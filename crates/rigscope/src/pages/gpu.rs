//! Render and compute benchmarks, and the GPU stress test, with a live preview.
use crate::app::{self, App, Heavy, Page};
use crate::charts;
use crate::demo;
use crate::jobs::{Job, JobState};
use crate::pages::{benchmarks, stress};
use crate::theme::{self, pal, CAPTION};
use crate::widgets::{self, Kind, Tone};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, ColorImage, Context, Frame, Key, Margin, Panel, Rect,
    RichText, Role, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, ViewportCommand,
    WidgetInfo,
};
use egui_phosphor::regular as icon;
use rig_bench::{Group, Preview, StressConfig};
use rig_core::Reading;
use std::collections::VecDeque;
use std::time::Duration;

/// Render scenes: benchmark id, name, what it does.
pub const SCENES: [(&str, &str, &str); 4] = [
    (
        "render-fur",
        "Fur torus",
        "The heaviest shader load: most heat and power.",
    ),
    (
        "render-fractal",
        "Fractal",
        "Ray marching with soft shadows.",
    ),
    (
        "render-geometry",
        "Geometry",
        "8 million triangles and 16 moving lights.",
    ),
    (
        "render-fill",
        "Fill rate",
        "64 blended layers over the whole screen.",
    ),
];
const COMPUTE: (&str, &str, &str) = (
    "compute",
    "Compute and memory",
    "FP32, FP64, integer, video memory and bus speed.",
);

const SIZES: [(u32, u32); 4] = [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)];

pub struct State {
    pub stress_mode: bool,
    pub adapters: Option<Vec<String>>,
    pub job: Option<Job<Vec<String>>>,
    pub adapter: usize,
    /// Index into SCENES; SCENES.len() is the compute card.
    pub scene: usize,
    pub size: usize,
    pub vram: u32,
    pub minutes: u32,
    pub max_temp: f64,
    pub fullscreen: bool,
    pub preview: Preview,
    pub texture: Option<TextureHandle>,
    pub fps: f64,
    /// Frame rates of the current run, one per preview frame.
    pub history: VecDeque<f64>,
    pub show_all: bool,
    /// Benchmark ids of the last run started here.
    pub last: Vec<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            stress_mode: false,
            adapters: None,
            job: None,
            adapter: 0,
            scene: 0,
            size: 1,
            vram: 1,
            minutes: 15,
            max_temp: 95.0,
            fullscreen: false,
            preview: Preview::default(),
            texture: None,
            fps: 0.0,
            history: VecDeque::new(),
            show_all: false,
            last: Vec::new(),
        }
    }
}

pub fn set_frame(app: &mut App, frame: &rig_bench::Frame) {
    let (w, h) = (frame.width as usize, frame.height as usize);
    if w == 0 || h == 0 || frame.rgba.len() != w * h * 4 {
        return;
    }
    let image = ColorImage::from_rgba_unmultiplied([w, h], &frame.rgba);
    match &mut app.gpu.texture {
        Some(t) => t.set(image, TextureOptions::LINEAR),
        None => {
            app.gpu.texture = Some(app.ctx.load_texture(
                "gpu-preview",
                image,
                TextureOptions::LINEAR,
            ))
        }
    }
    app.gpu.fps = frame.fps;
    app.gpu.history.push_back(frame.fps);
    if app.gpu.history.len() > 600 {
        app.gpu.history.pop_front();
    }
}

pub fn poll(app: &mut App) {
    if let Some(job) = &mut app.gpu.job {
        let got = job.drain();
        let state = job.state();
        if let Some(list) = got.into_iter().next_back() {
            app.gpu.adapters = Some(list);
        }
        if state != JobState::Running {
            app.gpu.adapters.get_or_insert_default();
            app.gpu.job = None;
        }
    }
    let frame = app
        .gpu
        .preview
        .try_lock()
        .ok()
        .and_then(|mut slot| slot.take());
    if let Some(frame) = frame {
        set_frame(app, &frame);
    }
}

/// Something is rendering on behalf of this page.
fn running(app: &App) -> bool {
    match app.heavy {
        Some(Heavy::Bench(_)) => app
            .bench
            .current
            .as_ref()
            .is_some_and(|c| c.starts_with("gpu-") || c.starts_with("render-")),
        Some(Heavy::Stress(_)) => app.stress.run.as_ref().is_some_and(|r| r.page == Page::Gpu),
        _ => false,
    }
}

fn set_fullscreen(app: &mut App, ctx: &Context, on: bool) {
    app.gpu.fullscreen = on;
    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(on));
}

/// Draws the latest frame letterboxed into `area`.
fn picture(app: &App, ui: &Ui, area: Rect) {
    ui.painter().rect_filled(area, 0.0, Color32::BLACK);
    let Some(t) = &app.gpu.texture else {
        let font = theme::body(13.5);
        let text = if running(app) {
            "Starting the graphics card…"
        } else {
            "The picture appears here while a test runs."
        };
        ui.painter().text(
            area.center(),
            Align2::CENTER_CENTER,
            text,
            font,
            Color32::from_gray(160),
        );
        return;
    };
    let size = t.resolution_vec2();
    let scale = (area.width() / size.x).min(area.height() / size.y);
    let shown = Rect::from_center_size(area.center(), size * scale);
    ui.painter().image(
        t.id(),
        shown,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// The chosen card's "temp", "load", "clock" or "power" sensor. Cards are matched by name; a lone
/// card is taken to be the chosen one unless a software renderer is chosen.
// ponytail: two identical cards both show the first one's readings; match by PCI address if
// adapter names ever carry it.
pub fn card<'a>(
    chosen: &str,
    what: &str,
    get: impl Fn(&str) -> Option<&'a Reading>,
) -> Option<&'a Reading> {
    let cards: Vec<&Reading> = (0..8)
        .filter_map(|n| get(&format!("gpu/{what}/{n}")))
        .collect();
    let named = cards.iter().find(|r| r.label.starts_with(chosen));
    match (named, cards.as_slice()) {
        (Some(r), _) => Some(r),
        (None, [only]) if !chosen.starts_with("llvmpipe") => Some(only),
        _ => None,
    }
}

pub fn chosen(app: &App) -> &str {
    app.gpu
        .adapters
        .as_ref()
        .and_then(|a| a.get(app.gpu.adapter))
        .map_or("", String::as_str)
}

fn reading(app: &App, what: &str) -> Option<String> {
    card(chosen(app), what, |id| app.feed.get(id))
        .map(|r| app::reading(r.kind, r.value, app.settings.fahrenheit))
}

pub fn fullscreen(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let leave = ctx.input_mut(|i| {
        i.consume_key(egui::Modifiers::NONE, Key::Escape)
            || i.consume_key(egui::Modifiers::NONE, Key::F11)
    });
    egui::CentralPanel::default()
        .frame(Frame::NONE)
        .show(ui, |ui| {
            let area = ui.max_rect();
            picture(app, ui, area);
            let status = app
                .stress
                .run
                .as_ref()
                .filter(|r| r.page == Page::Gpu)
                .and_then(|r| r.status.as_ref());
            let mut parts = vec![format!("{:.0} FPS", app.gpu.fps)];
            parts.extend(reading(app, "temp"));
            if let Some(Heavy::Bench(j)) = &app.heavy {
                parts.push(app::clock(j.started.elapsed()));
            }
            if let Some(s) = status {
                parts.push(app::clock(s.elapsed));
                parts.push(format!("{} errors", s.gpu_errors));
            }
            parts.push("Esc to leave".into());
            let galley = ui.painter().layout_no_wrap(
                parts.join("   ·   "),
                theme::mono(15.0),
                Color32::WHITE,
            );
            let chip = Rect::from_min_size(
                area.min + vec2(16.0, 16.0),
                galley.size() + vec2(24.0, 14.0),
            );
            ui.painter()
                .rect_filled(chip, 8.0, Color32::from_black_alpha(170));
            ui.painter()
                .galley(chip.min + vec2(12.0, 7.0), galley, Color32::WHITE);
        });
    if running(app) {
        ctx.request_repaint_after(Duration::from_millis(33));
    }
    if leave {
        set_fullscreen(app, &ctx, false);
    }
}

fn scene_card(ui: &mut Ui, scene: (&str, &str, &str), selected: bool) -> egui::Response {
    let p = pal(ui);
    let width = ui.available_width();
    let galley = ui.fonts_mut(|f| {
        f.layout(
            scene.2.to_owned(),
            theme::body(CAPTION),
            p.muted,
            width - 24.0,
        )
    });
    let (rect, r) = ui.allocate_exact_size(vec2(width, galley.size().y + 30.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), selected, scene.1));
    let fill = if selected || r.hovered() {
        p.raised
    } else {
        p.bg
    };
    let stroke = if selected { p.accent } else { p.line };
    ui.painter().rect(
        rect,
        6.0,
        fill,
        Stroke::new(1.0, stroke),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.min + vec2(12.0, 14.0),
        Align2::LEFT_CENTER,
        scene.1,
        theme::semi(14.0),
        p.text,
    );
    if selected {
        ui.painter().text(
            rect.right_top() + vec2(-12.0, 14.0),
            Align2::RIGHT_CENTER,
            icon::CHECK,
            theme::body(15.0),
            p.accent,
        );
    }
    ui.painter()
        .galley(rect.min + vec2(12.0, 23.0), galley, p.muted);
    widgets::focus_ring(ui, &r, rect, 6);
    r
}

/// The choices, which scroll. Returns the temperature limit to stress with.
fn controls(app: &mut App, ui: &mut Ui) -> Option<f64> {
    let busy = app.heavy.is_some();
    let mut limit = None;
    let adapters = app.gpu.adapters.clone().unwrap_or_default();
    widgets::card(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        if busy {
            ui.disable();
        }
        widgets::segmented(
            ui,
            "Mode",
            &mut app.gpu.stress_mode,
            &[(false, "Benchmark"), (true, "Stress")],
        );
        ui.label(RichText::new("Graphics card").font(theme::semi(14.0)));
        app.gpu.adapter = app.gpu.adapter.min(adapters.len().saturating_sub(1));
        widgets::select(
            ui,
            "gpu-adapter",
            "Graphics card",
            &mut app.gpu.adapter,
            &adapters,
            ui.available_width(),
        );
        ui.label(RichText::new("Scene").font(theme::semi(14.0)));
        let extra = (!app.gpu.stress_mode).then_some(COMPUTE);
        if app.gpu.stress_mode {
            app.gpu.scene = app.gpu.scene.min(SCENES.len() - 1);
        }
        for (i, scene) in SCENES.into_iter().chain(extra).enumerate() {
            if scene_card(ui, scene, app.gpu.scene == i).clicked() {
                app.gpu.scene = i;
                app.gpu.show_all = false;
            }
        }
        ui.add_space(4.0);
        if app.gpu.stress_mode {
            let sizes: Vec<String> = SIZES.iter().map(|(w, h)| format!("{w} x {h}")).collect();
            ui.label(RichText::new("Resolution").font(theme::semi(14.0)));
            widgets::select(
                ui,
                "gpu-size",
                "Resolution",
                &mut app.gpu.size,
                &sizes,
                ui.available_width(),
            );
            ui.label(RichText::new("Video memory test").font(theme::semi(14.0)));
            widgets::segmented(
                ui,
                "Video memory test",
                &mut app.gpu.vram,
                &[(0, "Off"), (1, "1 GiB"), (4, "4 GiB")],
            );
            ui.label(RichText::new("Time limit").font(theme::semi(14.0)));
            widgets::segmented(
                ui,
                "Time limit",
                &mut app.gpu.minutes,
                &[(5, "5 min"), (15, "15 min"), (30, "30 min"), (0, "None")],
            );
            limit = stress::temperature_limit(
                ui,
                "gpu-max-temp",
                &mut app.gpu.max_temp,
                rig_report::Load {
                    gpu: true,
                    ..Default::default()
                },
                &app.feed.latest,
                app.settings.fahrenheit,
            );
        } else {
            widgets::caption(
                ui,
                "Always 1920 x 1080 with the preview on, so scores compare.",
            );
        }
    });
    limit
}

/// The warning and the button stay in view below the choices, as on the Stability page.
fn setup(app: &mut App, ui: &mut Ui) {
    // In benchmark mode the button is alone down there.
    let footer = if app.gpu.stress_mode {
        stress::FOOTER
    } else {
        48.0
    };
    let limit = stress::scroll_above(ui, footer, |ui| controls(app, ui));
    ui.add_space(6.0);
    if app.gpu.stress_mode {
        let load = rig_report::Load {
            gpu: true,
            ..Default::default()
        };
        let readings = &app.feed.latest;
        // The badges above may be scrolled out of sight.
        let unprotected = rig_report::missing_temperatures(false, true, readings);
        let close = limit.and_then(|l| Some((stress::close_to(load, readings, l)?, l)));
        stress::full_load_warning(ui, &unprotected, close, app.settings.fahrenheit);
        ui.add_space(4.0);
        let blocked = app.blocked();
        if widgets::button_if(ui, blocked, Kind::Primary, icon::PLAY, "Start stress test").clicked()
        {
            start_stress(app, limit);
        }
    } else if widgets::button_if(
        ui,
        app.blocked(),
        Kind::Primary,
        icon::PLAY,
        "Run benchmark",
    )
    .clicked()
    {
        start_bench(app);
    }
}

fn scene_ids(app: &App) -> Vec<String> {
    match SCENES.get(app.gpu.scene) {
        Some(s) => vec![s.0.to_owned()],
        None => app
            .benches
            .iter()
            .filter(|b| b.group == Group::Gpu && b.id.starts_with("gpu-"))
            .map(|b| b.id.to_owned())
            .collect(),
    }
}

fn start_bench(app: &mut App) {
    app.gpu.history.clear();
    app.gpu.last = scene_ids(app);
    benchmarks::start(app, app.gpu.last.clone());
}

fn start_stress(app: &mut App, limit: Option<f64>) {
    app.gpu.history.clear();
    let g = &app.gpu;
    let config = StressConfig {
        gpu: true,
        gpu_adapter: Some(g.adapter),
        preview: Some(g.preview.clone()),
        gpu_scene: SCENES.get(g.scene).map(|s| s.0.to_owned()),
        gpu_size: SIZES[g.size.min(SIZES.len() - 1)],
        vram_mib: g.vram as usize * 1024,
        duration: (g.minutes > 0).then(|| Duration::from_secs(u64::from(g.minutes) * 60)),
        ..StressConfig::default()
    };
    stress::start(app, config, Page::Gpu, limit);
}

fn preview_card(app: &mut App, ui: &mut Ui) {
    let width = ui.available_width();
    let height = (width * 9.0 / 16.0).min((ui.ctx().content_rect().height() - 300.0).max(200.0));
    let (rect, r) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    r.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Preview"));
    picture(app, ui, rect);
    ui.painter().rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, pal(ui).line),
        StrokeKind::Inside,
    );
    let corner = Rect::from_min_size(rect.right_top() + vec2(-36.0, 8.0), vec2(28.0, 28.0));
    ui.painter()
        .rect_filled(corner, 6.0, pal(ui).surface.gamma_multiply(0.85));
    let mut full = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::F11));
    let mut over = ui.new_child(egui::UiBuilder::new().max_rect(corner));
    full |= widgets::icon_button(&mut over, icon::CORNERS_OUT, "Full screen (F11)").clicked();
    if full {
        let ctx = ui.ctx().clone();
        set_fullscreen(app, &ctx, true);
    }
}

fn stats(app: &mut App, ui: &mut Ui) {
    let run = app
        .stress
        .run
        .as_ref()
        .filter(|r| r.page == Page::Gpu && app.gpu.stress_mode);
    let status = run.and_then(|r| r.status.as_ref());
    let history = &app.gpu.history;
    let dash = || "–".to_owned();
    let fps = if running(app) {
        format!("{:.0}", app.gpu.fps)
    } else {
        "Idle".into()
    };
    let average = if history.is_empty() {
        dash()
    } else {
        format!("{:.0}", history.iter().sum::<f64>() / history.len() as f64)
    };
    let low = app
        .gpu
        .last
        .first()
        .filter(|_| !app.gpu.stress_mode && !running(app))
        .and_then(|id| app.latest.get(id))
        .and_then(|r| {
            Some(
                r.1.detail
                    .split_once("1% low ")?
                    .1
                    .split_whitespace()
                    .next()?
                    .to_owned(),
            )
        })
        .unwrap_or_else(dash);
    let temp = reading(app, "temp").unwrap_or_else(|| "No sensor".into());
    let clock = reading(app, "clock").unwrap_or_else(dash);
    let power = reading(app, "power").unwrap_or_else(dash);
    let mut tiles = vec![
        ("Frames per second", fps, None),
        ("Average", average, None),
        ("Temperature", temp, None),
        ("Clock", clock, None),
        ("Power", power, None),
    ];
    if app.gpu.stress_mode {
        let errors = status.map(|s| s.gpu_errors);
        let tone = errors.map(|e| if e > 0 { Tone::Bad } else { Tone::Good });
        tiles.push((
            "Artifact errors",
            errors.map_or_else(dash, |e| app::thousands(e as f64, 0)),
            tone,
        ));
    } else {
        tiles.push(("1% low", low, None));
    }
    let per_row = match ui.available_width() {
        w if w >= 860.0 => 6,
        w if w >= 420.0 => 3,
        _ => 2,
    };
    stress::stat_tiles(ui, &tiles, per_row);
}

/// Whether it failed comes before the picture and the numbers, as on the Stability page.
fn verdict(app: &App, ui: &mut Ui) {
    if app.gpu.stress_mode {
        if let Some(run) = app.stress.run.as_ref().filter(|r| r.page == Page::Gpu) {
            stress::result_banner(ui, run);
        }
        return;
    }
    for id in scene_ids(app) {
        if let Some(e) = app.bench.errors.get(&id) {
            widgets::banner(ui, Tone::Warn, &format!("{id}: {e}"));
        }
    }
}

fn results(app: &mut App, ui: &mut Ui) {
    if app.gpu.stress_mode {
        let Some(run) = app.stress.run.as_ref().filter(|r| r.page == Page::Gpu) else {
            return;
        };
        let fahrenheit = app.settings.fahrenheit;
        let convert = move |c: f64| if fahrenheit { c * 1.8 + 32.0 } else { c };
        stress::run_chart(ui, run, "Frame rate", "FPS", None, None, |s| s.fps);
        let unit = if fahrenheit { "°F" } else { "°C" };
        stress::run_chart(
            ui,
            run,
            "Temperature",
            unit,
            None,
            run.max_temp.map(convert),
            |s| s.temp.map(convert),
        );
        if let Some(status) = &run.status {
            stress::log(ui, &status.log);
        }
        return;
    }
    let ids = scene_ids(app);
    let done: Vec<_> = ids
        .iter()
        .filter_map(|id| app.latest.get(id).map(|r| r.1.clone()))
        .collect();
    if ids.len() > 1 {
        if done.is_empty() {
            return;
        }
        widgets::card(ui, |ui| {
            widgets::section_title(ui, "Compute and memory");
            for r in &done {
                ui.horizontal(|ui| {
                    ui.label(&r.name);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} {}", app::number(r.value), r.unit))
                                .font(theme::mono(13.0)),
                        );
                    });
                });
            }
        });
        return;
    }
    let Some(r) = done.first() else { return };
    let p = pal(ui);
    widgets::card(ui, |ui| {
        widgets::section_title(ui, &r.name);
        ui.horizontal(|ui| {
            ui.label(RichText::new(app::number(r.value)).font(theme::mono(30.0)));
            ui.label(RichText::new(&r.unit).color(p.muted));
        });
        widgets::caption(ui, format!("{} · {}", r.device, r.detail));
        if let Some(ranking) = app.rankings.get(&r.id) {
            ui.add_space(8.0);
            charts::ranking_bars(ui, ranking, &mut app.gpu.show_all);
        }
    });
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let p = pal(ui);
    if app.gpu.adapters.is_none() && app.gpu.job.is_none() && !app.demo {
        app.gpu.job = Some(Job::spawn(&app.ctx, |send, _| {
            send(rig_bench::gpu_adapters())
        }));
    }
    app.header(
        ui,
        "Render and compute tests with artifact checking",
        |_, _| {},
    );
    match &app.gpu.adapters {
        None => {
            let since = app
                .gpu
                .job
                .as_ref()
                .map(|j| j.started.elapsed())
                .unwrap_or_default();
            widgets::loading(ui, "Looking for graphics cards", since);
            return;
        }
        Some(a) if a.is_empty() => {
            if widgets::empty(
                ui,
                icon::GRAPHICS_CARD,
                "No usable GPU found. Install the graphics driver.",
                Some("Look again"),
            ) {
                app.gpu.adapters = None;
                if app.demo {
                    app.gpu.adapters = Some(demo::adapters());
                }
            }
            return;
        }
        Some(_) => {}
    }
    if running(app) {
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
    let narrow = ui.available_width() < 760.0;
    Panel::left("gpu-controls")
        .exact_size(if narrow { 272.0 } else { 312.0 })
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().inner_margin(Margin {
            right: 12,
            ..Margin::ZERO
        }))
        .show(ui, |ui| setup(app, ui));
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(p.bg))
        .show(ui, |ui| {
            widgets::page_scroll(ui, "gpu-live", |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                verdict(app, ui);
                preview_card(app, ui);
                stats(app, ui);
                results(app, ui);
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensors_follow_the_chosen_card() {
        let sensor = |id: &str, label: &str| Reading {
            id: id.into(),
            label: label.into(),
            kind: rig_core::ReadingKind::Temperature,
            value: 0.0,
        };
        let two = [
            sensor("gpu/temp/0", "Card A temperature"),
            sensor("gpu/temp/1", "Card B temperature"),
        ];
        let found = |all: &[Reading], chosen| {
            card(chosen, "temp", |id| all.iter().find(|r| r.id == id)).map(|r| r.id.clone())
        };
        assert_eq!(found(&two, "Card B").as_deref(), Some("gpu/temp/1"));
        assert_eq!(found(&two, "Card C"), None);
        assert_eq!(
            found(&two[..1], "Card A (driver)").as_deref(),
            Some("gpu/temp/0")
        );
        assert_eq!(found(&two[..1], "llvmpipe (LLVM)"), None);
    }
}
