# Security policy

## Reporting a vulnerability

Report privately through GitHub: this repository's Security tab, "Report a vulnerability" (private vulnerability reporting). Please do not open a public issue for an exploitable bug. Include the command you ran, a minimal reproduction (fake data only) and your OS.

This is maintained by one person. I aim to reply within about 7 days. I make no promise about fix timelines.

## Supported versions

Only the latest commit on `main` / the latest release (0.1.x). There are no backports.

## Scope

In scope: `restore` or `snap` writing, reading or deleting outside the project root; following symlinks into other locations; the `.agent-undo` store or restored files having wider permissions than the originals; panics or hangs on a malformed or hostile `.agent-undo` directory; terminal escape injection through printed labels or file names.

Out of scope (documented limits, see the README): an attacker who can already run code as you; integrity of the store against an agent that can write to the project directory (it can delete or replace `.agent-undo` itself; objects are checked against their hash, but whole snapshots can be deleted); binary files, files over the size limit and symlinks are not protected; a race between the symlink checks and the write; file content printed raw by `diff`.

## What this is not

No third-party audit has been done and there are no CVEs. Findings from the maintainer's own review are in the commit history (`security:` commits); that is a self-review, not an audit.
