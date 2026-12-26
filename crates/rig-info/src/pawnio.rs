//! Optional PawnIO driver (installed by the user, never by us): CPU temperature, voltage and power on Windows.
//! Only the modules' read functions are used. The decoders are pure and compiled everywhere so they can be tested.
#![cfg_attr(not(windows), allow(dead_code))]

/// Input buffer of an execute call: the function name in 32 zero-padded bytes, then u64 arguments.
pub fn execute_input(function: &str, args: &[u64]) -> Vec<u8> {
    let mut buffer = vec![0u8; 32];
    let n = function.len().min(31);
    buffer[..n].copy_from_slice(&function.as_bytes()[..n]);
    buffer.extend(args.iter().flat_map(|a| a.to_le_bytes()));
    buffer
}

/// TjMax from MSR 0x1A2.
pub fn intel_tjmax(msr: u64) -> u64 {
    match (msr >> 16) & 0xFF {
        0 => 100,
        t => t,
    }
}

/// MSR 0x1B1 (package) or 0x19C (core): degrees below TjMax, if the reading is valid.
pub fn intel_temp(status: u64, tjmax: u64) -> Option<f64> {
    (status & (1 << 31) != 0).then_some(tjmax as f64 - ((status >> 16) & 0x7F) as f64)
}

/// MSR 0x198.
pub fn intel_volts(msr: u64) -> f64 {
    ((msr >> 32) & 0xFFFF) as f64 / 8192.0
}

/// SMN 0x59800.
pub fn amd_tctl(reg: u32) -> f64 {
    f64::from(reg >> 21) * 0.125 - if reg & (1 << 19) != 0 { 49.0 } else { 0.0 }
}

/// One CCD temperature register, if it is valid.
pub fn amd_ccd(reg: u32) -> Option<f64> {
    (reg & (1 << 11) != 0).then(|| f64::from(reg & 0x7FF) * 0.125 - 49.0)
}

/// SMN address of the first CCD temperature, for the models where it is known.
pub fn amd_ccd_base(family: u32, model: u32) -> Option<u32> {
    match (family, model) {
        (0x17, 0x30..=0x3F | 0x60..=0x7F) | (0x19, 0x00..=0x0F | 0x20..=0x2F | 0x50..=0x5F) => {
            Some(0x59954)
        }
        (0x19, 0x60..=0x7F) | (0x1A, 0x20..=0x4F) => Some(0x59B08),
        _ => None,
    }
}

/// Older parts report Tctl with an offset for fan control.
pub fn amd_tctl_offset(name: &str) -> f64 {
    let has = |part: &str| name.contains(part);
    if has("1600X") || has("1700X") || has("1800X") {
        20.0
    } else if has("2700X") {
        10.0
    } else if has("Threadripper 19") || has("Threadripper 29") {
        27.0
    } else {
        0.0
    }
}

/// MSR 0xC0010293, SVI2 parts only.
pub fn svi2_volts(msr: u64) -> f64 {
    1.55 - 0.00625 * ((msr >> 14) & 0xFF) as f64
}

/// Energy unit MSR (Intel 0x606, AMD 0xC0010299).
pub fn rapl_joules(unit: u64) -> f64 {
    0.5f64.powi(((unit >> 8) & 0x1F) as i32)
}

/// The energy counter is 32 bits and wraps.
pub fn rapl_delta(previous: u32, now: u32) -> u32 {
    now.wrapping_sub(previous)
}

#[cfg(windows)]
pub use driver::Reader;

/// PawnIO modules exist for x86-64 processors only.
#[cfg(all(windows, not(target_arch = "x86_64")))]
mod driver {
    pub struct Reader;

    impl Reader {
        pub fn open() -> Result<Self, String> {
            Err("No sensor support for this processor".into())
        }
        pub fn read(&mut self, _: &mut Vec<rig_core::Reading>) {}
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
mod driver {
    use super::*;
    use crate::common::{cpu_family_model, cpu_name};
    use crate::sensors::reading;
    use crate::windows::{Handle, Key};
    use rig_core::{Reading, ReadingKind};
    use std::time::Instant;
    use windows::core::w;
    use windows::Win32::Foundation::{
        ERROR_ACCESS_DENIED, GENERIC_READ, GENERIC_WRITE, WAIT_ABANDONED, WAIT_OBJECT_0,
    };
    use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY};
    use windows::Win32::System::Threading::{
        CreateMutexW, GetCurrentThread, ReleaseMutex, SetThreadAffinityMask, WaitForSingleObject,
    };

    // LGPL-2.1, see assets/pawnio/README.
    const INTEL: &[u8] = include_bytes!("../assets/pawnio/IntelMSR.bin");
    const AMD: &[u8] = include_bytes!("../assets/pawnio/AMDFamily17.bin");

    fn installed_version() -> Option<String> {
        let path = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\PawnIO";
        let key = Key::open(HKEY_LOCAL_MACHINE, path, KEY_WOW64_64KEY)?;
        Some(key.string("DisplayVersion"))
    }

    /// One loaded module on its own device handle.
    struct Module(Handle);

    impl Module {
        fn load(blob: &[u8]) -> windows::core::Result<Self> {
            let handle = Handle::open(
                "\\\\?\\GLOBALROOT\\Device\\PawnIO",
                GENERIC_READ.0 | GENERIC_WRITE.0,
            )?;
            handle.ioctl(0xA1B2_2084, blob, &mut [])?;
            Ok(Self(handle))
        }

        fn call(&self, function: &str, arg: u32) -> Option<u64> {
            let mut out = [0u8; 8];
            let n = self
                .0
                .ioctl(
                    0xA1B2_2104,
                    &execute_input(function, &[arg.into()]),
                    &mut out,
                )
                .ok()?;
            (n == 8).then(|| u64::from_le_bytes(out))
        }

        fn msr(&self, register: u32) -> Option<u64> {
            self.call("ioctl_read_msr", register)
        }
    }

    enum Cpu {
        Intel {
            tjmax: u64,
        },
        Amd {
            family: u32,
            model: u32,
            offset: f64,
            pci_lock: Handle,
        },
    }

    pub struct Reader {
        module: Module,
        cpu: Cpu,
        energy: Option<(u32, Instant)>,
    }

    impl Reader {
        /// The error says what is missing, for `system/access`.
        pub fn open() -> Result<Self, String> {
            installed_version().ok_or("PawnIO driver not installed")?;
            let vendor = raw_cpuid::CpuId::new()
                .get_vendor_info()
                .map(|v| v.as_str().to_string())
                .unwrap_or_default();
            let load = |blob| {
                Module::load(blob).map_err(|e| match e.code() == ERROR_ACCESS_DENIED.to_hresult() {
                    true => "The PawnIO driver is only open to administrators".to_string(),
                    false => e.message(),
                })
            };
            let (family, model) = cpu_family_model();
            let (module, cpu) = match vendor.as_str() {
                "GenuineIntel" => {
                    let module = load(INTEL)?;
                    let tjmax = intel_tjmax(module.msr(0x1A2).unwrap_or(0));
                    (module, Cpu::Intel { tjmax })
                }
                "AuthenticAMD" if (0x17..=0x1A).contains(&family) => {
                    let module = load(AMD)?;
                    // The name other monitoring tools use to share the PCI config space.
                    // SAFETY: a named mutex with default security; the handle is owned by `Handle`.
                    let lock = unsafe { CreateMutexW(None, false, w!("Global\\Access_PCI")) }
                        .map_err(|e| e.message())?;
                    let offset = amd_tctl_offset(&cpu_name());
                    (
                        module,
                        Cpu::Amd {
                            family,
                            model,
                            offset,
                            pci_lock: Handle::from_raw(lock),
                        },
                    )
                }
                _ => return Err("No sensor support for this processor".into()),
            };
            let mut reader = Self {
                module,
                cpu,
                energy: None,
            };
            reader.power();
            Ok(reader)
        }

        /// Watts since the previous call.
        fn power(&mut self) -> Option<f64> {
            let (unit, counter) = match self.cpu {
                Cpu::Intel { .. } => (0x606, 0x611),
                Cpu::Amd { .. } => (0xC001_0299, 0xC001_029B),
            };
            let joules = rapl_joules(self.module.msr(unit)?);
            let now = (self.module.msr(counter)? as u32, Instant::now());
            let previous = self.energy.replace(now)?;
            let seconds = now.1.duration_since(previous.1).as_secs_f64();
            (seconds > 0.05).then(|| f64::from(rapl_delta(previous.0, now.0)) * joules / seconds)
        }

        pub fn read(&mut self, out: &mut Vec<Reading>) {
            use ReadingKind::{Power, Temperature, Voltage};
            if let Some(watts) = self.power() {
                reading(out, "cpu/power/package", "CPU package power", Power, watts);
            }
            let module = &self.module;
            match &self.cpu {
                Cpu::Intel { tjmax } => {
                    if let Some(t) = module.msr(0x1B1).and_then(|s| intel_temp(s, *tjmax)) {
                        reading(
                            out,
                            "cpu/temp/package",
                            "CPU package temperature",
                            Temperature,
                            t,
                        );
                    }
                    if let Some(v) = module.msr(0x198).map(intel_volts).filter(|v| *v > 0.0) {
                        reading(out, "cpu/voltage/core", "CPU core voltage", Voltage, v);
                    }
                    for (core, t) in core_temps(module, *tjmax).into_iter().enumerate() {
                        reading(
                            out,
                            format!("cpu/temp/core{core}"),
                            format!("CPU core {core} temperature"),
                            Temperature,
                            t,
                        );
                    }
                }
                Cpu::Amd {
                    family,
                    model,
                    offset,
                    pci_lock,
                } => {
                    // Parts after SVI2 encode the voltage differently.
                    if *family == 0x17 || (*family == 0x19 && *model < 0x60) {
                        if let Some(v) =
                            module.msr(0xC001_0293).map(svi2_volts).filter(|v| *v > 0.0)
                        {
                            reading(out, "cpu/voltage/core", "CPU core voltage", Voltage, v);
                        }
                    }
                    // SMN reads are an index/data pair: skip this poll if someone else holds the lock.
                    // SAFETY: waits on the mutex handle we own, with a timeout.
                    let wait = unsafe { WaitForSingleObject(pci_lock.raw(), 100) };
                    if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
                        return;
                    }
                    let smn =
                        |address: u32| module.call("ioctl_read_smn", address).map(|v| v as u32);
                    if let Some(t) = smn(0x59800).filter(|r| *r != 0) {
                        reading(
                            out,
                            "cpu/temp/package",
                            "CPU package temperature (Tctl)",
                            Temperature,
                            amd_tctl(t) - offset,
                        );
                    }
                    if let Some(base) = amd_ccd_base(*family, *model) {
                        for i in 0..8 {
                            if let Some(t) = smn(base + i * 4).and_then(amd_ccd) {
                                let n = i + 1;
                                reading(
                                    out,
                                    format!("cpu/temp/ccd{n}"),
                                    format!("CPU CCD{n} temperature"),
                                    Temperature,
                                    t,
                                );
                            }
                        }
                    }
                    // SAFETY: releases the mutex this thread acquired above.
                    let _ = unsafe { ReleaseMutex(pci_lock.raw()) };
                }
            }
        }
    }

    /// Reads MSR 0x19C on each physical core by pinning this thread to it.
    fn core_temps(module: &Module, tjmax: u64) -> Vec<f64> {
        // ponytail: one processor group, so the first 64 logical CPUs. Use SetThreadGroupAffinity beyond that.
        let cpus = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(64);
        let (mut cores, mut temps) = (Vec::new(), Vec::new());
        // SAFETY: the pseudo handle of the current thread is always valid.
        let thread = unsafe { GetCurrentThread() };
        let mut original = 0;
        for cpu in 0..cpus {
            // SAFETY: only changes the affinity of this thread; restored below.
            let previous = unsafe { SetThreadAffinityMask(thread, 1 << cpu) };
            if previous == 0 {
                continue;
            }
            if original == 0 {
                original = previous;
            }
            // Hyper-threads of one core share the x2APIC id above the SMT bits.
            let core = raw_cpuid::CpuId::new()
                .get_extended_topology_info()
                .and_then(|mut levels| levels.next())
                .map_or(cpu as u32, |l| {
                    l.x2apic_id() >> l.shift_right_for_next_apic_id()
                });
            if !cores.contains(&core) {
                cores.push(core);
                if let Some(t) = module.msr(0x19C).and_then(|s| intel_temp(s, tjmax)) {
                    temps.push(t);
                }
            }
        }
        if original != 0 {
            // SAFETY: restores the mask returned by the first call.
            unsafe { SetThreadAffinityMask(thread, original) };
        }
        temps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intel() {
        assert_eq!(intel_tjmax(0), 100);
        assert_eq!(intel_tjmax(105 << 16), 105);
        assert_eq!(intel_temp((1 << 31) | (35 << 16), 100), Some(65.0));
        assert_eq!(intel_temp(35 << 16, 100), None);
        assert_eq!(intel_volts(8192u64 << 32), 1.0);
    }

    #[test]
    fn amd() {
        assert_eq!(amd_tctl(520 << 21), 65.0);
        assert_eq!(amd_tctl((912 << 21) | (1 << 19)), 65.0);
        assert_eq!(amd_ccd((1 << 11) | 912), Some(65.0));
        assert_eq!(amd_ccd(912), None);
        assert_eq!(amd_ccd_base(0x19, 0x61), Some(0x59B08));
        assert_eq!(amd_ccd_base(0x17, 0x71), Some(0x59954));
        assert_eq!(amd_ccd_base(0x17, 0x01), None);
        assert_eq!(
            amd_tctl_offset("AMD Ryzen 7 2700X Eight-Core Processor"),
            10.0
        );
        assert!((svi2_volts(88 << 14) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn energy_and_buffer() {
        assert_eq!(rapl_joules(16 << 8), 1.0 / 65536.0);
        assert_eq!(rapl_delta(u32::MAX - 9, 10), 20);
        let b = execute_input("ioctl_read_msr", &[0x1A2]);
        assert_eq!(b.len(), 40);
        assert_eq!(&b[..15], b"ioctl_read_msr\0");
        assert_eq!(&b[32..], &0x1A2u64.to_le_bytes());
    }
}
