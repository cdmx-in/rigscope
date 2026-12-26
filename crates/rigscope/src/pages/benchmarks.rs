//! Benchmark list on the left; value, grid, ranking and history on the right.
use crate::app::{self, App, Heavy};
use crate::charts;
use crate::demo;
use crate::jobs::Job;
use crate::pages::overview::ordinal;
use crate::store;
use crate::theme::{self, pal, CAPTION};
use crate::widgets::{self, Kind, Tone};
use eframe::egui::{
    self, pos2, vec2, Align2, Frame, Margin, Panel, RichText, Role, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo,
};
use egui_phosphor::regular as icon;
use rig_bench::{Bench, Group, Options};
use rig_core::BenchResult;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

pub enum Msg {
    Started(String),
    Finished(String, Result<BenchResult, String>),
}

#[derive(Default)]
pub struct State {
    pub selected: String,
    pub show_all: bool,
    /// Ids of the current or last run, in order.
    pub queue: Vec<String>,
    pub done: usize,
    pub current: Option<String>,
    pub errors: HashMap<String, String>,
    fresh: HashSet<String>,
    /// Index into the drive list for the raw drive tests.
    pub drive: usize,
}

fn group_name(g: Group) -> &'static str {
    match g {
        Group::Cpu => "Processor",
        Group::Fpu => "Floating point",
        Group::Memory => "Cache and memory",
        Group::Disk => "Disk",
        Group::Gpu => "Graphics",
    }
}

const GROUPS: [Group; 5] = [
    Group::Cpu,
    Group::Fpu,
    Group::Memory,
    Group::Disk,
    Group::Gpu,
];

/// Paths of the physical drives, from the inventory.
pub fn drives(app: &App) -> Vec<(String, PathBuf)> {
    let Some(s) = app.section("hardware/storage") else {
        return Vec::new();
    };
    let Some(path) = s.columns.iter().position(|c| c == "Path") else {
        return Vec::new();
    };
    s.rows
        .iter()
        .filter_map(|r| {
            Some((
                r.first()?.clone(),
                PathBuf::from(r.get(path).filter(|p| !p.is_empty())?),
            ))
        })
        .collect()
}

/// Raw drive tests need administrator rights; without them "Run all" leaves them out.
fn runnable(app: &App, id: &str) -> bool {
    !id.starts_with("drive-") || (app.elevated && !drives(app).is_empty())
}

pub fn start(app: &mut App, ids: Vec<String>) {
    if app.heavy.is_some() || ids.is_empty() {
        return;
    }
    let demo = app.demo;
    let options = Options {
        disk_dir: app.settings.disk_dir(app.data.as_deref()),
        drive: drives(app).get(app.bench.drive).map(|d| d.1.clone()),
        gpu_adapter: app
            .gpu
            .adapters
            .as_ref()
            .filter(|a| !a.is_empty())
            .map(|_| app.gpu.adapter),
        preview: Some(app.gpu.preview.clone()),
        ..Options::default()
    };
    if !demo && ids.iter().any(|i| i.starts_with("disk-")) {
        let _ = std::fs::create_dir_all(&options.disk_dir);
    }
    app.bench.queue = ids.clone();
    app.bench.done = 0;
    app.bench.current = None;
    app.bench.fresh.clear();
    for id in &ids {
        app.bench.errors.remove(id);
    }
    app.heavy = Some(Heavy::Bench(Job::spawn(&app.ctx, move |send, cancel| {
        for id in ids {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            send(Msg::Started(id.clone()));
            let result = if demo {
                demo::bench(&id, cancel)
            } else {
                rig_bench::run(&id, &options, cancel)
            };
            send(Msg::Finished(id, result));
        }
    })));
}

pub fn message(app: &mut App, msg: Msg) {
    match msg {
        Msg::Started(id) => app.bench.current = Some(id),
        Msg::Finished(id, result) => {
            app.bench.done += 1;
            app.bench.current = None;
            match result {
                Ok(r) => {
                    app.bench.fresh.insert(id.clone());
                    app.latest.insert(id, (app::now_unix(), r));
                    app.rerank();
                }
                Err(e) if e != "cancelled" => {
                    app.bench.errors.insert(id, e);
                }
                Err(_) => {}
            }
        }
    }
}

/// Writes the run into the history folder.
pub fn finished(app: &mut App, crashed: bool) {
    if let Some(id) = app.bench.current.take() {
        if crashed {
            app.bench.errors.insert(
                id,
                "The benchmark stopped unexpectedly. Details are in crash.log.".into(),
            );
        }
    }
    let new: Vec<(u64, BenchResult)> = app
        .bench
        .fresh
        .iter()
        .filter_map(|id| app.latest.get(id).cloned())
        .collect();
    if let Some(data) = &app.data {
        if !new.is_empty() {
            let mut snapshot = app.snapshot();
            snapshot.results = new.iter().map(|n| n.1.clone()).collect();
            snapshot.results.sort_by(|a, b| a.id.cmp(&b.id));
            if let Err(e) = store::write_snapshot(&data.join("history"), &snapshot) {
                app.toast(Tone::Bad, format!("Result not saved: {e}"));
            }
        }
    }
    app.history.extend(new);
    app.rerank();
    let failed = app
        .bench
        .errors
        .keys()
        .filter(|k| app.bench.queue.contains(k))
        .count();
    if failed > 0 {
        app.toast(
            Tone::Warn,
            format!(
                "{failed} of {} benchmarks did not finish.",
                app.bench.queue.len()
            ),
        );
    }
}

fn bench_name(app: &App, id: &str) -> String {
    app.benches
        .iter()
        .find(|b| b.id == id)
        .map_or_else(|| id.to_owned(), |b| b.name.to_owned())
}

/// The text of the running strip.
pub fn progress(app: &App) -> String {
    let total = app.bench.queue.len();
    match &app.bench.current {
        Some(id) if total > 1 => format!(
            "Running {}, {} of {total}",
            bench_name(app, id),
            app.bench.done + 1
        ),
        Some(id) => format!("Running {}", bench_name(app, id)),
        None => "Starting benchmarks".to_owned(),
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    if app.bench.selected.is_empty() || !app.benches.iter().any(|b| b.id == app.bench.selected) {
        app.bench.selected = app
            .benches
            .iter()
            .find(|b| b.id == "ram-read")
            .or_else(|| app.benches.first())
            .map_or_else(String::new, |b| b.id.to_owned());
    }
    let done = app
        .benches
        .iter()
        .filter(|b| app.latest.contains_key(b.id))
        .count();
    let context = format!("{done} of {} measured on this PC", app.benches.len());
    app.header(ui, &context, |app, ui| {
        let blocked = app
            .blocked()
            .or(app.benches.is_empty().then_some("No benchmarks available"));
        if widgets::button_if(ui, blocked, Kind::Primary, icon::PLAY, "Run all").clicked() {
            let ids = app
                .benches
                .iter()
                .map(|b| b.id.to_owned())
                .filter(|id| runnable(app, id))
                .collect();
            start(app, ids);
        }
        if app.settings.results_dir.is_some() {
            let blocked = app.latest.is_empty().then_some("Run a benchmark first");
            if widgets::button_if(
                ui,
                blocked,
                Kind::Secondary,
                icon::SHARE_NETWORK,
                "Share result",
            )
            .clicked()
            {
                share(app);
            }
        }
    });
    if app.benches.is_empty() {
        widgets::empty(
            ui,
            icon::GAUGE,
            "No benchmarks are available in this build.",
            None,
        );
        return;
    }
    let narrow = ui.available_width() < 760.0;
    let p = pal(ui);
    Panel::left("bench-list")
        .exact_size(if narrow { 264.0 } else { 320.0 })
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().inner_margin(Margin {
            right: 12,
            ..Margin::ZERO
        }))
        .show(ui, |ui| list(app, ui, narrow));
    egui::CentralPanel::default()
        .frame(Frame::NONE.fill(p.bg))
        .show(ui, |ui| {
            widgets::page_scroll(ui, ("bench", app.bench.selected.clone()), |ui| {
                detail(app, ui)
            });
        });
}

fn share(app: &mut App) {
    let Some(dir) = app.settings.results_dir.clone() else {
        return;
    };
    if app.demo {
        app.toast(Tone::Neutral, "Demo data is not shared.");
        return;
    }
    let snapshot = app.snapshot();
    app.background(move || {
        let outcome = store::write_snapshot(&dir, &snapshot);
        Some(Box::new(move |app: &mut App| match outcome {
            Ok(path) => {
                app.toast(Tone::Good, format!("Shared as {}", path.display()));
                app.load_fleet();
            }
            Err(e) => app.toast(Tone::Bad, format!("Not shared: {e}")),
        }) as app::Action)
    });
}

fn list(app: &mut App, ui: &mut Ui, narrow: bool) {
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for group in GROUPS {
                let benches: Vec<Bench> = app
                    .benches
                    .iter()
                    .filter(|b| b.group == group)
                    .copied()
                    .collect();
                if benches.is_empty() {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.set_min_height(34.0);
                    ui.label(RichText::new(group_name(group)).font(theme::semi(14.0)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let name = format!("Run {} group", group_name(group).to_lowercase());
                        let blocked = app.blocked();
                        let r =
                            widgets::button_if(ui, blocked, Kind::Ghost, icon::PLAY, "Run group");
                        r.widget_info(|| {
                            WidgetInfo::labeled(Role::Button, blocked.is_none(), &name)
                        });
                        if r.clicked() {
                            let ids = benches
                                .iter()
                                .map(|b| b.id.to_owned())
                                .filter(|id| runnable(app, id))
                                .collect();
                            start(app, ids);
                        }
                    });
                });
                for b in &benches {
                    row(app, ui, b, narrow);
                }
                ui.add_space(6.0);
            }
        });
}

fn row(app: &mut App, ui: &mut Ui, b: &Bench, narrow: bool) {
    let p = pal(ui);
    let selected = app.bench.selected == b.id;
    let running = app.bench.current.as_deref() == Some(b.id);
    let queued = app.heavy.is_some()
        && !running
        && app
            .bench
            .queue
            .iter()
            .skip(app.bench.done)
            .any(|q| q == b.id);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    let (value, color) = if running {
        ("Running".to_owned(), p.accent)
    } else if queued {
        ("Queued".to_owned(), p.muted)
    } else if app.bench.errors.contains_key(b.id) {
        (format!("{} Failed", icon::WARNING), p.warn)
    } else if let Some((_, result)) = app.latest.get(b.id) {
        (
            format!("{} {}", app::number(result.value), result.unit),
            p.text,
        )
    } else {
        ("–".to_owned(), p.muted)
    };
    let place = app
        .rankings
        .get(b.id)
        .and_then(|r| r.place)
        .filter(|_| !narrow);
    let place = place.map(|(n, _)| ordinal(n));
    r.widget_info(|| {
        WidgetInfo::selected(Role::Button, true, selected, format!("{} {value}", b.name))
    });
    if selected {
        ui.painter().rect_filled(rect, 6.0, p.raised);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(pos2(rect.left(), rect.center().y - 8.0), vec2(3.0, 16.0)),
            2.0,
            p.accent,
        );
    } else if r.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, p.raised.gamma_multiply(0.6));
    }
    if !ui.is_rect_visible(rect) {
        return;
    }
    let y = rect.center().y;
    let mut right = rect.right() - 8.0;
    if !narrow {
        if let Some(place) = place {
            ui.painter().text(
                pos2(right, y),
                Align2::RIGHT_CENTER,
                place,
                theme::body(CAPTION),
                p.muted,
            );
        }
        right -= 34.0;
    }
    let value = ui.painter().layout_no_wrap(value, theme::mono(12.5), color);
    let value_x = right - value.size().x;
    ui.painter()
        .galley(pos2(value_x, y - value.size().y / 2.0), value, color);
    let font = if selected {
        theme::semi(13.5)
    } else {
        theme::body(13.5)
    };
    // The group heading already says CPU or FPU.
    let short = b.name.trim_start_matches("CPU ").trim_start_matches("FPU ");
    let mut short = short.to_owned();
    if let Some(first) = short.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let name = widgets::elided(ui, &short, font, p.text, value_x - rect.left() - 18.0);
    let cut = name.elided;
    ui.painter().galley(
        pos2(rect.left() + 10.0, y - name.size().y / 2.0),
        name,
        p.text,
    );
    widgets::focus_ring(ui, &r, rect.shrink(1.0), 6);
    if r.clicked() {
        app.bench.selected = b.id.to_owned();
        app.bench.show_all = false;
    }
    if cut {
        r.on_hover_text(b.name);
    }
}

fn detail(app: &mut App, ui: &mut Ui) {
    let Some(b) = app
        .benches
        .iter()
        .find(|b| b.id == app.bench.selected)
        .copied()
    else {
        return;
    };
    let p = pal(ui);
    ui.spacing_mut().item_spacing.y = 10.0;
    widgets::card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(widgets::HEIGHT);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if widgets::button_if(ui, app.blocked(), Kind::Secondary, icon::PLAY, "Run")
                    .clicked()
                {
                    start(app, vec![b.id.to_owned()]);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(b.name).font(theme::semi(theme::SECTION)))
                            .truncate(),
                    );
                });
            });
        });
        match app.latest.get(b.id) {
            Some((at, r)) => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(RichText::new(app::number(r.value)).font(theme::mono(30.0)));
                    ui.label(RichText::new(&r.unit).size(theme::SECTION).color(p.muted));
                });
                widgets::caption(
                    ui,
                    format!("{} · {}", r.device, rig_report::local_time(*at)),
                );
                if !r.detail.is_empty() {
                    widgets::caption(ui, r.detail.clone());
                }
            }
            None => {
                widgets::muted(ui, "Not measured on this PC yet.");
            }
        }
        if let Some(e) = app.bench.errors.get(b.id) {
            ui.horizontal_wrapped(|ui| {
                widgets::badge(ui, Tone::Warn, "Did not finish");
                ui.add(egui::Label::new(e).wrap());
            });
        }
    });
    if b.group == Group::Memory {
        grid(app, ui);
    }
    if b.group == Group::Disk {
        disk_options(app, ui, b.id);
    }
    if let Some(ranking) = app.rankings.get(b.id) {
        let mut choose = false;
        widgets::card(ui, |ui| {
            widgets::section_title(ui, "Where it fits");
            charts::ranking_bars(ui, ranking, &mut app.bench.show_all);
            if app.settings.results_dir.is_none() {
                ui.add_space(6.0);
                choose = widgets::button(
                    ui,
                    Kind::Secondary,
                    icon::FOLDER_OPEN,
                    "Choose results folder",
                )
                .clicked();
            }
        });
        if choose {
            app.choose_results_dir();
        }
    }
    history(app, ui, &b);
}

/// The familiar cache and memory grid; a cell selects its test.
fn grid(app: &mut App, ui: &mut Ui) {
    let p = pal(ui);
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "Cache and memory");
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        let first = 80.0;
        let width = ((ui.available_width() - first - 16.0) / 4.0).floor();
        let cell = |ui: &mut Ui| ui.allocate_exact_size(vec2(width, 40.0), Sense::click());
        ui.horizontal(|ui| {
            ui.allocate_exact_size(vec2(first, 18.0), Sense::hover());
            for name in ["Read", "Write", "Copy", "Latency"] {
                let (r, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
                ui.painter().text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    name,
                    theme::semi(CAPTION),
                    p.muted,
                );
            }
        });
        for (level, label) in [
            ("l1", "L1 cache"),
            ("l2", "L2 cache"),
            ("l3", "L3 cache"),
            ("ram", "Memory"),
        ] {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(first, 40.0), Sense::hover());
                ui.painter().text(
                    r.left_center(),
                    Align2::LEFT_CENTER,
                    label,
                    theme::body(13.5),
                    p.text,
                );
                for op in ["read", "write", "copy", "latency"] {
                    let id = format!("{level}-{op}");
                    let (rect, response) = cell(ui);
                    let result = app
                        .latest
                        .get(&id)
                        .map(|r| (app::number(r.1.value), r.1.unit.clone()));
                    let text = result
                        .as_ref()
                        .map_or_else(|| "Not run".to_owned(), |(v, u)| format!("{v} {u}"));
                    let selected = app.bench.selected == id;
                    response.widget_info(|| {
                        WidgetInfo::selected(
                            Role::Button,
                            true,
                            selected,
                            format!("{label} {op}: {text}"),
                        )
                    });
                    let fill = if selected || response.hovered() {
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
                    match result {
                        Some((v, u)) => {
                            let v = ui.painter().layout_no_wrap(v, theme::mono(14.0), p.text);
                            let u = ui
                                .painter()
                                .layout_no_wrap(u, theme::body(CAPTION), p.muted);
                            let (c, both) = (rect.center(), v.size().x + 4.0 + u.size().x);
                            // A narrow cell puts the unit under the figure.
                            let (at_v, at_u) = if both + 8.0 > rect.width() {
                                (
                                    pos2(c.x - v.size().x / 2.0, c.y - v.size().y + 2.0),
                                    pos2(c.x - u.size().x / 2.0, c.y + 1.0),
                                )
                            } else {
                                let left = c.x - both / 2.0;
                                (
                                    pos2(left, c.y - v.size().y / 2.0),
                                    pos2(left + v.size().x + 4.0, c.y - u.size().y / 2.0 + 1.0),
                                )
                            };
                            ui.painter().galley(at_v, v, p.text);
                            ui.painter().galley(at_u, u, p.muted);
                        }
                        None => {
                            ui.painter().text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                "Not run",
                                theme::body(CAPTION),
                                p.muted,
                            );
                        }
                    }
                    widgets::focus_ring(ui, &response, rect, 6);
                    if response.clicked() {
                        app.bench.selected = id;
                    }
                }
            });
        }
    });
}

fn disk_options(app: &mut App, ui: &mut Ui, id: &str) {
    widgets::card(ui, |ui| {
        if id.starts_with("drive-") {
            widgets::section_title(ui, "Drive to read");
            widgets::muted(ui, "The raw drive is only read, never written.");
            let drives = drives(app);
            if drives.is_empty() {
                widgets::muted(ui, "No drives were found.");
                return;
            }
            let names: Vec<String> = drives
                .iter()
                .map(|(n, p)| format!("{n} ({})", p.display()))
                .collect();
            app.bench.drive = app.bench.drive.min(names.len() - 1);
            widgets::select(
                ui,
                "bench-drive",
                "Drive",
                &mut app.bench.drive,
                &names,
                ui.available_width().min(420.0),
            );
            if !app.elevated {
                let path = drives[app.bench.drive].1.display();
                let command = format!("sudo rigscope-cli bench {id} --drive {path}");
                app.admin_offer(
                    ui,
                    "Reading a raw drive needs administrator rights.",
                    &command,
                );
            }
        } else {
            widgets::section_title(ui, "Test folder");
            let dir = app.settings.disk_dir(app.data.as_deref());
            let shown = if app.demo {
                "C:\\Sample\\Rigscope".to_owned()
            } else {
                dir.display().to_string()
            };
            ui.add(egui::Label::new(RichText::new(shown).font(theme::mono(13.0))).wrap());
            widgets::caption(
                ui,
                "A temporary file is written there and removed. Repeated write tests wear an SSD.",
            );
            if widgets::button(ui, Kind::Secondary, icon::FOLDER_OPEN, "Change folder").clicked() {
                app.background(|| {
                    let dir = rfd::FileDialog::new()
                        .set_title("Folder for disk tests")
                        .pick_folder()?;
                    Some(
                        Box::new(move |app: &mut App| app.settings.disk_dir = Some(dir))
                            as app::Action,
                    )
                });
            }
        }
    });
}

fn history(app: &mut App, ui: &mut Ui, b: &Bench) {
    let p = pal(ui);
    let mut runs: Vec<&(u64, BenchResult)> =
        app.history.iter().filter(|h| h.1.id == b.id).collect();
    if runs.len() < 2 {
        return;
    }
    runs.sort_by_key(|r| r.0);
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "History on this PC");
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
        let values: Vec<String> = runs.iter().map(|r| app::number(r.1.value)).collect();
        response.widget_info(|| {
            WidgetInfo::labeled(Role::Image, true, format!("History: {}", values.join(", ")))
        });
        charts::sparkline(
            ui,
            rect.shrink(4.0),
            runs.iter().map(|r| r.1.value),
            p.accent,
        );
        let list: Vec<(String, f64, String)> = runs
            .iter()
            .rev()
            .take(5)
            .map(|(at, r)| (rig_report::local_time(*at), r.value, r.unit.clone()))
            .collect();
        ui.spacing_mut().item_spacing.y = 2.0;
        for (when, value, unit) in list {
            ui.horizontal(|ui| {
                ui.label(RichText::new(when).size(theme::TABLE).color(p.muted));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{} {unit}", app::number(value)))
                            .font(theme::mono(13.0)),
                    );
                });
            });
        }
    });
}
