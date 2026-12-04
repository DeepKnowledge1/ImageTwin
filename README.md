<div align="center">

<img src="docs/banner.png" width="100%" alt="ImageTwin — Find the twins. Keep the best." />

# ImageTwin

**Find duplicate photos. Compare them side by side. Keep the best copy.**

Windows x64 · Direct3D 12 · Offline image analysis

[Releases](https://github.com/DeepKnowledge1/ImageTwin/releases) · [User guide](docs/guide.md#using-imagetwin) · [Build from source](docs/guide.md#build-from-source) · [Report an issue](https://github.com/DeepKnowledge1/ImageTwin/issues)

<img src="docs/comparison.png" width="900" alt="ImageTwin on Windows comparing two duplicate test images and marking the recommended copy" />

<sub>ImageTwin comparing two copies in a Windows test scan.</sub>

</div>

## How it works

```mermaid
flowchart LR
    A["Add folders"] --> B["Choose a scan"] --> C["Compare results"] --> D["Review paths and recycle"]
```

| Scan | What you can review |
| --- | --- |
| **Exact duplicates** | Byte-identical copies, even with different filenames |
| **Visual matches** | Lookalikes with a suggested copy to keep |
| **Image shortcuts** | Windows `.lnk` files and their target status. Recycling a shortcut leaves the target in place. |
| **Damaged images** | Supported files that fail to decode |
| **No person detected** | Photos flagged by the offline detector for manual review |

## Review before you recycle

Use **↑ / ↓** to browse results and **← / →** to browse copies. **Select all** includes verified files in groups hidden by the filter. Use **Select visible results** to stay within the active duplicate filter.

<details>
<summary>See the Recycle Bin confirmation</summary>

<img src="docs/recycle-confirmation.png" width="800" alt="Recycle Bin confirmation showing selected paths, a warning that every copy is selected, and the explicit override" />

</details>

> [!IMPORTANT]
> Keep a backup of important photos. Review visual matches, **Possibly damaged**, and **No person detected** before recycling. ImageTwin checks selected files and warns if a duplicate group would lose every copy. Recovery depends on Windows accepting the move to the Recycle Bin. [Safety and limitations](docs/guide.md#safety-and-limitations)

## Try ImageTwin

**Windows x64** is the desktop target. Beta builds are staged for validation. To try the current code, build from source and scan a disposable test folder. The scanning core is also tested on Linux.

**Formats** · JPEG, PNG, BMP, TIFF, WebP, GIF, ICO. See the [format and decoder limits](docs/guide.md#formats-and-scan-limits) for details.

[Build instructions](docs/guide.md#build-from-source) · [Performance and benchmarks](docs/guide.md#performance-and-benchmarks) · [Windows acceptance](docs/windows-acceptance.md) · [Beta validation](docs/beta-validation.md)


### YOLO26n comparison build

This branch uses the embedded YOLOX-Tiny detector by default. To try YOLO26n, use a local **COCO YOLO26n detection model** exported to ONNX at 416 × 416, batch 1, FP32, with the end-to-end output. YOLO26 weights are supplied locally for evaluation and are not included in the application or MSI.

With Ultralytics 8.4.226 and the official `yolo26n.pt` checkpoint:

```powershell
yolo export model=yolo26n.pt format=onnx imgsz=416 batch=1 dynamic=False half=False opset=17 simplify=False nms=False device=cpu
$env:IMAGETWIN_YOLO26_MODEL = (Resolve-Path .\yolo26n.onnx).Path
& "C:\path\to\branch\imagetwin.exe"
```

Choose **Find images without people** and verify that the scan heading shows **YOLO26n**. Remove the variable with `Remove-Item Env:IMAGETWIN_YOLO26_MODEL` and relaunch to use YOLOX-Tiny on the comparison build. For a comparison with the installed stable build, launch both EXEs separately and scan the same folder using the same exclusions. Record elapsed time, scanned and skipped counts, and whether labeled images containing people appear in **No person detected**. The build uses the same CPU backend and scan pipeline for both detectors. Keep a separate copy of the comparison EXE rather than replacing your installed app.

See [Ultralytics ONNX export](https://docs.ultralytics.com/integrations/onnx/) and [model licensing](https://www.ultralytics.com/license) before redistributing any weights.
