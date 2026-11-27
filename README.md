<p align="center">
  <img src="docs/banner.png" width="100%" alt="ImageTwin banner"/>
</p>

# ImageTwin

ImageTwin scans local folders for byte-identical images and visually similar copies. It runs offline and keeps visual candidates available for review.

## Build and test

Install stable Rust and the Visual Studio C++ build tools on Windows. The Windows desktop uses Direct3D 12. Run:

```powershell
cargo test --locked --all-targets
cargo run --locked --release
```

The Windows workflow runs formatting checks and tests, compiles the desktop executable, runs a cold and warm scan on a generated corpus, builds the x64 MSI and tests install, desktop startup and uninstall, and tests a Recycle Bin round trip. The executable and MSI are uploaded as run artifacts after those steps succeed. Manually dispatched runs can benchmark 1K, 10K and 100K images, with 1M available as an optional stress tier. Publishing is opt-in on an existing tag matching the package version and requires full validation.

## How scanning works

- Exact scans group files by byte length and hash the first and last 64 KiB of large files with BLAKE3. Files that share the sampled digest receive a full BLAKE3 digest. Small files are hashed in full during the sample pass.
- Visual scans compute pHash and dHash using an orientation-corrected image. pHash bands index distinct hashes and produce candidates, which are checked against both hash distances, aspect ratio and a downsampled RGB comparison. Each match is verified against its group's reference image. The keep recommendation prefers pixel count, then file size.
- SQLite reuses visual signatures when the path and encoded content match. Inputs larger than 16 MiB bypass the signature cache. The Windows cache is stored under `%LOCALAPPDATA%\ImageTwin`. Exact scans read current file content. Delete the cache while the application is closed to force fresh visual signatures.
- The scanner batches hash work and limits visual decoding to four workers. Discovery and the in-memory index still grow with the number of files, and common hashes can increase candidate checks. Pause and cancel are cooperative. An image decode already underway can finish before the operation settles.
- Add folders with the folder picker or by dropping them into the window. **Exclude icons and thumbnails** is off by default. It skips ICO files, known thumbnail caches, and files whose width and height are both below the saved threshold (128 px by default).
- Compare exact or visual matches, then select the copies to recycle. The confirmation lists every selected path and identifies groups where the selection includes every copy. ImageTwin checks file identity and contents before recycling, updates the results and cache after successful moves, and reports failures by path. Recover items with **Restore** in the Windows Recycle Bin.

### Find Windows image shortcuts

Add folders and choose **Find image shortcuts**. This separate scan checks Windows `.lnk` files pointing to supported image formats, including links whose targets are missing. Results show the shortcut path, target path, and target status. Select any shortcuts you want to recycle and review the confirmation. ImageTwin moves the selected shortcut files to the Recycle Bin and leaves their target images in place. The duplicate scan's visual matching and icon or thumbnail exclusions do not apply to this mode.

ONNX embeddings are optional in the design and are currently omitted. GIFs and other multi-frame formats are compared using the decoded image, without frame-by-frame verification. Tests for Windows shell behavior and performance on representative real-world photo libraries are required before promoting a build to v1.0.

[Windows acceptance and release procedures](docs/windows-acceptance.md) cover the desktop and installer checks.

## Reproduce the scan benchmarks

Build the benchmark and generate the four corpus sizes. Run each visual scan twice with a new SQLite database to compare initial and incremental scans. The corpus generator requires an unused output directory.

```powershell
cargo build --locked --release --example scan_benchmark
foreach ($n in 1000, 10000, 100000, 1000000) {
    python scripts/generate_corpus.py "bench-$n" $n
    .\target\release\examples\scan_benchmark.exe "bench-$n" exact
    .\target\release\examples\scan_benchmark.exe "bench-$n" visual "bench-$n.sqlite"
    .\target\release\examples\scan_benchmark.exe "bench-$n" visual "bench-$n.sqlite"
}
```

The benchmark reports file count, elapsed seconds, throughput, errors, group count, cache hits and peak process memory. Append `--cancel` after the cache path to measure cancellation latency once progress passes 100 discovered files. Record the CPU, memory, filesystem and storage device with your results. The generated 32 × 32 BMPs exercise discovery, hash filtering and index behavior. Use your own corpus to measure realistic decode costs and match accuracy.


## Find images without people

Choose folders, then click **Find images without people**. This separate, review-only scan uses the YOLOX-Tiny COCO person detector locally. The installer includes the model. Images stay on your computer during scanning. The results show **No person detected** because the model can miss people, especially small or partly hidden subjects. GIFs and animated PNG/WebP files are skipped. Multi-page TIFFs are checked using the decoded image only. Unreadable images are counted as errors and left out of the results.

Windows CI prepares the pinned model through `scripts/fetch-person-detector.ps1`. To build this mode locally, run that script before building on Windows or download the [official YOLOX-Tiny ONNX model](https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0/yolox_tiny.onnx) into `assets/yolox_tiny.onnx` and verify SHA-256 `427cc366d34e27ff7a03e2899b5e3671425c262ea2291f88bb942bc1cc70b0f7`. The [original YOLOX license](assets/YOLOX-LICENSE.txt) accompanies the Windows builds.
