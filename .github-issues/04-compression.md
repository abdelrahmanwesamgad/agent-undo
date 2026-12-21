Labels: enhancement, good first issue

# Compress stored objects

Objects are stored raw. Compress with deflate (flate2) or zstd, keep reading old uncompressed objects (detect by a one-byte header), and add a test. Report the store size before/after on a real repo.
