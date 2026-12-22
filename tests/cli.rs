use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn au(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_agent-undo")).args(args).current_dir(dir).output().unwrap()
}
fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).to_string()
}

#[test]
fn restore_takes_a_path_written_the_way_this_system_does() {
    let d = tempdir().unwrap();
    fs::create_dir(d.path().join("src")).unwrap();
    fs::write(d.path().join("src/a.txt"), "one\n").unwrap();
    assert!(au(d.path(), &["snap"]).status.success());
    fs::write(d.path().join("src/a.txt"), "two\n").unwrap();
    let p = Path::new("src").join("a.txt");
    assert!(au(d.path(), &["restore", "1", p.to_str().unwrap()]).status.success());
    assert_eq!(fs::read_to_string(d.path().join("src/a.txt")).unwrap(), "one\n");
}

#[test]
fn read_only_files_do_not_stop_a_restore() {
    let d = tempdir().unwrap();
    let read_only = |name: &str| {
        let mut p = fs::metadata(d.path().join(name)).unwrap().permissions();
        p.set_readonly(true);
        fs::set_permissions(d.path().join(name), p).unwrap();
    };
    for f in ["a.txt", "z.txt"] {
        fs::write(d.path().join(f), "one\n").unwrap();
    }
    assert!(au(d.path(), &["snap"]).status.success());
    for f in ["a.txt", "new.txt", "z.txt"] {
        fs::write(d.path().join(f), "two\n").unwrap();
    }
    read_only("a.txt");
    read_only("new.txt");
    let o = au(d.path(), &["restore", "1"]);
    assert!(o.status.success(), "{o:?}");
    for f in ["a.txt", "z.txt"] {
        assert_eq!(fs::read_to_string(d.path().join(f)).unwrap(), "one\n");
    }
    assert!(!d.path().join("new.txt").exists());
}

#[test]
fn untracked_file_survives_shell_deletion() {
    let d = tempdir().unwrap();
    fs::write(d.path().join("notes.txt"), "precious\n").unwrap(); // untracked, no git at all
    let o = au(d.path(), &["run", "--", "sh", "-c", "rm notes.txt && echo new > other.txt"]);
    assert!(o.status.success(), "{o:?}");
    assert!(!d.path().join("notes.txt").exists());
    let log = out(&au(d.path(), &["log"]));
    assert!(log.contains("before:") && log.contains("after:"), "{log}");
    // snapshot 1 = before the command
    let r = au(d.path(), &["restore", "1"]);
    assert!(r.status.success(), "{r:?}");
    assert_eq!(fs::read_to_string(d.path().join("notes.txt")).unwrap(), "precious\n");
    assert!(!d.path().join("other.txt").exists(), "file created after snapshot is removed");
}

#[test]
fn run_propagates_exit_code() {
    let d = tempdir().unwrap();
    assert_eq!(au(d.path(), &["run", "--", "sh", "-c", "exit 7"]).status.code(), Some(7));
}

#[test]
fn restore_is_itself_undoable_and_path_scoped() {
    let d = tempdir().unwrap();
    fs::create_dir(d.path().join("src")).unwrap();
    fs::write(d.path().join("src/a.txt"), "v1\n").unwrap();
    fs::write(d.path().join("b.txt"), "b1\n").unwrap();
    au(d.path(), &["snap", "start"]); // 1
    fs::write(d.path().join("src/a.txt"), "v2\n").unwrap();
    fs::write(d.path().join("b.txt"), "b2\n").unwrap();
    au(d.path(), &["snap", "edited"]); // 2
    fs::write(d.path().join("b.txt"), "b3 unsaved\n").unwrap(); // work not yet snapshotted
    au(d.path(), &["restore", "1", "src"]); // safety snapshot 3 captures the unsaved work
    assert_eq!(fs::read_to_string(d.path().join("src/a.txt")).unwrap(), "v1\n");
    assert_eq!(fs::read_to_string(d.path().join("b.txt")).unwrap(), "b3 unsaved\n", "outside scope untouched");
    let log = out(&au(d.path(), &["log"]));
    assert!(log.contains("pre-restore 1"), "{log}");
    au(d.path(), &["restore", "3"]);
    assert_eq!(fs::read_to_string(d.path().join("src/a.txt")).unwrap(), "v2\n");
    assert_eq!(fs::read_to_string(d.path().join("b.txt")).unwrap(), "b3 unsaved\n");
}

#[test]
fn gitignore_binary_and_large_files_are_skipped_and_not_deleted() {
    let d = tempdir().unwrap();
    fs::write(d.path().join(".gitignore"), "secret.env\n").unwrap();
    fs::write(d.path().join("secret.env"), "KEY=1\n").unwrap();
    fs::write(d.path().join("img.bin"), [0u8, 1, 2, 3]).unwrap();
    fs::write(d.path().join("big.txt"), "x".repeat(5000)).unwrap();
    fs::write(d.path().join("a.txt"), "a\n").unwrap();
    au(d.path(), &["snap", "--max-size", "1000"]);
    let diff = out(&au(d.path(), &["diff", "1"]));
    assert!(diff.contains("A a.txt"), "{diff}");
    for skipped in ["secret.env", "img.bin", "big.txt"] {
        assert!(!diff.contains(&format!("A {skipped}")), "{skipped} should be skipped: {diff}");
    }
    fs::write(d.path().join("new.txt"), "n\n").unwrap();
    au(d.path(), &["restore", "1", "--max-size", "1000"]);
    assert!(!d.path().join("new.txt").exists());
    for kept in ["secret.env", "img.bin", "big.txt"] {
        assert!(d.path().join(kept).exists(), "{kept} must survive a restore");
    }
}

#[test]
fn diff_shows_unified_hunks_and_no_change_makes_no_snapshot() {
    let d = tempdir().unwrap();
    fs::write(d.path().join("f.txt"), "one\ntwo\n").unwrap();
    au(d.path(), &["snap"]);
    assert!(out(&au(d.path(), &["snap"])).contains("no changes"));
    fs::write(d.path().join("f.txt"), "one\nTWO\n").unwrap();
    au(d.path(), &["snap"]);
    let diff = out(&au(d.path(), &["diff", "2"]));
    assert!(diff.contains("M f.txt") && diff.contains("-two") && diff.contains("+TWO"), "{diff}");
}

#[test]
fn gc_keeps_newest_and_drops_unused_objects() {
    let d = tempdir().unwrap();
    for i in 0..4 {
        fs::write(d.path().join("f.txt"), format!("v{i}\n")).unwrap();
        au(d.path(), &["snap"]);
    }
    let g = out(&au(d.path(), &["gc", "--keep", "2"]));
    assert!(g.contains("removed 2 snapshots, 2 objects"), "{g}");
    let log = out(&au(d.path(), &["log"]));
    assert_eq!(log.lines().count(), 2, "{log}");
    // restoring a kept snapshot still works after gc
    assert!(au(d.path(), &["restore", "3"]).status.success());
    assert_eq!(fs::read_to_string(d.path().join("f.txt")).unwrap(), "v2\n");
}

/// Start `watch` and return once it is listening.
fn start_watch(dir: &std::path::Path) -> std::process::Child {
    use std::io::BufRead;
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-undo"))
        .arg("watch").current_dir(dir).stdout(std::process::Stdio::piped()).spawn().unwrap();
    let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(lines.any(|l| l.unwrap().starts_with("watching")));
    std::thread::spawn(move || lines.for_each(drop)); // keep the pipe open
    child
}

fn wait_for_snapshots(dir: &std::path::Path, n: usize, secs: u64) -> bool {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
        if out(&au(dir, &["log"])).lines().count() >= n { return true; }
        std::thread::sleep(Duration::from_millis(250));
    }
    false
}

#[test]
fn watch_snapshots_on_change() {
    let d = tempdir().unwrap();
    fs::write(d.path().join("w.txt"), "0\n").unwrap();
    let mut child = start_watch(d.path());
    fs::write(d.path().join("w.txt"), "1\n").unwrap();
    fs::write(d.path().join("created.txt"), "x\n").unwrap();
    let ok = wait_for_snapshots(d.path(), 2, 20);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(ok, "watch produced no second snapshot");
}

#[test]
fn watch_snapshots_during_constant_writes() {
    let d = tempdir().unwrap();
    fs::write(d.path().join("w.txt"), "0\n").unwrap();
    let mut child = start_watch(d.path());
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (s2, f) = (stop.clone(), d.path().join("busy.log"));
    let writer = std::thread::spawn(move || {
        let mut i = 0;
        while !s2.load(std::sync::atomic::Ordering::Relaxed) {
            i += 1;
            fs::write(&f, format!("{i}\n")).unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let ok = wait_for_snapshots(d.path(), 2, 25);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    writer.join().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(ok, "constant writes blocked every snapshot");
}

#[test]
fn diff_without_id_shows_the_latest_snapshot() {
    let d = tempdir().unwrap();
    fs::write(d.path().join("a.txt"), "1\n").unwrap();
    au(d.path(), &["snap"]);
    fs::write(d.path().join("a.txt"), "2\n").unwrap();
    au(d.path(), &["snap"]);
    let latest = out(&au(d.path(), &["diff"]));
    assert!(latest.contains("M a.txt"), "{latest}");
    assert_eq!(latest, out(&au(d.path(), &["diff", "2"])));
    assert!(!au(d.path(), &["diff", "x"]).status.success());
}

#[test]
fn snap_names_files_it_does_not_back_up() {
    let d = tempdir().unwrap();
    fs::write(d.path().join("a.txt"), "hi\n").unwrap();
    let o = au(d.path(), &["snap"]);
    assert!(!String::from_utf8_lossy(&o.stderr).contains("WARNING"));
    fs::write(d.path().join("logo.png"), b"P\0NG").unwrap();
    fs::write(d.path().join("big.csv"), "x".repeat(1_000_001)).unwrap();
    fs::write(d.path().join(".env"), "K=v\n").unwrap();
    fs::write(d.path().join(".gitignore"), ".env\nbuild/\n").unwrap();
    fs::create_dir(d.path().join("build")).unwrap();
    fs::write(d.path().join("build/x.bin"), b"\0").unwrap();
    let o = au(d.path(), &["snap"]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success() && err.contains("3 file(s) NOT backed up"), "{err}");
    assert!([".env (ignored)", "big.csv", "logo.png"].iter().all(|f| err.contains(f)) && !err.contains("x.bin"), "{err}");
}
