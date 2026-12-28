//! Hardware/software inventory and live sensors.
use rig_core::{Reading, Section};
use util::{dedupe, Collector, Out};

mod common;
mod drives;
mod edid;
mod gpu;
#[cfg(target_os = "linux")]
mod linux;
mod pawnio;
mod sensors;
mod smart;
mod util;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(windows)]
use windows as platform;

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    pub const COLLECTORS: &[crate::util::Collector] = &[];
}

/// Display order; anything not listed goes to the end of its prefix.
const ORDER: &[&str] = &[
    "summary",
    "hardware/cpu",
    "hardware/board",
    "hardware/memory",
    "hardware/slots",
    "hardware/gpu",
    "hardware/displays",
    "hardware/storage",
    "hardware/smart",
    "hardware/smart-attributes",
    "hardware/volumes",
    "hardware/volume-use",
    "hardware/pci",
    "hardware/usb",
    "hardware/problems",
    "hardware/audio",
    "hardware/input",
    "hardware/printers",
    "hardware/battery",
    "software/programs",
    "software/updates",
    "software/startup",
    "software/tasks",
    "software/licenses",
    "system/os",
    "system/uptime",
    "system/access",
    "system/processes",
    "system/services",
    "system/service-state",
    "system/drivers",
    "system/users",
    "system/groups",
    "system/sessions",
    "system/shares",
    "system/environment",
    "system/power",
    "system/events",
    "system/network-adapters",
    "system/network-addresses",
    "system/routes",
    "system/connections",
    "system/security",
    "system/security-products",
];

/// Everything this user is allowed to see; what is missing is listed in `system/access`. Takes a few seconds.
pub fn inventory() -> Vec<Section> {
    let mut collectors: Vec<Collector> =
        vec![("Graphics", gpu::collect), ("Drives", drives::collect)];
    collectors.extend_from_slice(common::COLLECTORS);
    collectors.extend_from_slice(platform::COLLECTORS);
    #[cfg(windows)]
    windows::init_com();
    run(&collectors)
}

/// Runs each collector on its own thread and merges the results in list order.
fn run(collectors: &[Collector]) -> Vec<Section> {
    let outs: Vec<Out> = std::thread::scope(|scope| {
        let threads: Vec<_> = collectors
            .iter()
            .map(|&(name, collect)| {
                let thread = scope.spawn(move || {
                    let mut out = Out::default();
                    collect(&mut out);
                    out
                });
                (name, thread)
            })
            .collect();
        threads
            .into_iter()
            .map(|(name, thread)| {
                thread.join().unwrap_or_else(|_| {
                    let mut out = Out::default();
                    out.note(name, "the collector crashed", "");
                    out
                })
            })
            .collect()
    });

    let mut all = Out::default();
    for out in outs {
        for s in out.sections {
            let columns: Vec<&str> = s.columns.iter().map(String::as_str).collect();
            all.table(&s.id, &s.title, &columns, s.rows).volatile |= s.volatile;
        }
        all.notes.extend(out.notes);
    }
    // The fixed sections exist even when their collector found nothing or crashed.
    all.table(
        "hardware/memory",
        "Memory modules",
        common::MEMORY_COLUMNS,
        Vec::new(),
    );
    all.table("hardware/gpu", "Graphics", gpu::COLUMNS, Vec::new());
    let storage = [
        "Drive", "Model", "Bus", "Media", "Size", "Link", "Path", "Firmware", "Serial", "RPM",
    ];
    all.table("hardware/storage", "Drives", &storage, Vec::new());

    let mut notes = std::mem::take(&mut all.notes);
    notes.sort();
    notes.dedup();
    all.table(
        "system/access",
        "Access and missing data",
        &["Feature", "Why", "How to unlock"],
        notes.into_iter().map(Vec::from).collect(),
    );

    for s in all.sections.iter_mut().filter(|s| !s.volatile) {
        dedupe(s.rows.iter_mut().map(|r| &mut r[0]));
    }
    let summary = summary(&all.sections);
    all.fields("summary", "Summary", summary);
    all.sections.sort_by_key(|s| {
        ORDER
            .iter()
            .position(|id| *id == s.id)
            .unwrap_or(ORDER.len())
    });
    all.sections
}

fn summary(sections: &[Section]) -> [(&'static str, String); 9] {
    let rows = |id: &str| {
        sections
            .iter()
            .find(|s| s.id == id)
            .map_or(&[][..], |s| &s.rows)
    };
    let field = |id: &str, name: &str| {
        rows(id)
            .iter()
            .find(|r| r[0] == name)
            .and_then(|r| r.get(1))
            .cloned()
            .unwrap_or_default()
    };
    let join = |parts: &[String]| {
        parts
            .iter()
            .filter(|p| !p.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let installed: f64 = rows("hardware/memory")
        .iter()
        .filter_map(|r| r[1].strip_suffix(" GiB")?.parse::<f64>().ok())
        .sum();
    let memory = match installed > 0.0 {
        true => format!("{installed} GiB"),
        false => util::gib(sysinfo::System::new().ok().map_or(0, |mut s| {
            s.refresh_memory();
            s.total_memory()
        })),
    };
    let graphics = rows("hardware/gpu")
        .iter()
        .map(|r| r[1].clone())
        .collect::<Vec<_>>()
        .join(", ");
    let storage = rows("hardware/storage")
        .iter()
        .map(|r| join(&[r[1].clone(), r[4].clone()]))
        .collect::<Vec<_>>()
        .join(", ");
    let serial = Some(field("hardware/board", "System serial")).filter(|s| !s.is_empty());
    [
        ("Computer", field("system/os", "Host name")),
        ("Operating system", field("system/os", "Name")),
        ("Processor", field("hardware/cpu", "Name")),
        ("Memory", memory),
        ("Graphics", graphics),
        ("Storage", storage),
        (
            "Motherboard",
            join(&[
                field("hardware/board", "Board manufacturer"),
                field("hardware/board", "Board product"),
            ]),
        ),
        (
            "Firmware",
            join(&[
                field("hardware/board", "BIOS vendor"),
                field("hardware/board", "BIOS version"),
                field("hardware/board", "BIOS date"),
            ]),
        ),
        (
            "Serial number",
            serial.unwrap_or_else(|| field("hardware/board", "Board serial")),
        ),
    ]
}

/// Keeps whatever handles are needed between polls. Create it on the thread that polls it if you can: the first
/// call enumerates GPUs and drives.
pub struct Sensors {
    inner: sensors::Inner,
}

// Consumers may move it to their polling thread on every system.
const _: () = {
    const fn send<T: Send>() {}
    send::<Sensors>()
};

impl Default for Sensors {
    fn default() -> Self {
        Self::new()
    }
}

impl Sensors {
    pub fn new() -> Self {
        Self {
            inner: sensors::Inner::new(),
        }
    }
    /// Rates (CPU load and clock, power) need two samples: a `read` within 250 ms of `new` may omit them.
    pub fn read(&mut self) -> Vec<Reading> {
        self.inner.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn inventory_smoke() {
        let sections = inventory();
        let mut ids = HashSet::new();
        for s in &sections {
            assert!(ids.insert(&s.id), "duplicate section {}", s.id);
            assert!(
                s.id == "summary"
                    || ["hardware/", "software/", "system/"]
                        .iter()
                        .any(|p| s.id.starts_with(p)),
                "{}",
                s.id
            );
            let mut keys = HashSet::new();
            for row in &s.rows {
                assert_eq!(row.len(), s.columns.len(), "{}: {row:?}", s.id);
                assert!(
                    s.volatile || keys.insert(&row[0]),
                    "{}: repeated key {}",
                    s.id,
                    row[0]
                );
            }
        }
        let get = |id: &str| {
            sections
                .iter()
                .find(|s| s.id == id)
                .unwrap_or_else(|| panic!("no {id}"))
        };
        let names: Vec<&str> = get("summary").rows.iter().map(|r| r[0].as_str()).collect();
        assert_eq!(
            names,
            [
                "Computer",
                "Operating system",
                "Processor",
                "Memory",
                "Graphics",
                "Storage",
                "Motherboard",
                "Firmware",
                "Serial number"
            ]
        );
        assert_eq!(
            get("hardware/memory").columns,
            [
                "Slot",
                "Size",
                "Type",
                "Speed (MT/s)",
                "Rated (MT/s)",
                "Manufacturer",
                "Part number",
                "Serial",
                "Ranks",
                "Voltage"
            ]
        );
        assert_eq!(
            get("hardware/storage").columns,
            [
                "Drive", "Model", "Bus", "Media", "Size", "Link", "Path", "Firmware", "Serial",
                "RPM"
            ]
        );
        assert_eq!(
            get("hardware/gpu").columns,
            [
                "GPU",
                "Name",
                "VRAM",
                "Driver",
                "Vendor",
                "PCI address",
                "Max link",
                "BIOS"
            ]
        );
    }

    #[test]
    fn a_crashing_collector_becomes_a_note() {
        let sections = run(&[("Broken", |_| panic!("expected by the test"))]);
        let access = sections.iter().find(|s| s.id == "system/access").unwrap();
        assert_eq!(access.rows, [["Broken", "the collector crashed", ""]]);
        assert!(sections.iter().any(|s| s.id == "hardware/storage"));
    }

    #[test]
    fn sensors_smoke() {
        let mut sensors = Sensors::new();
        sensors.read();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let readings = sensors.read();
        let mut ids = HashSet::new();
        for r in &readings {
            assert!(r.value.is_finite(), "{}", r.id);
            assert!(ids.insert(&r.id), "duplicate reading {}", r.id);
        }
        assert!(ids.contains(&"cpu/load/total".to_string()));
    }
}
