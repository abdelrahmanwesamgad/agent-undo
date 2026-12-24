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

#[test]
fn version_is_printed() {
    let o = Command::new(env!("CARGO_BIN_EXE_agent-undo")).arg("--version").output().unwrap();
    assert!(o.status.success());
    assert_eq!(String::from_utf8_lossy(&o.stdout), concat!("agent-undo ", env!("CARGO_PKG_VERSION"), "\n"));
}

#[test]
fn restore_keeps_files_the_snapshot_had_to_skip() {
    let d = tempfile::tempdir().unwrap();
    let p = |n: &str| d.path().join(n);
    let tool = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_agent-undo")).args(args).current_dir(d.path()).output().unwrap();
    std::fs::write(p("a.txt"), "a\n").unwrap();
    std::fs::write(p("big.csv"), "1,2,3\n".repeat(300_000)).unwrap(); // over --max-size
    std::fs::write(p("logo.bin"), [0u8; 50]).unwrap();
    std::fs::write(p("medium.txt"), "x".repeat(500)).unwrap();
    assert!(tool(&["snap", "--max-size", "100"]).status.success());
    // nothing backed up changed, so no new snapshot, but the skipped file must still be remembered
    std::fs::write(p("late.bin"), [0u8; 50]).unwrap();
    assert!(tool(&["snap", "--max-size", "100"]).status.success());
    // an agent cuts the skipped files down to small text files, and adds a new one
    for f in ["big.csv", "logo.bin", "late.bin", "new.txt"] {
        std::fs::write(p(f), "cut\n").unwrap();
    }
    let o = tool(&["restore", "1"]); // default --max-size: medium.txt is small enough now
    let out = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{out}");
    for f in ["big.csv", "logo.bin", "late.bin", "medium.txt"] {
        assert!(p(f).exists(), "{f} was deleted: {out}");
    }
    assert!(!p("new.txt").exists());
    assert!(out.contains("left as they are") && out.contains("big.csv"), "{out}");
    // gc leaves no list behind for a snapshot it removes
    assert!(tool(&["gc", "--keep", "1"]).status.success());
    assert_eq!(std::fs::read_dir(p(".agent-undo/snaps")).unwrap().count(), 2); // one snapshot and its list
}
