use serde::Serialize;
use std::path::PathBuf;

pub const IMAGE_SHORTCUT: &str = "Image shortcut";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TargetStatus {
    Present,
    Missing,
    Unavailable,
}

impl TargetStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Present => "Target exists",
            Self::Missing => "Target missing",
            Self::Unavailable => "Target unavailable",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ShortcutTarget {
    pub path: PathBuf,
    pub status: TargetStatus,
}

#[cfg(windows)]
mod windows_scan {
    use super::*;
    use crate::{review::Snapshot, supported, Group, Item, Report, ScanControl};
    use std::{
        collections::HashSet,
        ffi::OsString,
        fs,
        io::ErrorKind,
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::Path,
        ptr,
        sync::atomic::Ordering,
    };
    use walkdir::WalkDir;
    use windows::{
        core::{Interface, PCWSTR},
        Win32::{
            System::{
                Com::{
                    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile,
                    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
                },
                Environment::ExpandEnvironmentStringsW,
            },
            UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH, SLR_NOSEARCH, SLR_NO_UI},
        },
    };

    struct ComApartment;

    impl ComApartment {
        fn initialize() -> windows::core::Result<Self> {
            // The scan worker owns this COM apartment for the duration of the scan.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
            Ok(Self)
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    fn wide_path(path: &Path) -> Vec<u16> {
        let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
        // Shell APIs prefer conventional DOS/UNC paths when they fit MAX_PATH.
        if wide.len() < 260 {
            let prefix = (*br"\\?\").map(u16::from);
            let unc_prefix = (*br"\\?\UNC\").map(u16::from);
            if wide.starts_with(&unc_prefix) {
                wide.splice(..unc_prefix.len(), (*br"\\").map(u16::from));
            } else if wide.starts_with(&prefix) && wide.get(5) == Some(&(b':' as u16)) {
                wide.drain(..prefix.len());
            }
        }
        wide.push(0);
        wide
    }

    fn reported_target(
        link: &IShellLinkW,
        shortcut: &Path,
        flags: u32,
    ) -> windows::core::Result<Option<ShortcutTarget>> {
        let mut target = [0; 260];
        unsafe { link.GetPath(&mut target, ptr::null_mut(), flags)? };
        if target[0] == 0 {
            return Ok(None);
        }
        let required = unsafe { ExpandEnvironmentStringsW(PCWSTR(target.as_ptr()), None) };
        if required == 0 {
            return Err(windows::core::Error::from_win32());
        }
        let mut expanded = vec![0; required as usize];
        let written =
            unsafe { ExpandEnvironmentStringsW(PCWSTR(target.as_ptr()), Some(&mut expanded)) };
        if written == 0 || written > required {
            return Err(windows::core::Error::from_win32());
        }
        let path = PathBuf::from(OsString::from_wide(&expanded[..written as usize - 1]));
        if !supported(&path) {
            return Ok(None);
        }
        let path = if path.is_absolute() {
            path
        } else {
            shortcut.parent().unwrap_or(Path::new("")).join(path)
        };
        Ok(Some(ShortcutTarget {
            status: target_status(&path),
            path,
        }))
    }

    fn read_target(path: &Path) -> windows::core::Result<Option<ShortcutTarget>> {
        let link: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? };
        let file: IPersistFile = link.cast()?;
        unsafe { file.Load(PCWSTR(wide_path(path).as_ptr()), STGM_READ)? };

        // The raw path can retain the old drive letter after Windows relocates a target.
        let shell_target = reported_target(&link, path, 0)?;
        if shell_target
            .as_ref()
            .is_some_and(|target| target.status == TargetStatus::Present)
        {
            return Ok(shell_target);
        }
        let raw_target = reported_target(&link, path, SLGP_RAWPATH.0 as u32)?;
        if shell_target.is_none() && raw_target.is_none() {
            return Ok(None);
        }

        // Resolve in memory. SLR_UPDATE can write a moved target back to the .lnk,
        // so the scan omits it and never calls IPersistFile::Save.
        let flags = (SLR_NO_UI.0 | SLR_NOSEARCH.0) as u32 | (500 << 16);
        let resolved = if unsafe { link.Resolve(None, flags) }.is_ok() {
            reported_target(&link, path, 0).ok().flatten()
        } else {
            None
        };
        Ok(preferred_target(resolved, shell_target, raw_target))
    }

    fn preferred_target(
        resolved: Option<ShortcutTarget>,
        shell: Option<ShortcutTarget>,
        raw: Option<ShortcutTarget>,
    ) -> Option<ShortcutTarget> {
        if resolved
            .as_ref()
            .is_some_and(|target| target.status == TargetStatus::Present)
        {
            return resolved;
        }
        if raw
            .as_ref()
            .is_some_and(|target| target.status == TargetStatus::Present)
        {
            return raw;
        }
        shell.or(raw)
    }

    fn target_status(path: &Path) -> TargetStatus {
        match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => TargetStatus::Present,
            Ok(_) => TargetStatus::Unavailable,
            Err(error) if error.kind() == ErrorKind::NotFound => TargetStatus::Missing,
            Err(_) => TargetStatus::Unavailable,
        }
    }

    pub fn scan_image_shortcuts(
        roots: &[PathBuf],
        control: &ScanControl,
    ) -> Result<Report, String> {
        let _apartment = ComApartment::initialize().map_err(|error| error.to_string())?;
        let mut report = Report::default();
        let mut seen = HashSet::new();
        control.set_phase(5);
        for root in roots {
            for entry in WalkDir::new(root).follow_links(false) {
                if !control.ready() {
                    report.cancelled = true;
                    return Ok(report);
                }
                let Ok(entry) = entry else {
                    report.errors += 1;
                    continue;
                };
                let path = entry.path();
                if !entry.file_type().is_file()
                    || !path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                {
                    continue;
                }
                // Canonicalize the directory only and keep the shortcut's own filename.
                let path = match (path.parent(), path.file_name()) {
                    (Some(parent), Some(name)) => {
                        fs::canonicalize(parent).map(|dir| dir.join(name))
                    }
                    _ => continue,
                };
                let Ok(path) = path else {
                    report.errors += 1;
                    continue;
                };
                if !seen.insert(path.clone()) {
                    continue;
                }
                report.discovered += 1;
                control.scanned.fetch_add(1, Ordering::Relaxed);
                let Ok(metadata) = entry.metadata() else {
                    report.errors += 1;
                    continue;
                };
                let bytes = metadata.len();
                let snapshot = Snapshot::capture(&path, bytes, &|| control.ready());
                let target = match read_target(&path) {
                    Ok(Some(target)) => target,
                    Ok(_) => {
                        report.skipped += 1;
                        control.skipped.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    Err(_) => {
                        report.errors += 1;
                        continue;
                    }
                };
                // The target path must describe the same shortcut that can later be recycled.
                let snapshot = snapshot.ok().filter(|expected| {
                    Snapshot::capture(&path, bytes, &|| control.ready())
                        .is_ok_and(|current| &current == expected)
                });
                if snapshot.is_none() {
                    report.errors += 1;
                }
                report.shortcuts.insert(path.clone(), target);
                report.groups.push(Group {
                    kind: IMAGE_SHORTCUT,
                    recommended: 0,
                    items: vec![Item {
                        path,
                        bytes,
                        dimensions: None,
                        snapshot,
                        modified: metadata.modified().ok(),
                    }],
                });
                control.found.fetch_add(1, Ordering::Relaxed);
            }
        }
        report.cancelled = !control.ready();
        Ok(report)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::recycle_items;

        fn write_link(link_path: &Path, target: &Path) {
            unsafe {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                link.SetPath(PCWSTR(wide_path(target).as_ptr())).unwrap();
                let file: IPersistFile = link.cast().unwrap();
                file.Save(PCWSTR(wide_path(link_path).as_ptr()), true)
                    .unwrap();
            }
        }

        #[test]
        #[ignore = "requires an interactive Windows user with a Recycle Bin"]
        fn recycle_and_restore_test_file_shortcut() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let target = root.join("photo.png");
            let links = [root.join("preview.lnk"), root.join("second.lnk")];
            fs::write(&target, b"unchanged image target").unwrap();
            let _apartment = ComApartment::initialize().unwrap();
            let originals = links.each_ref().map(|path| {
                write_link(path, &target);
                fs::read(path).unwrap()
            });
            let mut report =
                scan_image_shortcuts(std::slice::from_ref(&root), &ScanControl::default()).unwrap();
            let (batch, emptied) = report.plan_shortcut_cleanup();
            assert_eq!(batch.len(), links.len());
            assert!(emptied.is_empty());
            let moved = recycle_items(&batch, None);
            assert_eq!(
                moved.moved,
                HashSet::from(links.clone()),
                "{:?}",
                moved.failed
            );
            assert!(links.iter().all(|path| !path.exists()));
            assert_eq!(fs::read(&target).unwrap(), b"unchanged image target");
            report.remove_moved(&moved.moved);
            assert!(report.groups.is_empty());
            assert!(report.shortcuts.is_empty());

            let entries: Vec<_> = trash::os_limited::list()
                .unwrap()
                .into_iter()
                .filter(|item| {
                    let original = item.original_path();
                    links
                        .iter()
                        .any(|path| path.file_name() == original.file_name())
                        && original
                            .parent()
                            .and_then(|dir| dir.canonicalize().ok())
                            .as_ref()
                            == Some(&root)
                })
                .collect();
            assert_eq!(entries.len(), links.len());
            trash::os_limited::restore_all(entries).unwrap();
            for (link, original) in links.iter().zip(originals) {
                assert_eq!(fs::read(link).unwrap(), original);
            }
        }

        #[test]
        fn prefers_the_resolved_drive_and_preserves_the_broken_fallback() {
            let raw = || ShortcutTarget {
                path: PathBuf::from(r"D:\photos\image.jpg"),
                status: TargetStatus::Missing,
            };
            let resolved = ShortcutTarget {
                path: PathBuf::from(r"G:\photos\image.jpg"),
                status: TargetStatus::Present,
            };
            let found = preferred_target(Some(resolved), Some(raw()), Some(raw())).unwrap();
            assert_eq!(found.path, PathBuf::from(r"G:\photos\image.jpg"));
            assert_eq!(found.status, TargetStatus::Present);

            let broken = preferred_target(None, None, Some(raw())).unwrap();
            assert_eq!(broken.path, raw().path);
            assert_eq!(broken.status, TargetStatus::Missing);
        }

        #[test]
        fn finds_live_and_broken_image_links_and_skips_other_targets() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let _apartment = ComApartment::initialize().unwrap();
            for (name, target) in [
                ("live.LNK", "犬-é.PNG"),
                ("broken.lnk", "removed.jpg"),
                ("other.lnk", "notes.txt"),
            ] {
                let target = root.join(target);
                fs::write(&target, b"test file").unwrap();
                write_link(&root.join(name), &target);
                if name == "broken.lnk" {
                    fs::remove_file(target).unwrap();
                }
            }
            let broken_link = root.join("broken.lnk");
            let before_scan = fs::read(&broken_link).unwrap();
            let before_live = fs::read(root.join("live.LNK")).unwrap();
            let control = ScanControl::default();
            let report =
                scan_image_shortcuts(&[root.to_owned(), root.to_owned()], &control).unwrap();
            assert_eq!(control.found.load(Ordering::Relaxed), 2);
            assert_eq!(report.discovered, 3);
            assert_eq!(report.skipped, 1);
            assert_eq!(report.errors, 0);
            assert_eq!(report.groups.len(), 2);
            let live = root.join("live.LNK").canonicalize().unwrap();
            assert_eq!(fs::read(&broken_link).unwrap(), before_scan);
            assert_eq!(fs::read(&live).unwrap(), before_live);
            let broken = broken_link.canonicalize().unwrap();
            assert_eq!(report.shortcuts[&live].status, TargetStatus::Present);
            assert_eq!(
                report.shortcuts[&live].path.canonicalize().unwrap(),
                root.join("犬-é.PNG").canonicalize().unwrap()
            );
            assert_eq!(report.shortcuts[&broken].status, TargetStatus::Missing);
            assert!(report
                .groups
                .iter()
                .all(|group| group.items[0].snapshot.is_some()));
        }
    }
}

#[cfg(windows)]
pub use windows_scan::scan_image_shortcuts;
