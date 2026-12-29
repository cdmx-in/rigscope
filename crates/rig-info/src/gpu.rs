//! GPU list, and GPU sensors from NVML plus D3DKMT (Windows) or sysfs (Linux).
use crate::sensors::reading;
use crate::util::{dedupe, gib, row, Out};
use nvml_wrapper::enum_wrappers::device::{Clock as NvmlClock, TemperatureSensor};
use nvml_wrapper::Nvml;
use rig_core::{Reading, ReadingKind};

#[derive(Debug, Clone, Default)]
pub struct Gpu {
    /// Model, made unique.
    pub name: String,
    pub model: String,
    pub vram: u64,
    pub driver: String,
    pub vendor: String,
    /// Domain, bus, device, function.
    pub pci: (u32, u32, u32, u32),
    pub link: String,
    pub bios: String,
}

impl Gpu {
    pub fn address(&self) -> String {
        let (domain, bus, device, function) = self.pci;
        format!("{domain:04x}:{bus:02x}:{device:02x}.{function}")
    }
}

fn key(p: &sysinfo::PCI) -> (u32, u32, u32, u32) {
    (p.domain, p.bus, p.device, p.function)
}

/// NVML plus, for each entry of `gpus`, its NVML device index.
fn nvml(gpus: &[Gpu]) -> (Option<Nvml>, Vec<Option<u32>>) {
    let mut index = vec![None; gpus.len()];
    // Without an NVIDIA GPU there is nothing to ask, and starting NVML makes the kernel look
    // for the driver's module again each time (under Secure Boot: a rejected load per try).
    let lib = gpus
        .iter()
        .any(os::nvidia)
        .then(Nvml::init)
        .and_then(Result::ok);
    if let Some(lib) = &lib {
        for i in 0..lib.device_count().unwrap_or(0) {
            let Ok(info) = lib.device_by_index(i).and_then(|d| d.pci_info()) else {
                continue;
            };
            // D3DKMT and sysinfo on Windows do not always carry the PCI domain.
            let same = |g: &Gpu| {
                (g.pci.1, g.pci.2) == (info.bus, info.device)
                    && (g.pci.0 == info.domain || cfg!(windows))
            };
            if let Some(slot) = gpus.iter().position(same) {
                index[slot] = Some(i);
            }
        }
    }
    (lib, index)
}

/// Ordered by PCI address: GPU row N is `gpu/.../N`.
pub fn list() -> Vec<Gpu> {
    let mut gpus: Vec<Gpu> = sysinfo::Gpus::new_with_refreshed_list()
        .map(|list| {
            list.iter()
                .map(|g| Gpu {
                    pci: key(g.pci()),
                    model: g.model().unwrap_or_default().to_string(),
                    vendor: g.vendor().unwrap_or_default().to_string(),
                    vram: g.total_memory().unwrap_or(0),
                    ..Default::default()
                })
                .collect()
        })
        .unwrap_or_default();
    gpus.sort_by_key(|g| g.pci);
    os::describe(&mut gpus);
    let (lib, index) = nvml(&gpus);
    if let Some(lib) = &lib {
        let driver = lib.sys_driver_version().unwrap_or_default();
        for (g, i) in gpus.iter_mut().zip(index) {
            let Some(device) = i.and_then(|i| lib.device_by_index(i).ok()) else {
                continue;
            };
            g.driver.clone_from(&driver);
            g.bios = device.vbios_version().unwrap_or_default();
            if let Ok(name) = device.name() {
                g.model = name;
            }
            if let Ok(memory) = device.memory_info() {
                g.vram = memory.total;
            }
        }
    }
    for g in &mut gpus {
        if g.model.is_empty() {
            g.model = format!("{} GPU", g.vendor).trim().to_string();
        }
        g.name = g.model.clone();
    }
    dedupe(gpus.iter_mut().map(|g| &mut g.name));
    gpus
}

pub fn collect(out: &mut Out) {
    let rows = list()
        .iter()
        .map(|g| {
            // A VM without a PCI display adapter has no address to show.
            let address = if g.pci == Default::default() {
                String::new()
            } else {
                g.address()
            };
            row![
                g.name,
                g.model,
                gib(g.vram),
                g.driver,
                g.vendor,
                address,
                g.link,
                g.bios
            ]
        })
        .collect();
    out.table("hardware/gpu", "Graphics", COLUMNS, rows);
}

pub const COLUMNS: &[&str] = &[
    "GPU",
    "Name",
    "VRAM",
    "Driver",
    "Vendor",
    "PCI address",
    // The maximum: the current speed follows the power state, so it would change between snapshots.
    "Max link",
    "BIOS",
];

pub struct Sensors {
    gpus: Vec<Gpu>,
    nvml: (Option<Nvml>, Vec<Option<u32>>),
    os: os::Sensors,
}

impl Sensors {
    pub fn new() -> Self {
        let gpus = list();
        let nvml = nvml(&gpus);
        let os = os::Sensors::new(&gpus, &nvml.1);
        Self { gpus, nvml, os }
    }

    /// NVML first; the system source then fills what NVML lacks (the caller keeps the first of a repeated id).
    pub fn read(&mut self, out: &mut Vec<Reading>) {
        use ReadingKind::*;
        if let Some(lib) = &self.nvml.0 {
            for (n, (g, i)) in self.gpus.iter().zip(&self.nvml.1).enumerate() {
                let Some(d) = i.and_then(|i| lib.device_by_index(i).ok()) else {
                    continue;
                };
                let mut add = |id: String, what: &str, kind, value: f64| {
                    reading(out, id, format!("{} {what}", g.name), kind, value)
                };
                if let Ok(t) = d.temperature(TemperatureSensor::Gpu) {
                    add(
                        format!("gpu/temp/{n}"),
                        "temperature",
                        Temperature,
                        t.into(),
                    );
                }
                if let Ok(u) = d.utilization_rates() {
                    add(format!("gpu/load/{n}"), "load", Load, u.gpu.into());
                    add(
                        format!("gpu/load/{n}/memory"),
                        "memory controller load",
                        Load,
                        u.memory.into(),
                    );
                }
                if let Ok(c) = d.clock_info(NvmlClock::Graphics) {
                    add(format!("gpu/clock/{n}"), "clock", Clock, c.into());
                }
                if let Ok(c) = d.clock_info(NvmlClock::Memory) {
                    add(
                        format!("gpu/clock/{n}/memory"),
                        "memory clock",
                        Clock,
                        c.into(),
                    );
                }
                if let Ok(mw) = d.power_usage() {
                    add(
                        format!("gpu/power/{n}"),
                        "power",
                        Power,
                        f64::from(mw) / 1000.0,
                    );
                }
                if let Ok(mw) = d.enforced_power_limit() {
                    add(
                        format!("gpu/power-limit/{n}"),
                        "power limit",
                        Power,
                        f64::from(mw) / 1000.0,
                    );
                }
                for fan in 0..d.num_fans().unwrap_or(0) {
                    if let Ok(rpm) = d.fan_speed_rpm(fan) {
                        add(format!("gpu/fan/{n}/{fan}"), "fan", Fan, rpm.into());
                    } else if let Ok(percent) = d.fan_speed(fan) {
                        add(
                            format!("gpu/fan/{n}/{fan}"),
                            "fan speed",
                            Load,
                            percent.into(),
                        );
                    }
                }
            }
        }
        self.os.read(&self.gpus, out);
    }
}

#[cfg(target_os = "linux")]
mod os {
    use super::Gpu;
    use crate::linux::{channels, hex, list, pci_ids};
    use crate::sensors::reading;
    use crate::util::{pcie_link, read};
    use rig_core::{Reading, ReadingKind};
    use std::path::PathBuf;
    use std::time::Instant;

    fn sysfs(g: &Gpu) -> PathBuf {
        PathBuf::from("/sys/bus/pci/devices").join(g.address())
    }

    /// NVIDIA's, or a device whose vendor cannot be read.
    pub fn nvidia(g: &Gpu) -> bool {
        matches!(hex(sysfs(g).join("vendor")) as u16, 0x10de | 0)
    }

    pub fn describe(gpus: &mut [Gpu]) {
        let kernel = read("/proc/sys/kernel/osrelease");
        for g in gpus {
            let dir = sysfs(g);
            if let Ok(driver) = std::fs::read_link(dir.join("driver")) {
                g.driver = format!("{} (kernel {kernel})", crate::linux::file_name(&driver));
            }
            g.link = pcie_link(
                &read(dir.join("max_link_speed")),
                &read(dir.join("max_link_width")),
            );
            g.bios = read(dir.join("vbios_version"));
            // sysinfo only looks for pci.ids under /usr/share/hwdata.
            if g.model.is_empty() {
                if let Some(db) = pci_ids() {
                    let info = db.get_device_info(
                        hex(dir.join("vendor")) as u16,
                        hex(dir.join("device")) as u16,
                        0,
                        0,
                    );
                    g.model = info.device_name.unwrap_or_default().to_string();
                    g.vendor = info.vendor_name.unwrap_or(&g.vendor).to_string();
                }
            }
        }
    }

    pub struct Sensors {
        energy: Vec<Option<(u64, Instant)>>,
    }

    impl Sensors {
        pub fn new(gpus: &[Gpu], _nvml: &[Option<u32>]) -> Self {
            Self {
                energy: vec![None; gpus.len()],
            }
        }

        /// amdgpu, i915 and xe. The proprietary NVIDIA driver has none of these files.
        pub fn read(&mut self, gpus: &[Gpu], out: &mut Vec<Reading>) {
            use ReadingKind::*;
            for (n, g) in gpus.iter().enumerate() {
                let dir = sysfs(g);
                let mut add = |id: String, what: &str, kind, value: f64| {
                    reading(out, id, format!("{} {what}", g.name), kind, value)
                };
                let number = |p: PathBuf| read(p).parse::<f64>().ok();
                if let Some(v) = number(dir.join("gpu_busy_percent")) {
                    add(format!("gpu/load/{n}"), "load", Load, v);
                }
                if let Some(v) = number(dir.join("mem_busy_percent")) {
                    add(
                        format!("gpu/load/{n}/memory"),
                        "memory controller load",
                        Load,
                        v,
                    );
                }
                for hwmon in list(dir.join("hwmon")) {
                    for (prefix, i, value, label) in channels(&hwmon) {
                        match (prefix, i) {
                            ("temp", _) if label == "junction" => add(
                                format!("gpu/temp/{n}/hotspot"),
                                "hot spot",
                                Temperature,
                                value,
                            ),
                            ("temp", _) if label == "mem" => add(
                                format!("gpu/temp/{n}/memory"),
                                "memory temperature",
                                Temperature,
                                value,
                            ),
                            ("temp", _) => {
                                add(format!("gpu/temp/{n}"), "temperature", Temperature, value)
                            }
                            ("fan", _) => add(format!("gpu/fan/{n}/{}", i - 1), "fan", Fan, value),
                            ("power", _) => add(format!("gpu/power/{n}"), "power", Power, value),
                            ("freq", 1) => add(format!("gpu/clock/{n}"), "clock", Clock, value),
                            ("freq", _) => add(
                                format!("gpu/clock/{n}/memory"),
                                "memory clock",
                                Clock,
                                value,
                            ),
                            ("in", 0) => add(format!("gpu/voltage/{n}"), "voltage", Voltage, value),
                            _ => {}
                        }
                    }
                    if let Some(cap) = number(hwmon.join("power1_cap")) {
                        add(
                            format!("gpu/power-limit/{n}"),
                            "power limit",
                            Power,
                            cap / 1e6,
                        );
                    }
                    // Intel reports energy, not power.
                    if let Some(uj) = number(hwmon.join("energy1_input")).map(|v| v as u64) {
                        if let Some((last, at)) = self.energy[n] {
                            let watts =
                                uj.saturating_sub(last) as f64 / 1e6 / at.elapsed().as_secs_f64();
                            add(format!("gpu/power/{n}"), "power", Power, watts);
                        }
                        self.energy[n] = Some((uj, Instant::now()));
                    }
                }
                for card in list(dir.join("drm")) {
                    let clock = number(card.join("gt_act_freq_mhz"))
                        .or_else(|| number(card.join("device/tile0/gt0/freq0/act_freq")));
                    if let Some(mhz) = clock {
                        add(format!("gpu/clock/{n}"), "clock", Clock, mhz);
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
mod os {
    use super::{key, Gpu};
    use crate::sensors::reading;
    use crate::util::d3dkmt_mhz;
    use crate::windows::{device_link, query, text};
    use rig_core::{Reading, ReadingKind};
    use std::ffi::c_void;
    use windows::Wdk::Graphics::Direct3D::*;

    /// Windows loads no driver for the question, so NVML is always worth asking.
    pub fn nvidia(_: &Gpu) -> bool {
        true
    }

    pub fn describe(gpus: &mut Vec<Gpu>) {
        let controllers = query("root\\cimv2", "SELECT Name, DriverVersion, PNPDeviceID, AdapterCompatibility FROM Win32_VideoController")
            .unwrap_or_default();
        // Some VMs have no adapter sysinfo can see. AdapterRAM is 32 bit and wrong above 4 GB, so VRAM stays empty.
        if gpus.is_empty() {
            gpus.extend(controllers.iter().map(|c| Gpu {
                model: text(c, "Name"),
                vendor: text(c, "AdapterCompatibility"),
                driver: text(c, "DriverVersion"),
                ..Default::default()
            }));
            return;
        }
        // ponytail: joined by name, so two identical cards share the first one's driver and link. Join on the
        // devnode's bus number if that ever matters.
        for g in gpus {
            if let Some(c) = controllers.iter().find(|c| text(c, "Name") == g.model) {
                g.driver = text(c, "DriverVersion");
                g.link = device_link(&text(c, "PNPDeviceID"), true);
            }
        }
    }

    fn query_adapter<T>(
        adapter: u32,
        kind: KMTQUERYADAPTERINFOTYPE,
        data: &mut T,
        size: usize,
    ) -> bool {
        debug_assert!(size <= size_of::<T>());
        let mut q = D3DKMT_QUERYADAPTERINFO {
            hAdapter: adapter,
            Type: kind,
            pPrivateDriverData: (data as *mut T).cast::<c_void>(),
            PrivateDriverDataSize: size as u32,
        };
        // SAFETY: the driver writes at most `size` bytes into `data`, which is that large.
        unsafe { D3DKMTQueryAdapterInfo(&mut q) }.is_ok()
    }

    fn close(adapter: u32) {
        // SAFETY: closes a handle returned by D3DKMTEnumAdapters2, once.
        let _ = unsafe { D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: adapter }) };
    }

    /// (GPU index, adapter handle) for every adapter whose PCI address is in the list.
    fn adapters(gpus: &[Gpu]) -> Vec<(usize, u32)> {
        let mut e = D3DKMT_ENUMADAPTERS2 {
            NumAdapters: 0,
            pAdapters: std::ptr::null_mut(),
        };
        // SAFETY: a null array asks for the count only.
        if unsafe { D3DKMTEnumAdapters2(&mut e) }.is_err() {
            return Vec::new();
        }
        let mut info = vec![D3DKMT_ADAPTERINFO::default(); e.NumAdapters as usize];
        e.pAdapters = info.as_mut_ptr();
        // SAFETY: the array holds NumAdapters entries, and NumAdapters is updated to how many were written.
        if unsafe { D3DKMTEnumAdapters2(&mut e) }.is_err() {
            return Vec::new();
        }
        info.truncate(e.NumAdapters as usize);
        let mut found: Vec<(usize, u32)> = Vec::new();
        for a in info {
            let mut at = D3DKMT_ADAPTERADDRESS::default();
            let size = size_of_val(&at);
            let gpu = query_adapter(a.hAdapter, KMTQAITYPE_ADAPTERADDRESS, &mut at, size)
                .then(|| {
                    gpus.iter().position(|g| {
                        (g.pci.1, g.pci.2, g.pci.3)
                            == (at.BusNumber, at.DeviceNumber, at.FunctionNumber)
                    })
                })
                .flatten();
            match gpu {
                Some(n) if !found.iter().any(|f| f.0 == n) => found.push((n, a.hAdapter)),
                _ => close(a.hAdapter),
            }
        }
        found
    }

    /// The documented struct ends with 8 reserved bytes that the `windows` crate omits.
    #[repr(C)]
    #[derive(Default)]
    struct NodePerf {
        data: D3DKMT_NODE_PERFDATA,
        reserved: u64,
    }

    pub struct Sensors {
        adapters: Vec<(usize, u32)>,
        /// Only for load on GPUs NVML does not cover.
        load: Option<sysinfo::Gpus>,
    }

    // SAFETY: `sysinfo::Gpus` holds only plain data and PDH handles, and D3DKMT handles belong to the process.
    unsafe impl Send for Sensors {}

    impl Sensors {
        pub fn new(gpus: &[Gpu], nvml: &[Option<u32>]) -> Self {
            let load = nvml
                .iter()
                .any(Option::is_none)
                .then(|| sysinfo::Gpus::new_with_refreshed_list().ok())
                .flatten();
            Self {
                adapters: adapters(gpus),
                load,
            }
        }

        /// What Task Manager reads. Zero means "no sensor".
        pub fn read(&mut self, gpus: &[Gpu], out: &mut Vec<Reading>) {
            use ReadingKind::*;
            if let Some(load) = &mut self.load {
                load.refresh(false);
                for g in load.iter() {
                    let n = gpus.iter().position(|x| x.pci == key(g.pci()));
                    if let (Some(n), Some(v)) = (n, g.usage()) {
                        reading(
                            out,
                            format!("gpu/load/{n}"),
                            format!("{} load", gpus[n].name),
                            Load,
                            v.into(),
                        );
                    }
                }
            }
            for &(n, adapter) in &self.adapters {
                let name = &gpus[n].name;
                let mut add = |id: String, what: &str, kind, value: f64| {
                    if value > 0.0 {
                        reading(out, id, format!("{name} {what}"), kind, value);
                    }
                };
                let mut perf = D3DKMT_ADAPTER_PERFDATA::default();
                let size = size_of_val(&perf);
                if query_adapter(adapter, KMTQAITYPE_ADAPTERPERFDATA, &mut perf, size) {
                    add(
                        format!("gpu/temp/{n}"),
                        "temperature",
                        Temperature,
                        f64::from(perf.Temperature) / 10.0,
                    );
                    add(format!("gpu/fan/{n}/0"), "fan", Fan, perf.FanRPM.into());
                    add(
                        format!("gpu/clock/{n}/memory"),
                        "memory clock",
                        Clock,
                        d3dkmt_mhz(perf.MemoryFrequency),
                    );
                    // Tenths of a percent of the power limit, not watts.
                    add(
                        format!("gpu/power/{n}"),
                        "power (% of limit)",
                        Load,
                        f64::from(perf.Power) / 10.0,
                    );
                }
                let mut node = NodePerf::default();
                let ok = query_adapter(
                    adapter,
                    KMTQAITYPE_NODEPERFDATA,
                    &mut node,
                    size_of::<D3DKMT_NODE_PERFDATA>(),
                ) || query_adapter(
                    adapter,
                    KMTQAITYPE_NODEPERFDATA,
                    &mut node,
                    size_of::<NodePerf>(),
                );
                if ok {
                    add(
                        format!("gpu/clock/{n}"),
                        "clock",
                        Clock,
                        d3dkmt_mhz(node.data.Frequency),
                    );
                    add(
                        format!("gpu/voltage/{n}"),
                        "voltage",
                        Voltage,
                        f64::from(node.data.Voltage) / 1000.0,
                    );
                }
            }
        }
    }

    impl Drop for Sensors {
        fn drop(&mut self) {
            self.adapters.iter().for_each(|a| close(a.1));
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod os {
    use super::Gpu;
    use rig_core::Reading;

    pub fn nvidia(_: &Gpu) -> bool {
        true
    }
    pub fn describe(_: &mut Vec<Gpu>) {}
    pub struct Sensors;
    impl Sensors {
        pub fn new(_: &[Gpu], _: &[Option<u32>]) -> Self {
            Self
        }
        pub fn read(&mut self, _: &[Gpu], _: &mut Vec<Reading>) {}
    }
}
