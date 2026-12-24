//! Core: content-addressed snapshots of a working tree under `<root>/.agent-undo`.
use ignore::WalkBuilder;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DIR: &str = ".agent-undo";
pub const DEFAULT_MAX_SIZE: u64 = 1_000_000;

/// path (relative, '/' separated) -> (unix mode, sha256 hex)
pub type Entries = BTreeMap<String, (u32, String)>;

#[derive(Debug, Clone)]
pub struct Snap {
    pub id: u32,
    pub time: u64,
    pub label: String,
    pub entries: Entries,
    /// Files that were there but not backed up (binary, too big, unreadable). Restore must not take them for new files.
    pub skipped: BTreeSet<String>,
}

pub struct Store {
    pub root: PathBuf,
    pub max_size: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(unix)]
fn mode_of(m: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o777
}
#[cfg(not(unix))]
fn mode_of(_: &fs::Metadata) -> u32 {
    0o644
}

#[cfg(unix)]
fn set_mode(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(p, fs::Permissions::from_mode(mode));
}
#[cfg(not(unix))]
fn set_mode(_: &Path, _: u32) {}

/// Windows refuses to replace or delete a read-only file, which would stop a restore halfway.
#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
fn writable(p: &Path) {
    if let Ok(m) = fs::symlink_metadata(p) {
        let mut perm = m.permissions();
        if m.is_file() && perm.readonly() {
            perm.set_readonly(false);
            let _ = fs::set_permissions(p, perm);
        }
    }
}
#[cfg(not(windows))]
fn writable(_: &Path) {}

/// "YYYY-MM-DD HH:MM:SS" UTC.
pub fn fmt_time(t: u64) -> String {
    let (days, s) = ((t / 86400) as i64, t % 86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

/// Nearest ancestor of `from` that has a `.agent-undo` dir.
pub fn find_root(from: &Path) -> Option<PathBuf> {
    from.ancestors().find(|a| a.join(DIR).is_dir()).map(Path::to_path_buf)
}

/// Control characters (ESC, newline, ...) are replaced so snapshot labels and file names cannot inject terminal sequences.
pub fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { '?' } else { c }).collect()
}

/// File text for a terminal: newlines and tabs stay, every other control character (ESC, BEL, CR,
/// ...) is replaced, so content an agent wrote cannot retitle the terminal, write the clipboard
/// (OSC 52) or move the cursor to hide lines.
pub fn clean_text(s: &str) -> String {
    s.chars().map(|c| if c.is_control() && c != '\n' && c != '\t' { '?' } else { c }).collect()
}

fn valid_hash(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `.git` or our own store, under any name the disk may accept for it: `.GIT` on macOS and Windows,
/// `.git.` and the short name `GIT~1` on Windows.
fn reserved(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if cfg!(windows) && (n.starts_with("git~") || n.starts_with("agent-~")) {
        return true;
    }
    matches!(if cfg!(windows) { n.trim_end_matches(['.', ' ']) } else { &n }, ".git" | DIR)
}

/// A manifest path must be relative, inside the root, and never point into `.git` or our own store.
fn safe_rel(rel: &str) -> bool {
    !rel.is_empty() && rel.split('/').all(|c| !matches!(c, "" | "." | "..") && !reserved(c) && !c.contains('\\') && !(cfg!(windows) && c.contains(':')))
}

fn private_write(p: &Path, data: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)?.write_all(data)
}

fn is_binary(data: &[u8]) -> bool {
    data[..data.len().min(8192)].contains(&0)
}

fn is_ignore_file(rel: &str) -> bool {
    matches!(rel.rsplit('/').next(), Some(".gitignore" | ".ignore"))
}

fn in_scope(path: &str, scope: Option<&str>) -> bool {
    match scope {
        None => true,
        Some(s) => {
            let s = s.trim_end_matches('/');
            path == s || path.starts_with(&format!("{s}/"))
        }
    }
}

fn walk_error_path(e: &ignore::Error) -> Option<&Path> {
    match e {
        ignore::Error::WithPath { path, .. } => Some(path),
        ignore::Error::WithDepth { err, .. } | ignore::Error::WithLineNumber { err, .. } => walk_error_path(err),
        _ => None,
    }
}

/// Say what could not be done: "Permission denied (os error 13)" alone helps nobody.
fn ctx(what: impl std::fmt::Display) -> impl FnOnce(io::Error) -> io::Error {
    move |e| io::Error::new(e.kind(), format!("{what}: {e}"))
}

/// Remove `p` if it is a directory tree without any file. Symlinks count as files and are not followed.
fn remove_empty_dirs(p: &Path) {
    if fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
        for e in fs::read_dir(p).into_iter().flatten().flatten() {
            remove_empty_dirs(&e.path());
        }
        let _ = fs::remove_dir(p);
    }
}

impl Store {
    pub fn new(root: PathBuf, max_size: u64) -> Self {
        Store { root, max_size }
    }
    fn dir(&self) -> PathBuf {
        self.root.join(DIR)
    }

    /// One writer at a time: two snapshots at once would take the same id, and gc would delete data a snapshot is about to name.
    /// The lock goes away with the returned file, also when the process is killed.
    fn lock(&self) -> io::Result<fs::File> {
        let what = format!("cannot write the snapshot store in {}", clean(&self.dir().display().to_string()));
        fs::create_dir_all(self.dir().join("snaps")).map_err(ctx(&what))?;
        // copies of 0600 files (.env, keys) live here: keep the store owner-only
        set_mode(&self.dir(), 0o700);
        let f = fs::OpenOptions::new().write(true).create(true).truncate(false).open(self.dir().join("lock")).map_err(ctx(&what))?;
        f.lock().map_err(ctx(&what))?;
        Ok(f)
    }

    /// Files that would be snapshotted: .gitignore/.ignore respected (git repo or not),
    /// symlinks skipped, `.git` and our own store skipped. Size/binary filtering happens when reading.
    fn scan(&self) -> Vec<(String, PathBuf)> {
        self.walk().0
    }

    /// The files, then what could not be looked at: folders that cannot be read, and names we cannot record.
    fn walk(&self) -> (Vec<(String, PathBuf)>, Vec<String>, Vec<String>) {
        let (mut out, mut blind, mut unnamed) = (vec![], vec![], vec![]);
        let walk = WalkBuilder::new(&self.root)
            .hidden(false)
            .require_git(false)
            .filter_entry(|e| !e.file_name().to_str().is_some_and(reserved))
            .build();
        for e in walk {
            let e = match e {
                Ok(e) => e,
                Err(err) => {
                    let rel = walk_error_path(&err).and_then(|p| p.strip_prefix(&self.root).ok()).and_then(Path::to_str);
                    blind.extend(rel.filter(|r| !r.is_empty()).map(|r| if cfg!(windows) { r.replace('\\', "/") } else { r.to_string() }));
                    continue;
                }
            };
            let ft = match e.file_type() {
                Some(f) => f,
                None => continue,
            };
            if !ft.is_file() {
                continue;
            }
            // a name that is not UTF-8 would come back under another name
            let Some(path) = e.path().strip_prefix(&self.root).ok() else { continue };
            let Some(rel) = path.to_str() else {
                unnamed.push(path.to_string_lossy().into_owned());
                continue;
            };
            let rel = if cfg!(windows) { rel.replace('\\', "/") } else { rel.to_string() };
            // shortcut: names with control characters (tab, newline, CR, ESC) or, outside Windows, a backslash would break the manifest or the terminal; skipped.
            if rel.contains(|c: char| c.is_control() || c == '\\') {
                unnamed.push(rel);
                continue;
            }
            out.push((rel, e.into_path()));
        }
        (out, blind, unnamed)
    }

    /// Read a file if it is small and text; None means "not tracked by us".
    fn readable(&self, p: &Path) -> Option<(Vec<u8>, u32)> {
        let md = fs::symlink_metadata(p).ok()?;
        // a file swapped for a symlink after the walk must not be followed into the store
        if !md.file_type().is_file() || md.len() > self.max_size {
            return None;
        }
        let data = fs::read(p).ok()?;
        if is_binary(&data) {
            return None;
        }
        Some((data, mode_of(&md)))
    }

    /// Files a snapshot leaves out: too big, binary or unreadable, plus an ignored top-level `.env*`.
    pub fn unprotected(&self) -> Vec<String> {
        let skipped = |p: &Path| {
            let mut head = vec![];
            fs::metadata(p).map_or(true, |m| m.len() > self.max_size)
                || fs::File::open(p).and_then(|f| f.take(8192).read_to_end(&mut head)).is_err()
                || is_binary(&head)
        };
        let (files, blind, unnamed) = self.walk();
        // git cannot bring an ignored .env back either, so it is the one ignored file worth naming
        let mut out: Vec<String> = fs::read_dir(&self.root).into_iter().flatten().flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".env") && !files.iter().any(|(rel, _)| rel == n))
            .map(|n| format!("{n} (ignored)"))
            .collect();
        out.sort();
        out.extend(blind.into_iter().map(|d| format!("{d} (cannot be read)")));
        out.extend(unnamed.into_iter().map(|n| format!("{n} (unsupported file name)")));
        out.extend(files.into_iter().filter(|(_, p)| skipped(p)).map(|(rel, _)| rel));
        out
    }

    fn obj_path(&self, hash: &str) -> PathBuf {
        self.dir().join("objects").join(&hash[..2]).join(&hash[2..])
    }

    pub fn list(&self) -> io::Result<Vec<Snap>> {
        let d = self.dir().join("snaps");
        let mut snaps = vec![];
        if !d.is_dir() {
            return Ok(snaps);
        }
        for e in fs::read_dir(d)? {
            let e = e?;
            if let Some(s) = parse_snap(&e.path()) {
                snaps.push(s);
            }
        }
        snaps.sort_by_key(|s| s.id);
        Ok(snaps)
    }

    /// Ids of snapshot files that cannot be read back.
    pub fn damaged(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = fs::read_dir(self.dir().join("snaps"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| parse_snap(&e.path()).is_none())
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .collect();
        ids.sort();
        ids
    }

    pub fn get(&self, id: u32) -> io::Result<Snap> {
        self.list()?.into_iter().find(|s| s.id == id).ok_or_else(|| {
            let msg = if self.damaged().contains(&id) {
                format!("snapshot {id} is damaged and cannot be used; see `agent-undo log` for the others")
            } else {
                format!("no snapshot {id}; see `agent-undo log`")
            };
            io::Error::new(io::ErrorKind::NotFound, msg)
        })
    }

    /// Snapshot the tree. Returns None when nothing changed since the latest snapshot.
    pub fn snapshot(&self, label: &str) -> io::Result<Option<Snap>> {
        let _lock = self.lock()?;
        self.take(label, &[]).map(|(snap, ..)| snap)
    }

    fn store(&self, data: &[u8]) -> io::Result<String> {
        let hash: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
        let op = self.obj_path(&hash);
        // a crash can leave an empty or cut-off object behind: do not build on it
        if !fs::read(&op).is_ok_and(|old| old == data) {
            fs::create_dir_all(op.parent().unwrap())?;
            let tmp = op.with_extension("tmp");
            private_write(&tmp, data)?;
            fs::rename(&tmp, &op)?;
        }
        Ok(hash)
    }

    /// The name on disk of the regular file at `rel`, if it is not reached through a symlink.
    /// On a case-insensitive disk that can be `Readme` for `README`.
    fn real_file(&self, rel: &str) -> Option<String> {
        let (mut dir, mut name) = (self.root.clone(), String::new());
        for c in rel.split('/') {
            if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) || fs::symlink_metadata(dir.join(c)).is_err() {
                return None;
            }
            let names: Vec<String> = fs::read_dir(&dir).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
            let real = names.iter().find(|n| *n == c).or_else(|| names.iter().find(|n| n.to_lowercase() == c.to_lowercase())).map_or(c, |n| n);
            dir.push(real);
            name = if name.is_empty() { real.into() } else { format!("{name}/{real}") };
        }
        fs::symlink_metadata(&dir).is_ok_and(|m| m.is_file()).then_some(name)
    }

    /// Snapshot under the lock. `also` is backed up even if ignored, binary or too big. Returns what is backed up now, new snapshot or not,
    /// and the id of the snapshot that holds it.
    fn take(&self, label: &str, also: &[&String]) -> io::Result<(Option<Snap>, Entries, u32)> {
        let (mut entries, mut skipped) = (Entries::new(), BTreeSet::new());
        let (files, blind, _) = self.walk();
        skipped.extend(blind);
        for (rel, path) in files {
            let Some((data, mode)) = self.readable(&path) else {
                skipped.insert(rel);
                continue;
            };
            entries.insert(rel, (mode, self.store(&data)?));
        }
        for &rel in also {
            if entries.contains_key(rel) {
                continue;
            }
            let Some(rel) = self.real_file(rel).filter(|r| !entries.contains_key(r)) else { continue };
            let p = self.root.join(&rel);
            let err = |e: io::Error| io::Error::new(e.kind(), format!("nothing restored: cannot back up {} first: {e}", clean(&rel)));
            let (data, mode) = (fs::read(&p).map_err(err)?, mode_of(&fs::metadata(&p).map_err(err)?));
            skipped.remove(&rel);
            entries.insert(rel, (mode, self.store(&data)?));
        }
        let snaps = self.list()?;
        if let Some(l) = snaps.last().filter(|l| l.entries == entries) {
            if !skipped.is_subset(&l.skipped) {
                self.write_skipped(l.id, &skipped | &l.skipped)?;
            }
            return Ok((None, entries, l.id));
        }
        let snap = Snap {
            // past damaged files too: they are not ours to write over
            id: snaps.last().map(|l| l.id).max(self.damaged().pop()).unwrap_or(0)
                .checked_add(1).ok_or_else(|| io::Error::other("snapshot id overflow"))?,
            time: now(),
            label: label.replace('\n', " "),
            entries: entries.clone(),
            skipped,
        };
        // before the snapshot itself: a snapshot without its list would let restore delete those files
        self.write_skipped(snap.id, snap.skipped.clone())?;
        let mut text = format!("{}\n{}\n", snap.time, snap.label);
        for (p, (m, h)) in &snap.entries {
            text.push_str(&format!("{m:o}\t{h}\t{p}\n"));
        }
        let f = self.snap_path(snap.id);
        let tmp = f.with_extension("tmp");
        private_write(&tmp, text.as_bytes())?;
        fs::rename(&tmp, &f)?;
        let id = snap.id;
        Ok((Some(snap), entries, id))
    }

    fn snap_path(&self, id: u32) -> PathBuf {
        self.dir().join("snaps").join(format!("{id:08}"))
    }

    /// A file of its own, not lines in the snapshot: agent-undo 0.1.4 and older drop a snapshot with lines they do not know.
    fn write_skipped(&self, id: u32, paths: BTreeSet<String>) -> io::Result<()> {
        let f = self.snap_path(id).with_extension("skipped");
        let tmp = f.with_extension("skipped-tmp");
        private_write(&tmp, paths.into_iter().map(|p| p + "\n").collect::<String>().as_bytes())?;
        fs::rename(&tmp, &f)
    }

    /// Files `restore` leaves alone although they look like new ones: they were there, but not backed up.
    pub fn kept(&self, snap: &Snap, scope: Option<&str>) -> Vec<String> {
        snap.skipped.iter().filter(|p| in_scope(p, scope) && (self.root.join(p).is_dir() || self.readable(&self.root.join(p)).is_some())).cloned().collect()
    }

    /// Read an object and check it still hashes to its name (the store is writable by the agent).
    pub fn read_obj(&self, hash: &str) -> io::Result<Vec<u8>> {
        if !valid_hash(hash) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad object id"));
        }
        let data = fs::read(self.obj_path(hash)).map_err(ctx("saved data is missing from the snapshot store, so this snapshot cannot be used"))?;
        let got: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
        if got != hash {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("object {hash} is corrupt or was modified")));
        }
        Ok(data)
    }

    /// Write `data` at `rel` under the root without following symlinks: parent directories must be real
    /// directories, and the file is renamed into place so a symlink at the target is replaced, not written through.
    /// shortcut: a race between the check and the rename is still possible; std has no openat/O_NOFOLLOW walk.
    fn write_restored(&self, rel: &str, data: &[u8], mode: u32) -> io::Result<()> {
        let parts: Vec<&str> = rel.split('/').collect();
        let mut cur = self.root.clone();
        for c in &parts[..parts.len() - 1] {
            cur.push(c);
            match fs::symlink_metadata(&cur) {
                Ok(m) if m.is_dir() => {}
                Ok(_) => return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("refusing to restore through {}: not a real directory", clean(&cur.display().to_string())))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => fs::create_dir(&cur)?,
                Err(e) => return Err(e),
            }
        }
        let target = self.root.join(rel);
        remove_empty_dirs(&target); // in the way; a directory holding any file is left alone
        let tmp = target.with_file_name(format!(".agent-undo-restore-{}.tmp", std::process::id()));
        let _ = fs::remove_file(&tmp);
        {
            use std::io::Write;
            let mut o = fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(mode & 0o777); // never wider than intended, even before the explicit chmod below
            }
            o.open(&tmp)?.write_all(data)?;
        }
        set_mode(&tmp, mode & 0o777);
        writable(&target);
        fs::rename(&tmp, &target).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }

    /// Restore the tree (or just `scope`) to snapshot `id`. Takes a safety snapshot first,
    /// so a restore can itself be undone.
    /// Returns (written, deleted, id of the snapshot that holds what was there before).
    pub fn restore(&self, id: u32, scope: Option<&str>) -> io::Result<(usize, usize, u32)> {
        let _lock = self.lock()?;
        let snap = self.get(id)?;
        if scope.is_some() && !snap.entries.keys().any(|p| in_scope(p, scope)) && !self.scan().iter().any(|(p, _)| in_scope(p, scope)) {
            let msg = format!("nothing at {} in snapshot {id} or on disk (paths start at {})", clean(scope.unwrap_or(".")), self.root.display());
            return Err(io::Error::new(io::ErrorKind::NotFound, msg));
        }
        let wanted: Vec<_> = snap.entries.iter().filter(|(p, _)| in_scope(p, scope)).collect();
        // a missing or modified object must stop the restore before anything is touched
        for (_, (_, hash)) in &wanted {
            self.read_obj(hash)?;
        }
        // everything written over below is in here, whatever its size, type or ignore rules
        let (_, backed, before) = self.take(&format!("pre-restore {id}"), &wanted.iter().map(|(p, _)| *p).collect::<Vec<_>>())?;
        let (w, d) = self.apply(&snap, scope, &wanted, &backed).map_err(ctx(format!(
            "restore stopped partway; `agent-undo restore {before}` puts back what was there. Fix this and run it again"
        )))?;
        Ok((w, d, before))
    }

    /// The part of `restore` that changes files.
    fn apply(&self, snap: &Snap, scope: Option<&str>, wanted: &[(&String, &(u32, String))], backed: &Entries) -> io::Result<(usize, usize)> {
        let put = |rel: &str, mode: u32, hash: &str| -> io::Result<usize> {
            let target = self.root.join(rel);
            let data = self.read_obj(hash)?;
            let same = fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_file() && mode_of(&m) == mode)
                && fs::read(&target).ok().as_deref() == Some(&data[..]);
            if !same {
                self.write_restored(rel, &data, mode).map_err(ctx(clean(rel)))?;
            }
            Ok(!same as usize)
        };
        // Restoring one folder leaves a changed or deleted .gitignore above it as it is, so ask the snapshot's own rules too.
        let mut rules = vec![];
        if scope.is_some() {
            for (rel, (_, hash)) in snap.entries.iter().filter(|(p, _)| is_ignore_file(p)) {
                let mut b = ignore::gitignore::GitignoreBuilder::new(self.root.join(rel).parent().unwrap_or(&self.root));
                for l in String::from_utf8_lossy(&self.read_obj(hash)?).lines() {
                    let _ = b.add_line(None, l); // git skips a bad pattern as well
                }
                rules.extend(b.build());
            }
        }
        let was_ignored = |p: &Path| rules.iter().any(|g| p.starts_with(g.path()) && g.matched_path_or_any_parents(p, false).is_ignore());
        let (mut w, mut d) = (0, 0);
        // 1. ignore files first, or files they protect would look like new files in step 2.
        //    One that is blocked by something step 2 removes is written in step 3.
        for (rel, (mode, hash)) in wanted {
            if is_ignore_file(rel) {
                w += put(rel, *mode, hash).unwrap_or(0);
            }
        }
        // 2. Delete before writing: a new file may sit where a directory belongs (or the reverse), and on a
        //    case-insensitive disk `README` left for later would be the just restored `Readme`.
        //    Delete only files the snapshot above holds: step 1 can bring files into view that were ignored until now.
        for (rel, path) in self.scan() {
            // `skipped` also names folders that could not be read: nothing below one of those is new
            if snap.entries.contains_key(&rel) || Path::new(&rel).ancestors().any(|a| a.to_str().is_some_and(|a| snap.skipped.contains(a))) || !in_scope(&rel, scope) || was_ignored(&path) || !backed.contains_key(&rel) {
                continue;
            }
            writable(&path);
            fs::remove_file(&path).map_err(ctx(format!("cannot delete {}", clean(&rel))))?;
            d += 1;
            let mut p = path.parent();
            while let Some(dir) = p {
                if dir == self.root || fs::remove_dir(dir).is_err() {
                    break;
                }
                p = dir.parent();
            }
        }
        // 3. everything else
        for (rel, (mode, hash)) in wanted {
            w += put(rel, *mode, hash)?;
        }
        Ok((w, d))
    }

    /// Keep the newest `keep` snapshots, drop the rest and any unreferenced objects.
    /// Returns (snapshots removed, objects removed).
    pub fn gc(&self, keep: usize) -> io::Result<(usize, usize)> {
        let _lock = self.lock()?;
        // the data of a damaged snapshot looks unused, and may be the only copy left
        if let Some(id) = self.damaged().first() {
            let msg = format!("nothing removed: snapshot {id} is damaged, so its data would be lost. To give it up, delete {}", self.snap_path(*id).display());
            return Err(io::Error::new(io::ErrorKind::InvalidData, msg));
        }
        let snaps = self.list()?;
        let cut = snaps.len().saturating_sub(keep);
        for s in &snaps[..cut] {
            fs::remove_file(self.snap_path(s.id))?;
            let _ = fs::remove_file(self.snap_path(s.id).with_extension("skipped")); // missing in old stores
        }
        let live: std::collections::HashSet<&String> =
            snaps[cut..].iter().flat_map(|s| s.entries.values().map(|(_, h)| h)).collect();
        let mut objs = 0;
        let od = self.dir().join("objects");
        if od.is_dir() {
            for sub in fs::read_dir(&od)? {
                let sub = sub?.path();
                let prefix = sub.file_name().unwrap().to_string_lossy().to_string();
                for f in fs::read_dir(&sub)? {
                    let f = f?.path();
                    let hash = format!("{prefix}{}", f.file_name().unwrap().to_string_lossy());
                    if !live.contains(&hash) {
                        fs::remove_file(&f)?;
                        objs += 1;
                    }
                }
                let _ = fs::remove_dir(&sub);
            }
        }
        Ok((cut, objs))
    }

    /// Changes from `old` (None = empty) to `new`: (A|M|D, path).
    pub fn changes(old: Option<&Snap>, new: &Snap) -> Vec<(char, String)> {
        let empty = Entries::new();
        let o = old.map_or(&empty, |s| &s.entries);
        let mut v = vec![];
        for (p, (_, h)) in &new.entries {
            match o.get(p) {
                None => v.push(('A', p.clone())),
                Some((_, oh)) if oh != h => v.push(('M', p.clone())),
                _ => {}
            }
        }
        v.extend(o.keys().filter(|p| !new.entries.contains_key(*p)).map(|p| ('D', p.clone())));
        v.sort_by(|a, b| a.1.cmp(&b.1));
        v
    }

    /// Unified diff of snapshot `new` against `old` (None = empty).
    pub fn diff(&self, old: Option<&Snap>, new: &Snap) -> io::Result<String> {
        let mut out = String::new();
        for (kind, p) in Self::changes(old, new) {
            let text = |s: Option<&Snap>| -> io::Result<String> {
                match s.and_then(|s| s.entries.get(&p)) {
                    Some((_, h)) => Ok(String::from_utf8_lossy(&self.read_obj(h)?).into_owned()),
                    None => Ok(String::new()),
                }
            };
            let (a, b) = (text(old)?, text(Some(new))?);
            let (an, bn) = (if kind == 'A' { "/dev/null".into() } else { format!("a/{}", clean(&p)) },
                            if kind == 'D' { "/dev/null".into() } else { format!("b/{}", clean(&p)) });
            out.push_str(&similar::TextDiff::from_lines(&a, &b).unified_diff().header(&an, &bn).to_string());
        }
        Ok(out)
    }
}

fn parse_snap(p: &Path) -> Option<Snap> {
    let id: u32 = p.file_name()?.to_str()?.parse().ok()?;
    let text = fs::read_to_string(p).ok()?;
    if !text.ends_with('\n') {
        return None; // cut off: a shortened path would pass for another file
    }
    let mut lines = text.lines();
    let time = lines.next()?.parse().ok()?;
    let label = lines.next()?.to_string();
    let mut entries = Entries::new();
    for l in lines {
        let mut it = l.splitn(3, '\t');
        let (m, h, path) = (it.next()?, it.next()?, it.next()?);
        // the manifest is untrusted: drop the whole snapshot if any entry could escape the root or the store
        if !safe_rel(path) || !valid_hash(h) {
            return None;
        }
        entries.insert(path.to_string(), (u32::from_str_radix(m, 8).ok()? & 0o777, h.to_string()));
    }
    let skipped = fs::read_to_string(p.with_extension("skipped")).unwrap_or_default().lines().map(String::from).collect();
    Some(Snap { id, time, label, entries, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_format() {
        assert_eq!(fmt_time(0), "1970-01-01 00:00:00");
        assert_eq!(fmt_time(1_700_000_000), "2023-11-14 22:13:20");
    }

    #[test]
    fn scope_matching() {
        assert!(in_scope("src/a.rs", Some("src")));
        assert!(!in_scope("srcx/a.rs", Some("src")));
        assert!(in_scope("a.rs", Some("a.rs")));
        assert!(in_scope("x", None));
    }

    #[test]
    fn no_other_spelling_of_git_or_the_store() {
        for p in [".git/x", ".GIT/hooks/pre-commit", "a/.Git/x", ".Agent-Undo/x", "../x", "/x", "a\\..\\x"] {
            assert!(!safe_rel(p), "{p}");
        }
        for p in ["C:/x", "a:b", ".git./x", ".git /x", "GIT~1/x", "AGENT-~1/x"] {
            assert_eq!(safe_rel(p), !cfg!(windows), "{p}");
        }
        for p in [".gitignore", ".github/x", "git/x", "a.git/x"] {
            assert!(safe_rel(p), "{p}");
        }
    }

    #[test]
    fn binary_detect() {
        assert!(is_binary(&[1, 0, 2]));
        assert!(!is_binary(b"hello"));
    }
}
