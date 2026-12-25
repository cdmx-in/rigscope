//! sysfs/procfs/command collectors, hwmon and RAPL.
use crate::common::{bios_date, name_slots, MEMORY_COLUMNS};
use crate::sensors::reading;
use crate::util::{
    clean, cmd, date_time, env_value, gib, program_only, read, row, Collector, Out, NEEDS_ADMIN,
};
use crate::{edid, util};
use rig_core::{Reading, ReadingKind};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

pub const COLLECTORS: &[Collector] = &[
    ("Access", access),
    ("Processor mitigations", cpu),
    ("Displays", displays),
    ("PCI devices", pci),
    ("USB devices", usb),
    ("Peripherals", peripherals),
    ("Accounts", accounts),
    ("Services", services),
    ("Security and power", security),
    ("Event log", events),
    ("Routes and connections", routes),
    ("Programs", programs),
    ("Startup and tasks", startup),
];

pub fn is_admin() -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0)
}

fn access(out: &mut Out) {
    if !is_admin() {
        out.note(
            "SATA and USB SMART, NVMe SMART, CPU package power",
            "Not running as root",
            "Run Rigscope as root",
        );
    }
    out.note(
        "Memory SPD, XMP/EXPO and timings",
        "Needs SMBus access, not in this version",
        "",
    );
}

/// Directory entries, sorted by name; empty if unreadable.
pub fn list(dir: impl AsRef<Path>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn link_name(path: PathBuf) -> String {
    std::fs::read_link(path)
        .map(|p| file_name(&p))
        .unwrap_or_default()
}

pub fn hex(path: impl AsRef<Path>) -> u32 {
    u32::from_str_radix(read(path).trim_start_matches("0x"), 16).unwrap_or(0)
}

pub fn pci_ids() -> Option<&'static pciid_parser::Database> {
    static DB: OnceLock<Option<pciid_parser::Database>> = OnceLock::new();
    DB.get_or_init(|| pciid_parser::Database::read().ok())
        .as_ref()
}

/// Board and memory facts that do not need root: `/sys/class/dmi/id` and the udev database.
pub fn dmi_fallback(out: &mut Out, root: &Path) {
    let dmi = root.join("sys/class/dmi/id");
    let value = |name: &str| {
        let path = dmi.join(name);
        match std::fs::read(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => NEEDS_ADMIN.to_string(),
            _ => clean(&read(path)),
        }
    };
    let chassis = match read(dmi.join("chassis_type")).as_str() {
        "3" => "Desktop",
        "4" => "LowProfileDesktop",
        "6" => "MiniTower",
        "7" => "Tower",
        "9" => "Laptop",
        "10" => "Notebook",
        "13" => "AllInOne",
        "17" => "MainServerChassis",
        "23" => "RackMountChassis",
        _ => "",
    };
    out.fields(
        "hardware/board",
        "Motherboard and firmware",
        [
            ("BIOS vendor", value("bios_vendor")),
            ("BIOS version", value("bios_version")),
            ("BIOS date", bios_date(&value("bios_date"))),
            ("System manufacturer", value("sys_vendor")),
            ("System product", value("product_name")),
            ("System version", value("product_version")),
            ("System serial", value("product_serial")),
            ("System UUID", value("product_uuid")),
            ("Board manufacturer", value("board_vendor")),
            ("Board product", value("board_name")),
            ("Board version", value("board_version")),
            ("Board serial", value("board_serial")),
            ("Chassis type", chassis.to_string()),
        ],
    );

    let udev = read(root.join("run/udev/data/+dmi:id"));
    let devices: HashMap<&str, &str> = udev
        .lines()
        .filter_map(|l| l.strip_prefix("E:MEMORY_DEVICE_")?.split_once('='))
        .collect();
    let (mut rows, mut banks) = (Vec::new(), Vec::new());
    for n in 0..256 {
        let get = |key: &str| {
            clean(
                devices
                    .get(format!("{n}_{key}").as_str())
                    .copied()
                    .unwrap_or(""),
            )
        };
        let bytes: u64 = get("SIZE").parse().unwrap_or(0);
        if bytes == 0 {
            continue;
        }
        // systemd 252 truncates the voltage to a whole number: "1" for 1.1 V.
        let volts = Some(get("CONFIGURED_VOLTAGE"))
            .filter(|v| v.contains('.'))
            .and_then(|v| v.parse::<f64>().ok())
            .map(|v| format!("{v:.2} V"));
        banks.push(get("BANK_LOCATOR"));
        rows.push(row![
            get("LOCATOR"),
            gib(bytes),
            get("TYPE"),
            get("CONFIGURED_SPEED_MTS"),
            get("SPEED_MTS"),
            get("MANUFACTURER"),
            get("PART_NUMBER"),
            get("SERIAL_NUMBER"),
            get("RANK"),
            volts.unwrap_or_default(),
        ]);
    }
    name_slots(&mut rows, &banks);
    out.table("hardware/memory", "Memory modules", MEMORY_COLUMNS, rows);
}

fn cpu(out: &mut Out) {
    let info = read("/proc/cpuinfo");
    let microcode = info
        .lines()
        .find_map(|l| l.strip_prefix("microcode")?.split_once(':'))
        .map(|p| p.1.trim().to_string());
    let mut rows = vec![("Microcode".to_string(), microcode.unwrap_or_default())];
    for f in list("/sys/devices/system/cpu/vulnerabilities") {
        rows.push((format!("Vulnerability: {}", file_name(&f)), read(&f)));
    }
    out.fields("hardware/cpu", "Processor", rows);
}

fn displays(out: &mut Out) {
    let rows = list("/sys/class/drm")
        .into_iter()
        .filter_map(|dir| {
            let e = edid::parse(&std::fs::read(dir.join("edid")).ok()?)?;
            Some(e.row(&file_name(&dir)))
        })
        .collect();
    out.table("hardware/displays", "Displays", edid::COLUMNS, rows);
}

fn pci(out: &mut Out) {
    let db = pci_ids();
    let rows = list("/sys/bus/pci/devices")
        .into_iter()
        .map(|dir| {
            let id = |f: &str| hex(dir.join(f)) as u16;
            let (vendor, device, class) = (id("vendor"), id("device"), hex(dir.join("class")));
            let info = db.map(|db| {
                db.get_device_info(
                    vendor,
                    device,
                    id("subsystem_vendor"),
                    id("subsystem_device"),
                )
            });
            let name = info.as_ref().and_then(|i| i.device_name).map(String::from);
            let class_name = db.and_then(|db| {
                let c = db.classes.get(&((class >> 16) as u8))?;
                Some(
                    c.subclasses
                        .get(&((class >> 8) as u8))
                        .map_or(&c.name, |s| &s.name)
                        .clone(),
                )
            });
            row![
                name.unwrap_or_else(|| format!("Device {vendor:04x}:{device:04x}")),
                info.and_then(|i| i.vendor_name).unwrap_or_default(),
                class_name.unwrap_or_else(|| format!("{class:06x}")),
                link_name(dir.join("driver")),
                file_name(&dir),
                format!("{vendor:04x}:{device:04x}"),
            ]
        })
        .collect();
    out.table(
        "hardware/pci",
        "PCI devices",
        &["Device", "Manufacturer", "Class", "Driver", "Address", "ID"],
        rows,
    );
}

fn usb(out: &mut Out) {
    let rows = list("/sys/bus/usb/devices")
        .into_iter()
        .filter(|d| d.join("idVendor").exists())
        .map(|d| {
            let get = |f: &str| read(d.join(f));
            let id = format!("{}:{}", get("idVendor"), get("idProduct"));
            let name = get("product");
            row![
                if name.is_empty() {
                    format!("USB device {id}")
                } else {
                    name
                },
                get("manufacturer"),
                id,
                clean(&get("serial")),
                get("speed"),
                file_name(&d),
            ]
        })
        .collect();
    out.table(
        "hardware/usb",
        "USB devices",
        &[
            "Device",
            "Manufacturer",
            "ID",
            "Serial",
            "Speed (Mbit/s)",
            "Port",
        ],
        rows,
    );
}

fn peripherals(out: &mut Out) {
    let audio = read("/proc/asound/cards")
        .lines()
        .filter_map(|l| {
            let (head, tail) = l.split_once("]: ")?;
            let (driver, name) = tail.split_once(" - ")?;
            Some(row![
                name,
                driver,
                head.split_whitespace().next().unwrap_or("")
            ])
        })
        .collect();
    out.table(
        "hardware/audio",
        "Audio devices",
        &["Device", "Driver", "Card"],
        audio,
    );

    let input = read("/proc/bus/input/devices")
        .split("\n\n")
        .filter_map(|block| {
            let get = |p: &str| {
                block
                    .lines()
                    .find_map(|l| l.strip_prefix(p))
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"')
                    .to_string()
            };
            let name = get("N: Name=");
            (!name.is_empty()).then(|| row![name, get("H: Handlers="), get("I: ")])
        })
        .collect();
    out.table(
        "hardware/input",
        "Input devices",
        &["Device", "Handlers", "ID"],
        input,
    );

    let printers = cmd("lpstat", &["-v"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (name, uri) = l.strip_prefix("device for ")?.split_once(": ")?;
            Some(row![name, env_value("", uri)])
        })
        .collect();
    out.table(
        "hardware/printers",
        "Printers",
        &["Printer", "Port"],
        printers,
    );
}

fn accounts(out: &mut Out) {
    let colon_file = |path: &str, pick: &[usize]| -> Vec<Vec<String>> {
        read(path)
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let f: Vec<&str> = l.split(':').collect();
                pick.iter()
                    .map(|&i| f.get(i).map(|s| s.to_string()))
                    .collect()
            })
            .collect()
    };
    out.table(
        "system/users",
        "Local users",
        &["User", "UID", "Full name", "Home", "Shell"],
        colon_file("/etc/passwd", &[0, 2, 4, 5, 6]),
    );
    out.table(
        "system/groups",
        "Local groups",
        &["Group", "GID", "Members"],
        colon_file("/etc/group", &[0, 2, 3]),
    );

    let sessions = cmd("who", &[])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let from = f
                .last()
                .filter(|s| s.starts_with('('))
                .map_or("", |s| s.trim_matches(['(', ')']));
            (f.len() >= 4).then(|| row![f[0], f[1], format!("{} {}", f[2], f[3]), from])
        })
        .collect();
    out.volatile(
        "system/sessions",
        "Sessions",
        &["User", "Terminal", "Started", "From"],
        sessions,
    );

    let shares = cmd("net", &["usershare", "list"])
        .unwrap_or_default()
        .lines()
        .map(|l| row![l.trim()])
        .collect();
    out.table("system/shares", "Shared folders", &["Share"], shares);
}

fn services(out: &mut Out) {
    let unit_files = |kind: &str| -> Vec<Vec<String>> {
        let arg = format!("--type={kind}");
        cmd("systemctl", &["list-unit-files", &arg, "--no-legend"])
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut f = l.split_whitespace();
                Some(row![f.next()?, f.next()?])
            })
            .collect()
    };
    out.table(
        "system/services",
        "Services",
        &["Service", "Start mode"],
        unit_files("service"),
    );
    out.table(
        "software/tasks",
        "Scheduled tasks",
        &["Task", "State"],
        unit_files("timer"),
    );

    let state = cmd(
        "systemctl",
        &[
            "list-units",
            "--type=service",
            "--all",
            "--plain",
            "--no-legend",
        ],
    )
    .unwrap_or_default()
    .lines()
    .filter_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() >= 4).then(|| row![f[0], format!("{} ({})", f[2], f[3])])
    })
    .collect();
    out.volatile(
        "system/service-state",
        "Service state",
        &["Service", "State"],
        state,
    );

    let modules = read("/proc/modules")
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some(row![f.next()?, f.next()?])
        })
        .collect();
    out.table(
        "system/drivers",
        "Kernel modules",
        &["Driver", "Size (bytes)"],
        modules,
    );
}

fn security(out: &mut Out) {
    let secure_boot = match list("/sys/firmware/efi/efivars")
        .iter()
        .find(|p| file_name(p).starts_with("SecureBoot-"))
    {
        Some(var) => match std::fs::read(var).ok().and_then(|b| b.last().copied()) {
            Some(1) => "Enabled",
            Some(_) => "Disabled",
            None => NEEDS_ADMIN,
        },
        None if Path::new("/sys/firmware/efi").exists() => "",
        None => "Not supported (legacy BIOS boot)",
    };
    let tpm = read("/sys/class/tpm/tpm0/tpm_version_major");
    let tpm = if tpm.is_empty() {
        "Not found".to_string()
    } else {
        format!("Version {tpm}")
    };
    let selinux = match read("/sys/fs/selinux/enforce").as_str() {
        "1" => "Enforcing",
        "0" => "Permissive",
        _ => "Not active",
    };
    let apparmor = match read("/sys/module/apparmor/parameters/enabled").as_str() {
        "Y" => "Enabled",
        _ => "Not active",
    };
    let fields = [
        ("Secure Boot", secure_boot.to_string()),
        ("TPM", tpm),
        ("SELinux", selinux.into()),
        ("AppArmor", apparmor.into()),
    ];
    out.fields("system/security", "Security", fields);

    let cpufreq = "/sys/devices/system/cpu/cpu0/cpufreq";
    let fields = [
        (
            "Scaling governor",
            read(format!("{cpufreq}/scaling_governor")),
        ),
        ("Scaling driver", read(format!("{cpufreq}/scaling_driver"))),
    ];
    out.fields("system/power", "Power", fields);
}

fn events(out: &mut Out) {
    let rows = cmd(
        "journalctl",
        &["-p", "3", "-n", "200", "--no-pager", "-o", "short-iso"],
    )
    .unwrap_or_default()
    .lines()
    .filter_map(|l| {
        let (time, rest) = l.split_once(' ')?;
        if !time.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let (source, message) = rest.split_once(' ')?.1.split_once(": ")?;
        // sudo and friends log whole command lines; snapshots must not carry them.
        let message = match message.split_once("COMMAND=") {
            Some((head, _)) => format!("{head}COMMAND=(hidden)"),
            None => message.chars().take(300).collect(),
        };
        let time = time.get(..16).unwrap_or(time).replace('T', " ");
        Some(row![
            time,
            source.split('[').next().unwrap_or(source),
            env_value("", &message)
        ])
    })
    .collect();
    out.volatile(
        "system/events",
        "Recent errors",
        &["Time", "Source", "Message"],
        rows,
    );
}

fn routes(out: &mut Out) {
    let mut routes = Vec::new();
    for family in ["-4", "-6"] {
        for line in cmd("ip", &[family, "route"]).unwrap_or_default().lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            let after = |key: &str| {
                f.iter()
                    .position(|w| *w == key)
                    .and_then(|i| f.get(i + 1))
                    .copied()
                    .unwrap_or("")
            };
            routes.push(row![
                f.first().copied().unwrap_or(""),
                after("via"),
                after("dev"),
                after("metric")
            ]);
        }
    }
    out.volatile(
        "system/routes",
        "Routes",
        &["Destination", "Gateway", "Interface", "Metric"],
        routes,
    );
    let connections = cmd("ss", &["-Htuna"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            (f.len() >= 6).then(|| row![f[0], f[1], f[4], f[5]])
        })
        .collect();
    out.volatile(
        "system/connections",
        "Connections",
        &["Protocol", "State", "Local", "Remote"],
        connections,
    );
}

/// Driver, description, DHCP, DNS.
pub fn adapter_info(name: &str) -> [String; 4] {
    let dir = Path::new("/sys/class/net").join(name);
    let duplex = read(dir.join("duplex"));
    let description = if duplex.is_empty() || duplex == "unknown" {
        String::new()
    } else {
        format!("{duplex} duplex")
    };
    [
        link_name(dir.join("device/driver")),
        description,
        String::new(),
        String::new(),
    ]
}

fn programs(out: &mut Out) {
    let rpm = cmd(
        "rpm",
        &[
            "-qa",
            "--qf",
            "%{NAME}\\t%{VERSION}-%{RELEASE}\\t%{VENDOR}\\t%{INSTALLTIME}\\n",
        ],
    );
    let text = rpm
        .filter(|s| !s.is_empty())
        .or_else(|| {
            cmd(
                "dpkg-query",
                &["-W", "-f=${Package}\\t${Version}\\t${Maintainer}\\n"],
            )
        })
        .unwrap_or_default();
    let mut rows: Vec<Vec<String>> = text
        .lines()
        .map(|l| {
            let mut f = l.split('\t');
            let mut next = || f.next().unwrap_or("").to_string();
            let (name, version, publisher) = (next(), next(), next().replace("(none)", ""));
            let installed = next()
                .parse()
                .map(|t| date_time(t)[..10].to_string())
                .unwrap_or_default();
            vec![name, version, publisher, installed]
        })
        .collect();
    rows.sort();
    out.table(
        "software/programs",
        "Installed programs",
        &["Name", "Version", "Publisher", "Installed"],
        rows,
    );
}

fn startup(out: &mut Out) {
    let mut dirs = vec![PathBuf::from("/etc/xdg/autostart")];
    dirs.extend(std::env::var_os("HOME").map(|h| Path::new(&h).join(".config/autostart")));
    let rows = dirs
        .iter()
        .flat_map(list)
        .filter(|p| p.extension().is_some_and(|e| e == "desktop"))
        .map(|p| {
            let text = read(&p);
            let get = |key: &str| {
                text.lines()
                    .find_map(|l| l.strip_prefix(key))
                    .unwrap_or("")
                    .to_string()
            };
            let name = get("Name=");
            row![
                if name.is_empty() { file_name(&p) } else { name },
                p.parent().unwrap_or(&p).display(),
                program_only(&get("Exec=")),
            ]
        })
        .collect();
    out.table(
        "software/startup",
        "Startup programs",
        &["Name", "Location", "Command"],
        rows,
    );
}

fn number(path: impl AsRef<Path>) -> Option<f64> {
    read(path).parse().ok()
}

/// Every `<prefix><n>_{input,average}` channel of one hwmon directory: (prefix, n, value in base units, label).
pub fn channels(dir: &Path) -> Vec<(&'static str, u32, f64, String)> {
    let mut found: Vec<(&'static str, u32, f64, String)> = Vec::new();
    // Sorted, so power1_average is seen before power1_input and wins.
    for file in list(dir) {
        let name = file_name(&file);
        let Some((channel, "input" | "average")) = name.split_once('_') else {
            continue;
        };
        let kinds = [
            ("temp", 1e3),
            ("fan", 1.0),
            ("in", 1e3),
            ("power", 1e6),
            ("freq", 1e6),
        ];
        let Some((prefix, scale, n)) = kinds
            .iter()
            .find_map(|&(p, s)| Some((p, s, channel.strip_prefix(p)?.parse().ok()?)))
        else {
            continue;
        };
        let Some(value) = number(&file).map(|v| v / scale) else {
            continue;
        };
        // Disconnected inputs read 0, negative or absurd.
        if value <= 0.0
            || (prefix == "temp" && value > 150.0)
            || found.iter().any(|f| f.0 == prefix && f.1 == n)
        {
            continue;
        }
        let label = read(dir.join(format!("{channel}_label")));
        found.push((
            prefix,
            n,
            value,
            if label.is_empty() {
                channel.to_string()
            } else {
                label
            },
        ));
    }
    found.sort_by_key(|f| (f.0, f.1));
    found
}

/// Sensors of every hwmon chip under `root`, except drives and GPUs, which have their own owners.
pub fn hwmon(root: &Path, out: &mut Vec<Reading>) {
    let mut chips: Vec<(String, PathBuf, PathBuf)> = list(root.join("sys/class/hwmon"))
        .into_iter()
        .map(|dir| {
            (
                read(dir.join("name")),
                std::fs::canonicalize(dir.join("device")).unwrap_or_default(),
                dir,
            )
        })
        .filter(|c| {
            ![
                "nvme",
                "drivetemp",
                "amdgpu",
                "radeon",
                "nouveau",
                "i915",
                "xe",
                "",
            ]
            .contains(&c.0.as_str())
        })
        .collect();
    // hwmonN changes between boots; the device path does not.
    chips.sort();
    let mut names: Vec<String> = chips.iter().map(|c| c.0.clone()).collect();
    util::dedupe(names.iter_mut());
    for ((chip, _, dir), name) in chips.iter().zip(&names) {
        let cpu = ["k10temp", "coretemp", "zenpower"].contains(&chip.as_str());
        for (prefix, n, value, label) in channels(dir) {
            let kind = match prefix {
                "temp" => ReadingKind::Temperature,
                "fan" => ReadingKind::Fan,
                "in" => ReadingKind::Voltage,
                "power" => ReadingKind::Power,
                _ => ReadingKind::Clock,
            };
            let cpu_part = (cpu && prefix == "temp").then(|| match label.as_str() {
                "Tdie" | "Tctl" => Some("package".to_string()),
                l if l.starts_with("Package id") => Some("package".to_string()),
                l => l
                    .strip_prefix("Tccd")
                    .map(|c| format!("ccd{c}"))
                    .or_else(|| l.strip_prefix("Core ").map(|c| format!("core{c}"))),
            });
            match cpu_part.flatten() {
                // A second socket gets "#2".
                Some(part) => {
                    let mut id = format!("cpu/temp/{part}");
                    let mut i = 1;
                    while out.iter().any(|r| r.id == id) {
                        i += 1;
                        id = format!("cpu/temp/{part}#{i}");
                    }
                    reading(
                        out,
                        id,
                        format!("CPU {part} temperature ({label})"),
                        kind,
                        value,
                    );
                }
                None => reading(
                    out,
                    format!("board/{name}/{prefix}{n}"),
                    format!("{name} {label}"),
                    kind,
                    value,
                ),
            }
        }
    }
}

/// ACPI zones, only worth showing when hwmon has no CPU sensor.
pub fn thermal_zones(out: &mut Vec<Reading>) {
    for zone in list("/sys/class/thermal") {
        let name = file_name(&zone);
        let Some(value) = number(zone.join("temp")).map(|v| v / 1000.0) else {
            continue;
        };
        if name.starts_with("thermal_zone") && value > 1.0 && value < 125.0 {
            let label = format!("ACPI zone {}", read(zone.join("type")));
            reading(
                out,
                format!("acpi/temp/{}", &name["thermal_zone".len()..]),
                label,
                ReadingKind::Temperature,
                value,
            );
        }
    }
}

struct Zone {
    energy: PathBuf,
    name: String,
    max: u64,
    last: (u64, Instant),
}

/// CPU package power from the RAPL energy counters (root only; AMD uses the same driver name).
pub struct Rapl(Vec<Zone>);

impl Rapl {
    pub fn new(root: &Path) -> Self {
        let zones = list(root.join("sys/class/powercap"))
            .into_iter()
            .filter_map(|dir| {
                // Top level only: "intel-rapl:0", not the "intel-rapl:0:0" sub-zones.
                if file_name(&dir).strip_prefix("intel-rapl:")?.contains(':')
                    || !read(dir.join("name")).starts_with("package")
                {
                    return None;
                }
                let energy = dir.join("energy_uj");
                let last = (read(&energy).parse().ok()?, Instant::now());
                Some(Zone {
                    energy,
                    name: read(dir.join("name")),
                    max: read(dir.join("max_energy_range_uj")).parse().unwrap_or(0),
                    last,
                })
            });
        Self(zones.collect())
    }

    pub fn read(&mut self, out: &mut Vec<Reading>) {
        for (i, z) in self.0.iter_mut().enumerate() {
            let Ok(now) = read(&z.energy).parse::<u64>() else {
                continue;
            };
            let seconds = z.last.1.elapsed().as_secs_f64();
            if seconds < 0.05 {
                continue;
            }
            let used = if now >= z.last.0 {
                now - z.last.0
            } else {
                z.max.saturating_sub(z.last.0) + now
            };
            z.last = (now, Instant::now());
            let id = if i == 0 {
                "cpu/power/package".to_string()
            } else {
                format!("cpu/power/package#{}", i + 1)
            };
            reading(
                out,
                id,
                format!("CPU power ({})", z.name),
                ReadingKind::Power,
                used as f64 / 1e6 / seconds,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway directory tree built from (path, content) pairs.
    fn tree(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("rig-info-{name}-{}", std::process::id()));
        for (path, content) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        root
    }

    #[test]
    fn hwmon_tree() {
        let root = tree(
            "hwmon",
            &[
                ("sys/class/hwmon/hwmon3/name", "k10temp\n"),
                ("sys/class/hwmon/hwmon3/temp1_input", "48250\n"),
                ("sys/class/hwmon/hwmon3/temp1_label", "Tctl\n"),
                ("sys/class/hwmon/hwmon3/temp3_input", "41000\n"),
                ("sys/class/hwmon/hwmon3/temp3_label", "Tccd1\n"),
                ("sys/class/hwmon/hwmon0/name", "nct6798\n"),
                ("sys/class/hwmon/hwmon0/fan1_input", "900\n"),
                ("sys/class/hwmon/hwmon0/fan2_input", "0\n"),
                ("sys/class/hwmon/hwmon0/temp2_input", "200000\n"),
                ("sys/class/hwmon/hwmon0/in0_input", "1050\n"),
                ("sys/class/hwmon/hwmon1/name", "nvme\n"),
                ("sys/class/hwmon/hwmon1/temp1_input", "30000\n"),
            ],
        );
        let mut out = Vec::new();
        hwmon(&root, &mut out);
        let mut got: Vec<(&str, f64)> = out.iter().map(|r| (r.id.as_str(), r.value)).collect();
        got.sort_by_key(|g| g.0);
        assert_eq!(
            got,
            [
                ("board/nct6798/fan1", 900.0),
                ("board/nct6798/in0", 1.05),
                ("cpu/temp/ccd1", 41.0),
                ("cpu/temp/package", 48.25)
            ]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn udev_dmi_tree() {
        let root = tree(
            "dmi",
            &[
                ("sys/class/dmi/id/board_name", "B650\n"),
                ("sys/class/dmi/id/product_serial", "Default string\n"),
                ("sys/class/dmi/id/bios_date", "12/21/2026\n"),
                (
                    "run/udev/data/+dmi:id",
                    "I:1\nE:MEMORY_DEVICE_0_SIZE=34359738368\nE:MEMORY_DEVICE_0_LOCATOR=DIMM 0\n\
                     E:MEMORY_DEVICE_0_BANK_LOCATOR=A\nE:MEMORY_DEVICE_0_TYPE=<OUT OF SPEC>\n\
                     E:MEMORY_DEVICE_0_SPEED_MTS=4800\nE:MEMORY_DEVICE_0_CONFIGURED_VOLTAGE=1\nE:MEMORY_DEVICE_0_SERIAL_NUMBER=00000000\n\
                     E:MEMORY_DEVICE_1_SIZE=34359738368\nE:MEMORY_DEVICE_1_LOCATOR=DIMM 0\n\
                     E:MEMORY_DEVICE_1_BANK_LOCATOR=B\nE:MEMORY_DEVICE_2_SIZE=0\n",
                ),
            ],
        );
        let mut out = Out::default();
        dmi_fallback(&mut out, &root);
        let board = &out.sections[0].rows;
        assert!(board.contains(&row!["Board product", "B650"]));
        assert!(board.contains(&row!["System serial", ""]));
        assert!(board.contains(&row!["BIOS date", "2026-12-21"]));
        let memory = &out.sections[1].rows;
        assert_eq!(memory.len(), 2);
        assert_eq!(
            memory[0],
            row!["DIMM 0 (A)", "32 GiB", "", "", "4800", "", "", "", "", ""]
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rapl_tree_and_wrap() {
        let zone = "sys/class/powercap/intel-rapl:0";
        let root = tree(
            "rapl",
            &[
                (&format!("{zone}/name"), "package-0\n"),
                (&format!("{zone}/energy_uj"), "900000\n"),
                (&format!("{zone}/max_energy_range_uj"), "1000000\n"),
                ("sys/class/powercap/intel-rapl:0:0/name", "core\n"),
                ("sys/class/powercap/intel-rapl:0:0/energy_uj", "1\n"),
            ],
        );
        let mut rapl = Rapl::new(&root);
        assert_eq!(rapl.0.len(), 1);
        rapl.0[0].last.1 -= std::time::Duration::from_secs(1);
        std::fs::write(root.join(zone).join("energy_uj"), "100000\n").unwrap();
        let mut out = Vec::new();
        rapl.read(&mut out);
        // 100000 to the wrap plus 100000 after it, over one second.
        assert_eq!(out[0].id, "cpu/power/package");
        assert!((out[0].value - 0.2).abs() < 0.01, "{}", out[0].value);
        std::fs::remove_dir_all(root).unwrap();
    }
}
