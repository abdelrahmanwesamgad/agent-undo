Labels: performance, good first issue

# Skip re-hashing files whose mtime and size did not change

`Store::snapshot` reads and SHA-256 hashes every file on every run. Keep a small cache (`.agent-undo/cache`: path, mtime, size, hash) and reuse the hash when mtime+size match. Acceptance: a benchmark test with 5000 files shows the second snapshot is measurably faster; correctness test where content changes but size is the same and mtime is set back (must document the limit).
