use crate::{cache::Cache, Item, Report, IMAGE_SHORTCUT};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    identity: (u64, u64),
    digest: [u8; 32],
    modified: std::time::SystemTime,
    created: Option<std::time::SystemTime>,
}

#[cfg(unix)]
fn identity(file: &File) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let info = file.metadata()?;
    Ok((info.dev(), info.ino()))
}

#[cfg(windows)]
fn identity(file: &File) -> io::Result<(u64, u64)> {
    let info = windows_file_info(file)?;
    Ok((
        u64::from(info.dwVolumeSerialNumber),
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    ))
}

#[cfg(windows)]
fn windows_file_info(
    file: &File,
) -> io::Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The handle remains owned by file for the duration of this call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

#[cfg(windows)]
fn guard_parents(path: &Path) -> io::Result<Vec<File>> {
    use std::{
        os::windows::fs::OpenOptionsExt,
        path::{Component, Prefix},
    };
    use windows_sys::Win32::{
        Storage::FileSystem::{
            GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ,
        },
        System::WindowsProgramming::DRIVE_FIXED,
    };

    let unsupported = || io::Error::other("Recycling requires a fixed local drive path");
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(unsupported());
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err(unsupported());
    };
    if components.next() != Some(Component::RootDir)
        || components.any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(unsupported());
    }
    let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return Err(unsupported());
    }

    let mut parents: Vec<_> = path.ancestors().skip(1).filter(|p| p.has_root()).collect();
    parents.reverse();
    let mut guards = Vec::with_capacity(parents.len());
    for parent in parents {
        let guard = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(parent)?;
        let info = windows_file_info(&guard)?;
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !guard.metadata()?.is_dir()
        {
            return Err(io::Error::other(
                "Recycling through a redirected folder is unavailable",
            ));
        }
        guards.push(guard);
    }
    Ok(guards)
}

fn inspect(path: &Path, deny_writes: bool) -> io::Result<File> {
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(io::Error::other("Path no longer refers to a regular file"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    if deny_writes {
        use std::os::windows::fs::OpenOptionsExt;
        // Permit the shell to rename the file and deny new writable handles.
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
        };
        options
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(not(windows))]
    let _ = deny_writes;
    options.open(path)
}

impl Snapshot {
    pub(crate) fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub(crate) fn capture(path: &Path, bytes: u64, ready: &impl Fn() -> bool) -> io::Result<Self> {
        let mut file = inspect(path, false)?;
        Self::read(path, bytes, &mut file, ready)
    }

    fn read(
        path: &Path,
        bytes: u64,
        file: &mut File,
        ready: &impl Fn() -> bool,
    ) -> io::Result<Self> {
        let metadata = file.metadata()?;
        if metadata.len() != bytes {
            return Err(io::Error::other("File size changed since discovery"));
        }
        let initial = identity(file)?;
        let modified = metadata.modified()?;
        let mut hasher = blake3::Hasher::new();
        let mut buffer = [0; 64 * 1024];
        loop {
            if !ready() {
                return Err(io::Error::other("Scan cancelled"));
            }
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
        }
        let current = inspect(path, false)?;
        let current_metadata = current.metadata()?;
        if identity(&current)? != initial
            || current_metadata.modified()? != modified
            || current_metadata.len() != bytes
        {
            return Err(io::Error::other("File changed while being verified"));
        }
        Ok(Self {
            identity: initial,
            digest: *hasher.finalize().as_bytes(),
            modified,
            created: metadata.created().ok(),
        })
    }
}

#[derive(Default)]
pub struct Removal {
    pub moved: HashSet<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub cache_error: Option<String>,
}

pub fn recycle_items(items: &[Item], cache_path: Option<&Path>) -> Removal {
    recycle_with(items, cache_path, |path| {
        trash::delete(path).map_err(|error| error.to_string())
    })
}

/// Keep a verified unselected copy of each protected group available for the batch.
pub fn recycle_review_batch(
    items: &[Item],
    survivor_groups: &[Vec<Item>],
    cache_path: Option<&Path>,
) -> Removal {
    let mut guards = std::collections::HashMap::new();
    for group in survivor_groups {
        if group.iter().any(|item| {
            if guards.contains_key(&item.path) {
                return true;
            }
            if let Ok(guard) = guard_survivor(item) {
                guards.insert(item.path.clone(), guard);
                return true;
            }
            false
        }) {
            continue;
        }
        return Removal {
            failed: items
                .iter()
                .map(|item| (
                    item.path.clone(),
                    "A duplicate group has no verified copy outside this batch. Rescan before recycling.".into(),
                ))
                .collect(),
            ..Removal::default()
        };
    }
    let result = recycle_items(items, cache_path);
    drop(guards);
    result
}

fn guard_survivor(item: &Item) -> io::Result<(File, Vec<File>)> {
    let expected = item
        .snapshot
        .as_ref()
        .ok_or_else(|| io::Error::other("The remaining copy needs verification"))?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    let parents = {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
        };

        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        guard_parents(&item.path)?
    };
    #[cfg(not(windows))]
    let parents = Vec::new();
    if !fs::symlink_metadata(&item.path)?.file_type().is_file() {
        return Err(io::Error::other(
            "The remaining copy is no longer a regular file",
        ));
    }
    let mut file = options.open(&item.path)?;
    if &Snapshot::read(&item.path, item.bytes, &mut file, &|| true)? != expected {
        return Err(io::Error::other(
            "The remaining copy changed since the scan",
        ));
    }
    Ok((file, parents))
}

fn recycle_with(
    items: &[Item],
    cache_path: Option<&Path>,
    move_file: impl Fn(&Path) -> Result<(), String>,
) -> Removal {
    let mut result = Removal::default();
    for item in items {
        let verified = (|| {
            let expected = item.snapshot.as_ref().ok_or("Rescan to verify this file")?;
            #[cfg(windows)]
            let _parents = guard_parents(&item.path).map_err(|error| error.to_string())?;
            let mut file = inspect(&item.path, true).map_err(|error| error.to_string())?;
            #[cfg(windows)]
            {
                use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

                let info = windows_file_info(&file).map_err(|error| error.to_string())?;
                if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
                    || info.nNumberOfLinks != 1
                {
                    return Err(
                        "Recycling a reparse point or multiply linked file is unavailable".into(),
                    );
                }
            }
            if identity(&file).map_err(|error| error.to_string())? != expected.identity {
                return Err("File was replaced since the scan".into());
            }
            let current = Snapshot::read(&item.path, item.bytes, &mut file, &|| true)
                .map_err(|error| error.to_string())?;
            if &current != expected {
                return Err("File changed since the scan".into());
            }
            move_file(&item.path)
        })();
        match verified {
            Ok(()) => {
                result.moved.insert(item.path.clone());
            }
            Err(reason) => result.failed.push((item.path.clone(), reason)),
        }
    }
    if let Some(path) = cache_path.filter(|path| path.exists() && !result.moved.is_empty()) {
        result.cache_error = Cache::open(path)
            .and_then(|mut cache| cache.remove(&result.moved))
            .err()
            .map(|error| error.to_string());
    }
    result
}

impl Report {
    /// Build the batch and identify every duplicate group it would empty.
    pub fn plan_removal(&self, selected: &HashSet<PathBuf>) -> (Vec<Item>, Vec<usize>) {
        let mut paths = HashSet::new();
        let items = self
            .groups
            .iter()
            .flat_map(|group| &group.items)
            .filter(|item| {
                item.snapshot.is_some()
                    && selected.contains(&item.path)
                    && paths.insert(item.path.clone())
            })
            .cloned()
            .collect();
        let emptied = self
            .groups
            .iter()
            .enumerate()
            .filter(|(_, group)| {
                group.items.len() >= 2 && group.items.iter().all(|item| paths.contains(&item.path))
            })
            .map(|(index, _)| index)
            .collect();
        (items, emptied)
    }

    /// Return the unselected copies of each affected group that will remain after this batch.
    /// The confirmation handles groups the user explicitly chose to empty.
    pub fn removal_survivors(&self, items: &[Item]) -> Vec<Vec<Item>> {
        let paths: HashSet<_> = items.iter().map(|item| &item.path).collect();
        self.groups
            .iter()
            .filter(|group| {
                group.items.len() > 1 && group.items.iter().any(|item| paths.contains(&item.path))
            })
            .map(|group| {
                group
                    .items
                    .iter()
                    .filter(|item| !paths.contains(&item.path))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .filter(|survivors| !survivors.is_empty())
            .collect()
    }

    /// Recycle exact copies while keeping recommendations from every overlapping group.
    pub fn plan_recommended_cleanup(&self) -> (Vec<Item>, Vec<usize>) {
        let recommended: HashSet<_> = self
            .groups
            .iter()
            .filter_map(|group| group.items.get(group.recommended))
            .map(|item| &item.path)
            .collect();
        let selected = self
            .groups
            .iter()
            .filter(|group| group.kind == "Exact" && group.items.len() > 1)
            .flat_map(|group| &group.items)
            .filter(|item| item.snapshot.is_some() && !recommended.contains(&item.path))
            .map(|item| item.path.clone())
            .collect();
        self.plan_removal(&selected)
    }

    pub fn plan_shortcut_cleanup(&self) -> (Vec<Item>, Vec<usize>) {
        self.plan_removal(&self.shortcuts.keys().cloned().collect())
    }

    pub fn plan_damaged_cleanup(&self) -> (Vec<Item>, Vec<usize>) {
        self.plan_removal(&self.damaged.keys().cloned().collect())
    }

    pub fn remove_moved(&mut self, moved: &HashSet<PathBuf>) {
        for group in &mut self.groups {
            let previous = group.items[group.recommended].path.clone();
            group.items.retain(|item| !moved.contains(&item.path));
            group.recommended = group
                .items
                .iter()
                .position(|item| item.path == previous)
                .unwrap_or_else(|| {
                    group
                        .items
                        .iter()
                        .enumerate()
                        .max_by_key(|(_, item)| {
                            let area = item
                                .dimensions
                                .map_or(0, |(w, h)| u64::from(w) * u64::from(h));
                            (area, item.bytes)
                        })
                        .map_or(0, |(index, _)| index)
                });
        }
        self.groups.retain(|group| {
            if matches!(
                group.kind,
                IMAGE_SHORTCUT | crate::DAMAGED_IMAGE | crate::NO_PERSON
            ) {
                !group.items.is_empty()
            } else {
                group.items.len() > 1
            }
        });
        self.shortcuts.retain(|path, _| !moved.contains(path));
        self.damaged.retain(|path, _| !moved.contains(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{scan_for_review, Exclusions, ScanControl};

    fn fixtures(root: &Path) -> Report {
        for name in ["a.bmp", "b.bmp", "c.bmp"] {
            image::RgbImage::from_pixel(16, 16, image::Rgb([26, 84, 190]))
                .save(root.join(name))
                .unwrap();
        }
        scan_for_review(
            &[root.to_owned()],
            true,
            4,
            Exclusions::default(),
            Some(&root.join("review.sqlite")),
            &ScanControl::default(),
        )
    }

    #[test]
    fn planned_batch_checks_overlapping_groups_and_only_eligible_paths() {
        let dir = tempfile::tempdir().unwrap();
        let mut report = fixtures(dir.path());
        let items = report.groups[0].items.clone();
        let mut selected = HashSet::from([items[0].path.clone(), items[1].path.clone()]);
        report.groups[1].items.truncate(2);
        let (batch, emptied) = report.plan_removal(&selected);
        assert_eq!(batch.len(), 2);
        assert_eq!(emptied, vec![1]);

        selected.insert(items[2].path.clone());
        let (batch, emptied) = report.plan_removal(&selected);
        assert_eq!(batch.len(), 3);
        assert_eq!(emptied, vec![0, 1]);

        report.groups[0].items[1].snapshot = None;
        report.groups[1].items[1].snapshot = None;
        let (batch, emptied) = report.plan_removal(&selected);
        assert_eq!(batch.len(), 2);
        assert!(emptied.is_empty());
    }

    #[test]
    fn bulk_cleanup_keeps_recommendations_across_overlapping_groups() {
        let dir = tempfile::tempdir().unwrap();
        let mut report = fixtures(dir.path());
        let remaining = report.groups[0].items[2].path.clone();
        report.groups[0].recommended = 0;
        report.groups[1].recommended = 1;

        let (batch, emptied) = report.plan_recommended_cleanup();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].path, remaining);
        assert!(emptied.is_empty());

        for item in report.groups.iter_mut().flat_map(|group| &mut group.items) {
            if item.path == remaining {
                item.snapshot = None;
            }
        }
        let (batch, emptied) = report.plan_recommended_cleanup();
        assert!(batch.is_empty());
        assert!(emptied.is_empty());
    }

    #[test]
    fn bulk_cleanup_excludes_visual_only_copies() {
        let dir = tempfile::tempdir().unwrap();
        let mut report = fixtures(dir.path());
        let visual_only = report.groups[0].items.pop().unwrap();
        report.groups[0].recommended = 0;
        report.groups[1].recommended = 0;
        let (batch, emptied) = report.plan_recommended_cleanup();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].path, report.groups[0].items[1].path);
        assert!(batch.iter().all(|item| item.path != visual_only.path));
        assert!(emptied.is_empty());
    }

    #[test]
    fn recycling_stops_when_unselected_copies_are_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let report = fixtures(dir.path());
        let group = &report.groups[0];
        let selected = &group.items[..2];
        let keeper = &group.items[2].path;
        let survivors = report.removal_survivors(selected);
        assert!(!survivors.is_empty());
        assert!(survivors
            .iter()
            .all(|group| group.len() == 1 && group[0].path == *keeper));
        fs::rename(keeper, dir.path().join("moved-keeper.bmp")).unwrap();

        let result = recycle_review_batch(selected, &survivors, None);
        assert!(result.moved.is_empty());
        assert_eq!(result.failed.len(), selected.len());
        assert!(selected.iter().all(|item| item.path.exists()));
    }

    #[cfg(windows)]
    #[test]
    fn verified_survivor_is_locked_until_the_batch_releases_it() {
        let dir = tempfile::tempdir().unwrap();
        let report = fixtures(dir.path());
        let keeper = &report.groups[0].items[0];
        let renamed = dir.path().join("renamed-keeper.bmp");
        let guard = guard_survivor(keeper).unwrap();
        assert!(fs::rename(&keeper.path, &renamed).is_err());
        assert!(OpenOptions::new().write(true).open(&keeper.path).is_err());
        drop(guard);
        fs::rename(&keeper.path, &renamed).unwrap();
    }

    #[test]
    fn partial_removal_updates_overlapping_groups_and_cache() {
        let dir = tempfile::tempdir().unwrap();
        let mut report = fixtures(dir.path());
        let removed = report.groups[0].items[0].clone();
        let failed = report.groups[0].items[1].clone();
        let cache = dir.path().join("review.sqlite");
        let result = recycle_with(&[removed.clone(), failed.clone()], Some(&cache), |path| {
            if path == removed.path {
                Ok(())
            } else {
                Err("Recycle Bin unavailable".into())
            }
        });
        assert!(result.cache_error.is_none());
        assert_eq!(
            result.failed,
            vec![(failed.path.clone(), "Recycle Bin unavailable".into())]
        );
        assert!(failed.path.exists());
        report.remove_moved(&result.moved);
        assert_eq!(report.groups.len(), 2);
        for group in &report.groups {
            assert_eq!(group.items.len(), 2);
            assert!(group.items.iter().any(|item| item.path == failed.path));
            assert!(group.recommended < group.items.len());
        }
        let remaining = HashSet::from([failed.path]);
        report.remove_moved(&remaining);
        assert!(report.groups.is_empty());
        let warm = scan_for_review(
            &[dir.path().to_owned()],
            true,
            4,
            Exclusions::default(),
            Some(&cache),
            &ScanControl::default(),
        );
        assert_eq!(warm.cache_hits, 2);
    }

    #[test]
    fn removing_one_shortcut_keeps_other_shortcuts_in_results() {
        use crate::{Group, ShortcutTarget, TargetStatus};

        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("photo.png");
        fs::write(&target, b"image target").unwrap();
        let mut report = Report::default();
        for name in ["first.lnk", "second.lnk"] {
            let path = dir.path().join(name);
            let content = b"shortcut fixture";
            fs::write(&path, content).unwrap();
            let bytes = content.len() as u64;
            report.shortcuts.insert(
                path.clone(),
                ShortcutTarget {
                    path: target.clone(),
                    status: TargetStatus::Present,
                },
            );
            report.groups.push(Group {
                kind: IMAGE_SHORTCUT,
                recommended: 0,
                items: vec![Item {
                    snapshot: Some(Snapshot::capture(&path, bytes, &|| true).unwrap()),
                    path,
                    bytes,
                    dimensions: None,
                    modified: None,
                }],
            });
        }
        let (all, emptied_groups) = report.plan_shortcut_cleanup();
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|item| item.path != target));
        assert!(emptied_groups.is_empty());

        let selected = report.groups[0].items[0].path.clone();
        let (items, emptied_groups) = report.plan_removal(&HashSet::from([selected.clone()]));
        assert_eq!(items.len(), 1);
        assert!(emptied_groups.is_empty());
        let removed = recycle_with(&items, None, |path| {
            assert_eq!(path, selected);
            fs::remove_file(path).map_err(|error| error.to_string())
        });
        report.remove_moved(&removed.moved);
        assert!(!selected.exists());
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.shortcuts.len(), 1);
        assert!(report.groups[0].items[0].path.ends_with("second.lnk"));
        assert_eq!(fs::read(target).unwrap(), b"image target");
    }

    #[test]
    fn replacement_is_never_recycled_even_with_identical_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let report = fixtures(dir.path());
        let item = report.groups[0].items[0].clone();
        fs::rename(&item.path, dir.path().join("original.bmp")).unwrap();
        fs::copy(dir.path().join("original.bmp"), &item.path).unwrap();
        let result = recycle_with(std::slice::from_ref(&item), None, |_| {
            panic!("replacement reached recycler")
        });
        assert_eq!(result.failed.len(), 1);
        assert!(item.path.exists());
    }

    #[test]
    fn cancelled_report_keeps_overlap_guard_after_a_prior_batch() {
        let dir = tempfile::tempdir().unwrap();
        let mut report = fixtures(dir.path());
        report.cancelled = true;
        let first = report.groups[0].items[0].path.clone();
        let (batch, emptied) = report.plan_removal(&HashSet::from([first.clone()]));
        assert_eq!(batch.len(), 1);
        assert!(emptied.is_empty());
        report.remove_moved(&HashSet::from([first.clone()]));
        let selected = report.groups[0]
            .items
            .iter()
            .map(|item| item.path.clone())
            .chain([first])
            .collect();
        let (batch, emptied) = report.plan_removal(&selected);
        assert_eq!(batch.len(), 2);
        assert_eq!(emptied, vec![0, 1]);
    }

    #[cfg(windows)]
    #[test]
    fn standard_leaf_rename_is_rejected_while_file_is_verified() {
        let dir = tempfile::tempdir().unwrap();
        let report = fixtures(dir.path());
        let item = &report.groups[0].items[0];
        let renamed = dir.path().join("moved-original.bmp");
        let result = recycle_with(std::slice::from_ref(item), None, |path| {
            let attempt = fs::rename(path, &renamed);
            assert_eq!(attempt.unwrap_err().raw_os_error(), Some(32));
            assert_eq!(
                crate::hash(path).unwrap(),
                item.snapshot.as_ref().unwrap().digest()
            );
            Err("Stopped at the mock recycler".into())
        });
        assert!(result.moved.is_empty());
        assert_eq!(result.failed[0].1, "Stopped at the mock recycler");
        assert!(item.path.exists());
        assert!(!renamed.exists());
    }

    #[cfg(windows)]
    #[test]
    fn recycling_refuses_junction_and_network_paths() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::create_dir(&source).unwrap();
        let junction = dir.path().join("junction");
        let output = std::process::Command::new("cmd.exe")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(&junction)
            .arg(&source)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert!(guard_parents(&junction.join("test.bmp"))
            .unwrap_err()
            .to_string()
            .contains("redirected folder"));
        assert!(
            guard_parents(Path::new(r"\\fixture.invalid\share\test.bmp"))
                .unwrap_err()
                .to_string()
                .contains("fixed local")
        );
        fs::remove_dir(junction).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn recycling_guards_parent_and_rejects_hard_links() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("selected");
        fs::create_dir(&parent).unwrap();
        let report = fixtures(&parent);
        let item = &report.groups[0].items[0];
        let renamed = dir.path().join("renamed");
        let result = recycle_with(std::slice::from_ref(item), None, |path| {
            assert!(fs::rename(&parent, &renamed).is_err());
            assert_eq!(
                crate::hash(path).unwrap(),
                item.snapshot.as_ref().unwrap().digest()
            );
            Err("Fixture leaves the selected file in place".into())
        });
        assert_eq!(
            result.failed[0].1,
            "Fixture leaves the selected file in place"
        );
        assert!(item.path.exists());

        fs::hard_link(&item.path, dir.path().join("alias.bmp")).unwrap();
        let result = recycle_with(std::slice::from_ref(item), None, |_| {
            panic!("multiply linked file reached recycler")
        });
        assert!(result.failed[0].1.contains("multiply linked"));
        assert!(item.path.exists());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires a disposable fixed NTFS volume with recycling disabled or a 1 MiB bin quota"]
    fn unavailable_recycle_bin_preserves_original() {
        let root = std::env::var_os("IMAGETWIN_DISPOSABLE_BIN_FIXTURE").expect(
            "Set IMAGETWIN_DISPOSABLE_BIN_FIXTURE to a directory on the configured test volume",
        );
        let dir = tempfile::tempdir_in(root).unwrap();
        let path = dir
            .path()
            .canonicalize()
            .unwrap()
            .join("recycle-fixture.bin");
        let bytes = vec![0x5a; 4 * 1024 * 1024];
        fs::write(&path, &bytes).unwrap();
        // Ensure the path is eligible so a refusal cannot come from the drive/path guard.
        drop(guard_parents(&path).expect("fixture must be on a fixed local drive"));
        let size = bytes.len() as u64;
        let item = Item {
            snapshot: Some(Snapshot::capture(&path, size, &|| true).unwrap()),
            path: path.clone(),
            bytes: size,
            dimensions: None,
            modified: None,
        };
        let result = recycle_items(&[item], None);
        assert_eq!(
            fs::read(&path).ok().as_deref(),
            Some(bytes.as_slice()),
            "The original was removed or altered when recycling was unavailable"
        );
        assert!(result.moved.is_empty(), "Reported a successful move");
        assert_eq!(result.failed.len(), 1);
        assert_eq!(result.failed[0].0, path);
        eprintln!("Recycle refused: {}", result.failed[0].1);
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an interactive Windows user with a Recycle Bin"]
    fn recycle_and_restore_test_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut report = fixtures(dir.path());
        let group = &report.groups[0];
        let first = group.items[1].clone();
        let blocking = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&first.path)
            .unwrap();
        let failed = recycle_items(std::slice::from_ref(&first), None);
        assert!(failed.moved.is_empty());
        assert_eq!(failed.failed.len(), 1);
        assert!(first.path.exists());
        drop(blocking);
        let single = recycle_items(std::slice::from_ref(&first), None);
        assert_eq!(single.moved.len(), 1, "{:?}", single.failed);
        assert!(!first.path.exists());
        restore(&single.moved);
        assert!(first.path.exists());

        report = fixtures(dir.path());
        let items = &report.groups[0].items;
        let all = recycle_items(items, None);
        assert_eq!(all.moved.len(), items.len(), "{:?}", all.failed);
        assert!(items.iter().all(|item| !item.path.exists()));
        restore(&all.moved);
        assert!(items.iter().all(|item| crate::hash(&item.path).ok()
            == item.snapshot.as_ref().map(|snapshot| snapshot.digest)));
    }

    #[cfg(windows)]
    fn restore(paths: &HashSet<PathBuf>) {
        let expected: HashSet<_> = paths
            .iter()
            .map(|path| {
                (
                    path.parent().unwrap().to_owned(),
                    path.file_name().unwrap().to_owned(),
                )
            })
            .collect();
        let entries = trash::os_limited::list()
            .unwrap()
            .into_iter()
            .filter(|item| {
                let original = item.original_path();
                match (
                    original.parent().and_then(|path| path.canonicalize().ok()),
                    original.file_name(),
                ) {
                    (Some(parent), Some(name)) => expected.contains(&(parent, name.to_owned())),
                    _ => false,
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(entries.len(), paths.len());
        trash::os_limited::restore_all(entries).unwrap();
    }
}
