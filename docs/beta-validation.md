# ImageTwin Windows beta validation

The branch starts at [main 3ca965b](https://github.com/DeepKnowledge1/ImageTwin/commit/3ca965bf2f8d83709e49e6867243b3fa1664be70). The changes and review are in [draft PR #11](https://github.com/DeepKnowledge1/ImageTwin/pull/11).

- **Customer beta v0.9.0-beta.1 — NO-GO.** The final path-based Shell handoff has no verified identity guarantee. Explorer drive reassignment, customer Windows and DPI acceptance, signing, and legal approval remain open.
- **Stable v1.0.0 — NO-GO.** The recycle and customer acceptance blockers also apply to stable. Stable needs a real 1.0.0 upgrade candidate, a wider independent photo corpus, and agreed release thresholds for quality and performance.

## Blockers and evidence

| Area | Reproduction and code change | Regression and result |
| --- | --- | --- |
| Recycling | A disposable Windows fixture attempts to rename the leaf after the snapshot check, before the mock recycler performs any deletion. Windows CI rejected an ordinary rename with ERROR_SHARING_VIOLATION (32). The replacement step did not run. Windows now pins each ancestor during the operation and refuses reparse points on the guarded path, non-fixed drives and multiply linked files. | An attempted parent rename must fail while the guards are held. Replacement before verification, a junction, a UNC source, hard links and locked files have automated checks. The leaf fixture records the sharing violation and stops before Shell deletion. The Shell still consumes a pathname. The ordinary-rename result does not prove that the handoff is atomic or bound to the verified file. Actual recycle and restore and installed GUI acceptance are mandatory. |
| Keep-one | Exact and visual groups can overlap. A cancelled report can still contain eligible snapshots, and results shrink after successful removals. | Unit tests cover overlap, cancellation, and planning a repeat after updating both groups. The installed Windows GUI checks the disabled confirmation, per-batch override reset, recycling only one copy, and rescanning. Paths can still change externally after a scan. |
| Image shortcuts | Latest main already uses the Windows-resolved path in preference to a stale stored drive. The scan loads the shortcut read-only, resolves in memory without SLR_UPDATE and never saves it. | The resolver preference test uses D: and G: fixtures. Windows integration exercises live Unicode and broken shortcuts, compares both shortcut files byte for byte before and after scanning, and restores a recycled shortcut while checking the target survives. Explorer parity with an actual drive reassignment, a detached volume and reachable and disconnected UNC targets remains manual. |
| SQLite cache | On main, overwriting a BMP with equal-length bytes while retaining creation and modification times produced two hits and kept a stale visual group. Visual entries now key on BLAKE3 of the same encoded bytes used for decoding. Thumbnail exclusions read the current image header. | The replacement regression checks the old visual group disappears, the replacement misses and the unaffected file hits. Windows also sets and asserts the replacement's creation time. The Linux release suite passed 18 library and integration tests. Visual inputs over 16 MiB bypass the persistent cache. |
| Installer | The semver prerelease maps `0.9.0-beta.1` to MSI ProductVersion `0.9.0`. WiX applies major-upgrade removal inside the rollback transaction. | The workflow builds a version-only 1.0.0 MSI carrying the beta executable. It exercises rollback from an injected failure, then upgrade, downgrade refusal, uninstall and settings preservation. This fixture does not establish that the eventual stable installer upgrades the beta correctly. |
| Distribution | The Windows workflow packages the executable, MSI, SHA-256 manifest, a CycloneDX build-input SBOM, dependency license inventory, YOLOX license text, release notes and customer instructions. | The 312-component SBOM passed CycloneDX 1.6 schema and dependency-reference checks locally. The dependency inventory needs owner redistribution review. Signing credentials were unavailable. Commercial licensing, privacy policy and EULA remain owner decisions. |

## Measured scan performance

Linux x64 cloud workspace with a two-CPU quota and overlay filesystem. Cold means a fresh SQLite database. OS filesystem caches were uncontrolled. The photo tiers cycle 128 distinct COCO128 JPEGs as hard links. Those tiers exercise realistic JPEG decoding at scale with repeated source data and storage caching. They cannot represent a library of 100,000 distinct photos. The 1M stress tier was optional.

| Input | Paths | Exact s | Visual cold s | Visual warm s | Visual peak MiB cold / warm | Discovery cancel ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Generated BMPs | 1,000 | 0.014 | 0.042 | 0.019 | 6.4 / 6.0 | 0.065 |
| Generated BMPs | 10,000 | 0.111 | 0.409 | 0.334 | 18.0 / 19.7 | 0.070 |
| Generated BMPs | 100,000 | 1.323 | 5.464 | 3.447 | 119.1 / 118.4 | 0.070 |
| COCO128 JPEGs | 1,000 | 0.021 | 2.036 | 0.031 | 10.0 / 5.9 | 0.065 |
| COCO128 JPEGs | 10,000 | 0.162 | 20.819 | 0.277 | 17.1 / 13.7 | 0.060 |
| COCO128 JPEGs | 100,000 | 1.674 | 200.142 | 3.396 | 72.6 / 69.1 | 0.109 |

Warm scans hit the cache for every file in all six tiers. Cancellation was requested during discovery after at least 100 paths, so these latencies do not cover a decode already in flight. The measured paths show that cold JPEG scans dominate this workload. Matching and detection algorithms and their thresholds stayed the same.

[Raw benchmark JSON Lines](evidence/benchmarks-linux.jsonl) · [Test conditions JSON](evidence/conditions-linux.json)

## Detection quality

| Evaluation | TP | FP | FN | TN | Precision | Recall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Visual match, original and 50% re-encoded JPEG pairs | 128 | 0 | 0 | 32,512 | 100.0% | 100.0% |
| Annotated person present, offline YOLOX-Tiny | 59 | 3 | 2 | 64 | 95.2% | 96.7% |

Visual positive pairs use only one resize and re-encoding transformation on each photo. The sample has no dedicated crops, edits or hard negatives. The detector scores compare image-level presence against the COCO128 class labels. The two missed positives keep **No person detected** a review result. [Quality JSON and mismatched image IDs](evidence/quality-linux.json)

## Windows evidence and manual gates

The [initial Windows PR run](https://github.com/DeepKnowledge1/ImageTwin/actions/runs/46075372118) passed formatting, release tests, packaging, installed startup and GUI acceptance, and Recycle Bin recovery. The [expanded Windows run](https://github.com/DeepKnowledge1/ImageTwin/actions/runs/46075900107) includes the larger photo measurements and installer lifecycle. The [leaf fixture investigation](https://github.com/DeepKnowledge1/ImageTwin/actions/runs/46076310879) records the sharing violation. The regression now expects Windows to reject that ordinary rename.

Complete the [Windows 10/11 acceptance procedures](windows-acceptance.md) using actual Windows desktop builds, multiple DPI settings and disposable volumes. The procedure includes the Explorer D: → G: setup, raw-path inspection, byte checks and recovery steps. Check the Recycle Bin disabled and quota cases, offline drives and the real customer installer lifecycle. Owner approval is required before merging or publishing. No tag or release was created.
