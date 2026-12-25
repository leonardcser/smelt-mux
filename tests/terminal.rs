//! Runs terminals like a user or an agent does.

use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn run(state: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_smelt-mux"))
        .arg("terminal")
        .args(args)
        .env("XDG_STATE_HOME", state)
        .env("SHELL", "/bin/sh")
        .output()
        .unwrap()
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
