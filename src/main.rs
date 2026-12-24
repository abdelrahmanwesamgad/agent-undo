use agent_undo::{clean, find_root, fmt_time, Store, DEFAULT_MAX_SIZE, DIR};
use notify::{RecursiveMode, Watcher};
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
    let root = match find_root(&cwd) {
        Some(r) => r,
        None if creates => cwd.clone(),
        None => return die("no .agent-undo here; run `agent-undo snap` first"),
    };
    let st = Store::new(root, max_size);
    match run(&st, &cmd, &pos[1..], &tail, keep) {
        Ok(code) => code,
        Err(e) => die(e),
    }
}

fn snap_msg(st: &Store, label: &str) -> std::io::Result<()> {
    match st.snapshot(label)? {
        Some(s) => println!("snapshot {} ({} files) {}", s.id, s.entries.len(), clean(&s.label)),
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

fn run(st: &Store, cmd: &str, pos: &[String], tail: &[String], keep: usize) -> std::io::Result<ExitCode> {
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidInput, m.to_string());
    match cmd {
        "snap" => snap_msg(st, &pos.join(" ").trim().to_string().pipe(|l| if l.is_empty() { "manual".into() } else { l })).map(|()| warn_unprotected(st))?,
        "run" => {
            if tail.is_empty() {
                return Err(bad("usage: agent-undo run -- <cmd...>"));
            }
            let line = tail.join(" ");
            snap_msg(st, &format!("before: {line}"))?;
            warn_unprotected(st);
            let status = Command::new(&tail[0]).args(&tail[1..]).status()?;
            snap_msg(st, &format!("after: {line}"))?;
            return Ok(ExitCode::from(status.code().unwrap_or(1) as u8));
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
                snap_msg(st, "watch")?;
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
            if snaps.is_empty() {
                println!("no snapshots");
            }
        }
        "diff" => {
            let snaps = st.list()?;
            let id: u32 = match pos.first() {
                Some(s) => s.parse().map_err(|_| bad("usage: diff [id]"))?,
                None => snaps.last().ok_or_else(|| bad("no snapshots yet"))?.id,
            };
            let new = snaps.iter().find(|s| s.id == id).ok_or_else(|| bad("no such snapshot"))?;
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
            let id: u32 = pos.first().and_then(|s| s.parse().ok()).ok_or_else(|| bad("usage: restore <id> [path]"))?;
            if pos.get(1).is_some_and(|p| p.is_empty()) {
                return Err(bad("the path is empty; leave it out to restore everything")); // e.g. an unset shell variable
            }
            // accept `./a` and absolute paths; otherwise paths are relative to the root, as `diff` shows them
            let scope = pos.get(1).map(|p| {
                let p = std::path::Path::new(p);
                let rel: std::path::PathBuf = p.strip_prefix(&st.root).unwrap_or(p).components().filter(|c| *c != std::path::Component::CurDir).collect();
                let rel = rel.to_string_lossy();
                if cfg!(windows) { rel.replace('\\', "/") } else { rel.into_owned() }
            });
            // `restore 1 .` means everything
            let scope = scope.as_deref().filter(|s| !s.is_empty());
            let (w, d) = st.restore(id, scope)?;
            println!("restored snapshot {id}: {w} written, {d} deleted (undo with the 'pre-restore' snapshot)");
            let kept = st.kept(&st.get(id)?, scope);
            if !kept.is_empty() {
                let shown: Vec<String> = kept.iter().take(5).map(|p| clean(p)).collect();
                let more = if kept.len() > 5 { ", ..." } else { "" };
                println!("{} file(s) left as they are, snapshot {id} had no backup of them: {}{more}", kept.len(), shown.join(", "));
            }
        }
        "gc" => {
            let (s, o) = st.gc(keep)?;
            println!("removed {s} snapshots, {o} objects");
        }
        _ => return Err(bad(&format!("unknown command {cmd}; try --help"))),
    }
    Ok(ExitCode::SUCCESS)
}

trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> Pipe for T {}
