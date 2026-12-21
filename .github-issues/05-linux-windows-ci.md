Labels: ci, help wanted

# CI on Linux and Windows

Add a GitHub Actions matrix (ubuntu, macos, windows) running `cargo test`. Fix whatever breaks (path separators, permissions, watcher differences). Known risk: `watch_snapshots_on_change` timing on slow runners.
