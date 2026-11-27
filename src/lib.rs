mod cache;
mod control;
mod people;
mod review;
mod shortcuts;
pub use people::{scan_without_people, NO_PERSON};
#[cfg(windows)]
pub use shortcuts::scan_image_shortcuts;
pub use shortcuts::{ShortcutTarget, TargetStatus, IMAGE_SHORTCUT};
mod visual;
pub use review::{recycle_items, Removal, Snapshot};

pub use control::ScanControl;
pub use visual::open_image;

use rayon::prelude::*;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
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
        .filter(|_| visual || exclusions.enabled)
        .and_then(|path| match cache::Cache::open(path) {
            Ok(cache) => Some(cache),
            Err(_) => {
                report.errors += 1;
                None
            }
        });
    let mut dimension_updates = Vec::new();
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
                            let stamp = cache.as_ref().and_then(|_| cache::stamp(&metadata));
                            let cached = stamp
                                .as_deref()
                                .and_then(|stamp| cache.as_ref()?.dimensions(&path, stamp));
                            let dimensions = cached.or_else(|| image_dimensions(&path));
                            if let (None, Some(stamp), Some(dimensions)) =
                                (cached, stamp, dimensions)
                            {
                                dimension_updates.push((path.clone(), stamp, dimensions));
                                if dimension_updates.len() >= 256 {
                                    if cache.as_mut().is_some_and(|db| {
                                        db.store_dimensions(&dimension_updates).is_err()
                                    }) {
                                        report.errors += 1;
                                    }
                                    dimension_updates.clear();
                                }
                            }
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
    if !dimension_updates.is_empty()
        && cache
            .as_mut()
            .is_some_and(|db| db.store_dimensions(&dimension_updates).is_err())
    {
        report.errors += 1;
    }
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
            &mut report,
        );
    }
    if review && ready() {
        control.set_phase(3);
        let mut prepared = HashMap::new();
        for item in report.groups.iter_mut().flat_map(|group| &mut group.items) {
            if !ready() {
                break;
            }
            let (dimensions, snapshot) = prepared.entry(item.path.clone()).or_insert_with(|| {
                let now = std::fs::metadata(&item.path)
                    .ok()
                    .and_then(|metadata| metadata.modified().ok());
                let snapshot = if item.snapshot.is_some() {
                    item.snapshot.clone()
                } else if now.is_some() && now == item.modified {
                    Snapshot::capture(&item.path, item.bytes, &ready).ok()
                } else {
                    None
                };
                (
                    item.dimensions.or_else(|| image_dimensions(&item.path)),
                    snapshot,
                )
            });
            item.dimensions = *dimensions;
            item.snapshot = snapshot.clone();
        }
    }
    report.groups.sort_unstable_by(|a, b| {
        a.kind
            .cmp(b.kind)
            .then_with(|| a.items[0].path.cmp(&b.items[0].path))
    });
    report.cancelled = !ready();
    report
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

fn group_visual(
    all: &[Item],
    threshold: u32,
    cache: &mut Option<cache::Cache>,
    ready: &(impl Fn() -> bool + Sync),
    advance: &(impl Fn() + Sync),
    report: &mut Report,
) {
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(std::thread::available_parallelism().map_or(1, |threads| threads.get().min(4)))
        .build();
    let mut index = visual::VisualIndex::default();
    let mut representatives: Vec<(visual::Signature, Vec<usize>)> = Vec::new();
    let mut quality = vec![0; all.len()];
    for (batch_number, batch) in all.chunks(128).enumerate() {
        if !ready() {
            break;
        }
        let pending: Vec<_> = batch
            .iter()
            .map(|item| {
                let stamp = std::fs::metadata(&item.path)
                    .ok()
                    .and_then(|metadata| cache::stamp(&metadata));
                let cached = stamp
                    .as_deref()
                    .and_then(|stamp| cache.as_ref()?.get(&item.path, stamp));
                (item, stamp, cached)
            })
            .collect();
        let compute =
            |(item, stamp, cached): (&Item, Option<String>, Option<visual::Signature>)| {
                let hit = cached.is_some();
                let signature = if ready() {
                    cached.or_else(|| visual::signature(&item.path))
                } else {
                    None
                };
                let stamp = stamp.filter(|stamp| {
                    !hit && std::fs::metadata(&item.path)
                        .ok()
                        .and_then(|metadata| cache::stamp(&metadata))
                        .as_ref()
                        == Some(stamp)
                });
                advance();
                (signature, stamp, hit)
            };
        let signatures: Vec<_> = match &pool {
            Ok(pool) => pool.install(|| pending.into_par_iter().map(compute).collect()),
            Err(_) => pending.into_iter().map(compute).collect(),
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
                representatives[representative].1.push(id);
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
