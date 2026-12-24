# agent-undo

**Your AI agent deleted your work? Get it back.** `agent-undo` keeps snapshots of your project folder, so one command brings back files an agent deleted or overwrote, even ones you never committed.

```console
$ agent-undo watch            # leave this running while the agent works
$ agent-undo log              # find the snapshot from before it went wrong
$ agent-undo restore 1        # everything is back
```

It watches the folder itself, so it does not matter which agent (Codex, Claude Code, Cursor) or which command changed the file. Every restore can be undone too. No git needed, nothing leaves your machine. One Rust binary for macOS, Linux and Windows.

It protects text files up to 1 MB and names the ones it leaves out ([limits](#not-done--limits)).

## Install

With [Homebrew](https://brew.sh), on macOS or Linux (x86_64):

```bash
brew install abdelrahmanwesamgad/tap/agent-undo
```

Without Homebrew, macOS, or Linux on x86_64 (checks the download against its published checksum):

```bash
t=$(uname -m | sed s/arm64/aarch64/)-$([ "$(uname)" = Darwin ] && echo apple-darwin || echo unknown-linux-musl)
curl -fsSL --remote-name-all https://github.com/abdelrahmanwesamgad/agent-undo/releases/latest/download/agent-undo-$t.tar.gz{,.sha256}
shasum -a 256 -c agent-undo-$t.tar.gz.sha256 && tar -xzf agent-undo-$t.tar.gz && ./agent-undo --version
```

Then put it on your PATH, so `agent-undo watch` works from any folder:

```bash
sudo mkdir -p /usr/local/bin && sudo mv agent-undo /usr/local/bin/
```

Windows (PowerShell):

```powershell
$f = "agent-undo-x86_64-pc-windows-gnu.tar.gz"
curl.exe -fsSLO "https://github.com/abdelrahmanwesamgad/agent-undo/releases/latest/download/$f" -O "https://github.com/abdelrahmanwesamgad/agent-undo/releases/latest/download/$f.sha256"
if ((Get-FileHash $f).Hash -eq (Get-Content "$f.sha256").Split(" ")[0]) { tar -xzf $f; .\agent-undo.exe --version } else { "checksum does not match" }
```

Run it from that folder as `.\agent-undo.exe`, or move it to a folder on your PATH.

With [Rust](https://rustup.rs), on any of them:

```bash
cargo install --locked --git https://github.com/abdelrahmanwesamgad/agent-undo
```

## 20-second demo

```console
$ echo "my unsaved draft" > draft.txt            # untracked, never committed
$ agent-undo run -- sh -c 'python3 -c "import os; os.remove(\"draft.txt\")"; echo oops > main.py'
snapshot 1 (1 files) before: sh -c ...
snapshot 2 (1 files) after: sh -c ...
$ agent-undo log
   1  2026-12-21 14:28:02    1 changed  before: ...
   2  2026-12-21 14:28:02    2 changed  after: ...
$ agent-undo diff 2
D draft.txt
A main.py
$ agent-undo restore 1
restored snapshot 1: 1 written, 1 deleted
$ cat draft.txt
my unsaved draft
```

## Commands

| Command | What it does |
|---|---|
| `agent-undo snap [label]` | snapshot now (no-op if nothing changed) |
| `agent-undo watch` | run in a second terminal; snapshots 500 ms after each burst of file changes; during nonstop writes, one about every 10 s |
| `agent-undo run -- <cmd>` | snapshot, run the command, snapshot again; passes through the exit code |
| `agent-undo log` | list snapshots with number of changed files |
| `agent-undo diff [id]` | unified diff of snapshot `id` (default: the latest) against the one before it |
| `agent-undo restore <id> [path]` | restore everything (or one path) as of `<id>`; files created since are removed |
| `agent-undo gc [--keep N]` | keep the newest N snapshots (default 50, at least 1), delete unreferenced data |

`--max-size <bytes>` (default 1 MB) skips big files. Binary files (NUL byte in first 8 KB) are skipped. `.gitignore` / `.ignore` are respected even outside a git repo. A snapshot remembers which files it skipped, and `restore` never deletes them, even if they have become small text files since; it names them instead. (Versions before 0.1.5 could delete such a file.) Every `restore` first takes a safety snapshot, so a restore can be undone.

A `restore` path can be written from the folder you are in or from the project root; if both exist, it asks for `./path`. `snap`, `run` and `watch` refuse your home folder, anything above it, and the inside of `.git`.

Snapshots are stored in `./.agent-undo/` (content-addressed, SHA-256, uncompressed). Add it to `.gitignore`.

## Use with an agent

Simplest: run `agent-undo watch` next to the agent. After a bad turn: `agent-undo log`, pick the snapshot from before it, `agent-undo restore <id>`.

**Claude Code, automatic:** take a snapshot before every message you send. Put this in the project's `.claude/settings.json` (per project, not in your home folder's settings: there it would also snapshot any folder you start Claude Code in):

```json
{
  "hooks": {
    "UserPromptSubmit": [{ "hooks": [{ "type": "command",
      "command": "cd \"$CLAUDE_PROJECT_DIR\" && agent-undo snap before prompt >/dev/null 2>&1 || echo '{\"systemMessage\": \"agent-undo could not take a snapshot, so this turn is not backed up\"}'" }] }]
  }
}
```

Claude Code has to find `agent-undo`: put it on your PATH ([above](#install)), or use its full path in the hook. To check, send Claude any message, then run `agent-undo log` in the project: it lists a `before prompt` snapshot. If a snapshot ever fails, Claude Code shows you a warning.

If a turn goes wrong, `agent-undo log` and `agent-undo restore <id>`. Checked in a live session with Claude Code 2.1.353: the agent overwrote one untracked file and added another, and `restore` brought the folder back. The rest of the output is hidden because Claude Code would add it to the conversation, so run `agent-undo snap` by hand once to see which files are not backed up. Old snapshots stay until you run `agent-undo gc`.

**Codex, automatic:** put this in the project's `.codex/hooks.json`:

```json
{
  "hooks": {
    "UserPromptSubmit": [{ "hooks": [{ "type": "command",
      "command": "cd \"$(git rev-parse --show-toplevel 2>/dev/null || pwd)\" && agent-undo snap before prompt >/dev/null 2>&1 || echo '{\"systemMessage\": \"agent-undo could not take a snapshot, so this turn is not backed up\"}'" }] }]
  }
}
```

Start Codex in the project, trust the project, then trust the hook when Codex asks (or type `/hooks`). **Codex skips a hook you have not trusted, and then no snapshot is taken**, so check once: send any message, then run `agent-undo log`. The snapshot covers the whole Git repo, or the folder you started Codex in if there is none. `codex exec` does not print the warning text when a snapshot fails.

Checked in a live run with Codex 0.179.0-alpha.5.1: the agent overwrote one file and added another, and `restore` brought the folder back.

## Build

```
cargo build --release   # ~1.3 MB binary
cargo test
```

## Not done / limits

- Only text files up to the size limit are protected; large and binary files are not. `snap`, `run` and `watch` name the files they left out (up to 5), including a gitignored top-level `.env`; other ignored files are not mentioned.
- Every snapshot re-reads and re-hashes the whole tree (5000 small files: about 0.7 s first run, 0.1 s with a warm cache; large repos will be slower).
- No compression, no per-file mtime cache, file names containing a tab, newline or backslash, or that are not UTF-8, are skipped, symlinks are not tracked. On a case-insensitive disk (macOS default) a leftover empty directory keeps its current letter case.
- `watch` re-snapshots the whole tree on any event; it cannot say which process changed a file, so it cannot attribute changes to a specific agent turn.
- `restore` first backs up every file it is about to overwrite, even one that is now ignored, binary or too big, so a restore can be undone. A new file that is ignored is left alone.
- Windows: the read-only flag of a file is not recorded, so a restored file is writable. `agent-undo run -- npm test` needs `npm.cmd`, because npm is a script there.
- The store sits inside the directory an agent can write to. Restore treats it as untrusted: manifest paths must stay inside the root (no `..`, absolute paths, `.git` or the store itself, in any letter case; versions before 0.1.7 missed `.GIT` on macOS), objects are checked against their SHA-256 name, setuid/setgid bits are dropped, restore does not write through symlinks (checked, not race-free), and the store is mode 0700. An agent can still delete or replace the whole store; there is no integrity protection against that.
- Restored directories get default permissions (directory modes are not recorded). Terminal escapes in labels and file names are replaced when printed. File content shown by `diff` has its control characters other than newline and tab replaced when it goes to a terminal, so an escape sequence an agent wrote into a file cannot retitle the terminal, write the clipboard or hide lines; piped or redirected (`agent-undo diff > patch`), it is printed exactly.
- A snapshot taken mid-write by the agent can capture a half-written file; the next one fixes it.

## License

agent-undo is free to use, change and share, but not to sell. The code is public. The exact terms are the MIT License plus the Commons Clause, in [LICENSE](LICENSE). Versions up to commit 9eb3f4c (release v0.1.10) were under the plain MIT License and stay that way.
