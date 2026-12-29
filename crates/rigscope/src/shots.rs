//! `--screenshot`: walk a list of app states in one process and save each as a PNG.
use crate::app::{App, Page};
use crate::jobs::{self, Job};
use crate::pages::{alerts, benchmarks, drives, fleet, monitor, stress};
use crate::{demo, widgets};
use eframe::egui::{self, Context};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Shot {
    pub name: &'static str,
    /// Needs the sample data.
    demo_only: bool,
    setup: fn(&mut App, &Context),
}

enum Phase {
    Setup,
    Wait { since: Instant, frames: u32 },
    Saving(Arc<AtomicBool>),
}

pub struct Run {
    dir: PathBuf,
    /// The window size asked for, in points.
    size: [f32; 2],
    queue: Vec<&'static Shot>,
    index: usize,
    phase: Phase,
}

/// The shots `what` names, in order. With real data only the page shots make sense.
pub fn select(what: &str, demo: bool) -> Vec<&'static Shot> {
    SHOTS
        .iter()
        .filter(|s| (what == "all" || s.name == what) && (demo || !s.demo_only))
        .collect()
}

impl Run {
    pub fn new(dir: PathBuf, size: [f32; 2], queue: Vec<&'static Shot>) -> Self {
        Self {
            dir,
            size,
            queue,
            index: 0,
            phase: Phase::Setup,
        }
    }

    pub fn file(&self, shot: &Shot) -> PathBuf {
        self.dir.join(format!("{}.png", shot.name))
    }
}

/// Why an image of `got` pixels does not show a window of `size` points.
fn wrong_size(got: [usize; 2], size: [f32; 2], pixels_per_point: f32) -> Option<String> {
    let want = size.map(|n| (n * pixels_per_point).round() as usize);
    // A fractional scale can round either way.
    let ok = (0..2).all(|i| got[i].abs_diff(want[i]) <= 1);
    (!ok).then(|| {
        let ([w, h], [x, y]) = (got, want);
        // The window manager does not let a window be larger than the screen has room for.
        let hint = if w < x || h < y {
            ": the screen may be too small, try a smaller --size"
        } else {
            ""
        };
        format!("not saved, the window was {w}x{h} pixels and {x}x{y} was asked for{hint}")
    })
}

pub fn step(app: &mut App, ctx: &Context) {
    let Some(mut run) = app.shots.take() else {
        return;
    };
    let Some(shot) = run.queue.get(run.index).copied() else {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        app.shots = Some(run);
        return;
    };
    match &mut run.phase {
        Phase::Setup => {
            apply(app, ctx, shot);
            run.phase = Phase::Wait {
                since: Instant::now(),
                frames: 0,
            };
        }
        Phase::Wait { since, frames } => {
            if !app.busy() || since.elapsed() > Duration::from_secs(60) {
                *frames += 1;
            }
            if *frames >= 4 {
                let saved = Arc::new(AtomicBool::new(false));
                let (flag, path, repaint) = (saved.clone(), run.file(shot), ctx.clone());
                let (size, scale) = (run.size, ctx.pixels_per_point());
                ctx.request_screenshot(move |image| {
                    let [w, h] = image.resolution();
                    // A file that is not written fails the run, see `main`.
                    if let Some(why) = wrong_size([w, h], size, scale) {
                        eprintln!("{}: {why}", path.display());
                    } else if let Err(e) = image::save_buffer(
                        &path,
                        image.as_raw(),
                        w as u32,
                        h as u32,
                        image::ColorType::Rgba8,
                    ) {
                        eprintln!("{}: {e}", path.display());
                    }
                    flag.store(true, Ordering::Release);
                    repaint.request_repaint();
                });
                run.phase = Phase::Saving(saved);
            }
        }
        Phase::Saving(saved) => {
            if saved.load(Ordering::Acquire) {
                run.index += 1;
                run.phase = Phase::Setup;
            }
        }
    }
    app.shots = Some(run);
    ctx.request_repaint_after(Duration::from_millis(16));
}

/// Puts the app into the state of one shot. Demo states start from a fresh app.
pub fn apply(app: &mut App, ctx: &Context, shot: &Shot) {
    if app.demo {
        let theme = app.theme_override;
        let shots = app.shots.take();
        egui::Popup::close_all(ctx);
        ctx.data_mut(egui::util::IdTypeMap::clear);
        *app = App::new(ctx, true, None);
        app.shots = shots;
        app.theme_override = theme;
        app.apply_theme();
    }
    // Fading popups and switches must not be caught half way.
    ctx.all_styles_mut(|s| s.animation_time = 0.0);
    (shot.setup)(app, ctx);
    // The monitor patterns go full screen; every picture is to be the requested size.
    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
}

/// A job that does nothing until cancelled, so a running state can be shown.
fn forever<T: Send + 'static>(ctx: &Context, ran_for: u64) -> Job<T> {
    let mut job = Job::spawn(ctx, |_, cancel| {
        while !cancel.load(Ordering::Relaxed) {
            jobs::pause(cancel, Duration::from_secs(1));
        }
    });
    job.started = Instant::now()
        .checked_sub(Duration::from_secs(ran_for))
        .unwrap_or(job.started);
    job
}

fn page(app: &mut App, p: Page) {
    app.page = p;
}

fn bench(app: &mut App, id: &str) {
    app.page = Page::Benchmarks;
    app.bench.selected = id.into();
}

fn benchmarking(app: &mut App, ctx: &Context) {
    app.page = Page::Benchmarks;
    app.bench.queue = app.benches.iter().map(|b| b.id.to_owned()).collect();
    app.bench.done = 12;
    app.bench.current = app.bench.queue.get(12).cloned();
    app.bench.selected = app.bench.current.clone().unwrap_or_default();
    app.heavy = Some(crate::app::Heavy::Bench(forever::<benchmarks::Msg>(
        ctx, 47,
    )));
}

fn samples(seconds: u64) -> std::collections::VecDeque<stress::Sample> {
    (0..=seconds)
        .map(|t| {
            let t = t as f64;
            let warm = 1.0 - (-t / 90.0).exp();
            let wobble = (t / 7.0).sin() + (t / 2.3).sin() * 0.4;
            stress::Sample {
                t,
                temp: Some(46.0 + 34.0 * warm + wobble),
                load: Some((97.0 + wobble * 2.0).min(100.0)),
                clock: Some(5300.0 - 420.0 * warm + wobble * 25.0),
                fps: Some(94.0 - 6.0 * warm + wobble * 1.5),
            }
        })
        .collect()
}

enum Outcome {
    Running,
    Passed,
    Failed,
}

fn stressing(app: &mut App, ctx: &Context, on: Page, outcome: &Outcome) {
    app.page = on;
    let running = matches!(outcome, Outcome::Running);
    let seconds = if running { 312 } else { 900 };
    let mut status = demo::status(seconds);
    status.running = running;
    if on == Page::Gpu {
        status.gpu_fps = Some(91.0);
        status.log = vec![
            "[    0.0s] GPU stress test started: fur torus, 1920 x 1080".into(),
            "[    2.1s] video memory test running, 1 GiB".into(),
        ];
    }
    if matches!(outcome, Outcome::Failed) {
        status.errors = 12;
        status.gpu_errors = if on == Page::Gpu { 12 } else { 0 };
        status.log.push(if on == Page::Gpu {
            "[  581.3s] GPU: 1,204 pixels wrong in frame 31,880".into()
        } else {
            "[  581.3s] FPU on processor 6: expected 3f449f371c8a4098, got 3f449f371c8a4018".into()
        });
    }
    app.stress.run = Some(stress::Run {
        page: on,
        planned: Some(Duration::from_secs(900)),
        max_temp: Some(if on == Page::Gpu { 95.0 } else { 100.0 }),
        load: rig_report::Load {
            cpu: on != Page::Gpu,
            gpu: on == Page::Gpu,
            disk: false,
        },
        acpi: false,
        status: Some(status),
        samples: samples(seconds),
        ended: (!running).then_some(stress::Ended::Limit),
        failed: None,
        done: !running,
    });
    if running {
        app.heavy = Some(crate::app::Heavy::Stress(forever::<stress::Msg>(
            ctx, seconds,
        )));
    }
    if on == Page::Gpu {
        app.gpu.stress_mode = true;
        crate::pages::gpu::set_frame(app, &demo::frame(91.0));
        app.gpu.history = (0..200)
            .map(|i| 90.0 + (f64::from(i) / 9.0).sin() * 3.0)
            .collect();
    }
}

fn scanning(app: &mut App, ctx: &Context, upto: u64) {
    app.page = Page::Drives;
    let mut scan = drives::Scan::new(r"\\.\PhysicalDrive1".into());
    for step in 1..=upto {
        scan.update(demo::scan_step(step), Duration::from_secs(step * 34));
    }
    if upto < 1000 {
        app.heavy = Some(crate::app::Heavy::Scan(forever::<drives::Msg>(
            ctx,
            upto * 34,
        )));
    } else {
        scan.finished = Some(Ok(()));
    }
    app.drives.scan = Some(scan);
    app.drives.target = 1;
}

fn pattern(app: &mut App, ctx: &Context, name: &str) {
    app.page = Page::Monitor;
    let index = monitor::PATTERNS
        .iter()
        .position(|p| p.2 == name)
        .unwrap_or(0);
    monitor::begin(app, ctx, index);
}

fn audit(app: &mut App, tab: fleet::Tab) {
    app.page = Page::Audit;
    app.audit.tab = tab;
}

macro_rules! shots {
    ($($name:literal, $demo:literal, $setup:expr;)*) => {
        pub const SHOTS: &[Shot] = &[$(Shot { name: $name, demo_only: $demo, setup: $setup }),*];
    };
}

shots! {
    "overview", false, |a, _| page(a, Page::Overview);
    "hardware", false, |a, _| page(a, Page::Hardware);
    "software", false, |a, _| page(a, Page::Software);
    "system", false, |a, _| page(a, Page::System);
    "sensors", false, |a, _| page(a, Page::Sensors);
    "benchmarks", false, |a, _| page(a, Page::Benchmarks);
    "gpu", false, |a, _| page(a, Page::Gpu);
    "stability", false, |a, _| page(a, Page::Stability);
    "drives", false, |a, _| page(a, Page::Drives);
    "monitor", false, |a, _| page(a, Page::Monitor);
    "compare", false, |a, _| page(a, Page::Compare);
    "audit", false, |a, _| page(a, Page::Audit);
    "alerts", false, |a, _| page(a, Page::Alerts);
    "settings", false, |a, _| page(a, Page::Settings);

    "overview-loading", true, |a, ctx| {
        a.sections = Default::default();
        a.latest.clear();
        a.rankings.clear();
        a.feed = Default::default();
        a.inventory_job = Some(forever(ctx, 3));
    };
    "overview-empty", true, |a, _| {
        a.sections = Default::default();
        a.latest.clear();
        a.rankings.clear();
        a.feed = Default::default();
        a.feed.push(0.0, Vec::new());
    };
    "hardware-loading", true, |a, ctx| {
        a.page = Page::Hardware;
        a.sections = Default::default();
        a.inventory_job = Some(forever(ctx, 3));
    };
    "hardware-error", true, |a, _| {
        a.page = Page::Hardware;
        a.sections = Default::default();
        a.inventory_crashed = true;
    };
    "hardware-storage", true, |a, _| {
        a.page = Page::Hardware;
        a.inventory.selected.insert(Page::Hardware, "hardware/storage".into());
    };
    "hardware-pci", true, |a, _| {
        a.page = Page::Hardware;
        a.inventory.selected.insert(Page::Hardware, "hardware/pci".into());
    };
    "software-filter", true, |a, _| {
        a.page = Page::Software;
        a.inventory.filter = "suite".into();
        a.inventory.table.sort = Some((1, true));
        a.inventory.table.selected = Some(9);
    };
    "sensors-fahrenheit", true, |a, _| {
        a.page = Page::Sensors;
        a.settings.fahrenheit = true;
        a.sensors.minutes = 60;
    };
    "benchmarks-cpu", true, |a, _| bench(a, "cpu-queens");
    "benchmarks-latency", true, |a, _| bench(a, "ram-latency");
    "benchmarks-disk", true, |a, _| bench(a, "disk-seq1m-q8t1-read");
    "benchmarks-drive", true, |a, _| bench(a, "drive-linear");
    "benchmarks-1machine", true, |a, _| {
        bench(a, "ram-read");
        a.settings.results_dir = None;
        a.audit = Default::default();
        a.rerank();
    };
    "benchmarks-4machines", true, |a, _| {
        bench(a, "ram-read");
        a.audit.set(demo::fleet(4));
        a.rerank();
    };
    "benchmarks-empty", true, |a, _| {
        a.page = Page::Benchmarks;
        a.latest.clear();
        a.rankings.clear();
        a.history.clear();
    };
    "benchmarks-running", true, benchmarking;
    "benchmarks-failed", true, |a, _| {
        bench(a, "disk-seq1m-q8t1-write");
        a.bench.queue = vec![a.bench.selected.clone()];
        a.bench.errors.insert(a.bench.selected.clone(), "C:\\Sample\\Rigscope has 310 MiB free, the test needs 1,536 MiB".into());
    };
    "gpu-result", true, |a, _| {
        a.page = Page::Gpu;
        a.gpu.last = vec!["render-fur".into()];
        crate::pages::gpu::set_frame(a, &demo::frame(92.0));
    };
    "gpu-running", true, |a, ctx| stressing(a, ctx, Page::Gpu, &Outcome::Running);
    "gpu-failed", true, |a, ctx| stressing(a, ctx, Page::Gpu, &Outcome::Failed);
    "gpu-empty", true, |a, _| {
        a.page = Page::Gpu;
        a.gpu.adapters = Some(Vec::new());
    };
    "gpu-fullscreen", true, |a, ctx| {
        stressing(a, ctx, Page::Gpu, &Outcome::Running);
        a.gpu.fullscreen = true;
    };
    "stability-running", true, |a, ctx| stressing(a, ctx, Page::Stability, &Outcome::Running);
    "stability-passed", true, |a, ctx| stressing(a, ctx, Page::Stability, &Outcome::Passed);
    "stability-failed", true, |a, ctx| stressing(a, ctx, Page::Stability, &Outcome::Failed);
    "stability-no-sensor", true, |a, _| {
        a.page = Page::Stability;
        a.feed.latest.retain(|r| r.kind != rig_core::ReadingKind::Temperature);
        a.stress.memory = true;
        a.stress.disk = true;
    };
    "drives-running", true, |a, ctx| scanning(a, ctx, 640);
    "drives-result", true, |a, ctx| scanning(a, ctx, 1000);
    "monitor-grid", true, |a, ctx| pattern(a, ctx, "Grid and circles");
    "monitor-near-black", true, |a, ctx| pattern(a, ctx, "Near black");
    "monitor-text", true, |a, ctx| pattern(a, ctx, "Text");
    "compare-empty", true, |a, _| {
        a.page = Page::Compare;
        a.compare = Default::default();
    };
    "overview-refresh-failed", true, |a, _| a.inventory_crashed = true;
    "hardware-refreshing", true, |a, ctx| {
        a.page = Page::Hardware;
        a.inventory_job = Some(forever(ctx, 3));
    };
    "audit-distribution", true, |a, _| audit(a, fleet::Tab::Distribution);
    "audit-software", true, |a, _| audit(a, fleet::Tab::Software);
    "audit-changes", true, |a, _| audit(a, fleet::Tab::Changes);
    "audit-unreadable", true, |a, _| audit(a, fleet::Tab::Unreadable);
    "audit-empty", true, |a, _| {
        a.page = Page::Audit;
        a.settings.results_dir = None;
        a.audit = Default::default();
    };
    "audit-machine", true, |a, _| {
        a.page = Page::Hardware;
        a.viewing = a.audit.fleet.as_ref().map(|f| Arc::new(f.machines[4].latest.clone()));
    };
    "alerts-dialog", true, |a, _| {
        a.page = Page::Alerts;
        if let Some(rule) = a.settings.alerts.rules.first().cloned() {
            let fahrenheit = a.settings.fahrenheit;
            a.alerts.editing = Some(alerts::draft(rule, Some(0), None, fahrenheit));
        }
    };
    "select-open", true, |a, ctx| {
        a.page = Page::Gpu;
        a.gpu.stress_mode = true;
        egui::Popup::open_id(ctx, widgets::select_popup_id("gpu-size"));
    };
    "toast", true, |a, _| {
        a.toast(widgets::Tone::Good, r"Saved C:\Users\sample\Documents\SAMPLE-01_20261226T090000Z.html");
        a.raise(demo::alerts().into_iter().take(1).collect());
    };
    "close-dialog", true, |a, ctx| {
        stressing(a, ctx, Page::Stability, &Outcome::Running);
        a.ask_to_close();
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_of_another_size_is_refused() {
        assert_eq!(wrong_size([900, 600], [900.0, 600.0], 1.0), None);
        assert_eq!(wrong_size([1126, 750], [900.0, 600.0], 1.25), None);
        let why = wrong_size([1920, 1080], [900.0, 600.0], 1.0).unwrap();
        assert!(!why.contains("--size"), "{why}");
        let small = wrong_size([1290, 704], [1200.0, 720.0], 1.0).unwrap();
        assert!(small.ends_with("try a smaller --size"), "{small}");
        assert!(
            why.contains("1920x1080") && why.contains("900x600"),
            "{why}"
        );
    }
}
