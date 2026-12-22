//! Whatever happens to the tree, `restore` must bring back exactly what was snapshotted, and the
//! 'pre-restore' snapshot must bring back what was there before. Longer run: FUZZ_ITERS=5000
use agent_undo::{Store, DEFAULT_MAX_SIZE, DIR};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use tempfile::tempdir;

fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn go(d: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(d).unwrap().flatten() {
            if e.file_name() == DIR {
                continue;
            }
            if e.path().is_dir() {
                go(&e.path(), root, out);
            } else {
                out.insert(e.path().strip_prefix(root).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"), fs::read(e.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    go(root, root, &mut out);
    out
}
fn put(root: &Path, rel: &str, data: &[u8]) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}
/// Snapshot, run `change`, restore, compare; then undo the restore, compare.
fn check(before: &[(&str, &str)], change: impl Fn(&Path)) {
    let d = tempdir().unwrap();
    let st = Store::new(d.path().into(), DEFAULT_MAX_SIZE);
    before.iter().for_each(|(p, c)| put(d.path(), p, c.as_bytes()));
    let (want, id) = (tree(d.path()), st.snapshot("t").unwrap().unwrap().id);
    change(d.path());
    let changed = tree(d.path());
    st.restore(id, None).unwrap();
    assert_eq!(tree(d.path()), want);
    let pre = st.list().unwrap().iter().rev().find(|s| s.label.starts_with("pre-restore")).map(|s| s.id);
    if let Some(pre) = pre {
        st.restore(pre, None).unwrap();
        assert_eq!(tree(d.path()), changed);
    }
}

#[test]
fn file_replaced_by_a_directory() {
    check(&[("a", "file\n"), ("b", "b\n")], |d| {
        fs::remove_file(d.join("a")).unwrap();
        put(d, "a/x", b"new\n");
    });
}
#[test]
fn directory_replaced_by_a_file() {
    check(&[("a/x", "1\n"), ("a/y/z", "2\n")], |d| {
        fs::remove_dir_all(d.join("a")).unwrap();
        put(d, "a", b"file\n");
    });
}
#[test]
fn file_replaced_by_an_empty_directory() {
    check(&[("a", "file\n")], |d| {
        fs::remove_file(d.join("a")).unwrap();
        fs::create_dir_all(d.join("a/b/c")).unwrap();
    });
}
#[test]
fn name_changed_only_in_letter_case() {
    check(&[("Readme.md", "hi\n"), ("b", "b\n")], |d| fs::rename(d.join("Readme.md"), d.join("README.md")).unwrap());
}
#[test]
fn deleted_gitignore_does_not_get_ignored_files_deleted() {
    check(&[(".gitignore", "local.txt\n"), ("a", "1\n"), ("local.txt", "mine\n")], |d| fs::remove_file(d.join(".gitignore")).unwrap());
}

#[test]
fn restoring_one_folder_keeps_files_the_snapshot_ignored() {
    let d = tempdir().unwrap();
    let st = Store::new(d.path().into(), DEFAULT_MAX_SIZE);
    for (p, c) in [(".gitignore", "local.txt\ncache/\n"), ("src/a", "1\n"), ("src/local.txt", "mine\n"), ("src/cache/c", "c\n")] {
        put(d.path(), p, c.as_bytes());
    }
    let id = st.snapshot("t").unwrap().unwrap().id;
    fs::remove_file(d.path().join(".gitignore")).unwrap();
    put(d.path(), "src/a", b"2\n");
    put(d.path(), "src/new.txt", b"agent\n");
    st.restore(id, Some("src")).unwrap();
    let t = tree(d.path());
    assert_eq!(t.keys().collect::<Vec<_>>(), ["src/a", "src/cache/c", "src/local.txt"]);
    assert_eq!(t["src/a"], b"1\n");
}

#[test]
fn random_changes() {
    let n = std::env::var("FUZZ_ITERS").ok().and_then(|v| v.parse().ok()).unwrap_or(150);
    let seed = std::cell::Cell::new(0x9E37_79B9_7F4A_7C15u64);
    let below = |n: usize| {
        let mut x = seed.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        seed.set(x);
        (x % n as u64) as usize
    };
    // no directory names that differ only in case: on macOS an existing empty `c/` is reused for `C/` (documented)
    const NAMES: &[&str] = &["a", "A", "b/c", "b", "b/cc/d", "é.txt", "sp ace/#x", "-rf", "b/c/d/e", "..x", ".hidden/f"];
    const DATA: &[&str] = &["", "x", "x\n", "x\r\n", "مرحبا\n", "x\ty\n"];
    // clear whatever blocks the path, then write
    let force = |d: &Path, rel: &str, data: &[u8]| {
        for a in Path::new(rel).ancestors().skip(1).filter(|a| !a.as_os_str().is_empty()) {
            if d.join(a).is_file() {
                fs::remove_file(d.join(a)).unwrap();
            }
        }
        let _ = fs::remove_dir_all(d.join(rel));
        put(d, rel, data);
    };
    for _ in 0..n {
        let d = tempdir().unwrap();
        for _ in 0..1 + below(6) {
            force(d.path(), NAMES[below(NAMES.len())], DATA[below(DATA.len())].as_bytes());
        }
        let before = tree(d.path());
        let b: Vec<(&str, &str)> = before.iter().map(|(p, c)| (p.as_str(), std::str::from_utf8(c).unwrap())).collect();
        check(&b, |d| {
            for _ in 0..1 + below(6) {
                let p = NAMES[below(NAMES.len())];
                match below(4) {
                    0 => drop(fs::remove_file(d.join(p))),
                    1 => drop(fs::remove_dir_all(d.join(p))),
                    _ => force(d, p, DATA[below(DATA.len())].as_bytes()),
                }
            }
        });
    }
}
