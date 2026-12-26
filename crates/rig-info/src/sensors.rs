//! Body of [`crate::Sensors`].
use crate::{drives, gpu};
use rig_core::{Reading, ReadingKind};
use std::collections::HashSet;
use std::time::{Duration, Instant};
use sysinfo::{CpuRefreshKind, Disks, System};

/// Appends a reading; NaN and infinity are dropped.
pub fn reading(
    out: &mut Vec<Reading>,
    id: impl Into<String>,
    label: impl Into<String>,
    kind: ReadingKind,
    value: f64,
) {
    if value.is_finite() {
        out.push(Reading {
            id: id.into(),
            label: label.into(),
            kind,
            value,
        });
    }
}

pub struct Inner {
    started: Instant,
    system: Option<System>,
    gpu: gpu::Sensors,
    drives: drives::Temps,
    disks: Option<Disks>,
    volumes: (Option<Instant>, Vec<Reading>),
    battery: Option<starship_battery::Manager>,
    #[cfg(target_os = "linux")]
    rapl: crate::linux::Rapl,
    #[cfg(windows)]
    windows: crate::windows::Sensors,
}

impl Inner {
    pub fn new() -> Self {
        let mut system = System::new().ok();
        if let Some(s) = &mut system {
            s.refresh_cpu_specifics(CpuRefreshKind::everything());
        }
        Self {
            system,
            gpu: gpu::Sensors::new(),
            drives: drives::Temps::new(),
            disks: Disks::new_with_refreshed_list().ok(),
            volumes: (None, Vec::new()),
            battery: starship_battery::Manager::new().ok(),
            #[cfg(target_os = "linux")]
            rapl: crate::linux::Rapl::new(std::path::Path::new("/")),
            #[cfg(windows)]
            windows: crate::windows::Sensors::new(),
            // Last: rates are measured from here.
            started: Instant::now(),
        }
    }

    pub fn read(&mut self) -> Vec<Reading> {
        use ReadingKind::*;
        let mut out = Vec::new();
        if let Some(s) = &mut self.system {
            if self.started.elapsed() >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
                s.refresh_cpu_usage();
                reading(
                    &mut out,
                    "cpu/load/total",
                    "CPU load",
                    Load,
                    s.global_cpu_usage().into(),
                );
                for (n, c) in s.cpus().iter().enumerate() {
                    reading(
                        &mut out,
                        format!("cpu/load/{n}"),
                        format!("CPU thread {n} load"),
                        Load,
                        c.usage().into(),
                    );
                }
            }
            // On Windows the clock comes from PDH, which sees boost.
            if cfg!(not(windows)) {
                s.refresh_cpu_frequency();
                for (n, c) in s.cpus().iter().enumerate().filter(|c| c.1.frequency() > 0) {
                    reading(
                        &mut out,
                        format!("cpu/clock/{n}"),
                        format!("CPU thread {n} clock"),
                        Clock,
                        c.frequency() as f64,
                    );
                }
            }
            s.refresh_memory();
            if s.total_memory() > 0 {
                let percent = s.used_memory() as f64 * 100.0 / s.total_memory() as f64;
                reading(&mut out, "memory/load", "Memory load", Load, percent);
            }
        }
        #[cfg(target_os = "linux")]
        {
            crate::linux::hwmon(std::path::Path::new("/"), &mut out);
            if !out.iter().any(|r| r.id.starts_with("cpu/temp/")) {
                crate::linux::thermal_zones(&mut out);
            }
            self.rapl.read(&mut out);
        }
        #[cfg(windows)]
        self.windows.read(&mut out);
        self.gpu.read(&mut out);
        self.drives.read(&mut out);
        self.volumes(&mut out);
        self.batteries(&mut out);
        let mut seen = HashSet::new();
        out.retain(|r| seen.insert(r.id.clone()));
        out
    }

    /// Volume use, refreshed every 30 s.
    fn volumes(&mut self, out: &mut Vec<Reading>) {
        let Some(disks) = &mut self.disks else { return };
        let (last, cached) = &mut self.volumes;
        if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
            if last.is_some() {
                disks.refresh(true);
            }
            *last = Some(Instant::now());
            cached.clear();
            for d in crate::common::real_volumes(disks) {
                let mount = d.mount_point().display().to_string();
                let percent = d.total_space().saturating_sub(d.available_space()) as f64 * 100.0
                    / d.total_space() as f64;
                reading(
                    cached,
                    format!("volume/used/{mount}"),
                    format!("{mount} used"),
                    ReadingKind::Load,
                    percent,
                );
            }
        }
        out.extend(cached.iter().cloned());
    }

    fn batteries(&mut self, out: &mut Vec<Reading>) {
        use starship_battery::units::{electric_potential::volt, power::watt, ratio::percent};
        let Some(Ok(batteries)) = self.battery.as_ref().map(|m| m.batteries()) else {
            return;
        };
        for (n, b) in batteries.flatten().enumerate() {
            let fields = [
                (
                    "load",
                    "charge",
                    ReadingKind::Load,
                    b.state_of_charge().get::<percent>(),
                ),
                (
                    "power",
                    "power",
                    ReadingKind::Power,
                    b.energy_rate().get::<watt>(),
                ),
                (
                    "voltage",
                    "voltage",
                    ReadingKind::Voltage,
                    b.voltage().get::<volt>(),
                ),
            ];
            for (id, what, kind, value) in fields {
                reading(
                    out,
                    format!("battery/{id}/{n}"),
                    format!("Battery {n} {what}"),
                    kind,
                    value.into(),
                );
            }
        }
    }
}
