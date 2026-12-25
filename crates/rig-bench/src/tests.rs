//! Small, short runs only: at most 2 threads and 64 MiB, on a disk folder under target/.
use super::*;
use crate::disk::{queue, TempFile};
use crate::stress::Component;
use std::path::Path;
use std::time::Instant;

/// An empty folder of its own, on a real disk (never the default folder, often tmpfs).
fn folder(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/rig-bench-test")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn entries(dir: &Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

fn small(name: &str) -> Options {
    Options {
        seconds: 0.05,
        threads: 2,
        memory_mib: 32,
        disk_dir: folder(name),
        disk_mib: 8,
        ..Options::default()
    }
}

#[test]
fn prng_is_splitmix64() {
    assert_eq!(run::prng(0), 0xe220_a839_7b1d_cdaf);
    assert_eq!(run::prng(1), 0x910a_2dec_8902_5cc1);
}

#[test]
fn every_benchmark_returns_a_value() {
    let all = list();
    let mut ids: Vec<_> = all.iter().map(|b| b.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), all.len(), "ids must be unique");
    let options = small("every");
    let cancel = AtomicBool::new(false);
    for b in all {
        if b.group == Group::Gpu || b.id.starts_with("drive-") {
            continue;
        }
        let (value, device, detail) = if b.group == Group::Memory {
            mem::measure(b.id, &options, &cancel, false).unwrap()
        } else {
            let r = run(b.id, &options, &cancel).unwrap();
            (r.value, r.device, r.detail)
        };
        println!("{:24} {value:12.2} {:9} {device}; {detail}", b.id, b.unit);
        assert!(value.is_finite() && value > 0.0, "{}: {value}", b.id);
        // One 12-queens board takes over a millisecond: far more means it was optimised away.
        assert!(b.id != "cpu-queens" || value < 1e5, "{value}");
        assert!(!device.is_empty(), "{}", b.id);
    }
    assert_eq!(entries(&options.disk_dir), 0);
}

#[test]
fn bad_requests_are_errors() {
    let cancel = AtomicBool::new(false);
    let mut options = small("bad");
    assert!(run("nonsense", &options, &cancel).is_err());
    assert_eq!(
        run("drive-linear", &options, &cancel).unwrap_err(),
        "choose a drive"
    );
    options.seconds = f64::NAN;
    assert!(run("cpu-queens", &options, &cancel).is_err());
    let cancelled = AtomicBool::new(true);
    assert_eq!(
        run("cpu-queens", &small("cancelled"), &cancelled).unwrap_err(),
        "cancelled"
    );
}

#[test]
fn temp_file_never_stays_and_never_overwrites() {
    let dir = folder("temp");
    let cancel = AtomicBool::new(false);

    let mut file = TempFile::create(&dir, 8).unwrap();
    file.prepare(&cancel).unwrap();
    assert_eq!(file.bytes, 8 << 20);
    drop(file);
    assert_eq!(entries(&dir), 0);

    let panicked = std::panic::catch_unwind(|| {
        let _file = TempFile::create(&dir, 1).unwrap();
        panic!("on purpose");
    });
    assert!(panicked.is_err());
    assert_eq!(entries(&dir), 0);

    let stopped = AtomicBool::new(true);
    let mut file = TempFile::create(&dir, 8).unwrap();
    assert_eq!(file.prepare(&stopped).unwrap_err(), "cancelled");
    drop(file);
    assert_eq!(entries(&dir), 0);

    assert!(TempFile::create(&dir, 1 << 40).is_err());
    assert!(TempFile::create(&dir, u64::MAX).is_err());
    assert!(TempFile::create(&dir, 0).is_err());
    assert!(TempFile::create(&dir.join("missing"), 1).is_err());
    assert!(TempFile::create(Path::new(r"\\.\PhysicalDrive0"), 1).is_err());
    assert_eq!(entries(&dir), 0);

    let existing = dir.join("keep");
    std::fs::write(&existing, b"precious").unwrap();
    assert!(TempFile::create_named(&dir, "keep", 1).is_err());
    assert!(TempFile::create(&existing, 1).is_err());
    assert_eq!(std::fs::read(&existing).unwrap(), b"precious");
}

#[test]
fn queued_io_returns_what_was_written() {
    const BLOCK: usize = 4096;
    let file = TempFile::create(&folder("queue"), 1).unwrap();
    let pass = |write: bool| {
        let mut i = 0;
        let mut wrong = 0;
        let done = queue(
            &file.file,
            32,
            BLOCK,
            write,
            &mut |buffer| {
                if i == 256 {
                    return None;
                }
                // A scattered order, each block filled with its own offset.
                let offset = (i * 37 % 256) * BLOCK as u64;
                i += 1;
                if write {
                    buffer.fill(offset + 7);
                }
                Some(offset)
            },
            &mut |offset, result| {
                let data = result?;
                wrong += data.iter().filter(|&&w| w != offset + 7).count();
                Ok(())
            },
        )
        .unwrap();
        (done, wrong)
    };
    assert_eq!(pass(true).0, 256);
    assert_eq!(pass(false), (256, 0));
    // An error from `done` ends the queue with requests still in flight.
    let ended = queue(
        &file.file,
        32,
        BLOCK,
        false,
        &mut |_| Some(0),
        &mut |_, _| Err(std::io::Error::other("enough")),
    );
    assert_eq!(ended.unwrap_err().to_string(), "enough");
    // Reading past the end is an error for that request, not silence.
    let mut once = Some(1 << 30);
    let past = queue(
        &file.file,
        1,
        BLOCK,
        false,
        &mut |_| once.take(),
        &mut |_, r| r.map(drop),
    );
    assert!(past.is_err());
}

#[test]
fn surface_scan_reads_everything_and_changes_nothing() {
    let dir = folder("scan");
    let path = dir.join("image");
    let content: Vec<u8> = (0..(3 << 20) + 123).map(|i: u32| (i % 251) as u8).collect();
    std::fs::write(&path, &content).unwrap();
    let modified = std::fs::metadata(&path).unwrap().modified().unwrap();

    let cancel = AtomicBool::new(false);
    let mut reports = 0;
    let scan = surface_scan(&path, &cancel, &mut |_| reports += 1).unwrap();
    assert_eq!(scan.total_bytes, content.len() as u64);
    assert_eq!(scan.done_bytes, scan.total_bytes);
    assert!(scan.bad_offsets.is_empty());
    assert!(reports >= 1);

    let cancel = AtomicBool::new(true);
    let scan = surface_scan(&path, &cancel, &mut |_| {}).unwrap();
    assert!(scan.done_bytes < scan.total_bytes);

    assert!(surface_scan(&dir, &cancel, &mut |_| {}).is_err());
    std::fs::write(dir.join("empty"), b"").unwrap();
    assert!(surface_scan(&dir.join("empty"), &cancel, &mut |_| {}).is_err());

    assert_eq!(std::fs::read(&path).unwrap(), content);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        modified
    );
}

#[test]
fn drive_tests_read_a_file_standing_in_for_a_drive() {
    let dir = folder("drive");
    let path = dir.join("image");
    std::fs::write(&path, vec![1; 16 << 20]).unwrap();
    let options = Options {
        drive: Some(path.clone()),
        seconds: 0.05,
        ..Options::default()
    };
    for id in ["drive-linear", "drive-access"] {
        let r = run(id, &options, &AtomicBool::new(false)).unwrap();
        assert!(r.value > 0.0, "{id}");
    }
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 16 << 20);
}

#[test]
fn read_only_code_cannot_write() {
    let source = include_str!("disk.rs");
    let from = source.find("// --- read-only code").unwrap();
    let to = source.find("// --- end of read-only code").unwrap();
    let region = &source[from..to];
    assert!(region.contains("fn open_read_only") && region.contains("fn surface_scan"));
    for banned in [
        ".write",
        ".append",
        ".truncate",
        ".create",
        "set_len",
        "remove_",
        "TempFile",
        "queue(",
    ] {
        assert!(!region.contains(banned), "{banned} in the read-only code");
    }
}

fn config(component: Component, dir: &Path) -> StressConfig {
    StressConfig {
        cpu: component == Component::Cpu,
        fpu: component == Component::Fpu,
        cache: component == Component::Cache,
        memory_mib: if component == Component::Memory {
            16
        } else {
            0
        },
        disk_dir: (component == Component::Disk).then(|| dir.to_path_buf()),
        disk_mib: 16,
        threads: 2,
        ..StressConfig::default()
    }
}

/// Waits for `ready`, then stops and waits for the workers.
fn finish(mut stress: Stress, ready: impl Fn(&StressStatus) -> bool) -> StressStatus {
    let start = Instant::now();
    while !ready(&stress.status()) && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    stress.stop();
    while stress.status().running {
        std::thread::sleep(Duration::from_millis(10));
    }
    stress.status()
}

#[test]
fn every_injected_fault_is_found() {
    let dir = folder("inject");
    for (component, expected) in [
        (Component::Cpu, "SHA3"),
        (Component::Fpu, "FPU chain"),
        (Component::Cache, "cache word"),
        (Component::Memory, "write or cell fault"),
        (Component::Disk, "disk offset"),
    ] {
        let stress = Stress::start_with(config(component, &dir), Some(component)).unwrap();
        // One more pass after the error shows the test carries on.
        let status = finish(stress, |s| s.errors >= 1 && s.passes >= 1);
        assert_eq!(status.errors, 1, "{component:?}: {:?}", status.log);
        assert!(
            status.log.iter().any(|l| l.contains(expected)),
            "{component:?}: {:?}",
            status.log
        );
    }
    assert_eq!(entries(&dir), 0);
}

#[test]
fn healthy_runs_pass_and_end() {
    let dir = folder("healthy");
    for component in [
        Component::Cpu,
        Component::Fpu,
        Component::Cache,
        Component::Memory,
        Component::Disk,
    ] {
        let stress = Stress::start(config(component, &dir)).unwrap();
        let status = finish(stress, |s| s.passes >= 4);
        assert_eq!(status.errors, 0, "{component:?}: {:?}", status.log);
        assert!(status.passes > 0 && !status.incomplete, "{component:?}");
    }

    // Everything at once, ended by its own duration.
    let stress = Stress::start(StressConfig {
        cpu: true,
        fpu: true,
        cache: true,
        memory_mib: 16,
        disk_dir: Some(dir.clone()),
        disk_mib: 16,
        threads: 2,
        duration: Some(Duration::from_millis(600)),
        ..StressConfig::default()
    })
    .unwrap();
    let start = Instant::now();
    while stress.status().running && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let status = stress.status();
    assert!(!status.running && status.errors == 0 && status.passes > 0);
    assert!(status.elapsed >= Duration::from_millis(600));
    assert_eq!(
        stress.status().elapsed,
        status.elapsed,
        "frozen after the end"
    );

    // Dropping a running test stops it.
    let stress = Stress::start(config(Component::Memory, &dir)).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    let start = Instant::now();
    drop(stress);
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(entries(&dir), 0);
}

/// Wiring only, the GPU module has its own tests. Software adapter, under a second.
#[test]
fn gpu_benches_and_stress_are_wired_in() {
    let all = list();
    for id in ["gpu-fp32", "render-fur"] {
        assert!(all.iter().any(|b| b.id == id && b.group == Group::Gpu));
    }
    if std::env::var("RIGSCOPE_SOFTWARE_GPU").as_deref() != Ok("1") {
        return eprintln!("skipped: set RIGSCOPE_SOFTWARE_GPU=1 to run on a software adapter");
    }
    let Some(adapter) = gpu_adapters().iter().position(|n| n.contains("llvmpipe")) else {
        return eprintln!("skipped: no software adapter");
    };
    let missing = Options {
        gpu_adapter: Some(99),
        ..Options::default()
    };
    let error = run("gpu-fp32", &missing, &AtomicBool::new(false)).unwrap_err();
    assert!(error.contains("99"), "{error}");

    let stress = Stress::start(StressConfig {
        gpu: true,
        gpu_adapter: Some(adapter),
        gpu_size: (160, 90),
        gpu_scene: Some("render-fill".into()),
        vram_mib: 8,
        ..StressConfig::default()
    })
    .unwrap();
    let start = Instant::now();
    // Generous: software rendering on a small, busy CI machine takes long to get going. It returns at once.
    while stress.status().gpu_fps.is_none() && start.elapsed() < Duration::from_secs(120) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(stress.status().gpu_fps.is_some_and(|fps| fps > 0.0));
    let status = finish(stress, |_| true);
    assert_eq!(
        (status.errors, status.gpu_errors),
        (0, 0),
        "{:?}",
        status.log
    );
    assert!(status.gpu_fps.is_none());
    assert!(status.log.iter().any(|l| l.contains("llvmpipe")));
    // Stopped during the warm-up, before any check: that must not look like a pass.
    assert!(status.incomplete, "{:?}", status.log);
    for name in ["GPU", "video memory"] {
        let line = format!("{name}: no check was completed");
        assert!(
            status.log.iter().any(|l| l.contains(&line)),
            "{:?}",
            status.log
        );
    }
}

#[test]
fn a_run_stopped_at_once_does_not_pass() {
    let dir = folder("early");
    let mut stress = Stress::start(StressConfig {
        cpu: true,
        fpu: true,
        cache: true,
        memory_mib: 16,
        disk_dir: Some(dir.clone()),
        disk_mib: 16,
        threads: 2,
        ..StressConfig::default()
    })
    .unwrap();
    stress.stop();
    let status = finish(stress, |_| true);
    assert!(status.incomplete && status.errors == 0, "{:?}", status.log);
    // These two need far longer than the time between start and stop.
    for name in ["memory", "disk"] {
        let line = format!("{name}: no check was completed");
        assert!(
            status.log.iter().any(|l| l.contains(&line)),
            "{:?}",
            status.log
        );
    }
    assert_eq!(entries(&dir), 0);
}

#[test]
fn a_test_that_cannot_run_does_not_start() {
    assert!(Stress::start(StressConfig::default()).is_err());
    assert!(Stress::start(StressConfig {
        memory_mib: usize::MAX,
        ..StressConfig::default()
    })
    .is_err());
    assert!(Stress::start(StressConfig {
        cpu: true,
        disk_dir: Some("/nonexistent/folder".into()),
        disk_mib: 1,
        ..StressConfig::default()
    })
    .is_err());
}
