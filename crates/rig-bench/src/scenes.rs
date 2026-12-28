//! The four render scenes, the preview copy and the render benchmark loop.
//! Everything is procedural: no asset files.

use super::Gpu;
use crate::{Frame, Options, Preview};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const KNOTS: u32 = 4096;
// Must match RINGS and SIDES in geometry.wgsl.
const RINGS: u32 = 128;
const SIDES: u32 = 8;
const LAYERS: u32 = 64;
const PICTURE: u32 = 1024;
const PREVIEW_WIDTH: u32 = 1280;
const PREVIEW_EVERY: Duration = Duration::from_millis(33);
const UNCOUNTED_SECONDS: f64 = 0.5;

macro_rules! scene_source {
    ($file:literal) => {
        concat!(include_str!("scenes/common.wgsl"), include_str!($file))
    };
}

pub(super) const IDS: [&str; 4] = [
    "render-fur",
    "render-fractal",
    "render-geometry",
    "render-fill",
];

pub(super) fn shader(id: &str) -> Result<&'static str, String> {
    Ok(match id {
        "render-fur" => scene_source!("scenes/fur.wgsl"),
        "render-fractal" => scene_source!("scenes/fractal.wgsl"),
        "render-geometry" => scene_source!("scenes/geometry.wgsl"),
        "render-fill" => scene_source!("scenes/fill.wgsl"),
        _ => return Err(format!("unknown scene: {id}")),
    })
}

/// (0, 0) means 1920x1080.
pub(super) fn size_of(size: (u32, u32)) -> (u32, u32) {
    if size.0 == 0 || size.1 == 0 {
        (1920, 1080)
    } else {
        size
    }
}

/// The animation is a 600 frame loop, so every machine draws the same frames.
pub(super) fn animation_time(frame: u64) -> f32 {
    (frame % 600) as f32 / 60.0
}

fn texture(
    gpu: &Gpu,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

/// A colour target that can also be sampled, compared and copied.
pub(super) fn target(gpu: &Gpu, size: (u32, u32)) -> (wgpu::Texture, wgpu::TextureView) {
    texture(
        gpu,
        size,
        FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
    )
}

fn pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    depth: Option<&wgpu::TextureView>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: depth.map(|view| wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations {
                load: wgpu::LoadOp::Clear(1.0),
                store: wgpu::StoreOp::Discard,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    })
}

fn pipeline(
    gpu: &Gpu,
    source: &str,
    vertex: &str,
    blend: Option<wgpu::BlendState>,
    depth: bool,
) -> wgpu::RenderPipeline {
    let module = gpu
        .device
        .create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
    gpu.device
        .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some(vertex),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: depth.then_some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: depth.then(|| wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: FORMAT,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
}

fn linear_sampler(gpu: &Gpu, address: wgpu::AddressMode) -> wgpu::Sampler {
    gpu.device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: address,
        address_mode_v: address,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    })
}

pub(super) struct Scene {
    pipeline: wgpu::RenderPipeline,
    bind: wgpu::BindGroup,
    globals: wgpu::Buffer,
    depth: Option<wgpu::TextureView>,
    indices: Option<wgpu::Buffer>,
    vertices: u32,
    pub(super) instances: u32,
    size: (u32, u32),
}

impl Scene {
    pub(super) fn new(gpu: &Gpu, id: &str, size: (u32, u32)) -> Result<Self, String> {
        let source = shader(id)?;
        let largest = gpu.device.limits().max_texture_dimension_2d;
        if size.0 == 0 || size.1 == 0 || size.0 > largest || size.1 > largest {
            return Err(format!(
                "render size {}x{} is outside 1..{largest}",
                size.0, size.1
            ));
        }
        let geometry = id == "render-geometry";
        let fill = id == "render-fill";
        let pipeline = pipeline(
            gpu,
            source,
            if geometry || fill { "vs" } else { "vs_full" },
            fill.then_some(wgpu::BlendState::ALPHA_BLENDING),
            geometry,
        );
        let globals = gpu.buffer(
            16,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        );
        let layout = pipeline.get_bind_group_layout(0);
        let bind = if fill {
            let (picture, view) = texture(
                gpu,
                (PICTURE, PICTURE),
                FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            );
            gpu.queue.write_texture(
                picture.as_image_copy(),
                &self::picture(),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(PICTURE * 4),
                    rows_per_image: None,
                },
                picture.size(),
            );
            let sampler = linear_sampler(gpu, wgpu::AddressMode::Repeat);
            gpu.bind(
                &layout,
                &[
                    globals.as_entire_binding(),
                    wgpu::BindingResource::TextureView(&view),
                    wgpu::BindingResource::Sampler(&sampler),
                ],
            )
        } else {
            gpu.bind(&layout, &[globals.as_entire_binding()])
        };
        let (mut vertices, mut instances, mut indices, mut depth) = (3, 1, None, None);
        if fill {
            instances = LAYERS;
        }
        if geometry {
            let mesh = knot_indices();
            vertices = mesh.len() as u32;
            instances = KNOTS;
            let buffer = gpu.buffer(
                mesh.len() as u64 * 2,
                wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            );
            gpu.queue
                .write_buffer(&buffer, 0, bytemuck::cast_slice(&mesh));
            indices = Some(buffer);
            depth = Some(texture(gpu, size, DEPTH, wgpu::TextureUsages::RENDER_ATTACHMENT).1);
        }
        gpu.check()?;
        Ok(Self {
            pipeline,
            bind,
            globals,
            depth,
            indices,
            vertices,
            instances,
            size,
        })
    }

    /// Queues one frame at animation time `time` into `view`.
    pub(super) fn draw(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        time: f32,
    ) {
        let globals = [self.size.0 as f32, self.size.1 as f32, time, 0.0];
        gpu.queue
            .write_buffer(&self.globals, 0, bytemuck::cast_slice(&globals));
        let mut pass = pass(encoder, view, self.depth.as_ref());
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        match &self.indices {
            Some(indices) => {
                pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint16);
                pass.draw_indexed(0..self.vertices, 0, 0..self.instances);
            }
            None => pass.draw(0..self.vertices, 0..self.instances),
        }
    }
}

/// Triangles of a closed tube of RINGS x SIDES vertices, counter-clockwise from outside.
fn knot_indices() -> Vec<u16> {
    let at = |ring: u32, side: u32| ((ring % RINGS) * SIDES + side % SIDES) as u16;
    let mut out = Vec::with_capacity((RINGS * SIDES * 6) as usize);
    for i in 0..RINGS {
        for j in 0..SIDES {
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
            out.extend([a, c, b, a, d, c]);
        }
    }
    out
}

/// A tileable RGBA picture of soft clouds, out-of-focus discs and sparks.
/// Integer hashing and plain arithmetic only, so it is the same on every OS.
fn picture() -> Vec<u8> {
    fn hash(x: u32, y: u32, salt: u32) -> f32 {
        let mut h = x.wrapping_mul(0x8da6_b343)
            ^ y.wrapping_mul(0xd816_3841)
            ^ salt.wrapping_mul(0xcb1a_b31f);
        h = (h ^ (h >> 13)).wrapping_mul(0x5bd1_e995);
        (h ^ (h >> 15)) as f32 / u32::MAX as f32
    }
    fn noise(u: f32, v: f32, cells: u32, salt: u32) -> f32 {
        let (x, y) = (u * cells as f32, v * cells as f32);
        let (i, j) = (x as u32, y as u32);
        let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
        let (s, t) = (smooth(x.fract()), smooth(y.fract()));
        let at = |di: u32, dj: u32| hash((i + di) % cells, (j + dj) % cells, salt);
        let top = at(0, 0) + (at(1, 0) - at(0, 0)) * s;
        let bottom = at(0, 1) + (at(1, 1) - at(0, 1)) * s;
        top + (bottom - top) * t
    }
    fn fbm(u: f32, v: f32, salt: u32) -> f32 {
        let (mut sum, mut weight) = (0.0, 0.5);
        for octave in 0..5 {
            sum += weight * noise(u, v, 6 << octave, salt + octave);
            weight *= 0.55;
        }
        sum
    }
    // Distance (in cells) to a jittered point in each of the 3x3 cells around (u, v), with that cell's random numbers.
    fn near(u: f32, v: f32, cells: u32, salt: u32, mut visit: impl FnMut(f32, f32, f32)) {
        let (x, y) = (u * cells as f32, v * cells as f32);
        let (i, j) = (x as i64, y as i64);
        for dj in -1..=1 {
            for di in -1..=1 {
                let (ci, cj) = (i + di, j + dj);
                let (wi, wj) = (
                    ci.rem_euclid(cells as i64) as u32,
                    cj.rem_euclid(cells as i64) as u32,
                );
                let dx = x - (ci as f32 + hash(wi, wj, salt));
                let dy = y - (cj as f32 + hash(wi, wj, salt + 1));
                visit(
                    (dx * dx + dy * dy).sqrt(),
                    hash(wi, wj, salt + 2),
                    hash(wi, wj, salt + 3),
                );
            }
        }
    }
    let smoothstep = |a: f32, b: f32, x: f32| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let mut out = Vec::with_capacity((PICTURE * PICTURE * 4) as usize);
    for py in 0..PICTURE {
        for px in 0..PICTURE {
            let (u, v) = (px as f32 / PICTURE as f32, py as f32 / PICTURE as f32);
            // Warped noise gives filaments rather than round blobs.
            let warp = fbm(u, v, 40) - 0.5;
            let cloud = fbm(
                (u + 0.22 * warp).rem_euclid(1.0),
                (v - 0.22 * warp).rem_euclid(1.0),
                1,
            );
            let filament = 1.0 - ((cloud - 0.5) * 9.0).abs().min(1.0);
            let (mut disc, mut rim, mut spark) = (0.0f32, 0.0f32, 0.0f32);
            near(u, v, 7, 100, |d, size, keep| {
                if keep > 0.6 {
                    let radius = 0.12 + 0.3 * size;
                    disc = disc.max(smoothstep(radius, radius - 0.04, d) * 0.45);
                    rim = rim.max((1.0 - (d - radius + 0.035).abs() / 0.025).max(0.0) * 0.8);
                }
            });
            near(u, v, 24, 200, |d, size, keep| {
                if keep > 0.7 {
                    spark = spark.max((1.0 - d / (0.08 + 0.2 * size * size)).max(0.0));
                }
            });
            let alpha = (smoothstep(0.47, 0.72, cloud) * 0.7 + filament * filament * 0.35)
                .max(disc)
                .max(rim)
                .max(spark);
            let byte = |x: f32| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            out.extend([
                byte(cloud * 1.2 - 0.15 + filament * 0.3),
                byte(spark.max(rim * 0.5)),
                byte(disc),
                byte(alpha),
            ]);
        }
    }
    out
}

const PENDING: u8 = 0;
const MAPPED: u8 = 1;
const FAILED: u8 = 2;

/// Copies a scaled down frame to the GUI a few times a second without ever waiting for it.
pub(super) struct Previewer {
    out: Preview,
    pipeline: wgpu::RenderPipeline,
    bind: wgpu::BindGroup,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    row: u32,
    buffers: [wgpu::Buffer; 2],
    /// Copies in flight, oldest first: buffer number and map state.
    busy: VecDeque<(usize, Arc<AtomicU8>)>,
    last: Option<Instant>,
}

impl Previewer {
    pub(super) fn new(
        gpu: &Gpu,
        source: &wgpu::TextureView,
        size: (u32, u32),
        out: Preview,
    ) -> Self {
        let width = size.0.min(PREVIEW_WIDTH);
        let height = ((u64::from(width) * u64::from(size.1) / u64::from(size.0)) as u32).max(1);
        let pipeline = pipeline(gpu, include_str!("scenes/blit.wgsl"), "vs", None, false);
        let sampler = linear_sampler(gpu, wgpu::AddressMode::ClampToEdge);
        let bind = gpu.bind(
            &pipeline.get_bind_group_layout(0),
            &[
                wgpu::BindingResource::TextureView(source),
                wgpu::BindingResource::Sampler(&sampler),
            ],
        );
        let (texture, view) = texture(
            gpu,
            (width, height),
            FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffers = [(); 2].map(|()| {
            gpu.buffer(
                u64::from(row) * u64::from(height),
                wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            )
        });
        Self {
            out,
            pipeline,
            bind,
            texture,
            view,
            row,
            buffers,
            busy: VecDeque::new(),
            last: None,
        }
    }

    /// Delivers finished copies and starts a new one of the current frame when it is time.
    pub(super) fn update(&mut self, gpu: &Gpu, fps: f64) {
        while let Some((slot, state)) = self.busy.front() {
            let state = state.load(Ordering::Acquire);
            if state == PENDING {
                break;
            }
            let buffer = &self.buffers[*slot];
            if state == MAPPED {
                if let Ok(data) = buffer.slice(..).get_mapped_range() {
                    let (width, height) = (self.texture.width(), self.texture.height());
                    let rgba = data
                        .chunks_exact(self.row as usize)
                        .flat_map(|row| &row[..width as usize * 4])
                        .copied()
                        .collect();
                    if let Ok(mut latest) = self.out.try_lock() {
                        *latest = Some(Frame {
                            width,
                            height,
                            rgba,
                            fps,
                        });
                    }
                }
                buffer.unmap();
            }
            self.busy.pop_front();
        }
        if self.busy.len() == self.buffers.len()
            || self.last.is_some_and(|at| at.elapsed() < PREVIEW_EVERY)
        {
            return;
        }
        self.last = Some(Instant::now());
        let slot = usize::from(self.busy.front().is_some_and(|(slot, _)| *slot == 0));
        let buffer = &self.buffers[slot];
        let mut encoder = gpu.encoder();
        {
            let mut pass = pass(&mut encoder, &self.view, None);
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(self.row),
            rows_per_image: None,
        };
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer, layout },
            self.texture.size(),
        );
        gpu.submit(encoder);
        let state = Arc::new(AtomicU8::new(PENDING));
        let done = state.clone();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                done.store(
                    if result.is_ok() { MAPPED } else { FAILED },
                    Ordering::Release,
                )
            });
        self.busy.push_back((slot, state));
    }
}

/// A driver resets the GPU after 2 s in one submission: try a small frame before the full size one.
pub(super) fn preflight(gpu: &Gpu, id: &str, size: (u32, u32)) -> Result<(), String> {
    const SMALL: (u32, u32) = (240, 135);
    let scene = Scene::new(gpu, id, SMALL)?;
    let (_texture, view) = target(gpu, SMALL);
    let timed = |draw: bool| -> Result<f64, String> {
        let start = Instant::now();
        gpu.run(|encoder| {
            if draw {
                scene.draw(gpu, encoder, &view, 0.0);
            }
        })?;
        Ok(start.elapsed().as_secs_f64())
    };
    // The first frame also pays for the driver's lazy setup, so the second one counts.
    timed(true)?;
    // Without the fixed cost of a submission, which must not be multiplied by the pixel ratio.
    let seconds = (timed(true)? - timed(false)?).max(0.0);
    // The cost of the geometry scene is mostly vertices, which do not grow with the resolution.
    let ratio = if id == "render-geometry" {
        1.0
    } else {
        f64::from(size.0) * f64::from(size.1) / f64::from(SMALL.0 * SMALL.1)
    };
    if seconds * ratio > 1.5 {
        return Err(format!(
            "GPU too slow for this scene at {}x{}",
            size.0, size.1
        ));
    }
    Ok(())
}

/// Average frame rate, and "1 % low": the rate over the slowest 1 % of frames (at least one).
pub(super) fn frame_rates(times: &mut [f64]) -> (f64, f64) {
    let total: f64 = times.iter().sum();
    times.sort_by(|a, b| b.total_cmp(a));
    let slowest = &times[..(times.len() / 100).max(1)];
    (
        times.len() as f64 / total,
        slowest.len() as f64 / slowest.iter().sum::<f64>(),
    )
}

/// Returns (frames per second, detail).
pub(super) fn bench(
    gpu: &Gpu,
    id: &str,
    options: &Options,
    cancel: &AtomicBool,
) -> Result<(f64, String), String> {
    let size = size_of(options.gpu_size);
    preflight(gpu, id, size)?;
    let scene = Scene::new(gpu, id, size)?;
    let (_texture, view) = target(gpu, size);
    let mut preview = options
        .preview
        .clone()
        .map(|out| Previewer::new(gpu, &view, size, out));
    let mut pending = VecDeque::new();
    let mut times: Vec<f64> = Vec::new();
    let (mut counted, mut fps, mut last) = (0.0, 0.0, None::<Instant>);
    let started = Instant::now();
    let mut frame = 0;
    while times.is_empty() || counted < options.seconds {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let mut encoder = gpu.encoder();
        scene.draw(gpu, &mut encoder, &view, animation_time(frame));
        pending.push_back(gpu.submit(encoder));
        frame += 1;
        if let Some(preview) = &mut preview {
            preview.update(gpu, fps);
        }
        // Two frames in flight: a frame's time is the gap between two completions.
        if pending.len() < 2 {
            continue;
        }
        if let Some(oldest) = pending.pop_front() {
            gpu.wait(oldest)?;
        }
        let now = Instant::now();
        if let Some(before) = last.replace(now) {
            let seconds = now.duration_since(before).as_secs_f64().max(1e-7);
            fps = if fps == 0.0 {
                1.0 / seconds
            } else {
                0.9 * fps + 0.1 / seconds
            };
            if started.elapsed().as_secs_f64() > UNCOUNTED_SECONDS {
                times.push(seconds);
                counted += seconds;
            }
        }
    }
    // The loop can end before anything collected the first preview copy, on a very slow GPU.
    if let Some(preview) = &mut preview {
        for frame in pending {
            gpu.wait(frame)?;
        }
        preview.update(gpu, fps);
    }
    let (average, low) = frame_rates(&mut times);
    let mut detail = format!(
        "{}x{}, 1% low {low:.1} fps, {:.2} ms average",
        size.0,
        size.1,
        1000.0 / average
    );
    if id == "render-fill" {
        let pixels = f64::from(LAYERS) * f64::from(size.0) * f64::from(size.1);
        detail += &format!(", {:.2} GPixel/s", pixels * average / 1e9);
    }
    if preview.is_some() {
        detail += ", preview on";
    }
    Ok((average, detail))
}
