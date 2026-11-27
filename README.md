# ImageTwin
Native Rust desktop prototype for offline duplicate image detection.

## Build
Install stable Rust and the Visual Studio C++ build tools on Windows.
Run `cargo run --release`. Run `cargo test` for the initial regression test.
GitHub Actions builds a Windows executable on pushes when workflow permissions allow.

## Features
Multiple folders, exact BLAKE3 hashing after size filtering, parallel decoding and hashing, indexed 64-bit dHash candidate grouping, cancellation, side-by-side previews and confirmed recycling of exact duplicates only. Files are rehashed before recycling. Visual groups are review-only. Exact and visual groups can overlap.

## Limitations
Initial implementation, not a validated commercial release. No persistent cache, installer, pause/resume, deep embeddings, RAW/HEIC support or measured performance yet. Band indexing can degrade on highly repetitive images; representative grouping is not exhaustive. Preview decoding is synchronous. Do not use on irreplaceable files without backups. Hard links and concurrent file modifications require further safety testing. Windows build and tests must be verified in CI.
