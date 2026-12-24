//! Security regression tests: a store under `.agent-undo` sits inside the directory an agent can write to,
//! so everything read back from it (manifests, objects) is untrusted. All data here is fake.
#![cfg(unix)]
use sha2::{Digest, Sha256};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::{Command, Output};
use tempfile::tempdir;

fn au(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_agent-undo")).args(args).current_dir(dir).output().unwrap()
}
fn sha(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}
/// Plant an object and a snapshot manifest the way a hostile agent could.
fn plant(proj: &Path, id: u32, label: &str, entries: &[(&str, &str, &str)], objects: &[(&str, &[u8])]) {
    let store = proj.join(".agent-undo");
    fs::create_dir_all(store.join("snaps")).unwrap();
    for (h, data) in objects {
        let p = store.join("objects").join(&h[..2]);
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join(&h[2..]), data).unwrap();
    }
    let mut t = format!("1\n{label}\n");
    for (m, h, p) in entries {
        t += &format!("{m}\t{h}\t{p}\n");
    }
    fs::write(store.join("snaps").join(format!("{id:08}")), t).unwrap();
}
/// project dir `proj` next to an `outside` dir that must never be touched
fn setup() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let d = tempdir().unwrap();
    let proj = d.path().join("proj");
    let outside = d.path().join("outside");
    fs::create_dir(&proj).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(proj.join("keep.txt"), "keep\n").unwrap();
    assert!(au(&proj, &["snap"]).status.success());
    (d, proj, outside)
}

#[test]
fn planted_manifest_cannot_write_outside_root() {
    let (d, proj, outside) = setup();
    let evil = b"pwned\n";
    let h = sha(evil);
    let abs = outside.join("abs.txt");
    plant(&proj, 2, "x", &[("644", &h, "../outside/rel.txt"), ("644", &h, abs.to_str().unwrap())], &[(&h, evil)]);
    let _ = au(&proj, &["restore", "2"]);
    assert!(!outside.join("rel.txt").exists(), "relative traversal wrote outside the root");
    assert!(!abs.exists(), "absolute path wrote outside the root");
    drop(d);
}

#[test]
fn planted_manifest_cannot_write_into_git_or_store() {
    let (_d, proj, _o) = setup();
    fs::create_dir_all(proj.join(".git/hooks")).unwrap();
    let evil = b"#!/bin/sh\necho pwned\n";
    let h = sha(evil);
    for (id, name) in [(2, ".git/hooks/pre-commit"), (3, ".GIT/hooks/pre-commit")] {
        plant(&proj, id, "x", &[("755", &h, name)], &[(&h, evil)]);
        let _ = au(&proj, &["restore", &id.to_string()]);
    }
    assert!(!proj.join(".git/hooks/pre-commit").exists(), "restore planted a git hook");
}

#[test]
fn planted_hash_cannot_read_arbitrary_files() {
    let (_d, proj, outside) = setup();
    fs::write(outside.join("secret.txt"), "TOPSECRET\n").unwrap();
    // object path = .agent-undo/objects/ab/../../../../outside/secret.txt
    plant(&proj, 2, "x", &[("644", "ab../../../../outside/secret.txt", "stolen.txt")], &[]);
    fs::create_dir_all(proj.join(".agent-undo/objects/ab")).unwrap();
    let _ = au(&proj, &["restore", "2"]);
    assert!(!proj.join("stolen.txt").exists(), "arbitrary file read through a crafted hash");
}

#[test]
fn tampered_object_is_not_restored() {
    let (_d, proj, _o) = setup();
    let h = sha(b"keep\n");
    let p = proj.join(".agent-undo/objects").join(&h[..2]).join(&h[2..]);
    fs::write(&p, "tampered\n").unwrap();
    fs::write(proj.join("keep.txt"), "changed\n").unwrap();
    let o = au(&proj, &["restore", "1"]);
    assert!(!o.status.success());
    assert_eq!(fs::read_to_string(proj.join("keep.txt")).unwrap(), "changed\n");
}

#[test]
fn restore_does_not_follow_a_symlink_at_the_target() {
    let (_d, proj, outside) = setup();
    fs::write(outside.join("victim.txt"), "victim\n").unwrap();
    fs::remove_file(proj.join("keep.txt")).unwrap();
    symlink(outside.join("victim.txt"), proj.join("keep.txt")).unwrap();
    let _ = au(&proj, &["restore", "1"]);
    assert_eq!(fs::read_to_string(outside.join("victim.txt")).unwrap(), "victim\n", "wrote through a symlink");
    assert_eq!(fs::read_to_string(proj.join("keep.txt")).unwrap(), "keep\n");
    assert!(!fs::symlink_metadata(proj.join("keep.txt")).unwrap().file_type().is_symlink());
}

#[test]
fn restore_does_not_follow_a_symlinked_parent_dir() {
    let d = tempdir().unwrap();
    let proj = d.path().join("proj");
    let outside = d.path().join("outside");
    fs::create_dir_all(proj.join("src")).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(proj.join("src/a.txt"), "orig\n").unwrap();
    assert!(au(&proj, &["snap"]).status.success());
    fs::remove_dir_all(proj.join("src")).unwrap();
    symlink(&outside, proj.join("src")).unwrap();
    let _ = au(&proj, &["restore", "1"]);
    assert!(!outside.join("a.txt").exists(), "wrote through a symlinked directory");
}

#[test]
fn store_is_private_and_modes_are_preserved() {
    let d = tempdir().unwrap();
    fs::write(d.path().join(".env"), "KEY=fake\n").unwrap();
    fs::set_permissions(d.path().join(".env"), fs::Permissions::from_mode(0o600)).unwrap();
    assert!(au(d.path(), &["snap"]).status.success());
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&d.path().join(".agent-undo")), 0o700, "store dir readable by others");
    let h = sha(b"KEY=fake\n");
    let obj = d.path().join(".agent-undo/objects").join(&h[..2]).join(&h[2..]);
    assert_eq!(mode(&obj) & 0o077, 0, "object copy of a 0600 file is readable by others");
    fs::remove_file(d.path().join(".env")).unwrap();
    assert!(au(d.path(), &["restore", "1"]).status.success());
    assert_eq!(mode(&d.path().join(".env")), 0o600);
}

#[test]
fn planted_mode_cannot_set_setuid() {
    let (_d, proj, _o) = setup();
    let data = b"x\n";
    let h = sha(data);
    plant(&proj, 2, "x", &[("4755", &h, "suid.txt")], &[(&h, data)]);
    let _ = au(&proj, &["restore", "2"]);
    if let Ok(m) = fs::metadata(proj.join("suid.txt")) {
        assert_eq!(m.permissions().mode() & 0o7000, 0, "special mode bits restored");
    }
}

#[test]
fn terminal_escapes_in_labels_and_paths_are_not_printed() {
    let (_d, proj, _o) = setup();
    let data = b"x\n";
    let h = sha(data);
    plant(&proj, 2, "\x1b]0;PWNED\x07label", &[("644", &h, "a\x1b[2Jname.txt")], &[(&h, data)]);
    for args in [&["log"][..], &["diff", "2"][..]] {
        let o = au(&proj, args);
        assert!(!o.stdout.contains(&0x1b), "{:?} printed a raw ESC: {}", args, String::from_utf8_lossy(&o.stdout));
    }
}

#[test]
fn huge_snapshot_id_does_not_panic() {
    let (_d, proj, _o) = setup();
    plant(&proj, u32::MAX, "x", &[], &[]);
    let o = au(&proj, &["snap", "again"]);
    assert_ne!(o.status.code(), Some(101), "panicked: {}", String::from_utf8_lossy(&o.stderr));
}

/// File content printed by `diff` comes from files an agent wrote: on a terminal its escape
/// sequences (title, clipboard via OSC 52, cursor moves that hide lines) must not reach the terminal.
#[test]
fn diff_text_for_a_terminal_keeps_lines_and_drops_escapes() {
    let raw = "+ok\tline\n+\x1b]52;c;ZXZpbA==\x07hidden\n+\x1b[2Kerased\r\n";
    let safe = agent_undo::clean_text(raw);
    assert!(!safe.contains('\x1b') && !safe.contains('\x07') && !safe.contains('\r'), "{safe:?}");
    assert_eq!(safe.lines().count(), raw.lines().count());
    assert!(safe.contains("+ok\tline"));
    assert!(safe.contains("hidden") && safe.contains("erased"));
}
