<div align="center">

<img src="docs/banner.png" width="100%" alt="ImageTwin — Find the twins. Keep the best." />

# ImageTwin

### Less clutter. More space. Keep what matters.

Find duplicate photos, discover visual lookalikes, clean up image shortcuts,<br>and review photos without detected people — all from one Windows desktop app.

[Build from source](#-for-developers) · [Published releases](https://github.com/DeepKnowledge1/ImageTwin/releases)

![Platform](https://img.shields.io/badge/platform-Windows%20x64-0078D4)
![Rust](https://img.shields.io/badge/built%20with-Rust-DEA584?logo=rust&logoColor=white)
![Privacy](https://img.shields.io/badge/image%20analysis-local-16836B)
[![Issues](https://img.shields.io/github/issues/DeepKnowledge1/ImageTwin)](https://github.com/DeepKnowledge1/ImageTwin/issues)

[Features](#-what-imagetwin-can-find) · [Get started](#-get-started) · [Safety](#-your-files-your-decision) · [Performance](#-engineered-for-efficiency) · [Developers](#-for-developers)

</div>

---

## Your photo library deserves better than endless copies.

The same photo in multiple folders. Near-identical exports. Broken shortcuts. Images you no longer need. ImageTwin helps you discover these files, compare them and decide what stays — without uploading your photos to a cloud service.

<table>
<tr>
<td width="33%" align="center"><h3>⚡ Efficient</h3>Hash filtering, parallel decoding and reusable visual signatures.</td>
<td width="33%" align="center"><h3>🔒 Private</h3>Local scanning and offline person detection.</td>
<td width="33%" align="center"><h3>🛡️ In control</h3>Review selected files before sending them to the Recycle Bin.</td>
</tr>
</table>

## ✨ What ImageTwin can find

<table>
<tr>
<td width="50%" valign="top"><h3>01 · Exact duplicates</h3>🔍 <b>Same file. Multiple copies.</b><br><br>Identify byte-identical images using BLAKE3 hashing, even when their filenames differ.</td>
<td width="50%" valign="top"><h3>02 · Visual matches</h3>🖼️ <b>Different files. Similar appearance.</b><br><br>Discover visually similar candidates, compare them side by side and review the suggested copy to keep.</td>
</tr>
<tr>
<td valign="top"><h3>03 · Image shortcuts</h3>🔗 <b>Find links, not just photos.</b><br><br>Inspect Windows .lnk shortcuts, target paths and missing targets. Recycle the shortcut without removing its target image.</td>
<td valign="top"><h3>04 · Photos without detected people</h3>👤 <b>Review your collection with offline AI.</b><br><br>Use the bundled YOLOX-Tiny person detector to identify images labeled “No person detected.” Always review the results.</td>
</tr>
<tr>
<td colspan="2" valign="top"><h3>05 · Possibly damaged images</h3>Check supported image files for decoding errors, review the findings and recycle flagged files in bulk.</td>
</tr>
</table>

| What are you looking for? | Scan mode |
| :--- | :--- |
| Identical copies with different names | Exact duplicates |
| Images that look alike | Visual matching |
| Image shortcuts, including missing targets | Find image shortcuts |
| Photos with no detected person | Find images without people |
| Images that fail to decode | Find damaged images |

## 🚀 Get started

ImageTwin’s desktop build targets Windows x64 and requires Direct3D 12. The beta package is staged for validation. To try the current code, use the [source build instructions](#-for-developers) and work with disposable copies of your photos. [Windows acceptance checklist](docs/windows-acceptance.md)

**Supported files.** ImageTwin discovers JPEG, PNG, BMP, TIFF, WebP, GIF, and ICO. HEIC, AVIF, camera RAW, and JPEG XL are outside the current scan set. Modes that decode images have a 12,000-pixel limit per axis and a 96 MiB decoded-size limit. Exact scans compare file contents.

<table>
<tr>
<td width="33%" align="center"><h2>01</h2>📂<h3>Add folders</h3>Use the folder picker or drag folders into ImageTwin.</td>
<td width="33%" align="center"><h2>02</h2>🔎<h3>Scan & compare</h3>Find matches and inspect the results side by side.</td>
<td width="33%" align="center"><h2>03</h2>♻️<h3>Review & recycle</h3>Choose unwanted copies, confirm the paths and recycle.</td>
</tr>
</table>

> [!TIP]
> Enable **Exclude icons and thumbnails** to skip ICO files, known thumbnail-cache folders and images with both dimensions below your configured threshold (128 pixels by default). This option is off initially and does not affect shortcut scanning.

### Select and review results

Use **Select all** to check every verified file in the current scan, including duplicate groups hidden by the filter. With **Exact** or **Visual** active, **Select visible results** replaces the selection with verified files matching that filter. Uncheck the files you want to keep, or use **Clear selection** to start over. Choose **Move to Recycle Bin** to review and confirm the remaining selection.

Use **Up** and **Down** to move through results. In duplicate groups, use **Left** and **Right** to browse individual copies. Arrow keys leave the checked files as they are.

### Review damaged images

Choose **Find damaged images** to check supported files for decoding errors. Review the reported paths and decoder messages. **Recycle all flagged images** opens a confirmation for the verified files in the results. ImageTwin skips recycling files it cannot verify, including unsupported files, access errors, and images that exceed decoder limits. This check uses the default decoded image and can miss damage in later frames or pages.

## 🛡️ Your files, your decision

| Protection | How it helps |
| :--- | :--- |
| Offline scanning | Your photos stay on your computer during scanning. |
| Explicit review | Choose which copies to recycle. |
| Path confirmation | Inspect every selected path before confirming. |
| Group warning | See a warning when every copy in a group is selected. |
| File revalidation | File identity and contents are checked before recycling. |
| Windows Recycle Bin | Recover recycled files using Restore while they remain available. |
| Shortcut protection | Recycling a shortcut leaves its target image in place. |

> [!IMPORTANT]
> Review visual matches, **No person detected**, and **Possibly damaged** results individually. The detector can miss people, and a file that fails to decode can still open in another viewer. Keep a separate backup of important photos. Recovery depends on the file reaching and remaining in the Recycle Bin. Disabled-bin, over-quota, and final Shell handoff behavior remain release validation items.

## ⚙️ Engineered for efficiency

```mermaid
flowchart LR
    A[Selected folders] --> B[File discovery]
    B --> C[Exact hash matching]
    B --> D[Visual signatures]
    E[(SQLite cache)] <--> D
    C --> F[Match groups]
    D --> F
    F --> G[User review]
    G --> H[Windows Recycle Bin]
```

<div align="center">

| **BLAKE3** | **pHash + dHash** | **SQLite** | **Rust** |
| :---: | :---: | :---: | :---: |
| Exact matching | Visual signatures | Warm-scan reuse | Native implementation |

</div>

ImageTwin batches hashing, uses up to four decoding workers for visual matching and damage scans and supports pausing and cancellation. An active decode may finish before a scan stops.

<details>
<summary><b>Explore the matching engine and cache</b></summary>

- **Exact matching** groups files by size. It hashes small files in full and samples the first and last 64 KiB of larger files with BLAKE3. Larger files with the same sampled digest receive a full BLAKE3 hash.
- **Visual matching** corrects image orientation, then computes pHash and dHash signatures. A pHash index finds candidates, which ImageTwin checks against the group’s reference image using both hash distances, aspect ratio, and a downsampled RGB comparison. The keep recommendation favors higher pixel count, then larger file size. Visual matching uses the decoded image from GIFs and other multi-frame formats. ONNX embeddings are currently omitted from visual matching.
- **Caching** stores visual signatures in SQLite under `%LOCALAPPDATA%\ImageTwin`. A cached signature is reused when the path and encoded content match. Inputs larger than 16 MiB bypass the signature cache. Exact scans read current file contents. To force fresh visual signatures, close ImageTwin and delete its cache.
- **Scan controls** let you pause or cancel. A decode already in progress can finish before the scan stops. ImageTwin batches hashing and uses up to four decoding workers for visual matching and damage scans. Larger libraries require more memory for discovery and indexing, and common hashes can increase the number of candidate comparisons.
- **Recycling** checks file identity and contents before asking Windows to recycle a selected path. ImageTwin updates the results and cache after a successful move and reports failures by path.

</details>

<details>
<summary><b>Person detection and image-format limitations</b></summary>

Choose **Find images without people** to review photos using the offline YOLOX-Tiny person detector included in the Windows installer. Results are labeled **No person detected**. Review them before deciding what to keep, since the detector can miss people who are small or partly hidden.

This mode skips GIFs and animated PNG and WebP files. For multipage TIFFs, it checks the decoded image. ImageTwin counts unreadable images as errors and leaves them out of the results.

</details>

## 🧑‍💻 For developers

<details>
<summary><b>Build and test on Windows</b></summary>

Install stable Rust and the Visual Studio C++ build tools. The Windows desktop app uses Direct3D 12.

```powershell
cargo test --locked --all-targets
cargo run --locked --release
```

To include the offline person detector in a local build, run `.\scripts\fetch-person-detector.ps1` before building. You can also download the [official YOLOX-Tiny ONNX model](https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0/yolox_tiny.onnx), save it as `assets/yolox_tiny.onnx`, and verify its SHA-256.

```text
427cc366d34e27ff7a03e2899b5e3671425c262ea2291f88bb942bc1cc70b0f7
```

The [YOLOX license](assets/YOLOX-LICENSE.txt) accompanies Windows builds.

</details>

<details>
<summary><b>Windows validation and release pipeline</b></summary>

The Windows workflow checks formatting and runs tests, builds the desktop executable and x64 MSI, and measures cold and warm scans on generated images. It also checks installation, desktop startup, uninstall, and a Recycle Bin round trip. The EXE and MSI are available as workflow artifacts.

Manual workflow runs can benchmark 1,000, 10,000, and 100,000 images, with an optional 1 million-image stress run. Publishing is opt-in and requires full validation and an existing tag that matches the package version. Stable release validation also requires Windows Shell checks and performance measurements on representative photo libraries. [Windows acceptance and release procedures](docs/windows-acceptance.md)

</details>

<details>
<summary><b>Reproduce scan benchmarks — 1K to 1M images</b></summary>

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

</details>

---

## 💬 Help shape ImageTwin

Found a bug or have an idea? [Open an issue](https://github.com/DeepKnowledge1/ImageTwin/issues). Include your Windows version, scan mode and steps to reproduce the problem. Avoid sharing private photos or sensitive paths.

<div align="center">

**Find the twins. Keep the best.**

[Published releases](https://github.com/DeepKnowledge1/ImageTwin/releases) · [Report an issue](https://github.com/DeepKnowledge1/ImageTwin/issues) · [Source code](https://github.com/DeepKnowledge1/ImageTwin)

If ImageTwin helps you, consider giving the project a ⭐ on GitHub.

</div>
