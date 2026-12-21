# Contributing

Small project, small rules. `cargo test` must pass; add a test for any behavior change. Keep dependencies minimal (currently: ignore, notify, sha2, similar). Core logic is in `src/lib.rs`, CLI in `src/main.rs`, end-to-end tests in `tests/cli.rs`.

## Starter issues

These are written as files in `.github-issues/` (not filed anywhere). Each has a label line.

| File | Label | Summary |
|---|---|---|
| `01-mtime-cache.md` | performance, good first issue | skip re-hashing unchanged files |
| `02-claude-code-hook-docs.md` | docs, good first issue | verified Claude Code hook config + test |
| `03-codex-gemini-hooks.md` | integration, help wanted | hook adapters for Codex and Gemini CLI |
| `04-compression.md` | enhancement, good first issue | zstd/deflate for objects |
| `05-linux-windows-ci.md` | ci, help wanted | CI matrix, fix platform bugs |
