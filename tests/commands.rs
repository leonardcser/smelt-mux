//! Runs the commands like a user or an agent does.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Output, Stdio};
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

fn printed(output: Output) -> String {
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_terminal_runs_on_until_it_is_stopped() {
    let state = tempfile::tempdir().unwrap();
    let state = state.path();
    let line = "echo hello; exec sleep 100";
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

    printed(run(state, &["stop", &id]));
    assert_eq!(list(), serde_json::json!([]));
    let gone = run(state, &["text", &id]);
    assert_eq!(gone.status.code(), Some(1));
    let error = String::from_utf8(gone.stderr).unwrap();
    assert_eq!(error, format!("Error: no terminal {id}\n"));
}

#[test]
fn a_terminal_that_cannot_start_says_why() {
    let state = tempfile::tempdir().unwrap();
    let failed = run(state.path(), &["start", "--cwd=/no/such/place"]);
    assert_eq!(failed.status.code(), Some(1));
    let error = String::from_utf8(failed.stderr).unwrap();
    assert!(error.starts_with("Error: no such directory: /no/such/place"));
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
    let mut opened = || opened.find(|line| line.starts_with("{\"open\"")).unwrap();
    assert_eq!(opened(), r#"{"open":"/usr"}"#);
    assert_eq!(opened(), r#"{"open":"dev:~/code"}"#);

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
