//! Stability test, and the run state it shares with the GPU stress test.
use crate::app::{self, span, App, Heavy, Page};
use crate::charts::{self, Chart, Series};
use crate::demo;
use crate::jobs::{self, Job};
use crate::pages::gpu as gpu_page;
use crate::theme::{self, pal, CAPTION};
use crate::widgets::{self, Kind, Tone};
use eframe::egui::{self, vec2, Frame, Id, Margin, Panel, RichText, Ui};
use egui_phosphor::regular as icon;
use rig_bench::{Stress, StressConfig, StressStatus};
use rig_core::{Reading, ReadingKind};
use rig_report::Load;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::Duration;

pub enum Msg {
    Status(StressStatus),
    /// The test could not start.
    Failed(String),
}

/// Why a run ended.
#[derive(Clone, PartialEq, Debug)]
pub enum Ended {
    Limit,
    User,
    /// The reading that passed the temperature limit.
    Temperature(String),
}

pub struct Sample {
    /// Seconds since the start.
    pub t: f64,
    pub temp: Option<f64>,
    pub load: Option<f64>,
    pub clock: Option<f64>,
    pub fps: Option<f64>,
}

pub struct Run {
    pub page: Page,
    pub planned: Option<Duration>,
    pub max_temp: Option<f64>,
    /// What is under test: the temperature limit is for these parts.
    pub load: Load,
    /// The CPU figure comes from an ACPI zone.
    pub acpi: bool,
    pub status: Option<StressStatus>,
    pub samples: VecDeque<Sample>,
    pub ended: Option<Ended>,
    pub failed: Option<String>,
    pub done: bool,
}

pub struct State {
    pub cpu: bool,
    pub fpu: bool,
    pub cache: bool,
    pub memory: bool,
    pub memory_gib: usize,
    pub disk: bool,
    pub gpu: bool,
    /// Time limit; 0 = until stopped.
    pub minutes: u32,
    pub max_temp: f64,
    pub run: Option<Run>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            cpu: true,
            fpu: true,
            cache: true,
            memory: false,
            memory_gib: 2,
            disk: false,
            gpu: false,
            minutes: 15,
            max_temp: 100.0,
            run: None,
        }
    }
}

const MEMORY_GIB: [usize; 5] = [1, 2, 4, 8, 16];

/// PASS only for a run that reached its limit with verified work and no error.
pub fn verdict(s: &StressStatus, ended: &Ended) -> (Tone, String) {
    let time = span(s.elapsed);
    if s.errors > 0 {
        let what = if s.gpu_errors > 0 {
            format!(
                " {} came from the graphics card: wrong pixels or results.",
                s.gpu_errors
            )
        } else {
            String::new()
        };
        let plural = if s.errors == 1 { "" } else { "s" };
        return (
            Tone::Bad,
            format!(
                "Failed: {} error{plural} in {time}.{what} Lower the overclock or check cooling.",
                s.errors
            ),
        );
    }
    // Also when the run is too short to have checked anything: that is not a failure of the hardware.
    if s.incomplete || (*ended == Ended::Limit && s.passes == 0) {
        let why = match ended {
            Ended::Temperature(t) => format!("stopped at {t}. "),
            _ => String::new(),
        };
        // Log lines start with "[  12.3s] ".
        let last = s.log.last().map_or("nothing was verified", |l| {
            l.split_once("] ").map_or(l.as_str(), |p| p.1)
        });
        return (Tone::Warn, format!("Not complete: {why}{last}"));
    }
    match ended {
        Ended::Temperature(t) => (
            Tone::Warn,
            format!("Stopped at {t} after {time}, no errors so far"),
        ),
        Ended::User => (
            Tone::Neutral,
            format!("Stopped after {time}, no errors so far"),
        ),
        Ended::Limit => (Tone::Good, format!("Passed: {time}, no errors")),
    }
}

pub fn start(app: &mut App, config: StressConfig, page: Page, max_temp: Option<f64>) {
    if app.heavy.is_some() {
        return;
    }
    let planned = config.duration;
    app.stress.run = Some(Run {
        page,
        planned,
        max_temp,
        load: Load {
            cpu: config.cpu || config.fpu || config.cache || config.memory_mib > 0,
            gpu: config.gpu,
            disk: config.disk_dir.is_some(),
        },
        acpi: false,
        status: None,
        samples: VecDeque::new(),
        ended: None,
        failed: None,
        done: false,
    });
    let demo = app.demo;
    app.heavy = Some(Heavy::Stress(Job::spawn(&app.ctx, move |send, cancel| {
        if demo {
            return demo::stress(send, cancel, planned);
        }
        let mut stress = match Stress::start(config) {
            Ok(s) => s,
            Err(e) => return send(Msg::Failed(e)),
        };
        let mut stopping = false;
        loop {
            if cancel.load(Ordering::Relaxed) && !stopping {
                stress.stop();
                stopping = true;
            }
            let status = stress.status();
            let running = status.running;
            send(Msg::Status(status));
            if !running {
                break;
            }
            if stopping {
                std::thread::sleep(Duration::from_millis(100));
            } else {
                jobs::pause(cancel, Duration::from_millis(500));
            }
        }
        // Dropping joins the workers, here and not on the UI thread.
    })));
}

pub fn message(app: &mut App, msg: Msg, _cancelled: bool) {
    let Some(run) = &mut app.stress.run else {
        return;
    };
    match msg {
        Msg::Status(s) => run.status = Some(s),
        Msg::Failed(e) => run.failed = Some(e),
    }
}

pub fn finished(app: &mut App, crashed: bool, cancelled: bool) {
    let Some(run) = &mut app.stress.run else {
        return;
    };
    run.done = true;
    if crashed {
        run.failed = Some("The stress test stopped unexpectedly. Details are in crash.log.".into());
    }
    let elapsed = run.status.as_ref().map_or(Duration::ZERO, |s| s.elapsed);
    let early = run.planned.is_none_or(|p| elapsed < p);
    run.ended.get_or_insert(if cancelled && early {
        Ended::User
    } else {
        Ended::Limit
    });
}

/// Text of the running strip.
pub fn progress(app: &App) -> String {
    match &app.stress.run {
        Some(r) if r.page == Page::Gpu => {
            "GPU stress test".to_owned()
                + if r.status.is_none() {
                    ", starting"
                } else {
                    " running"
                }
        }
        Some(r) if r.status.is_none() => "Stability test, starting".to_owned(),
        _ => "Stability test running".to_owned(),
    }
}

/// Time in the running strip and the share done: "5:12 of 15:00" when the run has a limit.
pub fn timing(planned: Option<Duration>, ran: Duration) -> (String, Option<f32>) {
    let Some(planned) = planned else {
        return (app::clock(ran), None);
    };
    // Stopping the workers takes a moment longer than the limit.
    let ran = ran.min(planned);
    (
        format!("{} of {}", app::clock(ran), app::clock(planned)),
        Some(ran.as_secs_f32() / planned.as_secs_f32()),
    )
}

/// The hottest of the sensors the temperature limit is for.
fn hottest_watched(load: Load, readings: &[Reading]) -> Option<&Reading> {
    rig_report::watched_temperatures(load, readings).max_by(|a, b| a.value.total_cmp(&b.value))
}

/// The sensor already within 5 °C of `limit`, or past it: a test would stop almost at once.
pub fn close_to(load: Load, readings: &[Reading], limit: f64) -> Option<&Reading> {
    hottest_watched(load, readings).filter(|r| limit - r.value <= 5.0)
}

/// One point per sensor poll, and the temperature limit.
pub fn sample(app: &mut App, readings: &[Reading]) {
    let chosen = gpu_page::chosen(app).to_owned();
    let Some(run) = &mut app.stress.run else {
        return;
    };
    if run.done {
        return;
    }
    let gpu = run.page == Page::Gpu;
    let find = |id: &str| readings.iter().find(|r| r.id == id);
    let value = |id: &str| find(id).map(|r| r.value);
    let card = |what| gpu_page::card(&chosen, what, find).map(|r| r.value);
    let hottest = |prefix: &str| {
        readings
            .iter()
            .filter(|r| r.kind == ReadingKind::Temperature && r.id.starts_with(prefix))
            .map(|r| r.value)
            .reduce(f64::max)
    };
    let clocks: Vec<f64> = readings
        .iter()
        .filter(|r| r.kind == ReadingKind::Clock && r.id.starts_with("cpu/clock/"))
        .map(|r| r.value)
        .collect();
    let status = run.status.as_ref();
    run.samples.push_back(Sample {
        t: status.map_or(0.0, |s| s.elapsed.as_secs_f64()),
        temp: if gpu {
            hottest("gpu/temp/")
        } else {
            rig_report::cpu_temperature(readings).map(|r| r.value)
        },
        load: if gpu {
            card("load")
        } else {
            value("cpu/load/total")
        },
        clock: if gpu {
            card("clock")
        } else {
            (!clocks.is_empty()).then(|| clocks.iter().sum::<f64>() / clocks.len() as f64)
        },
        fps: status.and_then(|s| s.gpu_fps),
    });
    if run.samples.len() > 3600 {
        run.samples.pop_front();
    }
    run.acpi = rig_report::cpu_temperature_is_acpi(readings);
    let hot = run
        .max_temp
        .and_then(|limit| hottest_watched(run.load, readings).filter(|r| r.value >= limit));
    if let Some(r) = hot {
        if run.ended.is_none() {
            run.ended = Some(Ended::Temperature(format!(
                "{} ({})",
                app::reading(r.kind, r.value, app.settings.fahrenheit),
                r.label
            )));
            app.cancel_heavy();
        }
    }
}

/// The "Stop at" field, with a warning for each part under load whose temperature no sensor reads.
/// Returns the limit to run with: None when there is no temperature sensor at all.
pub fn temperature_limit(
    ui: &mut Ui,
    id: &str,
    limit: &mut f64,
    load: Load,
    readings: &[Reading],
    fahrenheit: bool,
) -> Option<f64> {
    let p = pal(ui);
    let missing = rig_report::missing_temperatures(load.cpu, load.gpu, readings);
    for part in &missing {
        widgets::badge(ui, Tone::Warn, &format!("{part} not protected"));
        let why = format!("No {part} temperature sensor. See System, Access.");
        widgets::caption(ui, why);
    }
    if load.cpu && rig_report::cpu_temperature_is_acpi(readings) {
        widgets::badge(ui, Tone::Warn, "CPU watched by ACPI zone");
        widgets::caption(
            ui,
            "No processor temperature sensor. The limit uses the ACPI zone, which may not be \
             the processor. See System, Access.",
        );
    }
    if !readings.iter().any(|r| r.kind == ReadingKind::Temperature) {
        if missing.is_empty() {
            widgets::badge(ui, Tone::Warn, "No temperature limit");
        }
        return None;
    }
    let to = |c: f64| {
        if fahrenheit {
            (c * 1.8 + 32.0).round()
        } else {
            c
        }
    };
    let from = |v: f64| if fahrenheit { (v - 32.0) / 1.8 } else { v };
    let unit = if fahrenheit { "°F" } else { "°C" };
    let before = to(*limit);
    let mut shown = before;
    let rejected = widgets::row(ui, |ui| {
        ui.label("Stop at");
        let rejected = widgets::number_field(
            ui,
            Id::unique(id),
            "Stop at temperature",
            &mut shown,
            to(40.0)..=to(120.0),
        );
        ui.label(RichText::new(unit).color(p.muted));
        rejected
    });
    if shown != before {
        *limit = from(shown);
    }
    if rejected {
        let text = format!("Between {} and {} {unit}", to(40.0), to(120.0));
        ui.label(RichText::new(text).color(p.warn));
    }
    if let Some(r) = hottest_watched(load, readings) {
        let now = app::reading(r.kind, r.value, fahrenheit);
        widgets::caption(ui, format!("Now {now} ({})", r.label));
    }
    if close_to(load, readings, *limit).is_some() {
        widgets::badge(ui, Tone::Warn, "Close to the limit");
        widgets::caption(ui, "The test could stop almost at once.");
    }
    Some(*limit)
}

/// `unprotected`: parts no temperature limit covers. `close`: the sensor near the limit, with the
/// limit. Both are said again here, next to the button.
pub fn full_load_warning(
    ui: &mut Ui,
    unprotected: &[&str],
    close: Option<(&Reading, f64)>,
    fahrenheit: bool,
) {
    let p = pal(ui);
    let degrees = |c| app::reading(ReadingKind::Temperature, c, fahrenheit);
    let text = if !unprotected.is_empty() {
        let parts = unprotected.join(" or ");
        format!("Full load with no {parts} temperature limit. Save your work first.")
    } else if let Some((r, limit)) = close {
        format!(
            "Now {}, close to the {} limit. Save your work first.",
            degrees(r.value),
            degrees(limit)
        )
    } else {
        "This runs your hardware at full load. Save your work first.".to_owned()
    };
    ui.horizontal_top(|ui| {
        ui.label(RichText::new(icon::WARNING).color(p.warn));
        ui.add(egui::Label::new(RichText::new(text).size(CAPTION)).wrap());
    });
}

fn group(ui: &mut Ui, name: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(name).font(theme::semi(14.0)));
}

/// What to test and for how long. Returns the temperature limit to run with.
fn options(app: &mut App, ui: &mut Ui) -> Option<f64> {
    let running = app.heavy.is_some();
    let data = app.data.clone();
    let s = &mut app.stress;
    let fahrenheit = app.settings.fahrenheit;
    widgets::card(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        if running {
            ui.disable();
        }
        widgets::section_title(ui, "What to stress");
        widgets::switch(ui, &mut s.cpu, "CPU");
        widgets::switch(ui, &mut s.fpu, "FPU");
        widgets::switch(ui, &mut s.cache, "Cache");
        ui.horizontal(|ui| {
            widgets::switch(ui, &mut s.memory, "Memory");
            if s.memory {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let sizes: Vec<String> =
                        MEMORY_GIB.iter().map(|g| format!("{g} GiB")).collect();
                    widgets::select(
                        ui,
                        "stress-memory",
                        "Memory size",
                        &mut s.memory_gib,
                        &sizes,
                        96.0,
                    );
                });
            }
        });
        // A disk test writes all the time, so it starts with the shortest limit.
        if widgets::switch(ui, &mut s.disk, "Disk").changed() && s.disk {
            s.minutes = 10;
        }
        if s.disk {
            let dir = if app.demo {
                "C:\\Sample\\Rigscope".to_owned()
            } else {
                app.settings.disk_dir(data.as_deref()).display().to_string()
            };
            ui.add(egui::Label::new(RichText::new(dir).font(theme::mono(CAPTION))).truncate());
            widgets::caption(
                ui,
                "Long write tests wear an SSD. The folder is set on the Benchmarks page.",
            );
        }
        widgets::switch(ui, &mut s.gpu, "GPU");
        group(ui, "Time limit");
        widgets::segmented(
            ui,
            "Time limit",
            &mut s.minutes,
            &[(10, "10 min"), (15, "15 min"), (60, "1 hour"), (0, "None")],
        );
        group(ui, "Temperature");
        temperature_limit(
            ui,
            "stress-max-temp",
            &mut s.max_temp,
            Load {
                cpu: s.cpu || s.fpu || s.cache || s.memory,
                gpu: s.gpu,
                disk: s.disk,
            },
            &app.feed.latest,
            fahrenheit,
        )
    })
}

/// Two lines of warning, the button and the gaps between them.
pub const FOOTER: f32 = 100.0;

/// What `options` draws scrolls; the `footer` points below it stay in view in a low window.
pub fn scroll_above<R>(ui: &mut Ui, footer: f32, options: impl FnOnce(&mut Ui) -> R) -> R {
    egui::ScrollArea::vertical()
        .max_height(ui.available_height() - footer)
        .auto_shrink([false, true])
        .show(ui, options)
        .inner
}

fn setup(app: &mut App, ui: &mut Ui) {
    let limit = scroll_above(ui, FOOTER, |ui| options(app, ui));
    let s = &app.stress;
    let cpu = s.cpu || s.fpu || s.cache || s.memory;
    ui.add_space(6.0);
    // The badges above may be scrolled out of sight.
    let unprotected = rig_report::missing_temperatures(cpu, s.gpu, &app.feed.latest);
    let load = Load {
        cpu,
        gpu: s.gpu,
        disk: s.disk,
    };
    let close = limit.and_then(|l| Some((close_to(load, &app.feed.latest, l)?, l)));
    full_load_warning(ui, &unprotected, close, app.settings.fahrenheit);
    ui.add_space(4.0);
    let nothing = !(s.cpu || s.fpu || s.cache || s.memory || s.disk || s.gpu);
    let blocked = if app.heavy.is_some() {
        Some("Another test is running. Wait for it or cancel it.")
    } else {
        nothing.then_some("Choose at least one test")
    };
    if !widgets::button_if(ui, blocked, Kind::Primary, icon::PLAY, "Start test").clicked() {
        return;
    }
    let config = StressConfig {
        cpu: s.cpu,
        fpu: s.fpu,
        cache: s.cache,
        memory_mib: if s.memory {
            MEMORY_GIB[s.memory_gib.min(MEMORY_GIB.len() - 1)] * 1024
        } else {
            0
        },
        disk_dir: s.disk.then(|| app.settings.disk_dir(app.data.as_deref())),
        disk_mib: 1024,
        gpu: s.gpu,
        gpu_adapter: app
            .gpu
            .adapters
            .as_ref()
            .filter(|a| !a.is_empty())
            .map(|_| app.gpu.adapter),
        preview: s.gpu.then(|| app.gpu.preview.clone()),
        duration: (s.minutes > 0).then(|| Duration::from_secs(u64::from(s.minutes) * 60)),
        ..StressConfig::default()
    };
    if let (Some(dir), false) = (&config.disk_dir, app.demo) {
        let _ = std::fs::create_dir_all(dir);
    }
    start(app, config, Page::Stability, limit);
}

pub fn result_banner(ui: &mut Ui, run: &Run) {
    if let Some(e) = &run.failed {
        widgets::banner(ui, Tone::Bad, &format!("Could not run: {e}"));
    } else if let (true, Some(status @ StressStatus { running: false, .. }), Some(ended)) =
        (run.done, &run.status, &run.ended)
    {
        let (tone, text) = verdict(status, ended);
        widgets::banner(ui, tone, &text);
    }
}

pub fn stat_tiles(ui: &mut Ui, tiles: &[(&str, String, Option<Tone>)], per_row: usize) {
    let p = pal(ui);
    for chunk in tiles.chunks(per_row) {
        ui.columns(per_row, |cols| {
            for (ui, (name, value, tone)) in cols.iter_mut().zip(chunk) {
                widgets::card_frame(p)
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(
                            egui::Label::new(RichText::new(*name).size(CAPTION).color(p.muted))
                                .truncate(),
                        );
                        let color = tone.map_or(p.text, |t| t.color(p));
                        ui.add(
                            egui::Label::new(
                                RichText::new(value).font(theme::mono(20.0)).color(color),
                            )
                            .truncate(),
                        );
                    });
            }
        });
    }
}

fn series(
    run: &Run,
    name: &str,
    color: egui::Color32,
    value: impl Fn(&Sample) -> Option<f64>,
) -> Vec<Series> {
    let now = run.samples.back().map_or(0.0, |s| s.t);
    let points = run
        .samples
        .iter()
        .filter_map(|s| Some((now - s.t, value(s)?)))
        .collect();
    vec![Series {
        name: name.to_owned(),
        color,
        points,
    }]
}

/// A titled chart card over the samples of a run.
pub fn run_chart(
    ui: &mut Ui,
    run: &Run,
    title: &str,
    unit: &str,
    range: Option<(f64, f64)>,
    limit: Option<f64>,
    value: impl Fn(&Sample) -> Option<f64>,
) {
    let p = pal(ui);
    let elapsed = run.samples.back().map_or(0.0, |s| s.t);
    widgets::card(ui, |ui| {
        ui.label(RichText::new(format!("{title}, {unit}")).font(theme::semi(14.0)));
        let data = series(run, title, p.series[0], value);
        if data[0].points.is_empty() {
            widgets::muted(ui, format!("No {} sensor.", title.to_lowercase()));
            return;
        }
        let chart = Chart {
            height: 110.0,
            window: elapsed.max(60.0),
            unit,
            range,
            limit,
            name: title,
        };
        charts::line_chart(ui, &chart, &data);
    });
}

fn live(app: &mut App, ui: &mut Ui) {
    let Some(run) = app
        .stress
        .run
        .as_ref()
        .filter(|r| r.page == Page::Stability)
    else {
        widgets::empty(ui, icon::PULSE, "Choose what to stress and press Start test. Every result is checked, so a single wrong bit is counted as an error.", None);
        return;
    };
    ui.spacing_mut().item_spacing.y = 10.0;
    result_banner(ui, run);
    let status = run.status.clone().unwrap_or_default();
    let fahrenheit = app.settings.fahrenheit;
    let temperature = run.samples.back().and_then(|s| s.temp);
    let tiles = [
        ("Time", app::clock(status.elapsed), None),
        (
            "Checks passed",
            app::thousands(status.passes as f64, 0),
            None,
        ),
        (
            "Errors",
            app::thousands(status.errors as f64, 0),
            (status.errors > 0).then_some(Tone::Bad),
        ),
        (
            if run.acpi {
                "ACPI zone"
            } else {
                "CPU temperature"
            },
            temperature.map_or_else(
                || "No sensor".into(),
                |t| app::reading(ReadingKind::Temperature, t, fahrenheit),
            ),
            None,
        ),
    ];
    stat_tiles(
        ui,
        &tiles,
        if ui.available_width() >= 520.0 { 4 } else { 2 },
    );
    let unit = if fahrenheit { "°F" } else { "°C" };
    let convert = move |c: f64| if fahrenheit { c * 1.8 + 32.0 } else { c };
    run_chart(ui, run, "Load", "%", Some((0.0, 100.0)), None, |s| s.load);
    run_chart(
        ui,
        run,
        "Temperature",
        unit,
        None,
        run.max_temp.map(convert),
        |s| s.temp.map(convert),
    );
    run_chart(ui, run, "Clock", "MHz", None, None, |s| s.clock);
    log(ui, &status.log);
}

pub fn log(ui: &mut Ui, lines: &[String]) {
    let p = pal(ui);
    widgets::card(ui, |ui| {
        ui.label(RichText::new("Log").font(theme::semi(14.0)));
        if lines.is_empty() {
            widgets::muted(ui, "Nothing to report.");
        }
        egui::ScrollArea::vertical()
            .id_salt("stress-log")
            .max_height(150.0)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
                for line in lines {
                    ui.add(
                        egui::Label::new(
                            RichText::new(line).font(theme::mono(CAPTION)).color(p.text),
                        )
                        .wrap()
                        .selectable(true),
                    );
                }
            });
    });
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let p = pal(ui);
    app.header(ui, "Loads the hardware and checks every result", |_, _| {});
    let narrow = ui.available_width() < 760.0;
    Panel::left("stress-setup")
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
            widgets::page_scroll(ui, "stress-live", |ui| live(app, ui));
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_counts_up_to_the_time_limit() {
        let secs = Duration::from_secs;
        let (text, done) = timing(Some(secs(900)), secs(312));
        assert_eq!(text, "5:12 of 15:00");
        assert!((done.unwrap() - 0.3467).abs() < 0.001, "{done:?}");
        assert_eq!(
            timing(Some(secs(900)), secs(903)),
            ("15:00 of 15:00".into(), Some(1.0))
        );
        assert_eq!(timing(None, secs(312)), ("5:12".into(), None));
    }

    #[test]
    fn close_to_the_limit_looks_at_the_parts_under_load() {
        let reading = |id: &str, value| Reading {
            id: id.into(),
            label: id.into(),
            kind: ReadingKind::Temperature,
            value,
        };
        let all = [
            reading("cpu/temp/package", 95.0),
            reading("gpu/temp/0", 60.0),
        ];
        let cpu = Load {
            cpu: true,
            ..Default::default()
        };
        let gpu = Load {
            gpu: true,
            ..Default::default()
        };
        assert!(close_to(cpu, &all, 100.0).is_some());
        assert!(close_to(cpu, &all, 101.0).is_none());
        assert!(close_to(cpu, &all, 90.0).is_some(), "already past it");
        assert!(close_to(gpu, &all, 95.0).is_none());
    }

    #[test]
    fn pass_needs_a_reached_limit_verified_work_and_no_errors() {
        let ok = StressStatus {
            elapsed: Duration::from_secs(240),
            passes: 10,
            ..Default::default()
        };
        let check = |s: &StressStatus, e: Ended, tone: Tone, start: &str| {
            let v = verdict(s, &e);
            assert_eq!(v.0, tone, "{}", v.1);
            assert!(v.1.starts_with(start), "{}", v.1);
        };
        check(&ok, Ended::Limit, Tone::Good, "Passed: 4 min");
        check(
            &StressStatus {
                errors: 3,
                ..ok.clone()
            },
            Ended::Limit,
            Tone::Bad,
            "Failed: 3 errors",
        );
        let short = StressStatus {
            incomplete: true,
            log: vec!["[    0.4s] CPU: no check was completed".into()],
            ..ok.clone()
        };
        check(
            &short,
            Ended::Limit,
            Tone::Warn,
            "Not complete: CPU: no check",
        );
        check(&short, Ended::User, Tone::Warn, "Not complete: CPU");
        check(
            &short,
            Ended::Temperature("101 °C".into()),
            Tone::Warn,
            "Not complete: stopped at 101 °C. CPU",
        );
        check(
            &StressStatus {
                passes: 0,
                ..ok.clone()
            },
            Ended::Limit,
            Tone::Warn,
            "Not complete",
        );
        check(
            &ok,
            Ended::User,
            Tone::Neutral,
            "Stopped after 4 min, no errors so far",
        );
    }
}
