//! GPU compute and render benchmarks and the GPU part of the stress test.
//! This file (and scenes*) belongs to the GPU executor; the rest of the crate only calls what is declared here.

#[path = "scenes.rs"]
mod scenes;

use crate::{Bench, Group, Options, StressConfig};
use rig_core::BenchResult;
use std::any::Any;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const BACKENDS: wgpu::Backends = wgpu::Backends::VULKAN.union(wgpu::Backends::DX12);
/// Longer than this for one piece of work means the GPU hangs.
const TIMEOUT: Duration = Duration::from_secs(10);
/// Buffer size of the memory read and copy benchmarks, and of upload and download.
const MEMORY_BYTES: u64 = 256 << 20;
const BUS_BYTES: u64 = 64 << 20;
/// Largest channel difference (of 255) that is not an artifact. Real hardware may need tuning.
const TOLERANCE: u8 = 8;
const REFERENCES: usize = 16;
const VRAM_CHUNK: u64 = 128 << 20;

const fn entry(id: &'static str, name: &'static str, unit: &'static str) -> Bench {
    Bench {
        id,
        name,
        group: Group::Gpu,
        unit,
        higher_is_better: true,
    }
}

/// Every gpu-* and render-* benchmark.
pub(crate) const BENCHES: &[Bench] = &[
    entry("gpu-fp32", "GPU FP32 compute", "TFLOPS"),
    entry("gpu-fp64", "GPU FP64 compute", "TFLOPS"),
    entry("gpu-int32", "GPU INT32 compute", "TIOPS"),
    entry("gpu-int64", "GPU INT64 compute", "TIOPS"),
    entry("gpu-mem-read", "GPU memory read", "GB/s"),
    entry("gpu-mem-copy", "GPU memory copy", "GB/s"),
    entry("gpu-upload", "GPU upload", "GB/s"),
    entry("gpu-download", "GPU download", "GB/s"),
    entry("render-fur", "Render: fur", "fps"),
    entry("render-fractal", "Render: fractal", "fps"),
    entry("render-geometry", "Render: geometry", "fps"),
    entry("render-fill", "Render: fill rate", "fps"),
];

fn software_allowed() -> bool {
    std::env::var_os("RIGSCOPE_SOFTWARE_GPU").is_some_and(|v| v == "1")
}

/// What the driver listed, kept with its instance for the whole run. Every new instance makes
/// the Vulkan loader load and question each installed driver again, which a benchmark run
/// used to do once per test (seen: 194 kernel module requests for the 12 GPU benchmarks on a
/// PC with an NVIDIA driver and no NVIDIA card).
static LISTED: Mutex<Option<Vec<wgpu::Adapter>>> = Mutex::new(None);

/// After a lost device or a driver crash the list may be stale: ask again next time.
fn forget_adapters() {
    *lock(&LISTED) = None;
}

/// Usable adapters, fastest kind first. A driver that panics counts as no GPU.
fn enumerate() -> Vec<wgpu::Adapter> {
    let mut listed = lock(&LISTED);
    if listed.is_none() {
        *listed = catch_unwind(|| {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: BACKENDS,
                // No object labels: the Vulkan loader can segfault naming one while another
                // instance comes or goes. Only debug builds ask for them (seen in CI tests).
                flags: wgpu::InstanceFlags::from_build_config()
                    .difference(wgpu::InstanceFlags::DEBUG),
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });
            pollster::block_on(instance.enumerate_adapters(BACKENDS))
        })
        .ok()
        // Nothing found is not kept: a driver may appear later.
        .filter(|all| !all.is_empty());
    }
    let mut all = listed.clone().unwrap_or_default();
    drop(listed);
    let vulkan: Vec<(u32, u32)> = all
        .iter()
        .map(|a| a.get_info())
        .filter(|i| i.backend == wgpu::Backend::Vulkan)
        .map(|i| (i.vendor, i.device))
        .collect();
    all.retain(|a| {
        let i = a.get_info();
        // DX12 here means the old FXC shader compiler: only use it when there is no Vulkan driver.
        let duplicate = i.backend == wgpu::Backend::Dx12 && vulkan.contains(&(i.vendor, i.device));
        !duplicate && (i.device_type != wgpu::DeviceType::Cpu || software_allowed())
    });
    all.sort_by_key(|a| match a.get_info().device_type {
        wgpu::DeviceType::DiscreteGpu => 0,
        wgpu::DeviceType::IntegratedGpu => 1,
        wgpu::DeviceType::VirtualGpu => 2,
        wgpu::DeviceType::Other => 3,
        wgpu::DeviceType::Cpu => 4,
    });
    all
}

pub(crate) fn adapters() -> Vec<String> {
    enumerate().iter().map(|a| a.get_info().name).collect()
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn panic_text(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("unknown panic")
}

/// An open device. wgpu reports errors through callbacks, so `check` is called after all work.
struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
    backend: wgpu::Backend,
    failure: Arc<Mutex<Option<String>>>,
    /// The driver dropped the device or stopped answering: a hardware or driver fault.
    lost: Arc<AtomicBool>,
}

impl Gpu {
    fn open(index: Option<usize>) -> Result<Self, String> {
        let mut all = enumerate();
        if all.is_empty() {
            return Err("no usable GPU found".into());
        }
        let index = index.unwrap_or(0);
        if index >= all.len() {
            return Err(format!(
                "GPU adapter {index} not found, there are {}",
                all.len()
            ));
        }
        catch_unwind(AssertUnwindSafe(|| {
            Self::from_adapter(&all.swap_remove(index))
        }))
        .unwrap_or_else(|p| Err(format!("GPU driver crashed: {}", panic_text(&*p))))
    }

    fn from_adapter(adapter: &wgpu::Adapter) -> Result<Self, String> {
        let info = adapter.get_info();
        let wanted = wgpu::Features::SHADER_F64
            | wgpu::Features::SHADER_INT64
            | wgpu::Features::MAPPABLE_PRIMARY_BUFFERS;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: adapter.features() & wanted,
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .map_err(|e| {
            // The kept list may be stale, for example after a driver update.
            forget_adapters();
            format!("cannot open {}: {e}", info.name)
        })?;
        let failure = Arc::new(Mutex::new(None));
        let lost = Arc::new(AtomicBool::new(false));
        let slot = failure.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            lock(&slot).get_or_insert_with(|| e.to_string());
        }));
        let (slot, flag) = (failure.clone(), lost.clone());
        device.set_device_lost_callback(move |reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                flag.store(true, Ordering::Relaxed);
                lock(&slot).get_or_insert_with(|| format!("device lost: {message}"));
            }
        });
        Ok(Self {
            device,
            queue,
            name: info.name,
            backend: info.backend,
            failure,
            lost,
        })
    }

    fn backend_name(&self) -> &'static str {
        match self.backend {
            wgpu::Backend::Vulkan => "Vulkan",
            wgpu::Backend::Dx12 => "Direct3D 12",
            _ => "other backend",
        }
    }

    fn check(&self) -> Result<(), String> {
        match &*lock(&self.failure) {
            Some(failure) => Err(failure.clone()),
            None => Ok(()),
        }
    }

    fn encoder(&self) -> wgpu::CommandEncoder {
        self.device.create_command_encoder(&Default::default())
    }

    fn submit(&self, encoder: wgpu::CommandEncoder) -> wgpu::SubmissionIndex {
        self.queue.submit([encoder.finish()])
    }

    /// Waits for one submission, or for all of them with None.
    fn poll(&self, submission_index: Option<wgpu::SubmissionIndex>) -> Result<(), String> {
        if let Err(e) = self.device.poll(wgpu::PollType::Wait {
            submission_index,
            timeout: Some(TIMEOUT),
        }) {
            self.lost.store(true, Ordering::Relaxed);
            return Err(format!("the GPU did not answer: {e}"));
        }
        self.check()
    }

    fn wait(&self, index: wgpu::SubmissionIndex) -> Result<(), String> {
        self.poll(Some(index))
    }

    fn run(&self, encode: impl FnOnce(&mut wgpu::CommandEncoder)) -> Result<(), String> {
        let mut encoder = self.encoder();
        encode(&mut encoder);
        let index = self.submit(encoder);
        self.wait(index)
    }

    /// Contents of a MAP_READ buffer once the submission that wrote it (`after`) is done.
    fn read(
        &self,
        buffer: &wgpu::Buffer,
        after: Option<wgpu::SubmissionIndex>,
    ) -> Result<Vec<u8>, String> {
        let (send, receive) = mpsc::channel();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        self.poll(after)?;
        let mapped = match receive.try_recv() {
            Ok(result) => result,
            Err(_) => {
                self.poll(None)?;
                receive
                    .try_recv()
                    .map_err(|_| "a GPU buffer was not mapped".to_string())?
            }
        };
        mapped.map_err(|e| e.to_string())?;
        let data = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| format!("{e:?}"))?
            .to_vec();
        buffer.unmap();
        Ok(data)
    }

    fn buffer(&self, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    }

    /// Binding numbers are the positions in `resources`.
    fn bind(
        &self,
        layout: &wgpu::BindGroupLayout,
        resources: &[wgpu::BindingResource],
    ) -> wgpu::BindGroup {
        let entries: Vec<_> = resources
            .iter()
            .enumerate()
            .map(|(i, r)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: r.clone(),
            })
            .collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &entries,
        })
    }

    fn kernel(&self, source: &str, constants: &[(&str, f64)]) -> wgpu::ComputePipeline {
        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: None,
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
        self.device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: None,
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants,
                    ..Default::default()
                },
                cache: None,
            })
    }
}

fn dispatch(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::ComputePipeline,
    bind: &wgpu::BindGroup,
    groups: (u32, u32),
) {
    let mut pass = encoder.begin_compute_pass(&Default::default());
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind, &[]);
    pass.dispatch_workgroups(groups.0, groups.1, 1);
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytemuck::pod_collect_to_vec(bytes)
}

/// Video memory buffers that are filled with a position dependent pattern and checked.
struct Vram {
    pipeline: wgpu::ComputePipeline,
    params: wgpu::Buffer,
    found: wgpu::Buffer,
    readback: wgpu::Buffer,
    chunks: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
}

impl Vram {
    fn new(gpu: &Gpu) -> Self {
        use wgpu::BufferUsages as U;
        Self {
            pipeline: gpu.kernel(include_str!("scenes/vram.wgsl"), &[]),
            params: gpu.buffer(16, U::UNIFORM | U::COPY_DST),
            found: gpu.buffer(8, U::STORAGE | U::COPY_DST | U::COPY_SRC),
            readback: gpu.buffer(8, U::MAP_READ | U::COPY_DST),
            chunks: Vec::new(),
        }
    }

    /// Adds a buffer of `bytes` (a multiple of 16). False when the video memory is used up.
    fn add(&mut self, gpu: &Gpu, bytes: u64) -> bool {
        let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let buffer = gpu.buffer(
            bytes,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
        );
        if pollster::block_on(scope.pop()).is_some() {
            return false;
        }
        let resources = [
            self.params.as_entire_binding(),
            self.found.as_entire_binding(),
        ];
        let [params, found] = resources;
        let bind = gpu.bind(
            &self.pipeline.get_bind_group_layout(0),
            &[buffer.as_entire_binding(), params, found],
        );
        self.chunks.push((buffer, bind));
        true
    }

    /// Fills chunk `i`, or with `check` returns (wrong words, index of the first one).
    fn run(
        &self,
        gpu: &Gpu,
        i: usize,
        seed: u32,
        invert: bool,
        check: bool,
    ) -> Result<(u32, u32), String> {
        let (buffer, bind) = &self.chunks[i];
        let invert = if invert { u32::MAX } else { 0 };
        gpu.queue.write_buffer(
            &self.params,
            0,
            bytemuck::cast_slice(&[seed, invert, u32::from(check), 0]),
        );
        gpu.queue
            .write_buffer(&self.found, 0, bytemuck::cast_slice(&[0, u32::MAX]));
        gpu.run(|encoder| {
            // At most 128 MiB per chunk, so one row of workgroups is enough.
            dispatch(
                encoder,
                &self.pipeline,
                bind,
                (buffer.size().div_ceil(16 * 256) as u32, 1),
            );
            encoder.copy_buffer_to_buffer(&self.found, 0, &self.readback, 0, 8);
        })?;
        if !check {
            return Ok((0, u32::MAX));
        }
        let found = words(&gpu.read(&self.readback, None)?);
        Ok((found[0], found[1]))
    }
}

/// Must match hash.wgsl.
const HASH_ITEMS: u32 = 65536;

/// The first `items` results of the integer hash kernel, computed on the CPU.
fn hash_reference(items: u32) -> Vec<u32> {
    const LANES: usize = 8;
    let mut out = Vec::with_capacity(items as usize);
    // Independent lanes, so the CPU can work on several at once.
    for first in (0..items).step_by(LANES) {
        let mut x: [u32; LANES] = std::array::from_fn(|l| first + l as u32 + 1);
        let mut y = [0x9E37_79B9u32; LANES];
        for _ in 0..4096 {
            for (x, y) in x.iter_mut().zip(&mut y) {
                *x = x.wrapping_mul(*y).wrapping_add(0x85EB_CA6B);
                *y = (*y ^ (*x >> 15)).wrapping_mul(0xC2B2_AE35);
            }
        }
        out.extend(x.iter().zip(&y).map(|(x, y)| x ^ y));
    }
    out.truncate(items as usize);
    out
}

struct Hash {
    pipeline: wgpu::ComputePipeline,
    bind: wgpu::BindGroup,
    out: wgpu::Buffer,
    readback: wgpu::Buffer,
}

impl Hash {
    fn new(gpu: &Gpu) -> Self {
        use wgpu::BufferUsages as U;
        let pipeline = gpu.kernel(include_str!("scenes/hash.wgsl"), &[]);
        let out = gpu.buffer(u64::from(HASH_ITEMS) * 4, U::STORAGE | U::COPY_SRC);
        let readback = gpu.buffer(out.size(), U::MAP_READ | U::COPY_DST);
        let bind = gpu.bind(
            &pipeline.get_bind_group_layout(0),
            &[out.as_entire_binding()],
        );
        Self {
            pipeline,
            bind,
            out,
            readback,
        }
    }

    /// Number of results that differ from the CPU's.
    fn wrong(&self, gpu: &Gpu, reference: &[u32]) -> Result<usize, String> {
        gpu.run(|encoder| {
            dispatch(encoder, &self.pipeline, &self.bind, (HASH_ITEMS / 256, 1));
            encoder.copy_buffer_to_buffer(&self.out, 0, &self.readback, 0, self.out.size());
        })?;
        let got = words(&gpu.read(&self.readback, None)?);
        Ok(got.iter().zip(reference).filter(|(a, b)| a != b).count())
    }
}

/// Counts the pixels of a frame that differ from a reference image.
struct Compare {
    pipeline: wgpu::ComputePipeline,
    counter: wgpu::Buffer,
    readback: wgpu::Buffer,
}

impl Compare {
    fn new(gpu: &Gpu) -> Self {
        use wgpu::BufferUsages as U;
        // Half a step above the tolerance, so rounding cannot move a pixel across the limit.
        let tolerance = (f64::from(TOLERANCE) + 0.5) / 255.0;
        Self {
            pipeline: gpu.kernel(
                include_str!("scenes/compare.wgsl"),
                &[("tolerance", tolerance)],
            ),
            counter: gpu.buffer(4, U::STORAGE | U::COPY_DST | U::COPY_SRC),
            readback: gpu.buffer(4, U::MAP_READ | U::COPY_DST),
        }
    }

    fn bind(
        &self,
        gpu: &Gpu,
        frame: &wgpu::TextureView,
        reference: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        use wgpu::BindingResource::TextureView;
        gpu.bind(
            &self.pipeline.get_bind_group_layout(0),
            &[
                TextureView(frame),
                TextureView(reference),
                self.counter.as_entire_binding(),
            ],
        )
    }

    fn encode(&self, encoder: &mut wgpu::CommandEncoder, bind: &wgpu::BindGroup, size: (u32, u32)) {
        encoder.clear_buffer(&self.counter, 0, None);
        dispatch(
            encoder,
            &self.pipeline,
            bind,
            (size.0.div_ceil(8), size.1.div_ceil(8)),
        );
        encoder.copy_buffer_to_buffer(&self.counter, 0, &self.readback, 0, 4);
    }

    fn wrong(&self, gpu: &Gpu, after: Option<wgpu::SubmissionIndex>) -> Result<u32, String> {
        Ok(words(&gpu.read(&self.readback, after)?)[0])
    }
}

type Steps<'a> = Box<dyn Fn(&mut wgpu::CommandEncoder, u32) + 'a>;

/// One compute benchmark: `encode(n)` queues n steps, each worth `amount` of the result unit.
struct Job<'a> {
    amount: f64,
    encode: Steps<'a>,
    detail: String,
}

/// Multiply-add chains for gpu-fp32, gpu-fp64, gpu-int32 and gpu-int64.
fn arithmetic<'a>(gpu: &'a Gpu, id: &str) -> Result<Job<'a>, String> {
    use wgpu::{BufferUsages as U, Features};
    let (needs, ty, rounds, mad, start) = match id {
        "gpu-fp32" => (
            None,
            "vec4<f32>",
            128,
            "fma(a, b, c)",
            "s - vec4<f32>(f32(i % 1024u) * 0.0001)",
        ),
        // Few GPUs have a fused f64 multiply-add in their drivers, so multiply and add.
        "gpu-fp64" => (
            Some(("FP64", Features::SHADER_F64)),
            "vec4<f64>",
            16,
            "a * b + c",
            "vec4<f64>(s - vec4<f32>(f32(i % 1024u) * 0.0001))",
        ),
        "gpu-int32" => (
            None,
            "vec4<u32>",
            128,
            "a * b + c",
            "vec4<u32>(i) * 2u + bitcast<vec4<u32>>(s)",
        ),
        _ => (
            Some(("INT64", Features::SHADER_INT64)),
            "vec4<u64>",
            32,
            "a * b + c",
            "vec4<u64>(vec4<u32>(i) * 2u + bitcast<vec4<u32>>(s))",
        ),
    };
    if let Some((name, feature)) = needs {
        if !gpu.device.features().contains(feature) {
            return Err(format!("{name} not supported by this GPU or driver"));
        }
    }
    let source = format!(
        "alias V = {ty};\nconst ROUNDS = {rounds}u;\nfn mad(a: V, b: V, c: V) -> V {{ return {mad}; }}\nfn start(i: u32, s: vec4<f32>) -> V {{ return {start}; }}\n{}",
        include_str!("scenes/arith.wgsl")
    );
    let pipeline = gpu.kernel(&source, &[]);
    let out = gpu.buffer(4096 * 32, U::STORAGE);
    let seed = gpu.buffer(16, U::UNIFORM | U::COPY_DST);
    gpu.queue.write_buffer(
        &seed,
        0,
        bytemuck::cast_slice(&[-0.3f32, -0.5, -0.7, -0.45]),
    );
    let bind = gpu.bind(
        &pipeline.get_bind_group_layout(0),
        &[out.as_entire_binding(), seed.as_entire_binding()],
    );
    Ok(Job {
        // Per workgroup: 256 invocations, each ROUNDS x 32 multiply-adds x 4 lanes x 2 operations.
        amount: f64::from(rounds * 256 * 256) / 1e12,
        encode: Box::new(move |encoder, n| {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            let mut left = n;
            while left > 0 {
                pass.dispatch_workgroups(left.min(16384), 1, 1);
                left = left.saturating_sub(16384);
            }
        }),
        detail: String::new(),
    })
}

/// Memory and bus benchmarks. `bytes` is the buffer size to aim for.
fn transfer<'a>(gpu: &'a Gpu, id: &str, bytes: u64) -> Result<Job<'a>, String> {
    use wgpu::BufferUsages as U;
    let limits = gpu.device.limits();
    let bytes = if matches!(id, "gpu-upload" | "gpu-download") {
        bytes.min(BUS_BYTES)
    } else {
        bytes
    };
    // Whole workgroups of the read kernel: 64 invocations x 256 vectors x 16 bytes.
    let size = bytes
        .min(limits.max_storage_buffer_binding_size)
        .min(limits.max_buffer_size)
        / (256 << 10)
        * (256 << 10);
    let detail = format!("{} MiB", size >> 20);
    let device_buffer = |usage| gpu.buffer(size, usage);
    // Video memory with real content: all zero buffers can be served without reading them.
    let filled = || -> Result<wgpu::Buffer, String> {
        let mut vram = Vram::new(gpu);
        // The pattern kernel handles up to 128 MiB, so fill larger buffers piece by piece.
        let whole = device_buffer(U::STORAGE | U::COPY_SRC | U::COPY_DST);
        if !vram.add(gpu, size.min(VRAM_CHUNK)) {
            return Err("not enough video memory".into());
        }
        vram.run(gpu, 0, 0x5EED, false, false)?;
        gpu.run(|encoder| {
            let piece = vram.chunks[0].0.size();
            for offset in (0..size).step_by(piece as usize) {
                encoder.copy_buffer_to_buffer(
                    &vram.chunks[0].0,
                    0,
                    &whole,
                    offset,
                    piece.min(size - offset),
                );
            }
        })?;
        Ok(whole)
    };
    let copy = |from: wgpu::Buffer, to: wgpu::Buffer, amount: u64| Job {
        amount: amount as f64 / 1e9,
        encode: Box::new(move |encoder, n| {
            (0..n).for_each(|_| encoder.copy_buffer_to_buffer(&from, 0, &to, 0, size))
        }),
        detail: detail.clone(),
    };
    Ok(match id {
        "gpu-mem-read" => {
            let data = filled()?;
            let out = gpu.buffer(size / 256, U::STORAGE);
            let pipeline = gpu.kernel(include_str!("scenes/memread.wgsl"), &[]);
            let bind = gpu.bind(
                &pipeline.get_bind_group_layout(0),
                &[data.as_entire_binding(), out.as_entire_binding()],
            );
            let groups = (size / (16 * 256 * 64)) as u32;
            Job {
                amount: size as f64 / 1e9,
                encode: Box::new(move |encoder, n| {
                    let mut pass = encoder.begin_compute_pass(&Default::default());
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0, &bind, &[]);
                    (0..n).for_each(|_| pass.dispatch_workgroups(groups, 1, 1));
                }),
                detail,
            }
        }
        // Bytes read plus bytes written.
        "gpu-mem-copy" => copy(filled()?, device_buffer(U::COPY_DST), 2 * size),
        "gpu-upload" => {
            // A MAP_WRITE buffer can land in video memory (resizable BAR), which would not cross the bus.
            // On Vulkan a MAP_READ one is in system memory for sure; on DX12 the upload heap is.
            let primary = gpu.backend == wgpu::Backend::Vulkan
                && gpu
                    .device
                    .features()
                    .contains(wgpu::Features::MAPPABLE_PRIMARY_BUFFERS);
            let staging = if primary {
                U::MAP_READ | U::COPY_SRC | U::COPY_DST
            } else {
                U::MAP_WRITE | U::COPY_SRC
            };
            copy(device_buffer(staging), device_buffer(U::COPY_DST), size)
        }
        _ => copy(filled()?, device_buffer(U::MAP_READ | U::COPY_DST), size),
    })
}

/// Doubles the work per submission until it takes 25 ms, then repeats it for `seconds`.
fn measure(gpu: &Gpu, job: &Job, seconds: f64, cancel: &AtomicBool) -> Result<f64, String> {
    let time = |n: u32| -> Result<f64, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let start = Instant::now();
        gpu.run(|encoder| (job.encode)(encoder, n))?;
        Ok(start.elapsed().as_secs_f64())
    };
    time(1)?; // the first use pays for the driver's lazy setup
    let mut n = 1;
    while time(n)? < 0.025 && n < 1 << 20 {
        n *= 2;
    }
    let (mut steps, mut spent) = (0.0, 0.0);
    while steps == 0.0 || spent < seconds {
        spent += time(n)?;
        steps += f64::from(n);
    }
    Ok(steps * job.amount / spent)
}

fn run_on(
    gpu: &Gpu,
    bench: &Bench,
    options: &Options,
    cancel: &AtomicBool,
    bytes: u64,
) -> Result<BenchResult, String> {
    let (value, detail) = if scenes::IDS.contains(&bench.id) {
        scenes::bench(gpu, bench.id, options, cancel)?
    } else {
        let job = if matches!(
            bench.id,
            "gpu-fp32" | "gpu-fp64" | "gpu-int32" | "gpu-int64"
        ) {
            arithmetic(gpu, bench.id)?
        } else {
            transfer(gpu, bench.id, bytes)?
        };
        gpu.check()?;
        (measure(gpu, &job, options.seconds, cancel)?, job.detail)
    };
    let mut full = gpu.backend_name().to_string();
    if !detail.is_empty() {
        full = format!("{full}, {detail}");
    }
    Ok(BenchResult {
        id: bench.id.into(),
        name: bench.name.into(),
        value,
        unit: bench.unit.into(),
        higher_is_better: bench.higher_is_better,
        device: gpu.name.clone(),
        detail: full,
    })
}

pub(crate) fn run(id: &str, options: &Options, cancel: &AtomicBool) -> Result<BenchResult, String> {
    let bench = BENCHES
        .iter()
        .find(|b| b.id == id)
        .ok_or_else(|| format!("unknown benchmark: {id}"))?;
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    catch_unwind(AssertUnwindSafe(|| {
        run_on(
            &Gpu::open(options.gpu_adapter)?,
            bench,
            options,
            cancel,
            MEMORY_BYTES,
        )
    }))
    .unwrap_or_else(|p| {
        forget_adapters();
        Err(format!("GPU driver crashed: {}", panic_text(&*p)))
    })
}

/// How the GPU stress worker reports into the shared status.
pub(crate) trait Report: Sync {
    fn error(&self, count: u64, message: String);
    fn log(&self, message: String);
    fn pass(&self);
    /// A video memory buffer was verified. Counted apart from the render and hash checks, so a
    /// run that never got to the video memory cannot pass.
    fn vram_pass(&self) {
        self.pass();
    }
    fn fps(&self, fps: f64);
    fn incomplete(&self, reason: String);
}

/// Quick check before anything starts, so a missing GPU is an error and never a silent pass.
pub(crate) fn check_stress(config: &StressConfig) -> Result<(), String> {
    let all = enumerate();
    let found = all.len();
    if found == 0 {
        return Err("no usable GPU found".into());
    }
    if let Some(index) = config.gpu_adapter.filter(|&i| i >= found) {
        return Err(format!("GPU adapter {index} not found, there are {found}"));
    }
    let kind = all[config.gpu_adapter.unwrap_or(0)].get_info().device_type;
    if config.vram_mib > 0 && kind == wgpu::DeviceType::IntegratedGpu {
        shared_memory_fits(
            config.vram_mib,
            config.memory_mib,
            crate::sys::free_memory(),
        )?;
    }
    scenes::shader(config.gpu_scene.as_deref().unwrap_or("render-fur")).map(|_| ())
}

/// An integrated GPU takes its video memory out of system memory, and its driver hands out
/// far more than is free: the same rule as the memory test, or the PC stalls instead of the
/// allocation failing. A memory test beside it counts too: its buffer is not touched yet at
/// this point, so it still shows as free.
fn shared_memory_fits(vram_mib: usize, memory_mib: usize, free: u64) -> Result<(), String> {
    const SPARE: u64 = 512 << 20;
    let wanted = (vram_mib as u64)
        .saturating_add(memory_mib as u64)
        .saturating_mul(1 << 20);
    if wanted.saturating_add(SPARE) > free {
        return Err(format!(
            "an integrated GPU uses system memory as video memory: the test needs {} MiB and 512 MiB to spare, {} MiB are free",
            wanted >> 20,
            free >> 20
        ));
    }
    Ok(())
}

/// Timings that the tests shorten.
struct Tuning {
    /// Drivers may swap in an optimised shader after a while, which changes rounding.
    warmup: Duration,
    /// Time between hash checks, and between video memory buffers once all have been verified.
    turn: Duration,
    hashed: u32,
    /// Largest video memory buffer.
    chunk: u64,
}

const TUNING: Tuning = Tuning {
    warmup: Duration::from_secs(2),
    turn: Duration::from_secs(1),
    hashed: HASH_ITEMS,
    chunk: VRAM_CHUNK,
};

/// Runs on its own thread until `stop` is set or the GPU fails.
pub(crate) fn stress(config: &StressConfig, stop: &AtomicBool, report: &dyn Report) {
    stress_with(config, stop, report, &TUNING);
}

fn stress_with(config: &StressConfig, stop: &AtomicBool, report: &dyn Report, tuning: &Tuning) {
    // Bytes of video memory verified at least once, however the run ends.
    let mut checked = 0;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let gpu = Gpu::open(config.gpu_adapter).map_err(|e| (false, e))?;
        run_stress(&gpu, config, stop, report, tuning, &mut checked)
            .map_err(|e| (gpu.lost.load(Ordering::Relaxed), e))
    }));
    match outcome {
        Ok(Ok(())) => {}
        Ok(Err((true, e))) => {
            forget_adapters();
            report.error(1, format!("GPU: driver was reset: {e}"));
        }
        Ok(Err((false, e))) => report.incomplete(format!("GPU: {e}")),
        Err(p) => {
            forget_adapters();
            report.error(
                1,
                format!("GPU: driver was reset or crashed: {}", panic_text(&*p)),
            );
        }
    }
    if checked < (config.vram_mib as u64) << 20 {
        report.incomplete(format!(
            "GPU: only {} of {} MiB video memory were checked",
            checked >> 20,
            config.vram_mib
        ));
    }
}

/// Keeps two frames in flight and reports the frame rate.
struct Load<'a> {
    gpu: &'a Gpu,
    report: &'a dyn Report,
    /// Submission, and the (frame number, reference) of a check frame.
    pending: VecDeque<(wgpu::SubmissionIndex, Option<(u64, usize)>)>,
    frames: u32,
    since: Instant,
    fps: f64,
}

impl Load<'_> {
    /// Submits a frame. Returns a check frame that has finished.
    fn push(
        &mut self,
        encoder: wgpu::CommandEncoder,
        check: Option<(u64, usize)>,
    ) -> Result<Option<(wgpu::SubmissionIndex, u64)>, String> {
        self.pending.push_back((self.gpu.submit(encoder), check));
        if self.pending.len() < 2 {
            return Ok(None);
        }
        let Some((index, check)) = self.pending.pop_front() else {
            return Ok(None);
        };
        self.gpu.wait(index.clone())?;
        self.frames += 1;
        let elapsed = self.since.elapsed();
        if elapsed >= Duration::from_millis(500) {
            self.fps = f64::from(self.frames) / elapsed.as_secs_f64();
            self.report.fps(self.fps);
            (self.frames, self.since) = (0, Instant::now());
        }
        Ok(check.map(|(frame, _)| (index, frame)))
    }
}

fn run_stress(
    gpu: &Gpu,
    config: &StressConfig,
    stop: &AtomicBool,
    report: &dyn Report,
    tuning: &Tuning,
    checked: &mut u64,
) -> Result<(), String> {
    let stopped = || stop.load(Ordering::Relaxed);
    let size = scenes::size_of(config.gpu_size);
    let id = config.gpu_scene.as_deref().unwrap_or("render-fur");
    scenes::preflight(gpu, id, size)?;
    let scene = scenes::Scene::new(gpu, id, size)?;
    let (_texture, view) = scenes::target(gpu, size);
    let mut preview = config
        .preview
        .clone()
        .map(|out| scenes::Previewer::new(gpu, &view, size, out));
    report.log(format!(
        "GPU: {id} at {}x{} on {} ({})",
        size.0,
        size.1,
        gpu.name,
        gpu.backend_name()
    ));
    let mut load = Load {
        gpu,
        report,
        pending: VecDeque::new(),
        frames: 0,
        since: Instant::now(),
        fps: 0.0,
    };
    let mut frame = 0u64;
    let mut draw_normal =
        |load: &mut Load, frame: u64| -> Result<Option<(wgpu::SubmissionIndex, u64)>, String> {
            let mut encoder = gpu.encoder();
            scene.draw(gpu, &mut encoder, &view, scenes::animation_time(frame));
            let done = load.push(encoder, None)?;
            if let Some(preview) = &mut preview {
                preview.update(gpu, load.fps);
            }
            Ok(done)
        };

    let started = Instant::now();
    while started.elapsed() < tuning.warmup && !stopped() {
        draw_normal(&mut load, frame)?;
        frame += 1;
    }

    // Reference images of 16 fixed moments, each rendered twice: the two must agree already.
    let compare = Compare::new(gpu);
    let fixed_time = |k: usize| k as f32 * 10.0 / REFERENCES as f32;
    let mut references = Vec::new();
    for k in 0..REFERENCES {
        if stopped() {
            return Ok(());
        }
        let (_texture, reference) = scenes::target(gpu, size);
        gpu.run(|encoder| scene.draw(gpu, encoder, &reference, fixed_time(k)))?;
        let bind = compare.bind(gpu, &view, &reference);
        gpu.run(|encoder| {
            scene.draw(gpu, encoder, &view, fixed_time(k));
            compare.encode(encoder, &bind, size);
        })?;
        match compare.wrong(gpu, None)? {
            0 => report.pass(),
            n => report.error(
                1,
                format!("GPU: {n} pixels differ between two renders of reference {k}"),
            ),
        }
        references.push(bind);
    }

    let hash = Hash::new(gpu);
    let expected = hash_reference(tuning.hashed);
    let mut vram = (config.vram_mib > 0).then(|| Vram::new(gpu));
    if let Some(vram) = &mut vram {
        let wanted = (config.vram_mib as u64) << 20;
        let limits = gpu.device.limits();
        let chunk = tuning
            .chunk
            .min(limits.max_storage_buffer_binding_size)
            .min(limits.max_buffer_size)
            / 16
            * 16;
        let mut got = 0;
        while got < wanted && !stopped() {
            let bytes = chunk.min(wanted - got);
            if !vram.add(gpu, bytes) {
                break;
            }
            got += bytes;
        }
        gpu.check()?;
        report.log(format!(
            "GPU: testing {} of {} MiB video memory",
            got >> 20,
            config.vram_mib
        ));
    }

    // One seed per chunk turn; every second turn uses the complement, so each bit is tested both ways.
    let seed = |round: usize, chunk: usize| (round / 2 * 0x9E37 + chunk) as u32;
    let mut turn = 0usize;
    let mut tick = Instant::now();
    (load.frames, load.since) = (0, Instant::now()); // the setup above drew no load frames
    while !stopped() {
        let done = if frame % 4 == 3 {
            let k = (frame / 4) as usize % REFERENCES;
            let mut encoder = gpu.encoder();
            scene.draw(gpu, &mut encoder, &view, fixed_time(k));
            compare.encode(&mut encoder, &references[k], size);
            load.push(encoder, Some((frame, k)))?
        } else {
            draw_normal(&mut load, frame)?
        };
        frame += 1;
        if let Some((index, at)) = done {
            match compare.wrong(gpu, Some(index))? {
                0 => report.pass(),
                n => report.error(1, format!("GPU: {n} pixels wrong in frame {at}")),
            }
        }
        let due = tick.elapsed() >= tuning.turn;
        if due {
            tick = Instant::now();
            match hash.wrong(gpu, &expected)? {
                0 => report.pass(),
                n => report.error(1, format!("GPU: {n} integer results differ from the CPU's")),
            }
        }
        let Some(vram) = vram.as_ref().filter(|v| !v.chunks.is_empty()) else {
            continue;
        };
        let count = vram.chunks.len();
        let (i, round) = (turn % count, turn / count);
        // A buffer after every frame until all have been verified, then one per turn, so that the
        // data has time to sit.
        if round > 0 && !due {
            continue;
        }
        let check = |round: usize, held: &str| -> Result<bool, String> {
            let (wrong, first) = vram.run(gpu, i, seed(round, i), round % 2 == 1, true)?;
            if wrong > 0 {
                report.error(u64::from(wrong), format!("GPU: {wrong} wrong video memory words {held} in buffer {i}, first at word {first}"));
            }
            Ok(wrong == 0)
        };
        // First what has been sitting there since this buffer's last turn, then a new pattern.
        let kept = round == 0 || check(round - 1, "after a pause")?;
        vram.run(gpu, i, seed(round, i), round % 2 == 1, false)?;
        if check(round, "right after writing")? && kept {
            report.vram_pass();
        }
        if round == 0 {
            *checked += vram.chunks[i].0.size();
        }
        turn += 1;
    }
    gpu.poll(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Preview;
    use std::sync::atomic::AtomicU64;

    /// The software adapter's index. GPU tests never open a real GPU.
    fn software_index() -> Option<usize> {
        if !software_allowed() {
            eprintln!(
                "skipped: set RIGSCOPE_SOFTWARE_GPU=1 to run GPU tests on a software adapter"
            );
            return None;
        }
        let index = enumerate()
            .iter()
            .position(|a| a.get_info().device_type == wgpu::DeviceType::Cpu);
        if index.is_none() {
            eprintln!("skipped: no software adapter");
        }
        index
    }

    fn software() -> Option<Gpu> {
        software_index().map(|i| Gpu::open(Some(i)).expect("software device"))
    }

    fn snapshot(gpu: &Gpu, scene: &scenes::Scene, size: (u32, u32), time: f32) -> Vec<u8> {
        let (texture, view) = scenes::target(gpu, size);
        let row = (size.0 * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = gpu.buffer(
            u64::from(row * size.1),
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        let mut encoder = gpu.encoder();
        scene.draw(gpu, &mut encoder, &view, time);
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(row),
            rows_per_image: None,
        };
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout,
            },
            texture.size(),
        );
        gpu.submit(encoder);
        let data = gpu.read(&buffer, None).unwrap();
        data.chunks_exact(row as usize)
            .flat_map(|r| &r[..size.0 as usize * 4])
            .copied()
            .collect()
    }

    fn dump(name: &str, size: (u32, u32), rgba: &[u8]) {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/shots");
        std::fs::create_dir_all(dir).unwrap();
        let mut ppm = format!("P6\n{} {}\n255\n", size.0, size.1).into_bytes();
        rgba.as_chunks::<4>()
            .0
            .iter()
            .for_each(|p| ppm.extend_from_slice(&p[..3]));
        std::fs::write(format!("{dir}/{name}_{}x{}.ppm", size.0, size.1), ppm).unwrap();
    }

    #[test]
    fn every_shader_builds() {
        let Some(gpu) = software() else { return };
        for id in scenes::IDS {
            scenes::Scene::new(&gpu, id, (32, 18)).unwrap();
        }
        for id in ["gpu-fp32", "gpu-fp64", "gpu-int32", "gpu-int64"] {
            if let Err(e) = arithmetic(&gpu, id) {
                assert!(e.contains("not supported"), "{e}");
            }
        }
        for id in ["gpu-mem-read", "gpu-mem-copy", "gpu-upload", "gpu-download"] {
            transfer(&gpu, id, 1 << 20).unwrap();
        }
        let (_texture, view) = scenes::target(&gpu, (32, 18));
        scenes::Previewer::new(&gpu, &view, (32, 18), Preview::default());
        Vram::new(&gpu);
        Hash::new(&gpu);
        Compare::new(&gpu);
        gpu.check().unwrap();
    }

    #[test]
    fn scenes_are_colourful_and_repeatable() {
        let Some(gpu) = software() else { return };
        let dumping = std::env::var_os("RIGSCOPE_DUMP").is_some();
        for id in scenes::IDS {
            let size = (160, 90);
            let scene = scenes::Scene::new(&gpu, id, size).unwrap();
            let first = snapshot(&gpu, &scene, size, 1.0);
            assert!(
                first == snapshot(&gpu, &scene, size, 1.0),
                "{id} is not repeatable"
            );
            let colours: std::collections::HashSet<&[u8; 4]> =
                first.as_chunks::<4>().0.iter().collect();
            assert!(
                colours.len() > 50,
                "{id} has only {} colours",
                colours.len()
            );
            if dumping {
                let size = (640, 360);
                let scene = scenes::Scene::new(&gpu, id, size).unwrap();
                for (time, name) in [(1.0, "a"), (6.0, "b")] {
                    let start = Instant::now();
                    let image = snapshot(&gpu, &scene, size, time);
                    println!("{id} {name}: {:?}", start.elapsed());
                    dump(&format!("{id}-{name}"), size, &image);
                }
            }
        }
    }

    #[test]
    fn preview_is_the_frame_right_way_up() {
        let Some(gpu) = software() else { return };
        // 160 pixels is not a multiple of the 256 byte row alignment, so padding gets stripped.
        let size = (160, 90);
        let scene = scenes::Scene::new(&gpu, "render-fur", size).unwrap();
        let (_texture, view) = scenes::target(&gpu, size);
        gpu.run(|e| scene.draw(&gpu, e, &view, 1.0)).unwrap();
        let out = Preview::default();
        let mut previewer = scenes::Previewer::new(&gpu, &view, size, out.clone());
        previewer.update(&gpu, 7.0);
        gpu.poll(None).unwrap();
        previewer.update(&gpu, 7.0);
        let frame = out.lock().unwrap().take().expect("a preview frame");
        assert_eq!((frame.width, frame.height, frame.fps), (160, 90, 7.0));
        let expected = snapshot(&gpu, &scene, size, 1.0);
        assert!(
            frame.rgba.len() == expected.len()
                && frame
                    .rgba
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| a.abs_diff(*b) <= 1)
        );
    }

    #[test]
    fn compare_counts_a_changed_pixel() {
        let Some(gpu) = software() else { return };
        let size = (64, 40);
        let scene = scenes::Scene::new(&gpu, "render-fur", size).unwrap();
        let frame = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let frame_view = frame.create_view(&Default::default());
        let (_reference, reference_view) = scenes::target(&gpu, size);
        for view in [&frame_view, &reference_view] {
            gpu.run(|e| scene.draw(&gpu, e, view, 2.0)).unwrap();
        }
        let compare = Compare::new(&gpu);
        let bind = compare.bind(&gpu, &frame_view, &reference_view);
        let count = || {
            gpu.run(|e| compare.encode(e, &bind, size)).unwrap();
            compare.wrong(&gpu, None).unwrap()
        };
        assert_eq!(count(), 0);
        // The scene never draws pure green.
        let mut at = frame.as_image_copy();
        at.origin = wgpu::Origin3d { x: 63, y: 39, z: 0 };
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4),
            rows_per_image: None,
        };
        gpu.queue.write_texture(
            at,
            &[0, 255, 0, 255],
            layout,
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        assert_eq!(count(), 1);
    }

    #[test]
    fn hash_matches_the_cpu() {
        let Some(gpu) = software() else { return };
        let mut expected = hash_reference(1024);
        let hash = Hash::new(&gpu);
        assert_eq!(hash.wrong(&gpu, &expected).unwrap(), 0);
        expected[7] ^= 1;
        assert_eq!(hash.wrong(&gpu, &expected).unwrap(), 1);
    }

    #[test]
    fn vram_check_finds_a_wrong_word() {
        let Some(gpu) = software() else { return };
        let mut vram = Vram::new(&gpu);
        assert!(vram.add(&gpu, 16 << 20));
        for invert in [false, true] {
            vram.run(&gpu, 0, 42, invert, false).unwrap();
            assert_eq!(vram.run(&gpu, 0, 42, invert, true).unwrap(), (0, u32::MAX));
        }
        gpu.queue.write_buffer(
            &vram.chunks[0].0,
            1_000_001 * 4,
            &0xDEAD_BEEFu32.to_le_bytes(),
        );
        assert_eq!(vram.run(&gpu, 0, 42, true, true).unwrap(), (1, 1_000_001));
    }

    #[test]
    fn memory_read_kernel_reads_every_vector_once() {
        use wgpu::BufferUsages as U;
        let Some(gpu) = software() else { return };
        // Two workgroups of 256 KiB, with contents that make a skipped or repeated vector change the sum.
        let data: Vec<u32> = (0..1u32 << 17)
            .map(|i| i.wrapping_mul(i ^ 0x9E37_79B9))
            .collect();
        let input = gpu.buffer(data.len() as u64 * 4, U::STORAGE | U::COPY_DST);
        gpu.queue
            .write_buffer(&input, 0, bytemuck::cast_slice(&data));
        let out = gpu.buffer(input.size() / 256, U::STORAGE | U::COPY_SRC);
        let readback = gpu.buffer(out.size(), U::MAP_READ | U::COPY_DST);
        let pipeline = gpu.kernel(include_str!("scenes/memread.wgsl"), &[]);
        let bind = gpu.bind(
            &pipeline.get_bind_group_layout(0),
            &[input.as_entire_binding(), out.as_entire_binding()],
        );
        gpu.run(|encoder| {
            dispatch(encoder, &pipeline, &bind, (2, 1));
            encoder.copy_buffer_to_buffer(&out, 0, &readback, 0, out.size());
        })
        .unwrap();
        let sum = |w: &[u32]| w.iter().fold(0u32, |a, &b| a.wrapping_add(b));
        assert_eq!(sum(&words(&gpu.read(&readback, None).unwrap())), sum(&data));
    }

    #[test]
    fn compute_benchmarks_give_a_figure() {
        let Some(gpu) = software() else { return };
        let options = Options {
            seconds: 0.02,
            ..Options::default()
        };
        for bench in BENCHES.iter().filter(|b| b.id.starts_with("gpu-")) {
            match run_on(&gpu, bench, &options, &AtomicBool::new(false), 4 << 20) {
                Ok(r) => {
                    println!("{} {:.4} {} ({})", r.id, r.value, r.unit, r.detail);
                    assert!(
                        r.value.is_finite() && r.value > 0.0 && !r.device.is_empty(),
                        "{r:?}"
                    );
                }
                Err(e) => assert!(e.contains("not supported"), "{}: {e}", bench.id),
            }
        }
    }

    #[test]
    fn render_benchmarks_give_frames_and_a_preview() {
        let Some(index) = software_index() else {
            return;
        };
        let preview = Preview::default();
        let options = Options {
            seconds: 0.2,
            gpu_adapter: Some(index),
            gpu_size: (160, 90),
            preview: Some(preview.clone()),
            ..Options::default()
        };
        let r = run("render-fill", &options, &AtomicBool::new(false)).unwrap();
        println!("{} {:.1} {} ({})", r.id, r.value, r.unit, r.detail);
        assert!(
            r.value > 0.0 && r.detail.contains("1% low") && r.detail.contains("GPixel/s"),
            "{r:?}"
        );
        let frame = preview.lock().unwrap().take().expect("a preview frame");
        assert_eq!(
            (frame.width, frame.height, frame.rgba.len()),
            (160, 90, 160 * 90 * 4)
        );
        assert_eq!(
            run("render-fur", &options, &AtomicBool::new(true)).unwrap_err(),
            "cancelled"
        );
    }

    #[test]
    fn frame_rates_use_the_slowest_percent() {
        let mut times = vec![0.01; 198];
        times.extend([0.05, 0.03]);
        let (average, low) = scenes::frame_rates(&mut times);
        assert!((average - 200.0 / 2.06).abs() < 1e-9);
        assert!((low - 25.0).abs() < 1e-9); // the two slowest: 80 ms for 2 frames
    }

    #[derive(Default)]
    struct Counts {
        errors: AtomicU64,
        passes: AtomicU64,
        vram: AtomicU64,
        /// Stop after this many video memory passes, if not 0.
        vram_stop: u64,
        incomplete: AtomicBool,
        log: Mutex<Vec<String>>,
        stop: AtomicBool,
    }

    impl Report for Counts {
        fn error(&self, count: u64, message: String) {
            self.errors.fetch_add(count, Ordering::Relaxed);
            self.log(message);
            self.stop.store(true, Ordering::Relaxed); // a failing run must not loop for ever
        }
        fn log(&self, message: String) {
            lock(&self.log).push(message);
        }
        fn pass(&self) {
            // 16 references, then check frames, hashes and video memory buffers.
            if self.passes.fetch_add(1, Ordering::Relaxed) >= 40 {
                self.stop.store(true, Ordering::Relaxed);
            }
        }
        fn vram_pass(&self) {
            if self.vram.fetch_add(1, Ordering::Relaxed) + 1 == self.vram_stop {
                self.stop.store(true, Ordering::Relaxed);
            }
            self.pass();
        }
        fn fps(&self, _fps: f64) {}
        fn incomplete(&self, reason: String) {
            self.incomplete.store(true, Ordering::Relaxed);
            self.log(reason);
        }
    }

    #[test]
    fn stress_runs_clean() {
        let Some(index) = software_index() else {
            return;
        };
        let config = StressConfig {
            gpu: true,
            gpu_adapter: Some(index),
            gpu_size: (160, 90),
            gpu_scene: Some("render-fill".into()),
            vram_mib: 8,
            preview: Some(Preview::default()),
            ..StressConfig::default()
        };
        check_stress(&config).unwrap();
        assert!(check_stress(&StressConfig {
            gpu_scene: Some("render-none".into()),
            ..config.clone()
        })
        .is_err());
        let counts = Counts::default();
        let tuning = Tuning {
            warmup: Duration::from_millis(100),
            turn: Duration::from_millis(50),
            hashed: 1024,
            chunk: VRAM_CHUNK,
        };
        stress_with(&config, &counts.stop, &counts, &tuning);
        let log = lock(&counts.log).join("\n");
        assert_eq!(counts.errors.load(Ordering::Relaxed), 0, "{log}");
        assert!(!counts.incomplete.load(Ordering::Relaxed), "{log}");
        assert!(counts.passes.load(Ordering::Relaxed) > 40, "{log}");
        assert!(log.contains("testing 8 of 8 MiB"), "{log}");
        assert!(config.preview.unwrap().lock().unwrap().is_some());
    }

    #[test]
    fn video_memory_passes_only_when_all_of_it_was_checked() {
        let Some(index) = software_index() else {
            return;
        };
        let config = StressConfig {
            gpu: true,
            gpu_adapter: Some(index),
            gpu_size: (160, 90),
            gpu_scene: Some("render-fill".into()),
            vram_mib: 4,
            ..StressConfig::default()
        };
        // Four buffers, and a turn that never comes: coverage must not wait for it.
        let tuning = Tuning {
            warmup: Duration::ZERO,
            turn: Duration::from_secs(3600),
            hashed: 1024,
            chunk: 1 << 20,
        };
        for (stop_after, complete) in [(4, true), (1, false)] {
            let counts = Counts {
                vram_stop: stop_after,
                ..Counts::default()
            };
            stress_with(&config, &counts.stop, &counts, &tuning);
            let log = lock(&counts.log).join("\n");
            assert_eq!(counts.errors.load(Ordering::Relaxed), 0, "{log}");
            assert_eq!(counts.vram.load(Ordering::Relaxed), stop_after, "{log}");
            assert_eq!(
                counts.incomplete.load(Ordering::Relaxed),
                !complete,
                "{log}"
            );
            assert_eq!(log.contains("only 1 of 4 MiB"), !complete, "{log}");
        }
    }

    #[test]
    fn integrated_video_memory_must_fit_in_free_memory() {
        let gib = 1u64 << 30;
        assert!(shared_memory_fits(1024, 0, 2 * gib).is_ok());
        assert!(shared_memory_fits(1024, 0, gib + (512 << 20)).is_ok());
        let refused = shared_memory_fits(8192, 0, 4 * gib).unwrap_err();
        assert!(refused.contains("needs 8192 MiB") && refused.contains("4096 MiB are free"));
        // Each fits alone; with the memory test running too they do not.
        assert!(shared_memory_fits(8000, 0, 12 * gib).is_ok());
        assert!(shared_memory_fits(8000, 8000, 12 * gib).is_err());
    }

    #[test]
    fn without_a_driver_there_is_no_gpu() {
        if std::env::var_os("RIGSCOPE_TEST_NO_DRIVER").is_some() {
            // The child process: no Vulkan driver can be loaded.
            assert!(adapters().is_empty());
            assert!(run("gpu-fp32", &Options::default(), &AtomicBool::new(false)).is_err());
            assert!(check_stress(&StressConfig::default()).is_err());
            println!("checked without a driver");
            return;
        }
        if !software_allowed() || !cfg!(target_os = "linux") {
            eprintln!("skipped: needs RIGSCOPE_SOFTWARE_GPU=1 and Linux");
            return;
        }
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "gpu::tests::without_a_driver_there_is_no_gpu",
                "--nocapture",
            ])
            .env("RIGSCOPE_TEST_NO_DRIVER", "1")
            .env("VK_DRIVER_FILES", "/nonexistent.json")
            // Vulkan loaders before 1.3.207 (Ubuntu 22.04) only know the old name.
            .env("VK_ICD_FILENAMES", "/nonexistent.json")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && out.contains("checked without a driver"),
            "{out}"
        );
    }
}
