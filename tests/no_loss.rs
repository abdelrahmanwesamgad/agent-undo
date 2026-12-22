//! Whatever a restore overwrites or deletes must come back with the snapshot it took first.
use std::fs;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn cmd(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_agent-undo"));
    c.args(args).current_dir(dir).stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}
fn au(dir: &Path, args: &[&str]) -> Output {
    let o = cmd(dir, args).output().unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    o
}
fn ids(dir: &Path) -> Vec<String> {
    String::from_utf8(au(dir, &["log"]).stdout).unwrap().lines().map(|l| l.split_whitespace().next().unwrap().to_string()).collect()
}

#[test]
fn a_restore_can_always_be_undone() {
    let big = "new line\n".repeat(150_000);
    // (file, content at the snapshot, .gitignore afterwards, content afterwards)
    let cases: &[(&str, Option<&str>, &str, &str)] = &[
        ("grew.csv", Some("old\n"), "t\n", &big),
        ("sub/db", Some("old\n"), "t\n", "new\0data"),
        ("c.ini", Some("old\n"), "t\nc.ini\n", "mine\n"),
        (".env", None, "t\n.env\n", "KEY=fake\n"),
    ];
    for (file, before, ignore, after) in cases {
        let t = tempfile::tempdir().unwrap();
        let (d, p) = (t.path(), t.path().join(file));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(d.join(".gitignore"), "t\n").unwrap();
        if let Some(b) = before {
            fs::write(&p, b).unwrap();
        }
        au(d, &["snap"]);
        fs::write(d.join(".gitignore"), ignore).unwrap();
        fs::write(&p, after).unwrap();
        au(d, &["restore", "1"]);
        if let Some(b) = before {
            assert_eq!(&fs::read_to_string(&p).unwrap(), b, "{file}");
        }
        au(d, &["restore", ids(d).last().unwrap()]);
        assert!(fs::read_to_string(&p).unwrap() == *after, "{file} lost");
    }
}

#[test]
fn snapshots_taken_at_once_are_all_kept() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    for i in 0..200 {
        fs::write(d.join(format!("f{i}")), format!("{i}\n")).unwrap();
    }
    let mut made = 0;
    for round in 0..8 {
        let ps: Vec<_> = (0..5).map(|k| {
            fs::write(d.join(format!("w{k}")), format!("{round} {k}\n")).unwrap();
            cmd(d, &["snap"]).spawn().unwrap()
        }).collect();
        for p in ps {
            let o = p.wait_with_output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            made += o.stdout.starts_with(b"snapshot ") as usize;
        }
    }
    assert_eq!(ids(d).len(), made);
}

#[test]
fn a_cut_off_object_is_written_again() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    fs::write(d.join("a"), "precious\n").unwrap();
    au(d, &["snap"]);
    for sub in fs::read_dir(d.join(".agent-undo/objects")).unwrap() {
        for f in fs::read_dir(sub.unwrap().path()).unwrap() {
            fs::write(f.unwrap().path(), "").unwrap();
        }
    }
    au(d, &["snap"]);
    fs::remove_file(d.join("a")).unwrap();
    au(d, &["restore", "1"]);
    assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "precious\n");
}

#[cfg(unix)]
#[test]
fn a_backslash_in_a_name_is_not_a_folder() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    fs::create_dir(d.join("a")).unwrap();
    fs::write(d.join("a/b"), "right\n").unwrap();
    fs::write(d.join("a\\b"), "other\n").unwrap();
    au(d, &["snap"]);
    fs::write(d.join("a/b"), "changed\n").unwrap();
    au(d, &["restore", "1"]);
    assert_eq!(fs::read_to_string(d.join("a/b")).unwrap(), "right\n");
    assert_eq!(fs::read_to_string(d.join("a\\b")).unwrap(), "other\n");
}

/// A planted snapshot must not make restore copy a file from outside the project into the store.
#[cfg(unix)]
#[test]
fn the_safety_snapshot_does_not_read_through_a_symlink() {
    let (t, o) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let d = t.path();
    fs::write(o.path().join("key"), "outside\n").unwrap();
    fs::create_dir(d.join("s")).unwrap();
    fs::write(d.join("s/key"), "inside\n").unwrap();
    au(d, &["snap"]);
    fs::remove_dir_all(d.join("s")).unwrap();
    std::os::unix::fs::symlink(o.path(), d.join("s")).unwrap();
    let r = cmd(d, &["restore", "1"]).output().unwrap();
    assert!(!r.status.success());
    let last = ids(d).last().unwrap().clone();
    let diff = au(d, &["diff", &last]);
    assert!(!String::from_utf8_lossy(&diff.stdout).contains("outside"));
    assert_eq!(fs::read_to_string(o.path().join("key")).unwrap(), "outside\n");
}

/// macOS: `README` and `Readme` are one file. The binary one on disk must be saved before the old text one replaces it.
#[test]
fn a_renamed_in_case_and_binary_file_comes_back() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path();
    fs::write(d.join("README"), "old\n").unwrap();
    au(d, &["snap"]);
    fs::remove_file(d.join("README")).unwrap();
    fs::write(d.join("Readme"), "new\0").unwrap();
    au(d, &["restore", "1"]);
    assert_eq!(fs::read_to_string(d.join("README")).unwrap(), "old\n");
    au(d, &["restore", ids(d).last().unwrap()]);
    assert_eq!(fs::read_to_string(d.join("Readme")).unwrap(), "new\0");
}
