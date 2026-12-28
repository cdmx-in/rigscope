//! Obviously fake data for `--demo`, screenshots and tests, and pretend tests that touch nothing.
use crate::app::App;
use crate::jobs;
use crate::pages::{drives, stress};
use crate::store::Settings;
use rig_bench::{ScanProgress, StressStatus};
use rig_core::{BenchResult, Reading, ReadingKind, Section, Snapshot};
use rig_report::{Alert, Fleet, Machine, Reference, ReferenceEntry};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const HOST: &str = "SAMPLE-01";
/// 26 Dec 2026, 09:00 UTC.
pub const NOW: u64 = 1_798_275_600;
const DAY: u64 = 86_400;

pub fn adapters() -> Vec<String> {
    vec![
        "Sample graphics A 12 GiB".into(),
        "Sample integrated graphics".into(),
    ]
}

pub fn settings() -> Settings {
    Settings {
        results_dir: Some(r"\\sample-server\audit$".into()),
        ..Settings::default()
    }
}

fn section(id: &str, title: &str, columns: &[&str], rows: Vec<Vec<String>>) -> Section {
    Section {
        id: id.into(),
        title: title.into(),
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        rows,
        volatile: false,
    }
}

fn rows(data: &[&[&str]]) -> Vec<Vec<String>> {
    data.iter()
        .map(|r| r.iter().map(|c| (*c).to_owned()).collect())
        .collect()
}

fn pairs(id: &str, title: &str, data: &[(&str, &str)]) -> Section {
    section(
        id,
        title,
        &["Field", "Value"],
        data.iter()
            .map(|(a, b)| vec![(*a).to_owned(), (*b).to_owned()])
            .collect(),
    )
}

pub fn sections() -> Vec<Section> {
    let mut out = vec![
        pairs("summary", "Summary", &[
            ("Computer", HOST),
            ("Operating system", "Sample OS 11 Professional"),
            ("Processor", "Sample processor A, 16 cores, 32 threads"),
            ("Memory", "64 GiB DDR5-6000"),
            ("Graphics", "Sample graphics A 12 GiB"),
            ("Storage", "Sample SSD 2 TB, Sample hard drive 8 TB"),
            ("Motherboard", "Sample Technologies Workstation Board X with a deliberately long product name, revision 1.02"),
            ("Firmware", "Sample Firmware 2.14, 2026-09-30"),
            ("Serial number", "SAMPLE-0000-0001"),
        ]),
        pairs("hardware/cpu", "Processor", &[
            ("Name", "Sample processor A"),
            ("Vendor", "Sample Semiconductor"),
            ("Cores", "16"),
            ("Logical processors", "32"),
            ("L1 data cache", "16 x 32 KiB"),
            ("L1 instruction cache", "16 x 32 KiB"),
            ("L2 cache", "16 x 1 MiB"),
            ("L3 cache", "2 x 32 MiB"),
            ("Socket", "Sample socket S5"),
            ("Maximum clock", "5,700 MHz"),
            ("Instruction sets", "MMX, SSE, SSE2, SSE3, SSSE3, SSE4.1, SSE4.2, AVX, AVX2, FMA3, AES-NI, SHA, AVX-512F, AVX-512DQ, AVX-512BW, AVX-512VL, BMI1, BMI2, POPCNT, F16C"),
        ]),
        pairs("hardware/board", "Motherboard and firmware", &[
            ("Manufacturer", "Sample Technologies"),
            ("Product", "Workstation Board X"),
            ("Firmware version", "2.14"),
            ("Firmware date", "2026-09-30"),
            ("Chassis", "Desktop"),
            ("Serial number", "SAMPLE-0000-0001"),
        ]),
        section("hardware/memory", "Memory modules", &["Slot", "Size", "Type", "Speed (MT/s)", "Rated (MT/s)", "Manufacturer", "Part number", "Serial", "Ranks", "Voltage"], rows(&[
            &["DIMM_A2", "32 GiB", "DDR5", "6000", "6000", "Sample Memory", "SM5-32G-6000-C30", "00000001", "2", "1.35 V"],
            &["DIMM_B2", "32 GiB", "DDR5", "6000", "6000", "Sample Memory", "SM5-32G-6000-C30", "00000002", "2", "1.35 V"],
        ])),
        section("hardware/gpu", "Graphics", &["GPU", "Name", "VRAM", "Driver", "Vendor", "PCI address", "Max link", "BIOS"], rows(&[
            &["Sample graphics A", "Sample graphics A", "12 GiB", "100.10", "Sample Semiconductor", "0000:01:00.0", "PCIe 4.0 x16", "90.00.1A"],
            &["Sample integrated graphics", "Sample integrated graphics", "0.5 GiB", "31.0.1", "Sample Semiconductor", "0000:0e:00.0", "PCIe 4.0 x16", ""],
        ])),
        section("hardware/displays", "Monitors", &["Monitor", "Manufacturer", "Resolution", "Size", "Made"], rows(&[
            &["Sample display 27", "Sample Displays", "2560 x 1440", "27 in", "2025, week 14"],
        ])),
        section("hardware/storage", "Drives", &["Drive", "Model", "Bus", "Media", "Size", "Link", "Path", "Firmware", "Serial", "RPM"], rows(&[
            &["Sample SSD 2 TB", "Sample SSD 2 TB", "NVMe", "SSD", "2.00 TB", "PCIe 4.0 x4", r"\\.\PhysicalDrive0", "1B2QEXM7", "SAMPLE0000001", ""],
            &["Sample hard drive 8 TB", "Sample hard drive 8 TB", "SATA", "HDD", "8.00 TB", "SATA 6 Gb/s", r"\\.\PhysicalDrive1", "CC64", "SAMPLE0000002", "7200"],
        ])),
        section("hardware/smart", "Drive health", &["Drive", "Health", "Reason", "Temperature", "Power-on hours", "Power cycles", "Data written", "Life left", "Path"], rows(&[
            &["Sample SSD 2 TB", "Good", "", "41 °C", "4,210", "512", "38.2 TB", "97 %", r"\\.\PhysicalDrive0"],
            &["Sample hard drive 8 TB", "Caution", "8 reallocated sectors", "36 °C", "31,044", "228", "", "", r"\\.\PhysicalDrive1"],
        ])),
    ];
    let pci = (0..48)
        .map(|i| {
            vec![
                format!(
                    "Sample PCI device {i}: {}",
                    [
                        "host bridge",
                        "PCI-to-PCI bridge",
                        "SMBus controller",
                        "USB 3.2 host controller",
                        "high definition audio controller with a long descriptive name"
                    ][i % 5]
                ),
                "Sample Semiconductor".into(),
                ["System", "System", "System", "USB", "Media"][i % 5].into(),
                "OK".into(),
                format!(
                    r"PCI\VEN_0000&DEV_{i:04X}&SUBSYS_00000000&REV_00\3&11583659&0&{:02X}",
                    i * 8
                ),
            ]
        })
        .collect();
    out.push(section(
        "hardware/pci",
        "PCI devices",
        &["Device", "Manufacturer", "Class", "Status", "Device id"],
        pci,
    ));
    out.push(section(
        "hardware/usb",
        "USB devices",
        &["Device", "Manufacturer", "Serial", "Speed"],
        rows(&[
            &["Sample keyboard", "Sample Peripherals", "", "12 Mbit/s"],
            &["Sample mouse", "Sample Peripherals", "", "12 Mbit/s"],
            &[
                "Sample webcam",
                "Sample Peripherals",
                "SAMPLE123",
                "480 Mbit/s",
            ],
            &[
                "Sample flash drive",
                "Sample Memory",
                "SAMPLE456",
                "5 Gbit/s",
            ],
        ]),
    ));
    let programs = (0..500)
        .map(|i| {
            let name = match i % 9 {
                0 => format!("Sample Application Suite {i} Professional Edition with Extended Language Support (x64)"),
                1 => format!("Sample Runtime {i}"),
                _ => format!("Sample Program {i}"),
            };
            vec![
                name,
                format!("{}.{}.{}", 1 + i % 14, i % 10, 1000 + i * 7),
                ["Sample Software Ltd", "Example Corporation", "Placeholder Project"][i % 3].into(),
                format!("2026-{:02}-{:02}", 1 + i % 12, 1 + i % 28),
            ]
        })
        .collect();
    out.push(section(
        "software/programs",
        "Installed programs",
        &["Name", "Version", "Publisher", "Installed"],
        programs,
    ));
    out.push(section(
        "software/startup",
        "Startup programs",
        &["Name", "Command", "Location", "User"],
        rows(&[
            &[
                "Sample Sync",
                r"C:\Program Files\Sample Sync\sync.exe --background",
                r"HKLM\...\Run",
                "Public",
            ],
            &[
                "Sample Updater",
                r"C:\Program Files (x86)\Sample\Updater\update.exe /quiet",
                r"HKCU\...\Run",
                "SAMPLE-01\\sample",
            ],
        ]),
    ));
    out.push(section(
        "software/updates",
        "Updates",
        &["Update", "Description", "Installed"],
        (0..24)
            .map(|i| {
                vec![
                    format!("KB{:07}", 5_000_000 + i * 313),
                    if i % 3 == 0 {
                        "Security Update"
                    } else {
                        "Update"
                    }
                    .into(),
                    format!("2026-{:02}-11", 1 + i % 12),
                ]
            })
            .collect(),
    ));
    out.push(pairs(
        "system/os",
        "Operating system",
        &[
            ("Name", "Sample OS 11 Professional"),
            ("Version", "10.0.00000"),
            ("Installed", "2026-02-03 10:12"),
            ("Domain", "sample.example"),
            ("Model", "Sample Workstation"),
            ("Hypervisor", "No"),
        ],
    ));
    let services = (0..160)
        .map(|i| {
            vec![
                format!("SampleSvc{i:03}"),
                format!(
                    "Sample Service {i} {}",
                    if i % 7 == 0 {
                        "for background synchronisation and telemetry collection"
                    } else {
                        "Host"
                    }
                ),
                ["Auto", "Manual", "Disabled"][i % 3].into(),
                "LocalSystem".into(),
                format!(r"C:\Windows\System32\sample.exe -k group{}", i % 12),
            ]
        })
        .collect();
    out.push(section(
        "system/services",
        "Services",
        &["Name", "Display name", "Start", "Account", "Path"],
        services,
    ));
    out.push(section(
        "system/access",
        "Access",
        &["Feature", "Why", "How to unlock"],
        rows(&[
            &[
                "SATA drive health",
                "Needs administrator",
                "Restart as administrator",
            ],
            &[
                "CPU temperature",
                "PawnIO driver not installed",
                "Install PawnIO from https://pawnio.eu and run Rigscope as administrator",
            ],
        ]),
    ));
    out
}

/// A steady wobble that is the same in every run.
fn wave(t: f64, seed: f64) -> f64 {
    ((t / 37.0 + seed).sin()
        + (t / 11.3 + seed * 2.0).sin() * 0.5
        + (t / 3.7 + seed * 5.0).sin() * 0.2)
        / 1.7
}

fn readings(t: f64) -> Vec<Reading> {
    use ReadingKind::{Clock, Fan, Load, Power, Temperature, Voltage};
    let mut list: Vec<(String, String, ReadingKind, f64, f64)> = vec![
        (
            "cpu/load/total".into(),
            "CPU total".into(),
            Load,
            34.0,
            28.0,
        ),
        (
            "cpu/temp/package".into(),
            "CPU package".into(),
            Temperature,
            58.0,
            9.0,
        ),
        (
            "cpu/temp/ccd1".into(),
            "CPU CCD 1".into(),
            Temperature,
            55.0,
            8.0,
        ),
        (
            "cpu/power/package".into(),
            "CPU package power".into(),
            Power,
            88.0,
            34.0,
        ),
        (
            "cpu/voltage/core".into(),
            "CPU core voltage".into(),
            Voltage,
            1.21,
            0.08,
        ),
        ("memory/load".into(), "Memory".into(), Load, 41.0, 4.0),
        (
            "gpu/temp/0".into(),
            "Sample graphics A".into(),
            Temperature,
            47.0,
            6.0,
        ),
        (
            "gpu/temp/0/hotspot".into(),
            "Sample graphics A hotspot".into(),
            Temperature,
            58.0,
            8.0,
        ),
        (
            "gpu/load/0".into(),
            "Sample graphics A".into(),
            Load,
            22.0,
            19.0,
        ),
        (
            "gpu/clock/0".into(),
            "Sample graphics A core".into(),
            Clock,
            1830.0,
            540.0,
        ),
        (
            "gpu/clock/0/memory".into(),
            "Sample graphics A memory".into(),
            Clock,
            9501.0,
            0.0,
        ),
        (
            "gpu/power/0".into(),
            "Sample graphics A".into(),
            Power,
            96.0,
            40.0,
        ),
        (
            "gpu/fan/0/0".into(),
            "Sample graphics A fan 1".into(),
            Fan,
            1320.0,
            180.0,
        ),
        (
            "disk/temp/0".into(),
            "Sample SSD 2 TB".into(),
            Temperature,
            41.0,
            2.0,
        ),
        (
            "disk/temp/1".into(),
            "Sample hard drive 8 TB".into(),
            Temperature,
            36.0,
            1.0,
        ),
        (
            "volume/used/C:".into(),
            "C: Sample system".into(),
            Load,
            63.0,
            0.0,
        ),
        (
            "volume/used/D:".into(),
            "D: Sample data".into(),
            Load,
            92.0,
            0.0,
        ),
        (
            "board/sample/fan1".into(),
            "Sample board chassis fan".into(),
            Fan,
            860.0,
            40.0,
        ),
    ];
    for core in 0..8 {
        list.push((
            format!("cpu/clock/{core}"),
            format!("CPU core {core}"),
            Clock,
            4900.0 - f64::from(core) * 40.0,
            600.0,
        ));
    }
    list.into_iter()
        .enumerate()
        .map(|(i, (id, label, kind, base, swing))| Reading {
            id,
            label,
            kind,
            value: base + swing * wave(t, i as f64 * 1.7),
        })
        .collect()
}

/// Typical value of one benchmark on the sample processor.
fn typical(id: &str) -> f64 {
    let table: &[(&str, f64)] = &[
        ("l1-read", 4120.0),
        ("l1-write", 2180.0),
        ("l1-copy", 4310.0),
        ("l1-latency", 0.71),
        ("l2-read", 2010.0),
        ("l2-write", 1630.0),
        ("l2-copy", 2390.0),
        ("l2-latency", 2.52),
        ("l3-read", 912.0),
        ("l3-write", 846.0),
        ("l3-copy", 1020.0),
        ("l3-latency", 11.4),
        ("ram-read", 74.6),
        ("ram-write", 79.8),
        ("ram-copy", 66.3),
        ("ram-latency", 74.2),
        ("cpu-queens", 412_600.0),
        ("cpu-photo", 2140.0),
        ("cpu-zlib", 2410.0),
        ("cpu-aes", 61.4),
        ("cpu-sha3", 3880.0),
        ("fpu-flops32", 2190.0),
        ("fpu-flops64", 1090.0),
        ("fpu-julia32", 1780.0),
        ("fpu-mandel64", 912.0),
        ("fpu-sinjulia", 141.0),
        ("fpu-ray32", 486.0),
        ("fpu-ray64", 248.0),
        ("disk-seq1m-q8t1-read", 6890.0),
        ("disk-seq1m-q8t1-write", 5930.0),
        ("disk-seq1m-q1t1-read", 4120.0),
        ("disk-seq1m-q1t1-write", 4480.0),
        ("disk-rnd4k-q32t1-read", 812.0),
        ("disk-rnd4k-q32t1-write", 604.0),
        ("disk-rnd4k-q1t1-read", 86.0),
        ("disk-rnd4k-q1t1-write", 214.0),
        ("disk-buffered-read", 3970.0),
        ("drive-linear", 5120.0),
        ("drive-access", 0.062),
        ("gpu-fp32", 28.4),
        ("gpu-fp64", 0.44),
        ("gpu-int32", 6.1),
        ("gpu-int64", 1.4),
        ("gpu-mem-read", 512.0),
        ("gpu-mem-copy", 468.0),
        ("gpu-upload", 24.8),
        ("gpu-download", 25.9),
        ("render-fur", 92.0),
        ("render-fractal", 118.0),
        ("render-geometry", 164.0),
        ("render-fill", 241.0),
    ];
    table.iter().find(|t| t.0 == id).map_or(100.0, |t| t.1)
}

fn result(id: &str, factor: f64) -> Option<BenchResult> {
    let b = rig_bench::list().into_iter().find(|b| b.id == id)?;
    let factor = if b.higher_is_better {
        factor
    } else {
        1.0 / factor
    };
    let (device, detail) = if id.starts_with("disk") || id.starts_with("drive") {
        (
            "Sample SSD 2 TB",
            if id.contains("rnd4k") {
                "21,000 IOPS, average 47 us"
            } else {
                "1,024 MiB test file"
            },
        )
    } else if id.starts_with("render") {
        (
            "Sample graphics A 12 GiB",
            "Vulkan, 1920x1080, preview on, 1% low 71 fps, average 10.8 ms",
        )
    } else if id.starts_with("gpu") {
        ("Sample graphics A 12 GiB", "Vulkan")
    } else if id.starts_with('l') || id.starts_with("ram") {
        ("Sample processor A", "32 threads, 16 KiB blocks")
    } else {
        ("Sample processor A", "32 threads, AVX-512")
    };
    Some(BenchResult {
        id: b.id.into(),
        name: b.name.into(),
        value: typical(id) * factor,
        unit: b.unit.into(),
        higher_is_better: b.higher_is_better,
        device: device.into(),
        detail: detail.into(),
    })
}

/// A spread of 0.45 to 1.25 that does not depend on the run.
fn spread(n: usize) -> f64 {
    0.45 + ((n * 37 + 11) % 81) as f64 / 100.0
}

fn machine(n: usize) -> Machine {
    let host = format!("SAMPLE-{:02}", n + 1);
    let factor = if n == 0 { 1.0 } else { spread(n) };
    let os = if n % 5 == 4 {
        "Sample OS Server 2025"
    } else if n.is_multiple_of(3) {
        "Sample OS 11 Professional"
    } else {
        "Sample OS 11 Enterprise"
    };
    let cpu = [
        "Sample processor A, 16 cores",
        "Sample processor B, 8 cores",
        "Sample processor C, 24 cores with a long marketing name",
    ][n % 3];
    let memory = [
        "64 GiB DDR5-6000",
        "32 GiB DDR5-5600",
        "16 GiB DDR4-3200",
        "128 GiB DDR5-4800",
    ][n % 4];
    let mut sections = if n == 0 {
        sections()
    } else {
        vec![
            pairs(
                "summary",
                "Summary",
                &[
                    ("Computer", &host),
                    ("Operating system", os),
                    ("Processor", cpu),
                    ("Memory", memory),
                ],
            ),
            pairs(
                "hardware/cpu",
                "Processor",
                &[("Name", cpu), ("Vendor", "Sample Semiconductor")],
            ),
            section(
                "software/programs",
                "Installed programs",
                &["Name", "Version"],
                (0..30 + n % 7)
                    .map(|i| vec![format!("Sample Program {i}"), "1.0".into()])
                    .collect(),
            ),
        ]
    };
    if n == 3 {
        sections.push(section(
            "hardware/smart",
            "Drive health",
            &["Drive", "Health"],
            rows(&[&["Sample hard drive", "Bad"]]),
        ));
    }
    let taken = NOW - (n as u64 % 6) * DAY - n as u64 * 977;
    let latest = Snapshot {
        schema: rig_report::SCHEMA,
        host: host.clone(),
        taken_unix: taken,
        sections,
        readings: Vec::new(),
        results: Vec::new(),
    };
    let live = (n % 4 != 2).then(|| Snapshot {
        taken_unix: if n.is_multiple_of(4) {
            NOW - 12
        } else {
            NOW - 7_200
        },
        host: host.clone(),
        ..Snapshot::default()
    });
    let results = rig_bench::list()
        .into_iter()
        .filter_map(|b| Some((taken, result(b.id, factor)?)))
        .collect();
    let changes = if n % 6 == 1 {
        let old = Snapshot {
            sections: vec![section(
                "software/programs",
                "Installed programs",
                &["Name", "Version"],
                rows(&[&["Sample Browser", "118.0"], &["Sample Viewer", "2.0"]]),
            )],
            ..latest.clone()
        };
        let new = Snapshot {
            sections: vec![section(
                "software/programs",
                "Installed programs",
                &["Name", "Version"],
                rows(&[&["Sample Browser", "121.0"], &["Sample Remote Tool", "5.4"]]),
            )],
            ..latest.clone()
        };
        vec![rig_report::ChangeSet {
            from_unix: taken - 7 * DAY,
            to_unix: taken,
            differences: rig_report::diff(&old, &new),
        }]
    } else {
        Vec::new()
    };
    Machine {
        host,
        latest,
        live,
        changes,
        results,
    }
}

pub fn fleet(machines: usize) -> Fleet {
    Fleet {
        machines: (0..machines).map(machine).collect(),
        errors: vec![(
            r"\\sample-server\audit$\SAMPLE-09_20261220T080000Z.json".into(),
            "expected value at line 1 column 1".into(),
        )],
    }
}

fn references() -> Vec<Reference> {
    let entry = |bench: &str, label: &str, value: f64, unit: &str| ReferenceEntry {
        bench: bench.into(),
        label: label.into(),
        value,
        unit: unit.into(),
        note: String::new(),
    };
    vec![Reference {
        source: "Sample lab, March 2026".into(),
        entries: vec![
            entry("ram-read", "Lab reference workstation", 88.1, "GB/s"),
            entry("cpu-aes", "Lab reference workstation", 70.2, "GB/s"),
        ],
    }]
}

/// Two earlier versions of this PC for the Compare page.
pub fn snapshots() -> (Snapshot, Snapshot) {
    let new = Snapshot {
        schema: rig_report::SCHEMA,
        host: HOST.into(),
        taken_unix: NOW,
        sections: sections(),
        readings: Vec::new(),
        results: Vec::new(),
    };
    let mut old = new.clone();
    old.taken_unix = NOW - 30 * DAY;
    for s in &mut old.sections {
        match s.id.as_str() {
            "software/programs" => {
                s.rows[2][1] = "0.9.0".into();
                s.rows[5][1] = "0.8.4".into();
                s.rows.remove(11);
                s.rows.push(vec![
                    "Sample Old Toolbar".into(),
                    "3.1".into(),
                    "Example Corporation".into(),
                    "2025-02-01".into(),
                ]);
            }
            "hardware/memory" => {
                s.rows.pop();
            }
            "system/services" => {
                s.rows[4][2] = "Auto".into();
            }
            "summary" => s.rows[3][1] = "32 GiB DDR5-6000".into(),
            "hardware/smart" => s.rows[1][1] = "Good".into(),
            _ => {}
        }
    }
    (old, new)
}

pub fn alerts() -> Vec<Alert> {
    let alert = |ago: u64, rule: &str, message: &str| Alert {
        unix: NOW - ago,
        host: HOST.into(),
        rule: rule.into(),
        message: message.into(),
    };
    vec![
        alert(
            240,
            "Volume almost full",
            "Volume almost full: D: Sample data is at 92 %, above 90 %",
        ),
        alert(
            9_000,
            "Drive health",
            "Drive health: Sample hard drive 8 TB is Caution",
        ),
        alert(
            DAY * 2,
            "Programs changed",
            "Programs changed: Sample Remote Tool was added",
        ),
    ]
}

pub fn fill(app: &mut App) {
    app.host = HOST.into();
    app.taken = NOW;
    app.sections = Arc::new(sections());
    app.benches = rig_bench::list();
    app.references = references();
    for (i, b) in app.benches.clone().iter().enumerate() {
        // The raw drive tests stay unmeasured, so the page shows that state too.
        if b.id.starts_with("drive-") {
            continue;
        }
        if let Some(r) = result(b.id, 1.0) {
            app.latest.insert(b.id.into(), (NOW - 120 - i as u64, r));
        }
        for (days, factor) in [(41, 0.94), (27, 0.97), (13, 0.955), (6, 1.012)] {
            if let Some(r) = result(b.id, factor) {
                app.history.push((NOW - days * DAY, r));
            }
        }
    }
    for t in 0..=3600 {
        app.feed.push(f64::from(t), readings(f64::from(t)));
    }
    app.gpu.adapters = Some(adapters());
    let (old, new) = snapshots();
    app.compare.files = vec![
        "SAMPLE-01_20261126T090000Z.json".into(),
        "SAMPLE-01_20261020T090000Z.json".into(),
    ];
    let differences = rig_report::diff(&old, &new);
    app.compare.loaded = Some(Arc::new(crate::pages::compare::Loaded {
        old,
        new,
        differences,
    }));
    app.audit.set(fleet(18));
    app.alert_log = alerts();
    app.rerank();
}

/// Pretends to run a benchmark for a moment. Nothing is measured.
pub fn bench(id: &str, cancel: &AtomicBool) -> Result<BenchResult, String> {
    jobs::pause(cancel, Duration::from_millis(1200));
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    result(id, 1.0).ok_or_else(|| format!("unknown benchmark: {id}"))
}

pub fn status(seconds: u64) -> StressStatus {
    StressStatus {
        elapsed: Duration::from_secs(seconds),
        running: true,
        passes: seconds * 37,
        log: vec![
            "[    0.0s] started CPU, FPU and cache on 32 logical processors".into(),
            "[    2.0s] first pass of every component checked".into(),
        ],
        ..StressStatus::default()
    }
}

pub fn stress(send: &dyn Fn(stress::Msg), cancel: &AtomicBool, planned: Option<Duration>) {
    let started = std::time::Instant::now();
    loop {
        let elapsed = started.elapsed();
        let running = !cancel.load(Ordering::Relaxed) && planned.is_none_or(|p| elapsed < p);
        let mut s = status(elapsed.as_secs());
        (s.elapsed, s.running, s.passes) = (elapsed, running, elapsed.as_millis() as u64 / 27 + 1);
        send(stress::Msg::Status(s));
        if !running {
            break;
        }
        jobs::pause(cancel, Duration::from_millis(500));
    }
}

const SCAN_BYTES: u64 = 8_001_563_222_016;

/// Progress of the pretend scan at `step` of 1000, with one slow area and two bad blocks.
pub fn scan_step(step: u64) -> ScanProgress {
    let slow = (312..330).contains(&step);
    let outer = 238.0 - step as f64 * 0.11;
    let bad_offsets = [(455, 3_641_000_000_000), (457, 3_652_000_000_000)]
        .iter()
        .filter(|b| step >= b.0)
        .map(|b| b.1)
        .collect();
    ScanProgress {
        done_bytes: SCAN_BYTES / 1000 * step,
        total_bytes: SCAN_BYTES,
        mib_per_s: if slow {
            41.0
        } else {
            outer + 6.0 * wave(step as f64 * 3.0, 1.0)
        },
        bad_offsets,
    }
}

pub fn scan(send: &dyn Fn(drives::Msg), cancel: &AtomicBool) {
    for step in 1..=1000 {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        send(drives::Msg::Progress(scan_step(step)));
        jobs::pause(cancel, Duration::from_millis(30));
    }
    send(drives::Msg::Done(Ok(scan_step(1000))));
}

/// A procedural picture standing in for a rendered frame.
pub fn frame(fps: f64) -> rig_bench::Frame {
    let (width, height) = (640u32, 360u32);
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let (u, v) = (
                (f64::from(x) - 320.0) / 180.0,
                (f64::from(y) - 180.0) / 180.0,
            );
            let ring = ((u * u + v * v * 2.2).sqrt() - 0.85).abs();
            let fur = ((u.atan2(v) * 90.0).sin() * (ring * 60.0).cos()).abs();
            let glow = (1.0 - ring * 3.2).max(0.0) * (0.55 + 0.45 * fur);
            let shade = |base: f64, gain: f64| (base + glow * gain).clamp(0.0, 255.0) as u8;
            rgba.extend([
                shade(8.0, 60.0 + 130.0 * (u + 1.0) / 2.0),
                shade(10.0, 150.0),
                shade(18.0, 190.0),
                255,
            ]);
        }
    }
    rig_bench::Frame {
        width,
        height,
        rgba,
        fps,
    }
}
