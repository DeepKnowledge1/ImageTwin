use crate::{open_image, supported, Group, Item, Report, ScanControl, Snapshot};
use image::ImageError;
use rayon::prelude::*;
use std::{
    collections::HashSet,
    fs::Metadata,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};
use walkdir::WalkDir;

pub const DAMAGED_IMAGE: &str = "Possible damage";

fn damage_reason(path: &Path) -> Result<Option<String>, ImageError> {
    match open_image(path) {
        Ok(_) => Ok(None),
        Err(error @ ImageError::Decoding(_)) => Ok(Some(error.to_string())),
        Err(ImageError::IoError(error)) if error.kind() == ErrorKind::UnexpectedEof => {
            Ok(Some("The image ended before decoding finished.".into()))
        }
        Err(error) => Err(error),
    }
}

pub fn scan_damaged_images(roots: &[PathBuf], control: &ScanControl) -> Report {
    let mut report = Report::default();
    let mut seen = HashSet::new();
    let ready = || control.ready();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(std::thread::available_parallelism().map_or(1, |threads| threads.get().min(4)))
        .build()
        .ok();
    let mut batch = Vec::with_capacity(64);
    let check = |(path, metadata): (PathBuf, Metadata)| {
        if !ready() {
            return None;
        }
        control.scanned.fetch_add(1, Ordering::Relaxed);
        Some(check_image(path, metadata, control))
    };
    let flush = |batch: &mut Vec<(PathBuf, Metadata)>, report: &mut Report| {
        if batch.is_empty() {
            return;
        }
        let checked: Vec<_> = match &pool {
            Some(pool) => pool.install(|| batch.par_drain(..).filter_map(check).collect()),
            None => batch.drain(..).filter_map(check).collect(),
        };
        report.discovered += checked.len();
        for result in checked {
            match result {
                Ok(Some((item, reason))) => {
                    report.damaged.insert(item.path.clone(), reason);
                    report.groups.push(Group {
                        kind: DAMAGED_IMAGE,
                        recommended: 0,
                        items: vec![item],
                    });
                }
                Ok(None) => {}
                Err(()) => report.errors += 1,
            }
        }
    };
    control.set_phase(6);
    'roots: for root in roots {
        for entry in WalkDir::new(root).follow_links(false) {
            if !ready() {
                break 'roots;
            }
            let Ok(entry) = entry else {
                report.errors += 1;
                continue;
            };
            if !entry.file_type().is_file() || !supported(entry.path()) {
                continue;
            }
            let (Ok(path), Ok(metadata)) = (entry.path().canonicalize(), entry.metadata()) else {
                report.errors += 1;
                continue;
            };
            if !seen.insert(path.clone()) {
                continue;
            }
            batch.push((path, metadata));
            if batch.len() == 64 {
                flush(&mut batch, &mut report);
            }
        }
    }
    flush(&mut batch, &mut report);
    report.cancelled = !ready();
    report
        .groups
        .sort_unstable_by(|a, b| a.items[0].path.cmp(&b.items[0].path));
    report
}

fn check_image(
    path: PathBuf,
    metadata: Metadata,
    control: &ScanControl,
) -> Result<Option<(Item, String)>, ()> {
    let Some(reason) = damage_reason(&path).map_err(|_| ())? else {
        return Ok(None);
    };
    let ready = || control.ready();
    let bytes = metadata.len();
    let snapshot = Snapshot::capture(&path, bytes, &ready)
        .ok()
        .filter(|before| {
            ready()
                && damage_reason(&path).ok().flatten().as_deref() == Some(&reason)
                && Snapshot::capture(&path, bytes, &ready).is_ok_and(|after| &after == before)
        });
    let Some(snapshot) = snapshot else {
        return if ready() { Err(()) } else { Ok(None) };
    };
    control.found.fetch_add(1, Ordering::Relaxed);
    Ok(Some((
        Item {
            path,
            bytes,
            dimensions: None,
            snapshot: Some(snapshot),
            modified: metadata.modified().ok(),
        },
        reason,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_scan_distinguishes_truncation_from_valid_unsupported_and_limited_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let valid = dir.path().join("valid.png");
        image::RgbImage::new(32, 32).save(&valid).unwrap();
        let encoded = std::fs::read(&valid).unwrap();
        let damaged = dir.path().join("damaged.png");
        std::fs::write(&damaged, &encoded[..encoded.len() / 2]).unwrap();
        std::fs::write(
            dir.path().join("unsupported.png"),
            b"qoif\0\0\0\x01\0\0\0\x01\x03\0",
        )
        .unwrap();
        let bmp = dir.path().join("oversized.bmp");
        image::RgbImage::new(12_001, 1).save(bmp).unwrap();
        let control = ScanControl::default();
        let mut report =
            scan_damaged_images(&[dir.path().to_owned(), dir.path().to_owned()], &control);
        assert_eq!(control.found.load(Ordering::Relaxed), 1);
        assert_eq!(report.discovered, 4);
        assert_eq!(report.errors, 2);
        assert_eq!(report.groups.len(), 1);
        let damaged = damaged.canonicalize().unwrap();
        assert!(report.damaged.contains_key(&damaged));
        let (batch, emptied) = report.plan_damaged_cleanup();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[0].path, damaged);
        assert!(emptied.is_empty());
        report.remove_moved(&HashSet::new());
        assert_eq!(report.groups.len(), 1);
        report.remove_moved(&HashSet::from([damaged]));
        assert!(report.groups.is_empty());
        assert!(report.damaged.is_empty());
        assert!(valid.exists());
    }
}
