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
    let cold = run();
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
