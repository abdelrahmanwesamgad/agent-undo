//! What a careless or confused user does.
#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn au(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_agent-undo")).args(args).current_dir(dir).output().unwrap()
}
fn all(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}
fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap()
}
fn mode(p: &Path, m: u32) {
    fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
}
fn root_user(d: &Path) -> bool {
    let p = d.join("probe");
    fs::write(&p, "x").unwrap();
    mode(&p, 0o000);
    let r = fs::read(&p).is_ok();
    fs::remove_file(p).unwrap();
    r
}

#[test]
fn a_path_typed_in_a_subfolder_is_the_file_in_that_folder() {
    let t = tempdir().unwrap();
    let d = t.path();
    fs::create_dir(d.join("src")).unwrap();
    for f in ["a", "src/a", "src/only", "top"] {
        fs::write(d.join(f), "old\n").unwrap();
    }
    assert!(au(d, &["snap"]).status.success());
    for f in ["a", "src/a", "src/only", "top"] {
        fs::write(d.join(f), "new\n").unwrap();
    }
    let src = d.join("src");
    let o = au(&src, &["restore", "1", "a"]); // two files it could be: ask
    assert_eq!(o.status.code(), Some(2), "{}", all(&o));
    assert_eq!((read(&d.join("a")), read(&d.join("src/a"))), ("new\n".into(), "new\n".into()));
    assert!(au(&src, &["restore", "1", "./a"]).status.success());
    assert_eq!((read(&d.join("a")), read(&d.join("src/a"))), ("new\n".into(), "old\n".into()));
    assert!(au(&src, &["restore", "1", "only"]).status.success());
    assert_eq!(read(&d.join("src/only")), "old\n");
    assert!(au(&src, &["restore", "1", "top"]).status.success()); // from the root, as `diff` shows it
    assert_eq!(read(&d.join("top")), "old\n");
    fs::write(d.join("src/a"), "new\n").unwrap();
    assert!(au(&src, &["restore", "1", "."]).status.success()); // this folder, not the project
    assert_eq!((read(&d.join("a")), read(&d.join("src/a"))), ("new\n".into(), "old\n".into()));
}

#[test]
fn files_in_a_folder_that_could_not_be_read_are_not_deleted() {
    let t = tempdir().unwrap();
    let d = t.path();
    if root_user(d) {
        return;
    }
    fs::create_dir(d.join("locked")).unwrap();
    fs::write(d.join("locked/f"), "mine\n").unwrap();
    fs::write(d.join("a"), "a\n").unwrap();
    mode(&d.join("locked"), 0o000);
    let o = au(d, &["snap"]);
    mode(&d.join("locked"), 0o755);
    let r = au(d, &["restore", "1"]);
    assert!(d.join("locked/f").exists(), "restore deleted a file it never backed up: {}", all(&r));
    assert!(r.status.success() && read(&d.join("locked/f")) == "mine\n", "{}", all(&r));
    assert!(all(&o).contains("locked (cannot be read)"), "{}", all(&o));
}

#[test]
fn a_restore_that_stops_partway_says_how_to_get_back() {
    let t = tempdir().unwrap();
    let d = t.path();
    if root_user(d) {
        return;
    }
    fs::create_dir(d.join("ro")).unwrap();
    fs::write(d.join("ro/f"), "old\n").unwrap();
    assert!(au(d, &["snap"]).status.success());
    fs::write(d.join("ro/f"), "new\n").unwrap();
    mode(&d.join("ro"), 0o555);
    let o = au(d, &["restore", "1"]);
    mode(&d.join("ro"), 0o755);
    let msg = all(&o);
    assert!(!o.status.success() && msg.contains("ro/f") && msg.contains("agent-undo restore 2"), "{msg}");
}

#[test]
fn restoring_twice_still_names_the_snapshot_that_undoes_it() {
    let t = tempdir().unwrap();
    let d = t.path();
    fs::write(d.join("a"), "1\n").unwrap();
    au(d, &["snap"]);
    fs::write(d.join("a"), "2\n").unwrap();
    for n in [2, 3] {
        let o = au(d, &["restore", "1"]);
        assert!(all(&o).contains(&format!("agent-undo restore {n}")), "{}", all(&o));
    }
}

#[test]
fn a_damaged_snapshot_keeps_its_data_and_its_number() {
    let t = tempdir().unwrap();
    let d = t.path();
    fs::write(d.join("a"), "1\n").unwrap();
    au(d, &["snap"]);
    fs::write(d.join("a"), "2\n").unwrap();
    au(d, &["snap"]);
    let f = d.join(".agent-undo/snaps/00000002");
    let text = read(&f);
    fs::write(&f, &text[..text.len() - 1]).unwrap(); // cut off
    assert!(all(&au(d, &["log"])).contains("2  damaged"));
    assert!(all(&au(d, &["restore", "2"])).contains("damaged"));
    let o = au(d, &["gc"]);
    assert!(!o.status.success() && all(&o).contains("nothing removed"), "{}", all(&o));
    fs::write(d.join("a"), "3\n").unwrap();
    assert!(all(&au(d, &["snap"])).contains("snapshot 3 "));
    fs::write(&f, text).unwrap(); // repaired by hand: its data is still there
    assert!(au(d, &["restore", "2"]).status.success());
    assert_eq!(read(&d.join("a")), "2\n");
}

#[test]
fn changed_data_in_the_store_is_written_again_and_missing_data_is_explained() {
    let t = tempdir().unwrap();
    let d = t.path();
    fs::write(d.join("a"), "good\n").unwrap();
    au(d, &["snap"]);
    let objects = d.join(".agent-undo/objects");
    for sub in fs::read_dir(&objects).unwrap() {
        for f in fs::read_dir(sub.unwrap().path()).unwrap() {
            fs::write(f.unwrap().path(), "evil\n").unwrap(); // same length
        }
    }
    au(d, &["snap"]);
    fs::write(d.join("a"), "new\n").unwrap();
    assert!(au(d, &["restore", "1"]).status.success());
    assert_eq!(read(&d.join("a")), "good\n");
    fs::remove_dir_all(objects).unwrap();
    let o = au(d, &["restore", "1"]);
    assert!(!o.status.success() && all(&o).contains("saved data is missing"), "{}", all(&o));
}

#[test]
fn the_home_folder_and_git_folder_are_not_snapshotted() {
    let t = tempdir().unwrap();
    let home = t.path().join("home");
    let proj = home.join("proj");
    fs::create_dir_all(proj.join(".git")).unwrap();
    let run = |dir: &Path, args: &[&str]| Command::new(env!("CARGO_BIN_EXE_agent-undo")).args(args).current_dir(dir).env("HOME", &home).output().unwrap();
    for dir in [home.as_path(), t.path(), Path::new("/"), &proj.join(".git")] {
        let o = run(dir, &["snap"]);
        assert!(!o.status.success() && all(&o).contains("cd into the project"), "{dir:?}: {}", all(&o));
    }
    assert!(!home.join(".agent-undo").exists() && !proj.join(".git/.agent-undo").exists());
    // a store someone once made in the home folder must not swallow the project
    fs::create_dir(home.join(".agent-undo")).unwrap();
    assert!(run(&proj, &["snap"]).status.success());
    assert!(proj.join(".agent-undo").is_dir());
}

#[test]
fn run_passes_exit_codes_on_like_a_shell() {
    let t = tempdir().unwrap();
    let d = t.path();
    assert_eq!(au(d, &["run", "--", "false"]).status.code(), Some(1));
    assert_eq!(au(d, &["run", "--", "sh", "-c", "kill -TERM $$"]).status.code(), Some(143));
    let o = au(d, &["run", "--", "no-such-command"]);
    assert!(o.status.code() == Some(127) && all(&o).contains("cannot run no-such-command"), "{}", all(&o));
    assert!(all(&au(d, &["run", "ls"])).contains("run -- ls"));
}

#[test]
fn typos_help_and_keep_zero() {
    let t = tempdir().unwrap();
    let d = t.path();
    for args in [&["sanp"][..], &["restor", "1"]] {
        assert!(all(&au(d, args)).contains("unknown command"), "{args:?}");
    }
    assert!(au(d, &["help"]).status.success());
    assert!(all(&au(d, &["snap"])).contains("holds no files"));
    assert_eq!(au(d, &["gc", "--keep", "0"]).status.code(), Some(2));
    assert!(all(&au(d, &["log"])).contains("manual"));
    fs::write(d.join("new\nline"), "x\n").unwrap();
    fs::write(d.join("b"), "x\n").unwrap();
    assert!(all(&au(d, &["snap"])).contains("new?line (unsupported file name)"));
}

#[test]
fn watch_keeps_going_after_a_failed_snapshot() {
    let t = tempdir().unwrap();
    let d = t.path();
    if root_user(d) {
        return;
    }
    fs::write(d.join("a"), "1\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-undo")).arg("watch").current_dir(d).spawn().unwrap();
    let wait = |ok: &dyn Fn() -> bool| {
        let t = Instant::now();
        while !ok() && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let snaps = d.join(".agent-undo/snaps");
    wait(&|| snaps.join("00000001").exists());
    mode(&snaps, 0o000); // the next snapshot fails (the lock step puts the store back to 0700, not this)
    fs::write(d.join("a"), "2\n").unwrap();
    std::thread::sleep(Duration::from_secs(2));
    mode(&snaps, 0o700);
    fs::write(d.join("a"), "3\n").unwrap();
    wait(&|| snaps.join("00000002").exists());
    let alive = child.try_wait().unwrap().is_none();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(alive && snaps.join("00000002").exists());
}

#[test]
fn a_word_instead_of_a_snapshot_number_says_so() {
    let t = tempdir().unwrap();
    let d = t.path();
    fs::write(d.join("a"), "x\n").unwrap();
    assert!(au(d, &["snap"]).status.success());
    for args in [&["restore", "abc"][..], &["diff", "latest"][..]] {
        let o = au(d, args);
        assert!(!o.status.success(), "{args:?}");
        assert!(all(&o).contains("is not a snapshot number") && all(&o).contains("agent-undo log"), "{args:?}: {}", all(&o));
    }
    assert!(all(&au(d, &["restore"])).contains("agent-undo log"));
    assert_eq!(read(&d.join("a")), "x\n");
}
