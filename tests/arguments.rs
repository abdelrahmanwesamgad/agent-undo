//! Wrong arguments are errors, and `tool | head` must not crash.
#![cfg(unix)]
use std::process::{Command, Stdio};

#[test]
fn a_closed_stdout_is_not_a_crash() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a"), "a\n").unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let o = Command::new(env!("CARGO_BIN_EXE_agent-undo")).args(["snap"]).current_dir(d.path()).stdout(writer).stderr(Stdio::piped()).output().unwrap();
    assert!(!String::from_utf8_lossy(&o.stderr).contains("panicked"), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.status.code(), Some(0));
}

#[test]
fn wrong_arguments_are_errors_not_silent_success() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (d.path().join("a"), d.path().join("b"));
    let tool = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_agent-undo")).args(args).current_dir(d.path()).output().unwrap();
    std::fs::write(&a, "1\n").unwrap();
    std::fs::write(&b, "1\n").unwrap();
    assert!(tool(&["snap", "two words"]).status.success());
    std::fs::write(&a, "2\n").unwrap();
    std::fs::write(&b, "2\n").unwrap();
    for args in [&["restore", "1", "typo.txt"][..], &["restore", "1", ""], &["restore", "1", "a", "b"], &["diff", "1", "2"],
                 &["gc", "--kep", "1"], &["gc", "5"], &["log", "--bogus"], &["snap", "--label", "x"], &["run", "ls"]] {
        assert_eq!(tool(args).status.code(), Some(2), "{args:?}");
    }
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "2\n");
    // `./a` restores only a, `.` restores everything
    assert!(tool(&["restore", "1", "./a"]).status.success());
    assert_eq!((std::fs::read_to_string(&a).unwrap(), std::fs::read_to_string(&b).unwrap()), ("1\n".into(), "2\n".into()));
    assert!(tool(&["restore", "1", "."]).status.success());
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "1\n");
}
