//! Runs the app in a terminal like its user does.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use smelt_pty::{Exit, Terminal};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT: Duration = Duration::from_secs(20);

/// A machine with nothing on it yet. It ends all its terminals.
struct Home(TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        let write = |path: &str, text: &str| {
            let path = home.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("config/smelt-mux/config.toml", "auto_update = false\n");
        // It has no smelt, whatever is installed here.
        write("bin/smelt", "#!/bin/sh\necho 'no smelt here' >&2\nexit 1\n");
        let smelt = home.path().join("bin/smelt");
        let done = Command::new("chmod").arg("+x").arg(smelt).status();
        assert!(done.unwrap().success());
        std::fs::create_dir(home.path().join("project")).unwrap();
        home
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn env(&self) -> Vec<(String, String)> {
        let at = |path: &str| self.path().join(path).display().to_string();
        [
            ("HOME", at("")),
            ("XDG_CONFIG_HOME", at("config")),
            ("XDG_STATE_HOME", at("state")),
            ("XDG_CACHE_HOME", at("cache")),
            ("PATH", format!("{}:/usr/bin:/bin", at("bin"))),
            ("SHELL", "/bin/sh".into()),
            ("PS1", "$ ".into()),
            ("ENV", String::new()),
        ]
        .map(|(name, value)| (name.to_owned(), value))
        .into()
    }

    /// Runs the app, or a command of it.
    fn app(&self, args: &[&str]) -> App {
        self.watch(args, |_| {})
    }

    fn watch(
        &self,
        args: &[&str],
        report: impl Fn(smelt_pty::Event) + Send + Sync + 'static,
    ) -> App {
        let mut env = self.env();
        // Skip palette probing: late replies from a busy test PTY become shell input.
        env.push(("TERM".into(), "dumb".into()));
        let command = smelt_pty::Command {
            program: env!("CARGO_BIN_EXE_smelt-mux").into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            cwd: Some(self.path().join("project")),
            env,
        };
        let terminal = Terminal::spawn(command, report);
        terminal.resize(100, 30);
        terminal.focus(true);
        App(terminal)
    }

    fn terminals(&self, args: &[&str]) -> serde_json::Value {
        let mut command = Command::new(env!("CARGO_BIN_EXE_smelt-mux"));
        let output = command.arg("terminal").args(args).envs(self.env()).output();
        serde_json::from_slice(&output.unwrap().stdout).unwrap_or_default()
    }

    fn ids(&self) -> Vec<String> {
        let known = self.terminals(&["list"]);
        let known = known.as_array().into_iter().flatten();
        known
            .map(|it| it["id"].as_str().unwrap().to_owned())
            .collect()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        for id in self.ids() {
            self.terminals(&["stop", &id]);
        }
    }
}

struct App(Terminal);

impl App {
    fn screen(&self) -> String {
        let shown = self.0.snapshot();
        let lines = shown.lines[shown.screen..].iter();
        lines.map(|line| format!("{}\n", line.text)).collect()
    }

    /// Waits until the screen is so.
    async fn until(&self, what: &str, is: impl Fn(&str) -> bool) {
        let shows = async {
            while !is(&self.screen()) {
                sleep(Duration::from_millis(5)).await;
            }
        };
        let shown = timeout(WAIT, shows).await;
        assert!(shown.is_ok(), "never {what}:\n{}", self.screen());
    }

    async fn shows(&self, text: &str) {
        self.until(text, |screen| screen.contains(text)).await;
    }

    fn press(&self, keys: &str) {
        for key in keys.chars() {
            self.0.key(match key {
                '\n' => KeyCode::Enter.into(),
                key => KeyCode::Char(key).into(),
            });
        }
    }

    fn prefix(&self) {
        let prefix = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        self.0.key(prefix);
    }

    /// Presses a key after the prefix.
    fn command(&self, key: char) {
        self.prefix();
        self.press(&key.to_string());
    }

    async fn quit(self) {
        self.command('d');
        let ends = async {
            while self.0.is_running() {
                sleep(Duration::from_millis(5)).await;
            }
        };
        assert!(timeout(WAIT, ends).await.is_ok(), "{}", self.screen());
        assert_eq!(self.0.exit(), Some(Exit::Code(0)));
    }
}

fn split_prompts(screen: &str) -> bool {
    // A login shell can put the host name in its prompt, making it wrap.
    let mut halves = screen.lines().filter_map(|line| line.split_once('│'));
    halves.clone().any(|(left, _)| left.contains('$'))
        && halves.any(|(_, right)| right.contains('$'))
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_allowed_machine_can_read_terminals() {
    use std::os::unix::fs::PermissionsExt;

    let home = Home::new();
    // Leave room for a 63-byte host name in macOS's 104-byte socket path.
    let other = tempfile::Builder::new()
        .prefix("")
        .tempdir_in("/tmp")
        .unwrap();
    let binary = env!("CARGO_BIN_EXE_smelt-mux");
    let config = home.path().join("config/smelt-mux/config.toml");
    std::fs::write(
        config,
        "auto_update = false\nmachines = ['trusted', 'other']\nread_terminals_from = ['trusted']\n",
    )
    .unwrap();
    let name = sysinfo::System::host_name().unwrap();
    let name = name.split('.').next().unwrap();
    // Neither host supports watch. Only the trusted host should get a read channel.
    let ssh = home.path().join("bin/ssh");
    let script = format!(
        r#"#!/bin/sh
case "$*" in
  *' trusted '*accept*{name}*)
    # The first connection drops. The app should reconnect on its own.
    mkdir "$HOME/attempted" 2>/dev/null && exit 1
    XDG_STATE_HOME='{}' exec '{}' terminal accept '{name}' ;;
  *' other '*accept*) touch "$HOME/denied" ;;
  *' other '*watch*) touch "$HOME/watched" ;;
  *) exit 1 ;;
esac
"#,
        other.path().display(),
        binary
    );
    std::fs::write(&ssh, script).unwrap();
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let start = Command::new(binary)
        .envs(home.env())
        .args([
            "terminal",
            "start",
            "--",
            "/bin/sh",
            "-c",
            r"printf '\033[31mhello\033[0m'",
        ])
        .output()
        .unwrap();
    assert!(start.status.success());
    let id = String::from_utf8(start.stdout).unwrap();
    let id = id.trim();
    let remote = |args: &[&str]| {
        Command::new(binary)
            .envs(home.env())
            .env("XDG_STATE_HOME", other.path())
            .arg("terminal")
            .args(args)
            .output()
            .unwrap()
    };
    let host = format!("@{name}");
    let list = || remote(&["list", "--host", &host]);
    assert!(!list().status.success());
    let app = home.app(&[]);
    let watched = home.path().join("watched");
    timeout(WAIT, async {
        while !watched.exists() || !list().status.success() {
            sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "sharing as {host}: {}\n{}",
            String::from_utf8_lossy(&list().stderr),
            app.screen()
        )
    });
    assert!(!home.path().join("denied").exists());
    let records: serde_json::Value = serde_json::from_slice(&list().stdout).unwrap();
    assert_eq!(records[0]["id"], id);
    let target = format!("{host}/{id}");
    let text = remote(&["text", &target, "--screen", "--ansi"]);
    assert_eq!(text.stdout, b"\x1b[0;38;5;1mhello\x1b[0m\n");
    assert!(!remote(&["stop", &target]).status.success());
    app.quit().await;
    assert!(!list().status.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn terminals_run_on_with_their_place_while_the_app_is_gone() {
    let home = Home::new();
    let app = home.app(&["open", "."]);
    app.shows("$").await;
    app.press("echo left-$((40 + 2))\n");
    app.shows("left-42").await;
    app.command('%');
    app.until("split", split_prompts).await;
    app.press("echo right-$((40 + 3))\n");
    app.shows("right-43").await;
    app.quit().await;
    assert_eq!(home.ids().len(), 2);

    let app = home.app(&[]);
    app.shows("left-42").await;
    app.shows("right-43").await;
    // The one on the right still has the focus.
    app.press("echo again-$((40 + 4))\n");
    app.until("again on the right", |screen| {
        let mut lines = screen.lines();
        lines.any(|line| line.find("again-44").is_some_and(|at| at > 40))
    })
    .await;

    app.press("exit\n");
    app.until("one pane", |screen| !screen.contains("again-44"))
        .await;
    app.shows("left-42").await;
    app.command('x');
    app.shows("close").await;
    app.press("y");
    app.until("closed", |screen| !screen.contains("left-42"))
        .await;
    app.quit().await;
    assert!(home.ids().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paste_reaches_the_program_in_front_but_not_through_the_help() {
    let home = Home::new();
    let app = home.app(&["open", "."]);
    app.shows("$").await;
    app.command('?');
    app.shows("KEYS").await;
    app.0.paste("hidden");
    app.press("q");
    app.until("no help", |screen| !screen.contains("KEYS"))
        .await;
    app.0.paste("echo seen");
    app.shows("$ echo seen").await;
    assert!(!app.screen().contains("hidden"));
    app.quit().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn copy_mode_reads_the_screen_beneath_the_prefix_keys() {
    let home = Home::new();
    let (send, mut copies) = tokio::sync::mpsc::unbounded_channel();
    let app = home.watch(&["open", "."], move |event| {
        if let smelt_pty::Event::Copy(text) = event {
            let _ = send.send(text);
        }
    });
    app.shows("$").await;
    app.press("echo preview-$((40 + 2))\n");
    app.shows("preview-42").await;
    app.command('s');
    app.shows("projects").await;
    app.shows("preview-42").await;
    app.prefix();
    app.shows("split to the right").await;
    app.press("[");
    app.prefix();
    app.press("y");
    let text = timeout(WAIT, copies.recv()).await.unwrap().unwrap();
    assert!(
        text.contains("projects") && text.contains("preview-42") && text.contains('│'),
        "{text}"
    );
    assert!(!text.contains("split to the right"));
    app.command('?');
    app.shows("KEYS").await;
    app.command('[');
    app.press("GVy");
    let text = timeout(WAIT, copies.recv()).await.unwrap().unwrap();
    assert!(text.contains("KEYS"), "{text}");
    app.shows("KEYS").await;
    app.press("q");
    app.quit().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_machine_panel_reopens_where_it_was_dragged() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};

    let home = Home::new();
    let app = home.app(&["open", "."]);
    app.shows("$").await;
    app.command('m');
    app.shows("Machines").await;
    let screen = app.screen();
    let (row, line) = screen
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("Machines"))
        .unwrap();
    let column = line.find("Machines").unwrap();
    let mouse = |kind, column, row| {
        assert!(app.0.mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE
        }));
    };
    let left = MouseButton::Left;
    mouse(MouseEventKind::Down(left), column as u16, row as u16);
    mouse(MouseEventKind::Drag(left), 7, 4);
    mouse(MouseEventKind::Up(left), 7, 4);
    let moved = |s: &str| {
        s.lines()
            .nth(4)
            .is_some_and(|line| line.find("Machines") == Some(7))
    };
    app.until("panel moved", moved).await;
    app.quit().await;

    let app = home.app(&[]);
    app.shows("$").await;
    app.command('m');
    app.until("saved position", moved).await;
    app.quit().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn machine_panel_leaves_the_shell_and_help_in_control() {
    let home = Home::new();
    let app = home.app(&["open", "."]);
    app.shows("$").await;
    app.command('m');
    app.shows("Machines").await;
    app.0.paste("echo ");
    app.press("mjq\n");
    app.shows("$ echo mjq").await;
    assert!(app.screen().contains("Machines"));
    app.command('m');
    app.until("shell", |screen| !screen.contains("Machines"))
        .await;
    app.command('?');
    app.shows("KEYS").await;
    app.command('m');
    app.shows("RTT").await;
    app.press("q");
    app.until("panel over shell", |s| {
        !s.contains("KEYS") && s.contains("RTT")
    })
    .await;
    app.command('m');
    app.press("echo visible\n");
    app.shows("$ echo visible").await;
    app.quit().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn who_knows_no_keys_is_told_them() {
    let home = Home::new();
    let app = home.app(&[]);
    app.shows("open a terminal here").await;
    app.press("t");
    app.shows("$").await;
    app.prefix();
    app.shows("split to the right").await;
    app.press("%");
    app.until("split", |screen| {
        split_prompts(screen) && !screen.contains("split to the right")
    })
    .await;
    app.command('?');
    app.shows("any key more").await;
    app.press(" ");
    app.shows("any key back").await;
    assert!(app.screen().contains("wider list"));
    app.press(" ");
    app.until("no help", |screen| !screen.contains("KEYS"))
        .await;
    app.quit().await;
}
