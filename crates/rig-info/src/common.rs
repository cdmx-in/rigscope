//! Collectors shared by every system: sysinfo, CPUID, SMBIOS, battery, environment.
use crate::util::{clean, date_time, env_value, gib, row, size, Collector, Out};
use smbioslib::*;
use std::collections::HashSet;
use sysinfo::{
    CpuRefreshKind, Disk, Disks, Networks, ProcessRefreshKind, ProcessesToUpdate, System,
    UpdateKind, Users,
};

pub const COLLECTORS: &[Collector] = &[
    ("Processor", cpu),
    ("Firmware tables", firmware),
    ("Volumes", volumes),
    ("Battery", battery),
    ("Environment", environment),
    ("Operating system", os),
    ("Processes", processes),
    ("Network", network),
];

pub const MEMORY_COLUMNS: &[&str] = &[
    "Slot",
    "Size",
    "Type",
    "Speed (MT/s)",
    "Rated (MT/s)",
    "Manufacturer",
    "Part number",
    "Serial",
    "Ranks",
    "Voltage",
];

/// (family, model) as the vendors number them.
#[cfg(target_arch = "x86_64")]
pub fn cpu_family_model() -> (u32, u32) {
    let f = raw_cpuid::CpuId::new().get_feature_info();
    f.map_or((0, 0), |f| {
        (u32::from(f.family_id()), u32::from(f.model_id()))
    })
}

pub fn cpu_name() -> String {
    #[cfg(target_arch = "x86_64")]
    if let Some(brand) = raw_cpuid::CpuId::new().get_processor_brand_string() {
        return brand.as_str().trim().to_string();
    }
    let sys = System::new().ok().map(|mut s| {
        s.refresh_cpu_list(CpuRefreshKind::nothing());
        s
    });
    sys.and_then(|s| s.cpus().first().map(|c| c.brand().trim().to_string()))
        .unwrap_or_default()
}

fn cpu(out: &mut Out) {
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut add = |k: &str, v: String| rows.push((k.to_string(), v));
    add("Name", cpu_name());
    #[cfg(target_arch = "x86_64")]
    {
        let id = raw_cpuid::CpuId::new();
        add(
            "Vendor",
            id.get_vendor_info()
                .map(|v| v.as_str().to_string())
                .unwrap_or_default(),
        );
        if let Some(f) = id.get_feature_info() {
            let (family, model) = cpu_family_model();
            add("Family", format!("{family:X}h"));
            add("Model", format!("{model:02X}h"));
            add("Stepping", f.stepping_id().to_string());
            add("Hypervisor present", yes_no(f.has_hypervisor()));
        }
        let vmx = id.get_feature_info().is_some_and(|f| f.has_vmx());
        let svm = id
            .get_extended_processor_and_feature_identifiers()
            .is_some_and(|f| f.has_svm());
        // A running hypervisor (Hyper-V on most Windows 11 machines) hides both flags.
        let hidden = id.get_feature_info().is_some_and(|f| f.has_hypervisor());
        add(
            "Virtualization",
            if vmx {
                "VT-x"
            } else if svm {
                "AMD-V"
            } else if hidden {
                "Hidden by the hypervisor"
            } else {
                ""
            }
            .to_string(),
        );
        macro_rules! detected {
            ($($f:tt),*) => { [$(($f, std::arch::is_x86_feature_detected!($f))),*] };
        }
        let sets = detected!(
            "sse",
            "sse2",
            "sse3",
            "ssse3",
            "sse4.1",
            "sse4.2",
            "sse4a",
            "avx",
            "avx2",
            "fma",
            "f16c",
            "bmi1",
            "bmi2",
            "aes",
            "pclmulqdq",
            "sha",
            "rdrand",
            "rdseed",
            "popcnt",
            "adx",
            "vaes",
            "vpclmulqdq",
            "gfni",
            "avx512f",
            "avx512cd",
            "avx512bw",
            "avx512dq",
            "avx512vl",
            "avx512ifma",
            "avx512vbmi",
            "avx512vbmi2",
            "avx512vnni",
            "avx512bitalg",
            "avx512vpopcntdq",
            "avx512bf16"
        );
        add(
            "Instruction sets",
            sets.iter()
                .filter(|s| s.1)
                .map(|s| s.0)
                .collect::<Vec<_>>()
                .join(" "),
        );
        if let Some(caches) = id.get_cache_parameters() {
            for c in caches {
                let kind = match c.cache_type() {
                    raw_cpuid::CacheType::Data => "data cache",
                    raw_cpuid::CacheType::Instruction => "instruction cache",
                    raw_cpuid::CacheType::Unified => "cache",
                    _ => continue,
                };
                let bytes = c.associativity()
                    * c.physical_line_partitions()
                    * c.coherency_line_size()
                    * c.sets();
                add(
                    &format!("L{} {kind}", c.level()),
                    format!(
                        "{} KiB, {}-way, {} B line, shared by up to {} threads",
                        bytes / 1024,
                        c.associativity(),
                        c.coherency_line_size(),
                        c.max_cores_for_cache()
                    ),
                );
            }
        }
    }
    add("Architecture", System::cpu_arch());
    add(
        "Physical cores",
        System::physical_core_count()
            .map(|n| n.to_string())
            .unwrap_or_default(),
    );
    if let Ok(mut sys) = System::new() {
        sys.refresh_cpu_list(CpuRefreshKind::nothing());
        add("Logical processors", sys.cpus().len().to_string());
    }
    if let Ok(data) = table_load_from_device() {
        if let Some(p) = data
            .defined_struct_iter::<SMBiosProcessorInformation>()
            .next()
        {
            add("Socket", dmi(p.socket_designation()));
            if let Some(ProcessorSpeed::MHz(mhz)) = p.max_speed() {
                add("Max clock (MHz)", mhz.to_string());
            }
        }
    }
    out.fields("hardware/cpu", "Processor", rows);
}

fn yes_no(b: bool) -> String {
    if b { "Yes" } else { "No" }.to_string()
}

fn dmi(s: SMBiosString) -> String {
    clean(&s.to_utf8_lossy().unwrap_or_default())
}

/// SMBIOS dates are MM/DD/YYYY.
pub fn bios_date(s: &str) -> String {
    match s.split('/').collect::<Vec<_>>()[..] {
        [m, d, y] if y.len() == 4 => format!("{y}-{m}-{d}"),
        _ => s.to_string(),
    }
}

fn firmware(out: &mut Out) {
    match table_load_from_device() {
        Ok(data) => {
            board(out, &data);
            memory(out, &data);
            slots(out, &data);
        }
        #[cfg(target_os = "linux")]
        Err(e) => {
            let why = match e.kind() {
                std::io::ErrorKind::PermissionDenied => {
                    "SMBIOS tables are readable by root only".to_string()
                }
                _ => e.to_string(),
            };
            out.note(
                "Expansion slots, board and memory details",
                why,
                "Run Rigscope as root",
            );
            crate::linux::dmi_fallback(out, std::path::Path::new("/"));
            out.table(
                "hardware/slots",
                "Expansion slots",
                SLOT_COLUMNS,
                Vec::new(),
            );
        }
        #[cfg(not(target_os = "linux"))]
        Err(e) => out.note("Motherboard, memory and slots", e, ""),
    }
}

fn board(out: &mut Out, data: &SMBiosData) {
    let mut rows: Vec<(&str, String)> = Vec::new();
    if let Some(b) = data.defined_struct_iter::<SMBiosInformation>().next() {
        rows.push(("BIOS vendor", dmi(b.vendor())));
        rows.push(("BIOS version", dmi(b.version())));
        rows.push(("BIOS date", bios_date(&dmi(b.release_date()))));
    }
    if let Some(s) = data.defined_struct_iter::<SMBiosSystemInformation>().next() {
        rows.push(("System manufacturer", dmi(s.manufacturer())));
        rows.push(("System product", dmi(s.product_name())));
        rows.push(("System version", dmi(s.version())));
        rows.push(("System serial", dmi(s.serial_number())));
        rows.push((
            "System UUID",
            s.uuid().map(|u| clean(&u.to_string())).unwrap_or_default(),
        ));
    }
    if let Some(b) = data
        .defined_struct_iter::<SMBiosBaseboardInformation>()
        .next()
    {
        rows.push(("Board manufacturer", dmi(b.manufacturer())));
        rows.push(("Board product", dmi(b.product())));
        rows.push(("Board version", dmi(b.version())));
        rows.push(("Board serial", dmi(b.serial_number())));
    }
    if let Some(c) = data
        .defined_struct_iter::<SMBiosSystemChassisInformation>()
        .next()
    {
        rows.push((
            "Chassis type",
            c.chassis_type()
                .map(|t| format!("{:?}", t.value))
                .unwrap_or_default(),
        ));
        rows.push(("Chassis manufacturer", dmi(c.manufacturer())));
        rows.push(("Chassis serial", dmi(c.serial_number())));
    }
    if let Some(a) = data
        .defined_struct_iter::<SMBiosPhysicalMemoryArray>()
        .next()
    {
        rows.push((
            "Memory slots",
            a.number_of_memory_devices()
                .map(|n| n.to_string())
                .unwrap_or_default(),
        ));
        let max = match a.maximum_capacity() {
            Some(MaximumMemoryCapacity::Kilobytes(k)) => u64::from(k) << 10,
            _ => a.extended_maximum_capacity().unwrap_or(0),
        };
        rows.push(("Maximum memory", gib(max)));
        rows.push((
            "Memory error correction",
            a.memory_error_correction()
                .map(|e| format!("{:?}", e.value))
                .unwrap_or_default(),
        ));
    }
    out.fields("hardware/board", "Motherboard and firmware", rows);
}

fn mts(speed: Option<MemorySpeed>, extended: Option<MemorySpeedExtended>) -> String {
    match (speed, extended) {
        (Some(MemorySpeed::MTs(n)), _) if n > 0 => n.to_string(),
        (Some(MemorySpeed::SeeExtendedSpeed), Some(MemorySpeedExtended::MTs(n))) => n.to_string(),
        _ => String::new(),
    }
}

fn memory(out: &mut Out, data: &SMBiosData) {
    let mut rows = Vec::new();
    let mut banks = Vec::new();
    for m in data.defined_struct_iter::<SMBiosMemoryDevice>() {
        let bytes = match (m.size(), m.extended_size()) {
            (Some(MemorySize::Kilobytes(k)), _) => u64::from(k) << 10,
            (Some(MemorySize::Megabytes(mb)), _) => u64::from(mb) << 20,
            (Some(MemorySize::SeeExtendedSize), Some(MemorySizeExtended::Megabytes(mb))) => {
                u64::from(mb) << 20
            }
            _ => 0,
        };
        if bytes == 0 {
            continue;
        }
        let kind = m
            .memory_type()
            .map(|t| format!("{:?}", t.value).to_uppercase())
            .unwrap_or_default();
        banks.push(dmi(m.bank_locator()));
        rows.push(row![
            dmi(m.device_locator()),
            gib(bytes),
            if ["OTHER", "UNKNOWN", "NONE"].contains(&kind.as_str()) {
                ""
            } else {
                &kind
            },
            mts(
                m.configured_memory_speed(),
                m.extended_configured_memory_speed()
            ),
            mts(m.speed(), m.extended_speed()),
            dmi(m.manufacturer()),
            dmi(m.part_number()),
            dmi(m.serial_number()),
            m.attributes()
                .map(|a| a & 0x0F)
                .filter(|r| *r > 0)
                .map(|r| r.to_string())
                .unwrap_or_default(),
            m.configured_voltage()
                .filter(|v| *v > 0)
                .map(|v| format!("{:.2} V", f64::from(v) / 1000.0))
                .unwrap_or_default(),
        ]);
    }
    name_slots(&mut rows, &banks);
    out.table("hardware/memory", "Memory modules", MEMORY_COLUMNS, rows);
}

/// Adds the bank locator to slot names that repeat, and names unnamed ones.
pub fn name_slots(rows: &mut [Vec<String>], banks: &[String]) {
    for (row, bank) in rows.iter_mut().zip(banks).filter(|r| r.0[0].is_empty()) {
        row[0] = if bank.is_empty() {
            "Module".to_string()
        } else {
            bank.clone()
        };
    }
    let locators: Vec<String> = rows.iter().map(|r| r[0].clone()).collect();
    for (row, bank) in rows.iter_mut().zip(banks) {
        if locators.iter().filter(|l| **l == row[0]).count() > 1
            && !bank.is_empty()
            && *bank != row[0]
        {
            row[0] = format!("{} ({bank})", row[0]);
        }
    }
}

const SLOT_COLUMNS: &[&str] = &["Slot", "Type", "Bus width", "Usage"];

fn slots(out: &mut Out, data: &SMBiosData) {
    let rows = data
        .defined_struct_iter::<SMBiosSystemSlot>()
        .map(|s| {
            row![
                dmi(s.slot_designation()),
                s.system_slot_type()
                    .map(|t| format!("{:?}", t.value))
                    .unwrap_or_default(),
                s.slot_data_bus_width()
                    .map(|t| format!("{:?}", t.value))
                    .unwrap_or_default(),
                s.current_usage()
                    .map(|t| format!("{:?}", t.value))
                    .unwrap_or_default(),
            ]
        })
        .collect();
    out.table("hardware/slots", "Expansion slots", SLOT_COLUMNS, rows);
}

/// One entry per device: bind mounts and container layers would bury the real volumes.
pub fn real_volumes(disks: &Disks) -> Vec<&Disk> {
    let mut list: Vec<&Disk> = disks
        .iter()
        .filter(|d| d.total_space() > 0 && d.file_system() != "overlay")
        .collect();
    list.sort_by_key(|d| (d.mount_point().as_os_str().len(), d.mount_point()));
    // On Windows the name is the volume label, which may repeat.
    let mut seen = HashSet::new();
    list.retain(|d| !d.name().to_string_lossy().starts_with("/dev/") || seen.insert(d.name()));
    list
}

fn volumes(out: &mut Out) {
    let Ok(disks) = Disks::new_with_refreshed_list() else {
        return out.note("Volumes", "the system did not return a volume list", "");
    };
    let (mut fixed, mut used) = (Vec::new(), Vec::new());
    for d in real_volumes(&disks) {
        let (mount, total, free) = (
            d.mount_point().display().to_string(),
            d.total_space(),
            d.available_space(),
        );
        fixed.push(row![
            mount,
            d.name().to_string_lossy(),
            d.file_system().to_string_lossy(),
            size(total)
        ]);
        let percent = match total {
            0 => String::new(),
            t => format!("{:.0}", t.saturating_sub(free) as f64 * 100.0 / t as f64),
        };
        used.push(row![
            mount,
            size(total.saturating_sub(free)),
            size(free),
            percent
        ]);
    }
    fixed.sort();
    used.sort();
    out.table(
        "hardware/volumes",
        "Volumes",
        &["Mount", "Device", "File system", "Size"],
        fixed,
    );
    out.volatile(
        "hardware/volume-use",
        "Volume use",
        &["Mount", "Used", "Free", "Used %"],
        used,
    );
}

fn battery(out: &mut Out) {
    use starship_battery::units::{energy::watt_hour, ratio::percent};
    let Ok(batteries) = starship_battery::Manager::new()
        .and_then(|m| m.batteries().map(Iterator::collect::<Vec<_>>))
    else {
        return;
    };
    let rows = batteries
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, b)| {
            let (full, design) = (
                b.energy_full().get::<watt_hour>(),
                b.energy_full_design().get::<watt_hour>(),
            );
            let wear =
                (design > 0.0).then(|| format!("{:.0}", (1.0 - full / design).max(0.0) * 100.0));
            row![
                format!("Battery {i}"),
                clean(b.vendor().unwrap_or_default()),
                clean(b.model().unwrap_or_default()),
                format!("{:?}", b.state()),
                format!("{:.0}", b.state_of_charge().get::<percent>()),
                format!("{full:.1}"),
                format!("{design:.1}"),
                wear.unwrap_or_default(),
                b.cycle_count().map(|c| c.to_string()).unwrap_or_default(),
            ]
        })
        .collect();
    let columns = [
        "Battery",
        "Manufacturer",
        "Model",
        "State",
        "Charge %",
        "Capacity (Wh)",
        "Design capacity (Wh)",
        "Wear %",
        "Cycles",
    ];
    out.volatile("hardware/battery", "Battery", &columns, rows);
}

fn environment(out: &mut Out) {
    let mut rows: Vec<Vec<String>> = std::env::vars_os()
        .map(|(k, v)| {
            let name = k.to_string_lossy().into_owned();
            let value = env_value(&name, &v.to_string_lossy());
            vec![name, value]
        })
        .collect();
    rows.sort();
    out.table(
        "system/environment",
        "Environment variables",
        &["Name", "Value"],
        rows,
    );
}

fn os(out: &mut Out) {
    let fields = [
        ("Name", System::long_os_version().unwrap_or_default()),
        ("Version", System::os_version().unwrap_or_default()),
        ("Kernel", System::kernel_long_version().unwrap_or_default()),
        ("Host name", System::host_name().unwrap_or_default()),
        ("Architecture", System::cpu_arch()),
    ];
    out.fields("system/os", "Operating system", fields);
    if let (Ok(boot), Ok(up)) = (System::boot_time(), System::uptime()) {
        let uptime = format!("{}d {}h {}m", up / 86400, up % 86400 / 3600, up % 3600 / 60);
        let rows = vec![
            row!["Boot time (UTC)", date_time(boot)],
            row!["Uptime", uptime],
        ];
        out.volatile("system/uptime", "Uptime", &["Field", "Value"], rows);
    }
}

fn processes(out: &mut Out) {
    let Ok(mut sys) = System::new() else { return };
    let kind = ProcessRefreshKind::nothing()
        .with_memory()
        .with_cpu()
        .with_user(UpdateKind::OnlyIfNotSet)
        .without_tasks();
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    // CPU use is a difference between two samples.
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    let users = Users::new_with_refreshed_list().ok();
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
    let mut list: Vec<_> = sys
        .processes()
        .values()
        .filter(|p| p.thread_kind().is_none())
        .collect();
    list.sort_by_key(|p| std::cmp::Reverse((p.memory(), p.pid())));
    let rows = list
        .into_iter()
        .map(|p| {
            let user = p
                .user_id()
                .and_then(|id| users.as_ref()?.get_user_by_id(id))
                .map(|u| u.name());
            row![
                p.pid(),
                p.name().to_string_lossy(),
                user.unwrap_or_default(),
                format!("{:.1} MiB", p.memory() as f64 / 1048576.0),
                format!("{:.1}", p.cpu_usage() / cores),
            ]
        })
        .collect();
    out.volatile(
        "system/processes",
        "Processes",
        &["PID", "Name", "User", "Memory", "CPU %"],
        rows,
    );
}

fn network(out: &mut Out) {
    let Ok(nets) = Networks::new_with_refreshed_list() else {
        return out.note(
            "Network adapters",
            "the system did not return an adapter list",
            "",
        );
    };
    #[cfg(windows)]
    let windows = crate::windows::adapter_info();
    let mut list: Vec<_> = nets.iter().collect();
    list.sort_by_key(|(name, _)| name.to_string_lossy().into_owned());
    let (mut adapters, mut addresses) = (Vec::new(), Vec::new());
    for (name, n) in list {
        let name = name.to_string_lossy().into_owned();
        // One per running container, with a random name.
        if cfg!(target_os = "linux") && name.starts_with("veth") {
            continue;
        }
        let mac = n.mac_address().to_string();
        #[cfg(target_os = "linux")]
        let [driver, description, dhcp, dns] = crate::linux::adapter_info(&name);
        #[cfg(windows)]
        let [driver, description, dhcp, dns] = windows
            .get(&mac.to_uppercase())
            .cloned()
            .unwrap_or_default();
        #[cfg(not(any(windows, target_os = "linux")))]
        let [driver, description, dhcp, dns]: [String; 4] = Default::default();
        adapters.push(row![name, mac, n.mtu(), driver, description, dhcp, dns]);
        let ips: Vec<String> = n
            .ip_networks()
            .iter()
            .map(|i| format!("{}/{}", i.addr, i.prefix))
            .collect();
        let speed = n
            .transmit_link_speed()
            .filter(|s| *s > 0)
            .map(|s| format!("{} Mbit/s", s / 1_000_000));
        addresses.push(row![name, ips.join(", "), speed.unwrap_or_default()]);
    }
    let columns = [
        "Adapter",
        "MAC",
        "MTU",
        "Driver",
        "Description",
        "DHCP",
        "DNS servers",
    ];
    out.table(
        "system/network-adapters",
        "Network adapters",
        &columns,
        adapters,
    );
    out.volatile(
        "system/network-addresses",
        "Network addresses",
        &["Adapter", "Addresses", "Link speed"],
        addresses,
    );
}

#[cfg(test)]
mod tests {
    #[test]
    fn bios_dates_and_slot_names() {
        assert_eq!(super::bios_date("12/21/2026"), "2026-12-21");
        assert_eq!(super::bios_date("2026"), "2026");
        let mut rows = vec![
            vec!["DIMM 0".to_string()],
            vec!["DIMM 0".to_string()],
            vec!["DIMM 1".to_string()],
        ];
        super::name_slots(&mut rows, &["A".into(), "B".into(), "A".into()]);
        assert_eq!(rows.concat(), ["DIMM 0 (A)", "DIMM 0 (B)", "DIMM 1"]);
    }
}
