//! Benchmarks, stress tests and read-only surface scan.
mod cpu;
mod disk;
mod gpu;
mod mem;
mod run;
mod stress;
mod sys;

pub use disk::surface_scan;
pub use stress::Stress;

use rig_core::BenchResult;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Cpu,
    Fpu,
    Memory,
    Disk,
    Gpu,
}

#[derive(Debug, Clone, Copy)]
pub struct Bench {
    pub id: &'static str,
    pub name: &'static str,
    pub group: Group,
    pub unit: &'static str,
    pub higher_is_better: bool,
}

/// A rendered GPU frame for on-screen preview, RGBA8.
#[derive(Debug, Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Frame rate at the moment of this frame.
    pub fps: f64,
}

/// The renderer drops its latest frame here a few times a second; the GUI takes it.
pub type Preview = Arc<Mutex<Option<Frame>>>;

/// Names of usable GPU adapters; the index is what `gpu_adapter` refers to.
pub fn gpu_adapters() -> Vec<String> {
    gpu::adapters()
}

#[derive(Debug, Clone)]
pub struct Options {
    /// Target run time of one benchmark.
    pub seconds: f64,
    /// 0 = all logical processors.
    pub threads: usize,
    pub memory_mib: usize,
    /// Disk tests create their own temporary file here and remove it afterwards.
    pub disk_dir: PathBuf,
    pub disk_mib: u64,
    /// None = the fastest adapter.
    pub gpu_adapter: Option<usize>,
    pub preview: Option<Preview>,
    /// Raw drive for the read-only drive-* tests: \\.\PhysicalDrive0, /dev/sda.
    pub drive: Option<PathBuf>,
    /// Render resolution. Only 1920x1080 scores are comparable.
    pub gpu_size: (u32, u32),
}

impl Default for Options {
    fn default() -> Self {
        Self {
            seconds: 3.0,
            threads: 0,
            memory_mib: 256,
            disk_dir: std::env::temp_dir(),
            disk_mib: 1024,
            gpu_adapter: None,
            preview: None,
            drive: None,
            gpu_size: (1920, 1080),
        }
    }
}

const fn bench(id: &'static str, name: &'static str, group: Group, unit: &'static str) -> Bench {
    Bench {
        id,
        name,
        group,
        unit,
        higher_is_better: true,
    }
}

pub fn list() -> Vec<Bench> {
    [cpu::BENCHES, mem::BENCHES, disk::BENCHES, gpu::BENCHES].concat()
}

/// What a CPU, memory or disk benchmark measured: value, device, detail.
type Measured = Result<(f64, String, String), String>;

/// Runs one benchmark on the calling thread (and threads of its own) until done or cancelled.
pub fn run(id: &str, options: &Options, cancel: &AtomicBool) -> Result<BenchResult, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    if !(options.seconds > 0.0 && options.seconds <= 3600.0) {
        return Err("seconds must be above 0 and at most 3600".into());
    }
    if id.starts_with("gpu-") || id.starts_with("render-") {
        return gpu::run(id, options, cancel);
    }
    let bench = list()
        .into_iter()
        .find(|b| b.id == id)
        .ok_or_else(|| format!("unknown benchmark: {id}"))?;
    let (value, device, detail) = match bench.group {
        Group::Cpu | Group::Fpu => cpu::run(id, options, cancel),
        Group::Memory => mem::run(id, options, cancel),
        Group::Disk => disk::run(id, options, cancel),
        Group::Gpu => return gpu::run(id, options, cancel),
    }?;
    Ok(BenchResult {
        id: bench.id.into(),
        name: bench.name.into(),
        value,
        unit: bench.unit.into(),
        higher_is_better: bench.higher_is_better,
        device,
        detail,
    })
}

#[derive(Debug, Clone, Default)]
pub struct StressConfig {
    pub cpu: bool,
    pub fpu: bool,
    pub cache: bool,
    /// 0 = memory stress off.
    pub memory_mib: usize,
    /// None = disk stress off. A temporary file is created here.
    pub disk_dir: Option<PathBuf>,
    pub disk_mib: u64,
    /// Continuous 3D rendering with artifact checking.
    pub gpu: bool,
    pub gpu_adapter: Option<usize>,
    pub preview: Option<Preview>,
    /// A render-* benchmark id; None = "render-fur".
    pub gpu_scene: Option<String>,
    /// (0, 0) means 1920x1080.
    pub gpu_size: (u32, u32),
    /// Video memory test, only with `gpu`. 0 = off.
    pub vram_mib: usize,
    pub threads: usize,
    pub duration: Option<Duration>,
}

#[derive(Debug, Clone, Default)]
pub struct StressStatus {
    pub elapsed: Duration,
    pub running: bool,
    /// Data verification failures. Anything above 0 means unstable hardware.
    pub errors: u64,
    /// Set while the GPU is being rendered on.
    pub gpu_fps: Option<f64>,
    /// The GPU part of `errors`: artifacts, wrong results, video memory, driver reset.
    pub gpu_errors: u64,
    /// Completed and verified work units.
    pub passes: u64,
    /// A requested test ended early for a reason that is not a hardware fault.
    /// A run passed only if `errors == 0 && !incomplete && passes > 0`.
    pub incomplete: bool,
    pub log: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ScanProgress {
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub mib_per_s: f64,
    /// Byte offsets of blocks that could not be read.
    pub bad_offsets: Vec<u64>,
}

#[cfg(test)]
mod tests;
