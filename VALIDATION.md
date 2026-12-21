# Validation: agent-undo (2026-12-21)

Method: `gh api` / `gh search repos` / README and CHANGELOG reads. GitHub search was flaky (many queries returned empty), so competitor coverage is partial.

## The failure users describe

| Issue | Numbers seen | Exact failure |
|---|---|---|
| https://github.com/openai/codex/issues/9203 "Please make /undo back" | 514 +1, 109 comments, open, 2026-01-14 | Codex deletes files not tracked by git, or modifies uncommitted work; the removed /undo was the only recovery. A Codex maintainer (etraut-openai) says the old experimental implementation caused problems and "will need to be redesigned" if it returns. Many replies say "just use git" (which does not help for untracked or uncommitted files). Workaround users report: ask Codex to undo via the patch tool; it cannot restore deleted files. |
| https://github.com/anthropics/claude-code/issues/87575 | 44 +1, 17 comments, open, 2026-08-18 | In auto mode the system prompt steers the model to edit via Bash (sed, heredocs, python). Those writes are not tracked by checkpoints, so /rewind reports success but leaves changes on disk. Comment: mixed sessions (one Edit + one `sed -i`) restore only the Edit file and still report success. A comment says "Shipped in 2.1.221" (unclear what shipped; I did not verify a fix). Opt-out `CLAUDE_CODE_THRIFTY_SONIC=0` reported by commenters. |

Conclusion: the pain is real and recent, and Bash-made edits are exactly the case a directory-level tool covers and agent-level checkpoints miss.

## Competitors

| Project | Stars | What it does | Covers untracked + shell edits? |
|---|---|---|---|
| https://github.com/entireio/cli (MIT, Go) | 5,423 | Captures agent sessions linked to git commits (prompts, transcripts). Its CHANGELOG says `entire rewind` and `entire checkpoint rewind` were removed as deprecated, and shadow branches per turn were dropped (checkpoints written only on commit). | No file-level undo. Not a competitor for this. |
| https://github.com/dredozubov/hazmat (MIT) | 186 | Agent containment (user isolation, sandbox, network); takes a pre-session Kopia snapshot, `hazmat snapshots` / `restore`. | Yes but per-session, tied to a whole sandbox product; Linux native is plan-only per its README. |
| https://github.com/Nainish-Rai/agent-rollback (MIT, Node) | 8 | Checkpoints for Codex via MCP server + hooks. | Codex only; I did not verify untracked handling. |
| https://github.com/Ixe1/claude-code-checkpointing-hook | 15 | Git-based checkpoint hook for Claude Code; last push 2025-07. | Needs git; stale. |
| https://github.com/hsingjui/cc-guardian | 10 | Claude Code checkpoint guardian; stale (2025-08). | Not checked. |
| https://github.com/NHTanvir/coding-agent-undo (Python) | 0 | Snapshots before each agent turn for Codex/Claude/Gemini, "untracked files included", needs git repo. | Claims yes. Closest to my idea. 0 stars. |
| https://github.com/majiayu000/codex-undo (Rust) | 0 | Local checkpoints for Codex hooks, pushed today. | Codex only. |
| Others seen at 0-2 stars: vollate/codex-undo, yudenglei/CodexUndoRedo, Zchary1106/claude-agent-toolkit (2), Alyan-khattak/Claude-Code-Mods (0) | | | |

Also not verified: Gemini CLI has its own built-in checkpointing/restore and Cursor has its own checkpoints (from memory, not checked today).

## Verdict

Gap: real but thin. No popular, agent-agnostic, git-independent tool exists (best competitor has 186 stars and is a sandbox product; the dedicated clones have 0 to 15 stars). The demand evidence (514 and 44 thumbs-up) is strong. Risks: (1) at least 7 near-identical clones appeared within months, so differentiation is weak; (2) vendors can ship native undo at any time (Codex maintainer already signalled a redesign). Differentiator I built: filesystem-level (watch plus run wrapper), agent-agnostic, no git needed, single small binary. Decision: gap is real enough for an MVP, not "uncovered" in the sense of an empty field.
