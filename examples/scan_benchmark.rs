use imagetwin::{scan_with_control, ScanControl};
use std::{path::PathBuf, time::Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or("expected corpus directory")?);
    let mode = args.next().ok_or("expected exact or visual")?;
    let cache = args.next().map(PathBuf::from);
    if (mode != "exact" && mode != "visual") || args.next().is_some() {
        return Err("usage: scan_benchmark DIRECTORY exact|visual [CACHE_PATH]".into());
    }
    let start = Instant::now();
    let report = scan_with_control(
        &[root],
        mode == "visual",
        4,
        cache.as_deref(),
        &ScanControl::default(),
    );
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "{}",
        serde_json::json!({
            "mode": mode.to_string_lossy(),
            "files": report.discovered,
            "seconds": seconds,
            "files_per_second": report.discovered as f64 / seconds,
            "errors": report.errors,
            "groups": report.groups.len(),
            "cache_hits": report.cache_hits,
            "arch": std::env::consts::ARCH,
            "os": std::env::consts::OS,
            "logical_threads": std::thread::available_parallelism()?.get()
        })
    );
    if report.errors != 0 || report.discovered == 0 {
        return Err("benchmark did not complete successfully".into());
    }
    Ok(())
}
