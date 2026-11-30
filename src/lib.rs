mod cache;
mod control;
mod damaged;
pub use damaged::{scan_damaged_images, DAMAGED_IMAGE};
mod people;
mod review;
mod shortcuts;
pub use people::{scan_without_people, NO_PERSON};
#[cfg(windows)]
pub use shortcuts::scan_image_shortcuts;
pub use shortcuts::{ShortcutTarget, TargetStatus, IMAGE_SHORTCUT};
mod visual;
pub use review::{recycle_items, recycle_review_batch, Removal, Snapshot};

pub use control::ScanControl;
pub use visual::open_image;

use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
};
use walkdir::WalkDir;

#[derive(Clone, Debug, Serialize)]
pub struct Item {
    pub path: PathBuf,
    pub bytes: u64,
    pub dimensions: Option<(u32, u32)>,
    #[serde(skip)]
    pub snapshot: Option<Snapshot>,
    #[serde(skip)]
    modified: Option<std::time::SystemTime>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Group {
    pub kind: &'static str,
    pub recommended: usize,
    pub items: Vec<Item>,
}

#[derive(Default, Serialize)]
pub struct Report {
    pub groups: Vec<Group>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub shortcuts: HashMap<PathBuf, ShortcutTarget>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub damaged: HashMap<PathBuf, String>,
    pub errors: usize,
    pub discovered: usize,
    pub skipped: usize,
    pub cancelled: bool,
    pub cache_hits: usize,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Exclusions {
    pub enabled: bool,
    pub threshold: u32,
}

impl Default for Exclusions {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold: 128,
        }
    }
}

fn excluded_path(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default();
    extension.eq_ignore_ascii_case("ico")
        || path.parent().is_some_and(|parent| {
            let parts: Vec<_> = parent.iter().filter_map(|part| part.to_str()).collect();
            parts.iter().any(|part| {
                [".thumbnails", "thumbcache", "thumbnail cache"]
                    .iter()
                    .any(|name| part.eq_ignore_ascii_case(name))
            }) || parts.windows(2).any(|pair| {
                (pair[0].eq_ignore_ascii_case(".cache")
                    && pair[1].eq_ignore_ascii_case("thumbnails"))
                    || (pair[0].eq_ignore_ascii_case("DCIM")
                        && pair[1].eq_ignore_ascii_case(".thumbnails"))
            }) || parts.windows(5).any(|pair| {
                pair.iter()
                    .zip(["AppData", "Local", "Microsoft", "Windows", "Explorer"])
                    .all(|(part, name)| part.eq_ignore_ascii_case(name))
            })
        })
}

pub fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "png" | "bmp" | "tiff" | "tif" | "webp" | "gif" | "ico"
            )
        })
}

pub fn hash(path: &Path) -> io::Result<[u8; 32]> {
    digest(path, None, false, &|| true)
}

fn digest(
    path: &Path,
    expected_size: Option<u64>,
    partial: bool,
    ready: &impl Fn() -> bool,
) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let initial = file.metadata()?;
    if expected_size.is_some_and(|size| size != initial.len()) {
        return Err(io::Error::other("file size changed after discovery"));
    }
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0; 64 * 1024];
    if partial && initial.len() > (buffer.len() * 2) as u64 {
        file.read_exact(&mut buffer)?;
        hasher.update(&buffer);
        file.seek(SeekFrom::End(-(buffer.len() as i64)))?;
        file.read_exact(&mut buffer)?;
        hasher.update(&buffer);
    } else {
        loop {
            if !ready() {
                return Err(io::Error::other("scan cancelled"));
            }
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
        }
    }
    let final_metadata = std::fs::metadata(path)?;
    if initial.len() != final_metadata.len() || initial.modified()? != final_metadata.modified()? {
        return Err(io::Error::other("file changed during hashing"));
    }
    Ok(*hasher.finalize().as_bytes())
}

pub fn fingerprint(path: &Path) -> Option<u64> {
    visual::signature(path).map(|signature| signature.dhash)
}

pub fn scan(
    roots: &[PathBuf],
    visual: bool,
    threshold: u32,
    cancel: &AtomicBool,
    progress: &AtomicUsize,
) -> Report {
    run_scan(
        roots,
        visual,
        threshold,
        None,
        &ScanControl::default(),
        Some((cancel, progress)),
        (Exclusions::default(), false),
    )
}

pub fn scan_with_control(
    roots: &[PathBuf],
    visual: bool,
    threshold: u32,
    cache_path: Option<&Path>,
    control: &ScanControl,
) -> Report {
    run_scan(
        roots,
        visual,
        threshold,
        cache_path,
        control,
        None,
        (Exclusions::default(), false),
    )
}

pub fn scan_for_review(
    roots: &[PathBuf],
    visual: bool,
    threshold: u32,
    exclusions: Exclusions,
    cache_path: Option<&Path>,
    control: &ScanControl,
) -> Report {
    run_scan(
        roots,
        visual,
        threshold,
        cache_path,
        control,
        None,
        (exclusions, true),
    )
}

fn run_scan(
    roots: &[PathBuf],
    visual: bool,
    threshold: u32,
    cache_path: Option<&Path>,
    control: &ScanControl,
    legacy: Option<(&AtomicBool, &AtomicUsize)>,
    (exclusions, review): (Exclusions, bool),
) -> Report {
    let ready =
        || legacy.is_none_or(|(cancel, _)| !cancel.load(Ordering::Relaxed)) && control.ready();
    let advance = || {
        control.advance();
        if let Some((_, progress)) = legacy {
            progress.fetch_add(1, Ordering::Relaxed);
        }
    };
    let mut report = Report::default();
    let mut cache = cache_path
        .filter(|_| visual)
        .and_then(|path| match cache::Cache::open(path) {
            Ok(cache) => Some(cache),
            Err(_) => {
                report.errors += 1;
                None
            }
        });
    let mut seen = HashSet::new();
    let mut sizes: HashMap<u64, Vec<Item>> = HashMap::new();
    for root in roots {
        for entry in WalkDir::new(root).follow_links(false) {
            if !ready() {
                report.cancelled = true;
                return report;
            }
            let Ok(entry) = entry else {
                report.errors += 1;
                continue;
            };
            if !entry.file_type().is_file() || !supported(entry.path()) {
                continue;
            }
            if exclusions.enabled && excluded_path(entry.path()) {
                report.skipped += 1;
                control.skipped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            match (entry.path().canonicalize(), entry.metadata()) {
                (Ok(path), Ok(metadata)) => {
                    if seen.insert(path.clone()) {
                        let bytes = metadata.len();
                        let dimensions = if exclusions.enabled {
                            let dimensions = image_dimensions(&path);
                            if dimensions.is_some_and(|(w, h)| {
                                w < exclusions.threshold && h < exclusions.threshold
                            }) {
                                report.skipped += 1;
                                control.skipped.fetch_add(1, Ordering::Relaxed);
                                continue;
                            }
                            dimensions
                        } else {
                            None
                        };
                        sizes.entry(bytes).or_default().push(Item {
                            path,
                            bytes,
                            dimensions,
                            snapshot: None,
                            modified: if review {
                                metadata.modified().ok()
                            } else {
                                None
                            },
                        });
                        control.scanned.fetch_add(1, Ordering::Relaxed);
                        report.discovered += 1;
                    }
                }
                _ => report.errors += 1,
            }
        }
    }
    drop(seen);
    control.set_phase(1);

    let candidates: Vec<_> = sizes
        .values()
        .filter(|items| items.len() > 1)
        .flatten()
        .collect();
    control.total.store(
        candidates.len() * 2 + if visual { report.discovered } else { 0 },
        Ordering::Relaxed,
    );
    let mut partials = hash_groups(
        &candidates,
        true,
        review,
        &ready,
        &advance,
        &mut report.errors,
    );
    let finalists: Vec<_> = partials
        .values()
        .filter(|items| items.len() > 1 && items[0].0.bytes > 128 * 1024)
        .flatten()
        .map(|(item, _)| *item)
        .collect();
    control
        .total
        .fetch_sub(candidates.len() - finalists.len(), Ordering::Relaxed);
    let exact = hash_groups(
        &finalists,
        false,
        review,
        &ready,
        &advance,
        &mut report.errors,
    );
    let small_exact = partials
        .drain()
        .filter_map(|((bytes, _), items)| (bytes <= 128 * 1024).then_some(items));
    for mut items in exact
        .into_values()
        .chain(small_exact)
        .filter(|items| items.len() > 1)
    {
        items.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        report.groups.push(Group {
            kind: "Exact",
            recommended: 0,
            items: items
                .into_iter()
                .map(|(item, snapshot)| {
                    let mut item = item.clone();
                    item.snapshot = snapshot;
                    item
                })
                .collect(),
        });
        control.found.fetch_add(1, Ordering::Relaxed);
    }
    if visual && ready() {
        let mut all: Vec<_> = sizes.into_values().flatten().collect();
        all.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        control.set_phase(2);
        group_visual(
            &all,
            threshold.min(8),
            &mut cache,
            &ready,
            &advance,
            &control.found,
            &mut report,
        );
    }
    if review && ready() {
        prepare_review(&mut report.groups, control, &ready);
    }
    report.groups.sort_unstable_by(|a, b| {
        a.kind
            .cmp(b.kind)
            .then_with(|| a.items[0].path.cmp(&b.items[0].path))
    });
    report.cancelled = !ready();
    report
}

fn prepare_review(groups: &mut [Group], control: &ScanControl, ready: &(impl Fn() -> bool + Sync)) {
    // Groups are emitted in exact-first order, so reuse an existing exact snapshot
    // when the same path also belongs to a visual group.
    let mut seen = HashSet::new();
    let items: Vec<_> = groups
        .iter()
        .flat_map(|group| &group.items)
        .filter(|item| seen.insert(&item.path))
        .collect();
    drop(seen);
    if items.is_empty() {
        return;
    }
    control.review_total.store(items.len(), Ordering::Relaxed);
    control.set_phase(3);
    let prepare = |item: &&Item| {
        if !ready() {
            return None;
        }
        let snapshot = item.snapshot.clone().or_else(|| {
            let now = std::fs::metadata(&item.path).ok()?.modified().ok()?;
            (Some(now) == item.modified)
                .then(|| Snapshot::capture(&item.path, item.bytes, ready).ok())
                .flatten()
        });
        let dimensions = item.dimensions.or_else(|| image_dimensions(&item.path));
        control.review_completed.fetch_add(1, Ordering::Relaxed);
        Some((item.path.clone(), (dimensions, snapshot)))
    };
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(std::thread::available_parallelism().map_or(1, |threads| threads.get().min(4)))
        .build();
    let prepared: HashMap<_, _> = match pool {
        Ok(pool) => pool.install(|| items.par_iter().filter_map(prepare).collect()),
        Err(_) => items.iter().filter_map(prepare).collect(),
    };
    for item in groups.iter_mut().flat_map(|group| &mut group.items) {
        if let Some((dimensions, snapshot)) = prepared.get(&item.path) {
            item.dimensions = *dimensions;
            item.snapshot = snapshot.clone();
        }
    }
}

type HashedItem<'a> = (&'a Item, Option<Snapshot>);

fn hash_groups<'a>(
    candidates: &[&'a Item],
    partial: bool,
    review: bool,
    ready: &(impl Fn() -> bool + Sync),
    advance: &(impl Fn() + Sync),
    errors: &mut usize,
) -> HashMap<(u64, [u8; 32]), Vec<HashedItem<'a>>> {
    let mut groups = HashMap::new();
    for batch in candidates.chunks(256) {
        if !ready() {
            break;
        }
        let hashes: Vec<_> = batch
            .par_iter()
            .filter_map(|&item| {
                if !ready() {
                    return None;
                }
                // A small file's sample is its whole content. Keep verifiable evidence
                // as soon as any full hash completes, even if the scan is later cancelled.
                let hash = if review && (!partial || item.bytes <= 128 * 1024) {
                    Snapshot::capture(&item.path, item.bytes, ready)
                        .map(|snapshot| (snapshot.digest(), Some(snapshot)))
                } else {
                    digest(&item.path, Some(item.bytes), partial, ready).map(|hash| (hash, None))
                };
                advance();
                Some((item, hash))
            })
            .collect();
        for (item, hash) in hashes {
            match hash {
                Ok((hash, snapshot)) => groups
                    .entry((item.bytes, hash))
                    .or_insert_with(Vec::new)
                    .push((item, snapshot)),
                Err(_) => *errors += 1,
            }
        }
    }
    groups
}

type VisualMemo =
    HashMap<(blake3::Hash, Option<image::ImageFormat>), Arc<OnceLock<Option<visual::Signature>>>>;

fn group_visual(
    all: &[Item],
    threshold: u32,
    cache: &mut Option<cache::Cache>,
    ready: &(impl Fn() -> bool + Sync),
    advance: &(impl Fn() + Sync),
    found: &AtomicUsize,
    report: &mut Report,
) {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(std::thread::available_parallelism().map_or(1, |threads| threads.get().min(4)))
        .build();
    let mut index = visual::VisualIndex::default();
    let mut representatives: Vec<(visual::Signature, Vec<usize>)> = Vec::new();
    let mut quality = vec![0; all.len()];
    let mut memo = Mutex::new(VisualMemo::new());
    for (batch_number, batch) in all.chunks(128).enumerate() {
        if !ready() {
            break;
        }
        // Bound the encoded data held by each worker. Larger files use the
        // existing streaming decoder and bypass the persistent cache.
        const MAX_CACHE_INPUT: u64 = 16 * 1024 * 1024;
        let cache_path_enabled = cache.is_some();
        let cache_lookup = Mutex::new(cache.as_mut());
        // Keep memory bounded without retaining any encoded or decoded pixels.
        let entries = memo.get_mut().unwrap();
        if entries.len() >= 4096 {
            entries.clear();
        }
        let compute = |item: &Item| {
            let result = if !ready() {
                (None, None, false)
            } else if cache_path_enabled && item.bytes <= MAX_CACHE_INPUT {
                let encoded = (|| -> io::Result<Vec<u8>> {
                    let mut file = File::open(&item.path)?.take(MAX_CACHE_INPUT + 1);
                    let mut bytes = Vec::new();
                    let mut buffer = [0; 64 * 1024];
                    while ready() {
                        let count = file.read(&mut buffer)?;
                        if count == 0 {
                            return Ok(bytes);
                        }
                        bytes.extend_from_slice(&buffer[..count]);
                    }
                    Err(io::Error::other("Scan cancelled"))
                })();
                match encoded {
                    Ok(bytes) if bytes.len() as u64 <= MAX_CACHE_INPUT => {
                        let digest = blake3::hash(&bytes);
                        let stamp = format!("content-v2:{digest}");
                        let cached = cache_lookup
                            .lock()
                            .unwrap()
                            .as_ref()
                            .and_then(|db| db.get(&item.path, &stamp));
                        match cached {
                            Some(signature) => (Some(signature), None, true),
                            None => {
                                // Decoder fallback depends on the path's format hint.
                                let key = (digest, image::ImageFormat::from_path(&item.path).ok());
                                let signature = {
                                    let mut entries = memo.lock().unwrap();
                                    Arc::clone(entries.entry(key).or_default())
                                };
                                let signature = signature
                                    .get_or_init(|| {
                                        visual::signature_from_bytes(&item.path, &bytes)
                                    })
                                    .clone();
                                (signature, Some(stamp), false)
                            }
                        }
                    }
                    Ok(_) => (visual::signature(&item.path), None, false),
                    Err(_) => (None, None, false),
                }
            } else {
                (visual::signature(&item.path), None, false)
            };
            advance();
            result
        };
        let signatures: Vec<_> = match &pool {
            Ok(pool) => pool.install(|| batch.par_iter().map(compute).collect()),
            Err(_) => batch.iter().map(compute).collect(),
        };
        let mut updates = Vec::new();
        for (offset, (signature, stamp, hit)) in signatures.into_iter().enumerate() {
            if !ready() {
                break;
            }
            let Some(signature) = signature else {
                report.errors += 1;
                continue;
            };
            let id = batch_number * 128 + offset;
            quality[id] = u64::from(signature.width) * u64::from(signature.height);
            report.cache_hits += usize::from(hit);
            if let Some(stamp) = stamp {
                updates.push((&all[id].path, stamp, signature.clone()));
            }
            let mut best = None;
            for candidate in index.candidates(&signature, threshold) {
                if let Some(distance) = signature.distance(&representatives[candidate].0, threshold)
                {
                    let score = (distance, candidate);
                    if best.is_none_or(|previous| score < previous) {
                        best = Some(score);
                    }
                    if distance == 0 {
                        break;
                    }
                }
            }
            if let Some((_, representative)) = best {
                let members = &mut representatives[representative].1;
                members.push(id);
                if members.len() == 2 {
                    found.fetch_add(1, Ordering::Relaxed);
                }
            } else {
                index.insert(&signature, threshold, representatives.len());
                representatives.push((signature, vec![id]));
            }
        }
        if let Some(database) = cache {
            if !updates.is_empty() && database.store(updates).is_err() {
                report.errors += 1;
                *cache = None;
            }
        }
    }
    for (_, members) in representatives
        .into_iter()
        .filter(|(_, members)| members.len() > 1)
    {
        let recommended = members
            .iter()
            .enumerate()
            .max_by_key(|&(index, &id)| (quality[id], all[id].bytes, std::cmp::Reverse(index)))
            .map_or(0, |(index, _)| index);
        report.groups.push(Group {
            kind: "Visual candidate",
            recommended,
            items: members.into_iter().map(|id| all[id].clone()).collect(),
        });
    }
}

#[cfg(test)]
mod cancelled_review_tests {
    use super::*;

    #[test]
    fn review_progress_counts_each_path_once_across_exact_and_visual_groups() {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png"] {
            image::RgbImage::new(32, 32)
                .save(directory.path().join(name))
                .unwrap();
        }
        let control = ScanControl::default();
        let report = scan_for_review(
            &[directory.path().to_owned()],
            true,
            4,
            Exclusions::default(),
            None,
            &control,
        );
        assert_eq!(report.groups.len(), 2);
        assert_eq!(control.review_total.load(Ordering::Relaxed), 2);
        assert_eq!(control.review_completed.load(Ordering::Relaxed), 2);
        assert!(report
            .groups
            .iter()
            .flat_map(|group| &group.items)
            .all(|item| item.snapshot.is_some() && item.dimensions == Some((32, 32))));
    }

    #[test]
    fn completed_exact_hashes_retain_snapshots_after_cancellation() {
        let directory = tempfile::tempdir().unwrap();
        for (bytes, partial) in [(16, true), (130 * 1024, false)] {
            let items: Vec<_> = ["a.jpg", "b.jpg", "c.jpg"]
                .into_iter()
                .map(|name| {
                    let path = directory.path().join(name);
                    std::fs::write(&path, vec![9; bytes]).unwrap();
                    Item {
                        path,
                        bytes: bytes as u64,
                        dimensions: None,
                        snapshot: None,
                        modified: None,
                    }
                })
                .collect();
            let progress = AtomicUsize::new(0);
            let mut errors = 0;
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(1)
                .build()
                .unwrap();
            let groups = pool.install(|| {
                hash_groups(
                    &items.iter().collect::<Vec<_>>(),
                    partial,
                    true,
                    &|| progress.load(Ordering::Relaxed) < 2,
                    &|| {
                        progress.fetch_add(1, Ordering::Relaxed);
                    },
                    &mut errors,
                )
            });
            assert_eq!(errors, 0);
            assert_eq!(groups.len(), 1);
            let completed = groups.values().next().unwrap();
            assert_eq!(completed.len(), 2);
            assert!(completed.iter().all(|(_, snapshot)| snapshot.is_some()));
        }
    }
}
