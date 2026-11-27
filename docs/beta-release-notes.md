# ImageTwin v0.9.0-beta.1

Windows x64 candidate for review. Customer distribution is pending release approval.

- Review exact and visual image groups, inspect Windows image shortcuts, and select files to send to the Recycle Bin.
- Visual cache entries use the content of the encoded image. Previously saved entries refresh as images are rescanned.
- The offline people scan presents **No person detected** for review. Check these images yourself before taking action.

## Install and use

Use the x64 MSI to install ImageTwin and open it from the Start menu. Add a test folder using the folder picker or drag it onto the window. Choose a scan, inspect the paths and previews, and select only the copies you want to recycle. Use Windows Recycle Bin **Restore** to recover a recycled file. Use **Find image shortcuts** to review shortcut files separately from their target images. Keep a backup of the folders involved in the beta.

You can uninstall ImageTwin in Windows **Installed apps**. Scan settings and the local signature cache are under `%LOCALAPPDATA%\ImageTwin`. Close ImageTwin before removing this folder if you also want to clear that data.

For a bug report, include the ImageTwin version, Windows build, display scale, reproduction steps, and the exact error. Use a disposable example or redact personal paths and image contents.
