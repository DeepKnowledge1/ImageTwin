use image::{Rgb, RgbImage};
use imagetwin::{scan_with_control, ScanControl};
use std::{fs, path::Path, sync::atomic::Ordering};

#[test]
fn full_digest_rejects_matching_sample_with_different_middle() {
    let dir = tempfile::tempdir().unwrap();
    let source = vec![42; 3 * 64 * 1024];
    let mut changed = source.clone();
    changed[64 * 1024] = 43;
    for (name, contents) in [("a.png", &source), ("b.png", &source), ("c.png", &changed)] {
        fs::write(dir.path().join(name), contents).unwrap();
    }
    let control = ScanControl::default();
    let report = scan_with_control(
        &[dir.path().into(), dir.path().into()],
        false,
        4,
        None,
        &control,
    );
    assert_eq!(report.discovered, 3);
    assert_eq!(report.errors, 0);
    assert_eq!(report.groups.len(), 1);
    assert_eq!(control.found.load(Ordering::Relaxed), 1);
    assert_eq!(report.groups[0].items.len(), 2);
    assert_eq!(
        control.completed.load(Ordering::Relaxed),
        control.total.load(Ordering::Relaxed)
    );
}

fn solid(path: &Path, side: u32, color: [u8; 3]) {
    RgbImage::from_pixel(side, side, Rgb(color))
        .save(path)
        .unwrap();
}

#[test]
fn visual_verification_rejects_color_collision_and_cache_invalidates_on_edit() {
    let dir = tempfile::tempdir().unwrap();
    let root = [dir.path().to_owned()];
    let cache = dir.path().join("catalog.sqlite");
    solid(&dir.path().join("a.png"), 16, [240, 0, 0]);
    solid(&dir.path().join("b.bmp"), 32, [240, 0, 0]);
    solid(&dir.path().join("c.png"), 16, [0, 0, 240]);
    let run = || scan_with_control(&root, true, 4, Some(&cache), &ScanControl::default());
    let control = ScanControl::default();
    let cold = scan_with_control(&root, true, 4, Some(&cache), &control);
    assert_eq!(control.found.load(Ordering::Relaxed), 1);
    assert_eq!(cold.errors, 0);
    assert_eq!(cold.cache_hits, 0);
    assert_eq!(cold.groups.len(), 1);
    assert_eq!(cold.groups[0].kind, "Visual candidate");
    assert_eq!(cold.groups[0].items.len(), 2);
    let warm = run();
    assert_eq!(warm.cache_hits, 3);
    assert_eq!(
        serde_json::to_value(&cold.groups).unwrap(),
        serde_json::to_value(&warm.groups).unwrap()
    );

    solid(&dir.path().join("b.bmp"), 48, [0, 240, 0]);
    let edited = run();
    assert_eq!(edited.cache_hits, 2);
    assert!(edited.groups.is_empty());
}

#[test]
fn repeated_bytes_preserve_exact_and_visual_review_groups() {
    use imagetwin::{scan_for_review, Exclusions};

    let dir = tempfile::tempdir().unwrap();
    let root = [dir.path().to_owned()];
    let cache = dir.path().join("catalog.sqlite");
    let original = dir.path().join("a.png");
    solid(&original, 16, [240, 0, 0]);
    fs::copy(&original, dir.path().join("b.png")).unwrap();
    solid(&dir.path().join("c.bmp"), 32, [240, 0, 0]);
    let run = |cache: Option<&Path>| {
        scan_for_review(
            &root,
            true,
            4,
            Exclusions {
                enabled: false,
                ..Exclusions::default()
            },
            cache,
            &ScanControl::default(),
        )
    };
    let uncached = run(None);
    let cold = run(Some(&cache));
    let warm = run(Some(&cache));
    assert_eq!(cold.cache_hits, 0);
    assert_eq!(warm.cache_hits, 3);
    assert_eq!(cold.groups.len(), 2);
    for report in [&cold, &warm] {
        assert_eq!(report.errors, 0);
        assert_eq!(
            serde_json::to_value(&report.groups).unwrap(),
            serde_json::to_value(&uncached.groups).unwrap()
        );
        assert!(report
            .groups
            .iter()
            .flat_map(|group| &group.items)
            .all(|item| item.snapshot.is_some()));
    }
}

#[test]
fn visual_cache_rejects_replacement_with_same_size_and_timestamps() {
    use std::fs::{FileTimes, OpenOptions};

    let dir = tempfile::tempdir().unwrap();
    let root = [dir.path().to_owned()];
    let cache = dir.path().join("catalog.sqlite");
    let original = dir.path().join("a.bmp");
    let replacement = dir.path().join("replacement.bmp");
    solid(&original, 16, [240, 0, 0]);
    solid(&dir.path().join("b.bmp"), 32, [240, 0, 0]);
    let run = || scan_with_control(&root, true, 4, Some(&cache), &ScanControl::default());
    assert_eq!(run().groups.len(), 1);
    assert_eq!(run().cache_hits, 2);

    let before = fs::metadata(&original).unwrap();
    solid(&replacement, 16, [0, 240, 0]);
    let times = FileTimes::new().set_modified(before.modified().unwrap());
    #[cfg(windows)]
    let times = {
        use std::os::windows::fs::FileTimesExt;
        times.set_created(before.created().unwrap())
    };
    OpenOptions::new()
        .write(true)
        .open(&replacement)
        .unwrap()
        .set_times(times)
        .unwrap();
    fs::rename(replacement, &original).unwrap();
    let after = fs::metadata(original).unwrap();
    assert_eq!(after.len(), before.len());
    assert_eq!(after.modified().unwrap(), before.modified().unwrap());
    #[cfg(windows)]
    assert_eq!(after.created().unwrap(), before.created().unwrap());

    let replaced = run();
    assert_eq!(replaced.errors, 0);
    assert_eq!(replaced.cache_hits, 1);
    assert!(replaced.groups.is_empty());
}

#[test]
fn cancel_unblocks_a_paused_scan() {
    let dir = tempfile::tempdir().unwrap();
    let control = ScanControl::default();
    control.toggle_pause();
    std::thread::scope(|scope| {
        let (finished, received) = std::sync::mpsc::channel();
        let root = dir.path().to_owned();
        let control = &control;
        scope.spawn(move || {
            let result = scan_with_control(&[root], true, 4, None, control);
            finished.send(result.cancelled).unwrap();
        });
        assert!(received
            .recv_timeout(std::time::Duration::from_millis(30))
            .is_err());
        control.cancel();
        assert!(received
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap());
    });
}

#[test]
fn many_equal_size_files_do_not_form_false_exact_groups() {
    let dir = tempfile::tempdir().unwrap();
    for id in 0..2048u32 {
        fs::write(dir.path().join(format!("{id}.png")), id.to_le_bytes()).unwrap();
    }
    let report = scan_with_control(
        &[dir.path().into()],
        false,
        4,
        None,
        &ScanControl::default(),
    );
    assert_eq!(report.discovered, 2048);
    assert_eq!(report.errors, 0);
    assert!(report.groups.is_empty());
}

#[test]
fn resuming_a_paused_scan_finishes_with_results() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("example.png"), b"content").unwrap();
    let control = ScanControl::default();
    control.toggle_pause();
    std::thread::scope(|scope| {
        let (sender, receiver) = std::sync::mpsc::channel();
        let root = dir.path().to_owned();
        let control = &control;
        scope.spawn(move || {
            let report = scan_with_control(&[root], false, 4, None, control);
            sender.send(report).unwrap();
        });
        assert!(receiver
            .recv_timeout(std::time::Duration::from_millis(30))
            .is_err());
        control.toggle_pause();
        let report = receiver
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert!(!report.cancelled);
        assert_eq!(report.discovered, 1);
    });
}

#[test]
fn exclusion_boundaries_apply_to_exact_and_visual_scans() {
    use imagetwin::{scan_for_review, Exclusions};
    let dir = tempfile::tempdir().unwrap();
    let root = [dir.path().to_path_buf()];
    let cache = dir.path().join("review.sqlite");
    for (name, w, h) in [("small", 127, 127), ("edge", 128, 127), ("wide", 300, 60)] {
        let source = dir.path().join(format!("{name}-a.bmp"));
        RgbImage::from_pixel(w, h, Rgb([22, 93, 175]))
            .save(&source)
            .unwrap();
        fs::copy(&source, dir.path().join(format!("{name}-b.bmp"))).unwrap();
    }
    image::RgbaImage::from_pixel(32, 32, image::Rgba([12, 45, 68, 255]))
        .save_with_format(dir.path().join("image.ICO"), image::ImageFormat::Ico)
        .unwrap();
    let thumbs = dir.path().join(".cache").join("thumbnails");
    fs::create_dir_all(&thumbs).unwrap();
    fs::copy(dir.path().join("wide-a.bmp"), thumbs.join("asset.bmp")).unwrap();

    let run = |enabled, threshold, visual| {
        scan_for_review(
            &root,
            visual,
            4,
            Exclusions { enabled, threshold },
            Some(&cache),
            &ScanControl::default(),
        )
    };
    let first = run(false, 128, true);
    assert_eq!(first.discovered, 8);
    assert_eq!(first.errors, 0);
    let filtered = run(true, 128, true);
    assert_eq!(
        (filtered.discovered, filtered.skipped, filtered.cache_hits),
        (4, 4, 4)
    );
    assert!(filtered
        .groups
        .iter()
        .flat_map(|group| &group.items)
        .all(|item| matches!(item.dimensions, Some((128, 127) | (300, 60)))));
    let filtered_again = run(true, 129, false);
    assert_eq!((filtered_again.discovered, filtered_again.skipped), (2, 6));
    assert_eq!(filtered_again.groups.len(), 1);
    let unfiltered = run(false, 129, true);
    assert_eq!(
        (
            unfiltered.discovered,
            unfiltered.skipped,
            unfiltered.cache_hits
        ),
        (8, 0, 8)
    );
}
