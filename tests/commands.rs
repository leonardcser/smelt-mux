//! Runs the commands like a user or an agent does.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn command(state: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_smelt-mux"));
    command.env("XDG_STATE_HOME", state).env("SHELL", "/bin/sh");
    command
}

fn run(state: &Path, args: &[&str]) -> Output {
    let mut command = command(state);
    command.arg("terminal").args(args).output().unwrap()
}

fn send(state: &Path, id: &str, bytes: &[u8]) -> Output {
    let mut child = command(state)
        .args(["terminal", "send", id])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    child.wait_with_output().unwrap()
}

fn printed(output: Output) -> String {
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_terminal_runs_on_until_it_is_stopped() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let line = "cd /usr; echo hello; exec sleep 100";
    let id = printed(run(
        state,
        &["start", "--name=greeter", "--cwd=/", "--", line],
    ));

    let deadline = Instant::now() + Duration::from_secs(10);
    while printed(run(state, &["text", &id])) != "hello" {
        assert!(Instant::now() < deadline);
    }
    let list =
        || -> serde_json::Value { serde_json::from_str(&printed(run(state, &["list"]))).unwrap() };
    let known = list();
    assert_eq!(known[0]["id"], id);
    assert_eq!(known[0]["name"], "greeter");
    assert_eq!(known[0]["cwd"], "/");
    assert_eq!(known[0]["foreground_cwd"], "/usr");

    printed(run(state, &["stop", &id]));
    assert_eq!(list(), serde_json::json!([]));
    let gone = run(state, &["text", &id]);
    assert_eq!(gone.status.code(), Some(1));
    let error = String::from_utf8(gone.stderr).unwrap();
    assert_eq!(error, format!("Error: no terminal {id}\n"));
}

#[test]
fn send_types_into_the_program_and_screen_leaves_out_scrollback() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let line = r"stty -echo; echo ready; read answer
        echo one; echo two; echo three; echo got:$answer; exit 23";
    let id = printed(run(state, &["start", "--size", "80", "3", "--", line]));
    wait_for(|| printed(run(state, &["text", &id])) == "ready");
    assert!(
        !send(state, &id, &vec![b'x'; 1024 * 1024 + 1])
            .status
            .success()
    );
    printed(send(state, &id, b"hel"));
    printed(send(state, &id, b"lo\r"));
    let waited = run(state, &["wait", &id]);
    assert_eq!(waited.status.code(), Some(23));
    assert!(waited.stdout.is_empty() && waited.stderr.is_empty());
    assert!(!run(state, &["send", &id]).status.success());
    wait_for(|| {
        let list: serde_json::Value =
            serde_json::from_str(&printed(run(state, &["list"]))).unwrap();
        list[0]["exit"] == serde_json::json!({"code":23})
    });
    let all = printed(run(state, &["text", &id]));
    let screen = printed(run(state, &["text", &id, "--screen"]));
    printed(run(state, &["stop", &id]));
    assert_eq!(all, "ready\none\ntwo\nthree\ngot:hello");
    assert_eq!(screen, "three\ngot:hello");
}

#[test]
fn follow_streams_new_bytes_and_returns_the_program_status() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let line = r"stty -echo; echo history
        for i in {1..10}; do read -t 1 answer && break; printf '.'; done
        printf '\033[31mend\033[0m'; exit 7";
    let id = printed(run(state, &["start", "--", "/bin/bash", "-c", line]));
    wait_for(|| printed(run(state, &["text", &id])).starts_with("history"));
    let mut follow = command(state)
        .args(["terminal", "follow", &id])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = follow.stdout.take().unwrap();
    let mut first = [0];
    stdout.read_exact(&mut first).unwrap();
    assert_eq!(first, [b'.']);
    printed(send(state, &id, b"\r"));
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    assert_eq!(follow.wait().unwrap().code(), Some(7));
    assert_eq!(rest.trim_start_matches('.'), "\x1b[31mend\x1b[0m");
    let styled = printed(run(state, &["text", &id, "--ansi"]));
    assert!(styled.ends_with("\x1b[0;38;5;1mend\x1b[0m"), "{styled:?}");
    printed(run(state, &["stop", &id]));
}

#[test]
fn ansi_capture_keeps_styles_aligned_after_wide_text_and_wraps() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let line = r"printf '界\033[1;38;2;9;40;255mabcdef\033[0m!'";
    let id = printed(run(state, &["start", "--size", "6", "3", "--", line]));
    printed(run(state, &["wait", &id]));
    let styled = printed(run(state, &["text", &id, "--screen", "--ansi"]));
    printed(run(state, &["stop", &id]));
    assert_eq!(styled, "界\x1b[0;1;38;2;9;40;255mabcdef\x1b[0m!");
}

#[test]
fn a_terminal_that_cannot_start_says_why() {
    let state = tempfile::tempdir().unwrap();
    let failed = run(state.path(), &["start", "--cwd=/no/such/place"]);
    assert_eq!(failed.status.code(), Some(1));
    let error = String::from_utf8(failed.stderr).unwrap();
    assert!(error.starts_with("Error: no such directory: /no/such/place"));
}

/// A program that shows a terminal, with a shell ready in `cwd`.
fn attach(state: &Path, cwd: &str) -> Child {
    let mut command = command(state);
    command.args(["terminal", "attach", "--shell", cwd]);
    let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
    command.spawn().unwrap()
}

/// The names of the files that the terminals have, and the ID in them.
fn files(state: &Path) -> Vec<String> {
    let files = std::fs::read_dir(state.join("smelt-mux/terminals"));
    let files = files.into_iter().flatten();
    files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn wait_for(what: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !what() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_ready_shell_is_a_terminal_only_once_asked_for() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let is_ready = || files(state).iter().any(|file| file.ends_with(".sock"));
    let start = |cwd: &str| {
        let mut shows = attach(state, "/");
        wait_for(is_ready);
        let ready = files(state).pop().unwrap();
        assert_eq!(printed(run(state, &["list"])), "[]");
        let ask = format!("{{\"start\":[\"{cwd}\",[90,30]]}}\n");
        let input = shows.stdin.as_mut().unwrap();
        input.write_all(ask.as_bytes()).unwrap();
        let mut answer = String::new();
        let mut output = BufReader::new(shows.stdout.take().unwrap());
        output.read_line(&mut answer).unwrap();
        let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
        let id = answer["Ok"].as_str().unwrap().to_owned();
        drop(shows.stdin.take());
        shows.wait().unwrap();
        let known: serde_json::Value =
            serde_json::from_str(&printed(run(state, &["list"]))).unwrap();
        assert_eq!(known.as_array().unwrap().len(), 1);
        assert_eq!(
            (&known[0]["id"], &known[0]["cwd"]),
            (&id.as_str().into(), &cwd.into())
        );
        printed(run(state, &["stop", &id]));
        wait_for(|| files(state).is_empty());
        ready.starts_with(&id)
    };
    assert!(start("/"));
    assert!(!start("/usr"));

    let mut unused = attach(state, "/");
    wait_for(is_ready);
    unused.kill().unwrap();
    unused.wait().unwrap();
    wait_for(|| files(state).is_empty());
}

#[test]
fn shared_reads_reject_ambiguous_names_and_keep_replies_with_their_clients() {
    let state = tempfile::tempdir_in("/tmp").unwrap();
    let state = state.path();
    let connect = || {
        let child = command(state)
            .args(["terminal", "accept", "guest"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let path = state.join(format!("smelt-mux/reads/guest/{}.sock", child.id()));
        wait_for(|| path.exists());
        child
    };
    let mut first = connect();
    let mut second = connect();
    let ambiguous = run(state, &["list", "--host", "@guest"]);
    assert!(!ambiguous.status.success());
    assert!(String::from_utf8_lossy(&ambiguous.stderr).contains("multiple apps"));
    assert!(second.wait().unwrap().success());

    let read = |id: &str| {
        command(state)
            .args(["terminal", "text", id])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut requests = BufReader::new(first.stdout.take().unwrap()).lines();
    let mut replies = first.stdin.take().unwrap();
    let mut abandoned = read("@guest/a");
    assert!(requests.next().unwrap().unwrap().contains(r#""id":"a""#));
    let next = read("@guest/b");
    abandoned.kill().unwrap();
    abandoned.wait().unwrap();
    replies.write_all(b"{\"Ok\":\"first\"}\n").unwrap();
    assert!(requests.next().unwrap().unwrap().contains(r#""id":"b""#));
    replies.write_all(b"{\"Ok\":\"second\"}\n").unwrap();
    assert_eq!(printed(next.wait_with_output().unwrap()), "second");
    let interrupted = read("@guest/c");
    assert!(requests.next().unwrap().is_ok());
    drop(replies);
    assert!(first.wait().unwrap().success());
    assert!(!interrupted.wait_with_output().unwrap().status.success());
}

#[test]
fn a_directory_opens_in_the_app_that_watches_the_machine() {
    let state = tempfile::tempdir().unwrap();
    let open = |place: &str| {
        let mut command = command(state.path());
        command.args(["open", place]).current_dir("/usr").output()
    };
    let unheard = open("bin/..").unwrap();
    let error = String::from_utf8(unheard.stderr).unwrap();
    assert_eq!(error, "Error: no smelt-mux shows this machine\n");

    let mut watch = command(state.path());
    watch.arg("watch");
    watch.stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut watch = watch.spawn().unwrap();
    let mut lines = BufReader::new(watch.stdout.take().unwrap()).lines();
    // It listens once it told how the machine is.
    assert!(lines.next().unwrap().unwrap().starts_with("{\"report\""));
    assert!(open("bin/..").unwrap().status.success());
    assert!(open("dev:~/code").unwrap().status.success());
    let mut opened = lines.map(Result::unwrap);
    let mut place = || opened.find(|line| line.starts_with("{\"open\"")).unwrap();
    assert_eq!(place(), r#"{"open":"/usr"}"#);
    assert_eq!(place(), r#"{"open":"dev:~/code"}"#);

    let id = printed(run(state.path(), &["start", "--", "sleep 20"]));
    printed(run(state.path(), &["focus", &id]));
    let focus = opened.find(|line| line.starts_with("{\"focus\"")).unwrap();
    assert_eq!(focus, format!(r#"{{"focus":"{id}"}}"#));
    printed(run(state.path(), &["stop", &id]));
    drop(watch.stdin.take());
    assert!(watch.wait().unwrap().success());
}

#[test]
fn a_linked_worktree_belongs_to_its_main_checkout() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path().canonicalize().unwrap();
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        // Whatever the config of the user says, such as to sign.
        git.env("GIT_CONFIG_GLOBAL", "/dev/null");
        git.args(["-c", "user.name=me", "-c", "user.email=me@example.invalid"]);
        let done = git.arg("-C").arg(&home).args(args).output().unwrap();
        assert!(done.status.success());
    };
    git(&["init", "-q", "app"]);
    git(&["-C", "app", "commit", "-q", "--allow-empty", "-m", "first"]);
    git(&["-C", "app", "worktree", "add", "-q", "../linked"]);
    for (from, to) in [("linked", "app"), ("app", "app"), (".", "")] {
        let mut command = command(&home);
        command.arg("main-checkout").arg(home.join(from));
        let main = printed(command.output().unwrap());
        assert_eq!(Path::new(&main), home.join(to));
    }
}
