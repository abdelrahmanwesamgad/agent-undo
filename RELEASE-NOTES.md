# agent-undo 0.1.12

## Update before you use `restore` or `gc` again

Every earlier release, **v0.1.0 to v0.1.11**, has these bugs:

1. **Restore from a subfolder restored the wrong file.** `cd src` then `agent-undo restore 1 a`
   restored `a` at the project root, not `src/a`.
2. **Restore deleted files from a folder that could not be read at snapshot time.** The snapshot
   left the folder out without saying so, and a later restore removed its files as if they were new.
3. **`gc` deleted the data of a damaged snapshot**, even when the snapshot file could have been repaired.
4. **A snapshot file cut off mid-line was accepted**, so restore could write a file under a shortened name.

**If 1 or 2 happened to you,** do not run `gc`. Run `agent-undo log`, find the `pre-restore` snapshot
taken at that time (if there is none, the newest snapshot before the restore) and run
`agent-undo restore <its number>`. From v0.1.6 it holds everything that restore overwrote or deleted.
Before v0.1.6, an overwritten binary, ignored or oversize file may not be in it.
Data removed by `gc` (3) cannot be brought back by agent-undo.

## Changed behaviour

- A `restore` path is now read from the folder you are in, then from the project root; if both exist
  you are asked to say which. In a subfolder, `restore 1 .` now restores **only that folder**, not the
  whole project.
- `gc --keep 0` is refused. To delete all history, delete the `.agent-undo` folder.
- `snap`, `run` and `watch` refuse your home folder, any folder above it, and the inside of `.git`.
- `run` exit codes follow the shell: 127 command not found, 126 cannot run, 128+n killed by signal n.

## Other fixes

- A restore that stops partway names the file and the command that puts things back.
- `restore` prints the number of the snapshot that undoes it.
- `watch` keeps running after a failed snapshot.
- Changed data in the store is written again by the next snapshot.
- Warnings for a snapshot with no files, unreadable folders and unsupported file names.
- `agent-undo help` works; typos are reported as unknown commands; errors say what failed and where.
