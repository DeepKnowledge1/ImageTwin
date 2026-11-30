# Windows beta acceptance

Use disposable Windows 10 and Windows 11 x64 VMs with a local NTFS volume and an interactive user. Record exact OS builds, display scale, filesystem, app commit, installer SHA-256, result, and screenshots or logs. Run the installed GUI at 100%, 125%, 150%, and 200%, including a scale change between monitors when available. Exercise folder selection, cancellation, keyboard and confirmation focus, both result types, and Recycle Bin restore. The workflow's installed GUI acceptance remains mandatory.

## Recycling and keep-one

Use three disposable copies that appear in both an exact and a visual group. Select all copies in one group through the other group and verify confirmation requires **Allow recycling every copy in these groups**. Cancel the confirmation, select a smaller batch, recycle it, and verify both groups update. Attempt another batch and verify the override is cleared. Repeat after cancelling a scan with partial results. Record the file list and digests before and after each operation. For a path the application reports as moved, restore it from the Recycle Bin and compare its original path and digest.

Use disposable files for tests covering a write-locked file, a hard link, a file symlink, a directory symlink or junction, an offline disk, a UNC share, and a volume configured to delete immediately. Record the error and verify original data survives whenever recycling fails. On Windows use Disk Management to reattach an offline disposable volume before checking its files. Include a large file exceeding the test volume's Recycle Bin quota. Restore normal Recycle Bin settings afterward.

For keep-one validation, move the only unselected fixture outside the scanned folder after results appear. Confirm the batch and verify it reports a refusal and leaves every selected copy in place. Restore the keeper, rescan, and repeat to verify that a valid survivor permits recycling. On Windows, verified survivors are held open against writes and deletion for the batch.

The Windows removal path holds directory handles that deny competing opens for writes and deletion, rejects reparse points on the guarded path and refuses files with more than one hard link at verification. The scanner canonicalizes paths, so a link encountered before canonicalization can leave the canonical destination eligible for review. The Shell operation still requires delete sharing for the selected file and consumes a path. Windows CI rejected an ordinary leaf rename at the handoff with a sharing violation. An identity guarantee across the path-based Shell handoff remains unverified. Drive-letter rebinding remains outside these guards. These limitations keep both releases at NO-GO.

### Recycle Bin refusal regression

Run the fixture in an interactive disposable Windows VM on a newly attached fixed NTFS test volume. Create an empty test folder on that volume. In Recycle Bin **Properties**, select only the test volume and enable immediate removal. Run the fixture below. Repeat with immediate removal turned off and the test volume's custom size set to 1 MB. The test creates a fresh 4 MiB file, invokes the actual recycler, and requires a refusal and byte-identical source contents. Record the volume setting and test output for each run.

```powershell
$env:IMAGETWIN_DISPOSABLE_BIN_FIXTURE = 'R:\imagetwin-bin-test'
cargo test --locked --release --lib unavailable_recycle_bin_preserves_original -- --ignored --nocapture
Remove-Item Env:IMAGETWIN_DISPOSABLE_BIN_FIXTURE
```

## Reassigned shortcut drive

1. In a disposable Windows VM with D: and G: free, create and attach a small VHDX in Disk Management. Initialize it, format a simple NTFS volume, and assign D:. Create `D:\photos\犬-é.png` and copy a valid image into that path.
2. Outside the VHDX create a shortcut to the image with Explorer or PowerShell's `WScript.Shell.CreateShortcut`. Make two byte-identical copies of the shortcut in separate test directories. Record their SHA-256 with `Get-FileHash` and run `powershell.exe -NoProfile -File scripts/shortcut-raw-path.ps1 -LiteralPath <ImageTwin-copy.lnk>`. Require the printed raw path to be on D:. The script loads the shortcut read-only and does not call Resolve.
3. Change the same volume's letter from D: to G: in Disk Management. Preserve the same VHDX and volume identity. Run the same raw-path command again on the ImageTwin copy and require D: before starting either scan. On the Explorer copy, inspect Properties and open the shortcut if necessary to let Explorer resolve it. Record the displayed or opened path and Explorer's result. Keep the ImageTwin copy untouched by Explorer.
4. Scan the ImageTwin directory with **Find image shortcuts**. Require `G:\photos\犬-é.png` and **Target exists** whenever Explorer resolves to G:. Record failure to establish the Explorer baseline as an inconclusive fixture. Require the shortcut's SHA-256 to match its pre-scan value.
5. Recycle only the selected ImageTwin shortcut. Require both the image on G: and the Explorer control shortcut to survive. Restore the selected shortcut and verify the original path and bytes.
6. Detach the VHDX and repeat the scan without opening the shortcut. Reattach it and verify the status recovers. Test a separate shortcut whose target was deleted and a shortcut to a Unicode image on a reachable UNC share. Disconnect the share and record the resulting status and response time.

## Installer lifecycle and signing

Test the baseline MSI, the beta MSI, and a future stable candidate with the same UpgradeCode. Windows Installer compares the numeric versions 0.1.0, 0.9.0, and 1.0.0. The Git tag for the beta is `v0.9.0-beta.1`. A subsequent beta with the same numeric ProductVersion does not automatically receive major-upgrade behavior. Use a new numeric ProductVersion when validating an upgrade between prerelease builds.

For each OS, install, launch, change and save scan options, then upgrade and check the saved options and installed version. Save verbose MSI logs via `msiexec /i <path> /l*v <log>`. Verify downgrade refusal and uninstall behavior. The CI rollback fixture aborts after RemoveExistingProducts to check that Windows Installer restores the beta product. Repeat with a production-like installer failure after file installation for manual acceptance. Verify the previous product still launches and the settings file at `%LOCALAPPDATA%\ImageTwin\scan-options.json` is byte-identical. Test stable upgrading the beta when a stable candidate exists.

Signing is blocked until the owner provides authorized Authenticode credentials and the approved timestamp service. On the signing host, sign the built executable using SignTool with SHA-256 file and RFC 3161 timestamp digests. Verify using `signtool verify /pa /all /v`. Build the MSI with that signed executable, then sign and verify the MSI the same way. Generate SHA-256 checksums after signing and verify them against the distribution copies. The owner must approve commercial licensing, third-party redistribution terms, the privacy policy, and the EULA before customer distribution.
