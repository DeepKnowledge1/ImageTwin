use imagetwin::{scan_with_control, ScanControl};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

#[cfg(windows)]
fn peak_memory_bytes() -> Option<u64> {
    use windows_sys::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };

    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = std::mem::size_of_val(&counters) as u32;
    counters.cb = size;
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    (ok != 0).then_some(counters.PeakWorkingSetSize as u64)
}

#[cfg(target_os = "linux")]
fn peak_memory_bytes() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()
        .map(|kilobytes| kilobytes * 1024)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn peak_memory_bytes() -> Option<u64> {
    None
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let root = PathBuf::from(args.next().ok_or("expected corpus directory")?);
    let mode = args.next().ok_or("expected exact, visual or damage")?;
    let cache = args.next().map(PathBuf::from);
    let cancel = match args.next() {
        None => false,
        Some(flag) if flag == "--cancel" => true,
        _ => return Err("expected --cancel after the cache path".into()),
    };
    let damage = mode == "damage";
    if (mode != "exact" && mode != "visual" && !damage)
        || (damage && cache.is_some())
        || args.next().is_some()
    {
        return Err("usage: scan_benchmark DIRECTORY exact|visual [CACHE_PATH [--cancel]], or DIRECTORY damage".into());
    }

    let control = ScanControl::default();
    let done = AtomicBool::new(false);
    let start = Instant::now();
    let (report, seconds, cancel_observation) = std::thread::scope(|scope| {
        let cancellation = cancel.then(|| {
            scope.spawn(|| {
                while !done.load(Ordering::Acquire) {
                    if control.scanned.load(Ordering::Relaxed) >= 100 {
                        let progress = control.scanned.load(Ordering::Relaxed);
                        let phase = control.phase();
                        let requested = Instant::now();
                        control.cancel();
                        return Some((requested, phase, progress));
                    }
                    std::thread::sleep(Duration::from_micros(100));
                }
                None
            })
        });
        let report = if damage {
            imagetwin::scan_damaged_images(&[root], &control)
        } else {
            scan_with_control(&[root], mode == "visual", 4, cache.as_deref(), &control)
        };
        let finished = Instant::now();
        done.store(true, Ordering::Release);
        let observation = cancellation.and_then(|worker| worker.join().unwrap());
        (
            report,
            finished.duration_since(start).as_secs_f64(),
            observation.map(|(at, phase, scanned)| {
                (
                    finished
                        .checked_duration_since(at)
                        .map(|elapsed| elapsed.as_secs_f64() * 1000.0),
                    phase,
                    scanned,
                )
            }),
        )
    });
    println!(
        "{}",
        serde_json::json!({
            "mode": mode.to_string_lossy(),
            "files": report.discovered,
            "seconds": seconds,
            "files_per_second": report.discovered as f64 / seconds,
            "errors": report.errors,
            "groups": report.groups.len(),
            "peak_memory_bytes": peak_memory_bytes(),
            "cancelled": report.cancelled,
            "cancel_latency_ms": cancel_observation.and_then(|(latency, _, _)| latency),
            "cancel_phase": cancel_observation.map(|(_, phase, _)| phase),
            "cancel_scanned": cancel_observation.map(|(_, _, scanned)| scanned),
            "cache_hits": report.cache_hits,
            "arch": std::env::consts::ARCH,
            "os": std::env::consts::OS,
            "logical_threads": std::thread::available_parallelism()?.get()
        })
    );
    if report.errors != 0 || report.discovered == 0 || cancel != report.cancelled {
        return Err("benchmark did not complete successfully".into());
    }
    Ok(())
}
