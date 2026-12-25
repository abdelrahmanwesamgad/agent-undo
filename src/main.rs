use agent_undo::{clean, find_root, fmt_time, Store, DEFAULT_MAX_SIZE, DIR};
use notify::{RecursiveMode, Watcher};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::mpsc;
use std::time::{Duration, Instant};

// std's print macros panic when the reader is gone (`| head`); losing the rest of the text is fine, crashing is not.
macro_rules! print { ($($t:tt)*) => {{ let _ = std::io::Write::write_fmt(&mut std::io::stdout(), format_args!($($t)*)); }} }
macro_rules! println { ($($t:tt)*) => {{ let _ = std::io::Write::write_fmt(&mut std::io::stdout(), format_args!("{}\n", format_args!($($t)*))); }} }
macro_rules! eprintln { ($($t:tt)*) => {{ let _ = std::io::Write::write_fmt(&mut std::io::stderr(), format_args!("{}\n", format_args!($($t)*))); }} }

const HELP: &str = "agent-undo: snapshot/restore your working tree around AI coding agents

USAGE:
  agent-undo snap [label]           take a snapshot now
  agent-undo watch                  snapshot on every burst of file changes (Ctrl-C to stop)
  agent-undo run -- <cmd...>        snapshot, run cmd, snapshot again
  agent-undo log                    list snapshots
  agent-undo diff [id]              what a snapshot (default: latest) changed vs the one before it
  agent-undo restore <id> [path]    put the tree (or one path) back as of <id>
  agent-undo gc [--keep N]          drop old snapshots (default keep 50) and unused data

OPTIONS (snap/watch/run/restore):
  --max-size <bytes>                skip files bigger than this (default 1000000)

Snapshots live in ./.agent-undo. .gitignore is respected; binary files are skipped.";

fn die(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("agent-undo: {msg}");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // Everything after `--` belongs to `run`; only parse our flags before it.
    let split = args.iter().position(|a| a == "--");
    let tail: Vec<String> = split.map(|i| args.split_off(i + 1)).unwrap_or_default();
    if split.is_some() {
        args.pop();
    }
    let mut max_size = DEFAULT_MAX_SIZE;
    let mut keep = 50usize;
    let mut pos = vec![];
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--max-size" | "--keep" => {
                let Some(v) = it.next().and_then(|v| v.parse::<u64>().ok()) else {
                    return die(format!("{a} needs a number"));
                };
                if a == "--keep" { keep = v as usize } else { max_size = v }
            }
            "-h" | "--help" => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("agent-undo {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            _ if a.starts_with('-') => return die(format!("unknown option {}; try --help", clean(&a))),
            _ => pos.push(a),
        }
    }
    let Some(cmd) = pos.first().cloned() else {
        println!("{HELP}");
        return ExitCode::from(2);
    };
    if cmd == "help" {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if !["snap", "watch", "run", "log", "diff", "restore", "gc"].contains(&cmd.as_str()) {
        return die(format!("unknown command {}; try --help", clean(&cmd)));
    }
    if cmd == "run" && tail.is_empty() && pos.len() > 1 {
        return die(format!("put -- before the command: agent-undo run -- {}", clean(&pos[1..].join(" "))));
    }
    let max_args = match cmd.as_str() {
        "snap" => usize::MAX, // the label
        "restore" => 2,
        "diff" => 1,
        _ => 0,
    };
    if let Some(x) = pos[1..].get(max_args).or(tail.first().filter(|_| cmd != "run")) {
        return die(format!("unexpected argument {}; try --help", clean(x)));
    }
    let cwd = std::env::current_dir().expect("cwd");
    let creates = matches!(cmd.as_str(), "snap" | "watch" | "run");
    // Never snapshot (by way of) the home folder or anything above it: that is every file you have.
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).and_then(|h| std::fs::canonicalize(h).ok());
    let too_wide = |p: &Path| p.parent().is_none() || home.as_ref().is_some_and(|h| h.starts_with(p));
    let root = match find_root(&cwd).filter(|r| !(creates && too_wide(r))) {
        Some(r) => r,
        None if creates && too_wide(&cwd) => return die(format!("{} is too big to snapshot (your home folder or above); cd into the project first", cwd.display())),
        None if creates && cwd.components().any(|c| c.as_os_str() == ".git") => return die("this is inside .git; cd into the project first"),
        None if creates => cwd.clone(),
        None => return die("no .agent-undo here; run `agent-undo snap` first"),
    };
    let st = Store::new(root, max_size);
    match run(&st, &cwd, &cmd, &pos[1..], &tail, keep) {
        Ok(code) => code,
        Err(e) => die(e),
    }
}

fn snap_msg(st: &Store, label: &str) -> std::io::Result<()> {
    match st.snapshot(label)? {
        Some(s) => {
            println!("snapshot {} ({} files) {}", s.id, s.entries.len(), clean(&s.label));
            if s.entries.is_empty() {
                eprintln!("agent-undo: WARNING: this snapshot holds no files. If the folder is not empty, check .gitignore / .ignore here and in the folders above.");
            }
        }
        None => println!("no changes"),
    }
    Ok(())
}

/// A backup that silently leaves files out is worse than none: name them.
fn warn_unprotected(st: &Store) {
    let v = st.unprotected();
    if !v.is_empty() {
        let shown: Vec<String> = v.iter().take(5).map(|p| clean(p)).collect();
        let more = if v.len() > 5 { format!(" and {} more", v.len() - 5) } else { String::new() };
        eprintln!("agent-undo: WARNING: {} file(s) NOT backed up (binary, unreadable, ignored or over --max-size): {}{more}", v.len(), shown.join(", "));
    }
}

/// `restore` paths: as typed from where you are, or from the project root (as `diff` shows them).
fn scope_of(st: &Store, cwd: &Path, id: u32, arg: &str) -> std::io::Result<String> {
    let snap = st.get(id)?;
    let relative = |p: PathBuf| {
        let mut n = PathBuf::new();
        for c in p.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => drop(n.pop()),
                c => n.push(c),
            }
        }
        let rel = n.strip_prefix(&st.root).unwrap_or(&n).to_string_lossy().into_owned();
        if cfg!(windows) { rel.replace('\\', "/") } else { rel }
    };
    let p = Path::new(arg);
    let here = relative(cwd.join(p));
    // `.`, `./a`, `../a` and absolute paths say where they start
    if p.is_absolute() || matches!(p.components().next(), Some(Component::CurDir | Component::ParentDir)) {
        return Ok(here);
    }
    let top = relative(st.root.join(p));
    let known = |r: &str| {
        st.root.join(r).symlink_metadata().is_ok() || snap.entries.keys().any(|k| k == r || k.strip_prefix(r).is_some_and(|rest| rest.starts_with('/')))
    };
    match (here != top && known(&here), here != top && known(&top)) {
        (true, true) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{} could be {} or {}; write ./{} for the one in this folder, or give the full path", clean(arg), clean(&here), clean(&top), clean(arg)),
        )),
        (true, false) => Ok(here),
        _ => Ok(top),
    }
}

fn run(st: &Store, cwd: &Path, cmd: &str, pos: &[String], tail: &[String], keep: usize) -> std::io::Result<ExitCode> {
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, m.to_string());
    let not_an_id = |s: &str| format!("{} is not a snapshot number; `agent-undo log` lists them", clean(s));
    match cmd {
        "snap" => snap_msg(st, &pos.join(" ").trim().to_string().pipe(|l| if l.is_empty() { "manual".into() } else { l })).map(|()| warn_unprotected(st))?,
        "run" => {
            if tail.is_empty() {
                return Err(bad("usage: agent-undo run -- <cmd...>"));
            }
            let line = tail.join(" ");
            snap_msg(st, &format!("before: {line}"))?;
            warn_unprotected(st);
            // exit codes as a shell gives them: 127 not found, 126 cannot run, 128+n killed by signal n
            let status = Command::new(&tail[0]).args(&tail[1..]).status();
            if let Err(e) = &status {
                eprintln!("agent-undo: cannot run {}: {e}", clean(&tail[0]));
                return Ok(ExitCode::from(if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 }));
            }
            let status = status?;
            // the command's own exit code matters more than a failed second snapshot
            if let Err(e) = snap_msg(st, &format!("after: {line}")) {
                eprintln!("agent-undo: WARNING: no snapshot after the command: {e}");
            }
            #[cfg(unix)]
            let signal = std::os::unix::process::ExitStatusExt::signal(&status).map(|n| 128 + n);
            #[cfg(not(unix))]
            let signal = None;
            return Ok(ExitCode::from(status.code().or(signal).unwrap_or(1) as u8));
        }
        "watch" => {
            let (tx, rx) = mpsc::channel();
            let mut w = notify::recommended_watcher(tx).map_err(|e| bad(&e.to_string()))?;
            w.watch(&st.root, RecursiveMode::Recursive).map_err(|e| bad(&e.to_string()))?;
            // listen first, then snapshot: a change made in between is queued, not lost
            snap_msg(st, "watch start")?;
            warn_unprotected(st);
            println!("watching {} (Ctrl-C to stop)", st.root.display());
            let relevant = |e: &notify::Result<notify::Event>| match e {
                // access events include our own reads while taking a snapshot (Linux)
                Ok(ev) => !ev.kind.is_access() && ev.paths.iter().any(|p| {
                    !p.components().any(|c| c.as_os_str() == DIR || c.as_os_str() == ".git")
                }),
                Err(_) => false,
            };
            while let Ok(ev) = rx.recv() {
                if !relevant(&ev) {
                    continue;
                }
                // debounce: wait for 500 ms of quiet, but at most 10 s, so constant writes cannot block snapshots
                let burst = Instant::now();
                while burst.elapsed() < Duration::from_secs(10) && rx.recv_timeout(Duration::from_millis(500)).is_ok() {}
                // one bad moment (disk full, a permission) must not end the watching
                if let Err(e) = snap_msg(st, "watch") {
                    eprintln!("agent-undo: WARNING: snapshot failed, still watching: {e}");
                }
            }
        }
        "log" => {
            let snaps = st.list()?;
            let mut prev = None;
            for s in &snaps {
                let n = Store::changes(prev, s).len();
                println!("{:>4}  {}  {:>3} changed  {}", s.id, fmt_time(s.time), n, clean(&s.label));
                prev = Some(s);
            }
            for id in st.damaged() {
                println!("{id:>4}  damaged, cannot be restored");
            }
            if snaps.is_empty() {
                println!("no snapshots");
            }
        }
        "diff" => {
            let snaps = st.list()?;
            let id: u32 = match pos.first() {
                Some(s) => s.parse().map_err(|_| bad(&not_an_id(s)))?,
                None => snaps.last().ok_or_else(|| bad("no snapshots yet"))?.id,
            };
            let new = snaps.iter().find(|s| s.id == id).ok_or_else(|| bad("no such snapshot; see `agent-undo log`"))?;
            let old = snaps.iter().rev().find(|s| s.id < id);
            for (k, p) in Store::changes(old, new) {
                println!("{k} {}", clean(&p));
            }
            let d = st.diff(old, new)?;
            // piped (`> patch`) it stays exact; on a terminal the agent's escape sequences are not run
            if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
                print!("{}", agent_undo::clean_text(&d));
            } else {
                print!("{d}");
            }
        }
        "restore" => {
            let id: u32 = match pos.first() {
                Some(s) => s.parse().map_err(|_| bad(&not_an_id(s)))?,
                None => return Err(bad("usage: restore <id> [path]; `agent-undo log` lists the numbers")),
            };
            if pos.get(1).is_some_and(|p| p.is_empty()) {
                return Err(bad("the path is empty; leave it out to restore everything")); // e.g. an unset shell variable
            }
            let scope = pos.get(1).map(|p| scope_of(st, cwd, id, p)).transpose()?;
            // `restore 1 .` at the root means everything
            let scope = scope.as_deref().filter(|s| !s.is_empty());
            let (w, d, before) = st.restore(id, scope)?;
            println!("restored snapshot {id}: {w} written, {d} deleted (undo with `agent-undo restore {before}`)");
            let kept = st.kept(&st.get(id)?, scope);
            if !kept.is_empty() {
                let shown: Vec<String> = kept.iter().take(5).map(|p| clean(p)).collect();
                let more = if kept.len() > 5 { ", ..." } else { "" };
                println!("{} file(s) left as they are, snapshot {id} had no backup of them: {}{more}", kept.len(), shown.join(", "));
            }
        }
        "gc" => {
            if keep == 0 {
                return Err(bad("--keep 0 would delete every snapshot; to really do that, delete the .agent-undo folder"));
            }
            let (s, o) = st.gc(keep)?;
            println!("removed {s} snapshots, {o} objects");
        }
        _ => unreachable!("checked in main"),
    }
    Ok(ExitCode::SUCCESS)
}

trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> Pipe for T {}
