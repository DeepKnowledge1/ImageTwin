# ImageTwin guide

[Back to ImageTwin](../README.md)

## Using ImageTwin

Add folders with the folder picker or drag them into the window. Choose a scan and inspect the results. Use **Move to Recycle Bin** to review the selected paths before confirming.

Enable **Exclude icons and thumbnails** to skip ICO files, known thumbnail-cache folders and images with both dimensions below your configured threshold (128 pixels by default). This option is off initially and does not affect shortcut scanning.

### Select and review results

Use **Select all** to check every verified file in the current scan, including duplicate groups hidden by the filter. **Select visible results** replaces the selection with verified files in the groups shown by the active match filter and search. A group appears when any copy’s name or folder matches the search. Uncheck the files you want to keep, or use **Clear selection** to start over. Choose **Move to Recycle Bin** to review and confirm the remaining selection.

Sort duplicate groups by estimated recoverable space or copy count to review larger groups first. Use **Reveal slider** to inspect two previews on the same canvas. Drag the divider or move the slider to reveal more of the recommended copy from the left.

Use **Up** and **Down** to move through results. In duplicate groups, use **Left** and **Right** to browse individual copies. Arrow keys leave the checked files as they are.

### Review damaged images

Choose **Find damaged images** to check supported files for decoding errors. Review the reported paths and decoder messages. **Recycle all flagged images** opens a confirmation for the verified files in the results. ImageTwin skips recycling files it cannot verify, including unsupported files, access errors, and images that exceed decoder limits. This check uses the default decoded image and can miss damage in later frames or pages.

## Safety and limitations

ImageTwin revalidates the selected files before asking Windows to recycle them. It warns when you select every copy of a protected group and requires an explicit override for that batch. For important photos, keep a separate backup. Windows controls whether a recycled file is available to restore. The final path-based handoff to Windows has a remaining race. See the [validation report](beta-validation.md) for release gates.

Choose **Find images without people** to review photos using the offline YOLOX-Tiny person detector included in the Windows installer. Results are labeled **No person detected**. Review them before deciding what to keep, since the detector can miss people who are small or partly hidden.

This mode skips GIFs and animated PNG and WebP files. For multipage TIFFs, it checks the decoded image. ImageTwin counts unreadable images as errors and leaves them out of the results.

## Formats and scan limits

ImageTwin discovers JPEG, PNG, BMP, TIFF, WebP, GIF, and ICO. HEIC, AVIF, RAW, and JPEG XL are outside the current scan set. Modes that decode images have a 12,000-pixel limit per axis and a 96 MiB decoded-size limit. Exact scans compare file contents.

## Build from source

Install stable Rust and the Visual Studio C++ build tools. The Windows desktop app uses Direct3D 12.

```powershell
cargo test --locked --all-targets
cargo run --locked --release
```

To include the offline person detector in a local build, run `.\scripts\fetch-person-detector.ps1` before building. You can also download the [official YOLOX-Tiny ONNX model](https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0/yolox_tiny.onnx), save it as `assets/yolox_tiny.onnx`, and verify its SHA-256.

```text
427cc366d34e27ff7a03e2899b5e3671425c262ea2291f88bb942bc1cc70b0f7
```

The [YOLOX license](../assets/YOLOX-LICENSE.txt) accompanies Windows builds.

Run builds and tests from the repository root.

## Performance and benchmarks

- **Exact matching** groups files by size. It hashes small files in full and samples the first and last 64 KiB of larger files with BLAKE3. Larger files with the same sampled digest receive a full BLAKE3 hash.
- **Visual matching** corrects image orientation, then computes pHash and dHash signatures. A pHash index finds candidates, which ImageTwin checks against the group’s reference image using both hash distances, aspect ratio, and a downsampled RGB comparison. The keep recommendation favors higher pixel count, then larger file size. Visual matching uses the decoded image from GIFs and other multi-frame formats. ONNX embeddings are currently omitted from visual matching.
- **Caching** stores visual signatures in SQLite under `%LOCALAPPDATA%\ImageTwin`. A cached signature is reused when the path and encoded content match. Inputs larger than 16 MiB bypass the signature cache. Exact scans read current file contents. To force fresh visual signatures, close ImageTwin and delete its cache.
- **Scan controls** let you pause or cancel. A decode already in progress can finish before the scan stops. ImageTwin batches hashing and uses up to four decoding workers for visual matching and damage scans. Larger libraries require more memory for discovery and indexing, and common hashes can increase the number of candidate comparisons.
- **Recycling** checks file identity and contents before asking Windows to recycle a selected path. ImageTwin updates the results and cache after a successful move and reports failures by path.

Generate each corpus in a new directory. For visual scans, start with a fresh SQLite database, then reuse it for the second scan to measure the effect of the cache.

```powershell
cargo build --locked --release --example scan_benchmark

# Add 1000000 to the list for the optional stress run.
foreach ($n in 1000, 10000, 100000) {
    python scripts/generate_corpus.py "bench-$n" $n
    .\target\release\examples\scan_benchmark.exe "bench-$n" exact
    .\target\release\examples\scan_benchmark.exe "bench-$n" visual "bench-$n.sqlite"
    .\target\release\examples\scan_benchmark.exe "bench-$n" visual "bench-$n.sqlite"
}
```

Use `scan_benchmark DIRECTORY damage` to measure damaged-image scanning on the same corpus. The benchmark reports file count, elapsed time, throughput, errors, group count, cache hits, and peak process memory. To measure cancellation latency during discovery, append `--cancel` after the cache path. The benchmark requests cancellation once at least 100 files have been discovered.

Record the CPU, memory, filesystem, and storage device alongside your results. The generated 32 × 32 BMPs exercise discovery, hash filtering, and indexing. Use a representative photo library to measure real-world decoding costs and match accuracy.

For a measured cold-scan improvement on a duplicate-heavy photo fixture, see [PR #26](https://github.com/DeepKnowledge1/ImageTwin/pull/26).

## Windows validation

The Windows workflow checks formatting and runs tests, builds the desktop executable and x64 MSI, and measures cold and warm scans on generated images. It also checks installation, desktop startup, uninstall, and a Recycle Bin round trip. The EXE and MSI are available as workflow artifacts.

Manual workflow runs can benchmark 1,000, 10,000, and 100,000 images, with an optional 1 million-image stress run. Publishing is opt-in and requires full validation and an existing tag that matches the package version. Stable release validation also requires Windows Shell checks and performance measurements on representative photo libraries. [Windows acceptance and release procedures](windows-acceptance.md)

## Report a problem

Include your ImageTwin version, Windows build, display scale, scan mode, and reproduction steps. Use disposable examples or redact private paths and photo contents. [Open a GitHub issue](https://github.com/DeepKnowledge1/ImageTwin/issues)
