//! Live sensors: a background poll, pinned charts, one row per reading.
use crate::app::{self, App};
use crate::charts::{self, Chart, Series};
use crate::jobs::{self, Job, JobState};
use crate::pages::alerts;
use crate::theme::{self, pal, CAPTION};
use crate::widgets::{self, Kind, Tone};
use eframe::egui::{
    self, pos2, vec2, Align2, Context, Frame, RichText, Role, Sense, Stroke, Ui, UiBuilder,
    WidgetInfo,
};
use egui_phosphor::regular as icon;
use rig_core::{Reading, ReadingKind};
use rig_report::{Rule, When};
use std::collections::{HashMap, VecDeque};
use std::io::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const KEEP: f64 = 3600.0;

pub struct Stat {
    /// (seconds since the feed started, value), at most one hour.
    pub history: VecDeque<(f64, f64)>,
    pub min: f64,
    pub max: f64,
    sum: f64,
    count: u64,
}

impl Default for Stat {
    fn default() -> Self {
        Self {
            history: VecDeque::new(),
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            sum: 0.0,
            count: 0,
        }
    }
}

impl Stat {
    pub fn average(&self) -> f64 {
        self.sum / self.count.max(1) as f64
    }
}

#[derive(Default)]
pub struct Feed {
    job: Option<Job<Vec<Reading>>>,
    epoch: Option<Instant>,
    /// Time of the last poll, seconds since the start.
    pub now: f64,
    pub latest: Vec<Reading>,
    /// A first reading has arrived, or never will: until then "no sensor" is not yet true.
    pub received: bool,
    pub stats: HashMap<String, Stat>,
}

impl Feed {
    pub fn start(&mut self, ctx: &Context, seconds: u32) {
        let every = Duration::from_secs(u64::from(seconds.clamp(1, 60)));
        self.epoch.get_or_insert_with(Instant::now);
        self.job = Some(Job::spawn(ctx, move |send, cancel| {
            // `Sensors` is not Send: it lives and dies on this thread.
            let mut sensors = rig_info::Sensors::new();
            jobs::pause(cancel, Duration::from_millis(300));
            while !cancel.load(std::sync::atomic::Ordering::Relaxed) {
                send(sensors.read());
                jobs::pause(cancel, every);
            }
        }));
    }

    pub fn push(&mut self, at: f64, readings: Vec<Reading>) {
        self.now = at;
        self.received = true;
        for r in &readings {
            let s = self.stats.entry(r.id.clone()).or_default();
            s.history.push_back((at, r.value));
            while s.history.front().is_some_and(|f| at - f.0 > KEEP) {
                s.history.pop_front();
            }
            s.min = s.min.min(r.value);
            s.max = s.max.max(r.value);
            s.sum += r.value;
            s.count += 1;
        }
        self.latest = readings;
    }

    pub fn poll(&mut self) -> Option<Vec<Reading>> {
        let job = self.job.as_mut()?;
        let batches = job.drain();
        self.received |= job.state() == JobState::Crashed;
        let at = self.epoch.map_or(0.0, |e| e.elapsed().as_secs_f64());
        let last = batches.into_iter().next_back()?;
        self.push(at, last.clone());
        Some(last)
    }

    pub fn reset(&mut self) {
        for s in self.stats.values_mut() {
            (s.min, s.max, s.sum, s.count) = (f64::INFINITY, f64::NEG_INFINITY, 0.0, 0);
            if let Some(&(_, v)) = s.history.back() {
                (s.min, s.max, s.sum, s.count) = (v, v, v, 1);
            }
        }
    }

    pub fn get(&self, id: &str) -> Option<&Reading> {
        self.latest.iter().find(|r| r.id == id)
    }

    /// (seconds ago, value) for a chart.
    pub fn series(&self, id: &str) -> Vec<(f64, f64)> {
        self.stats.get(id).map_or_else(Vec::new, |s| {
            s.history.iter().map(|(t, v)| (self.now - t, *v)).collect()
        })
    }
}

pub struct State {
    pub minutes: u32,
    pub popout: bool,
    pub csv: Option<PathBuf>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            minutes: 1,
            popout: false,
            csv: None,
        }
    }
}

/// Appends one poll to the log, long form.
pub fn log_csv(app: &mut App, readings: &[Reading]) {
    let Some(path) = &app.sensors.csv else { return };
    let when = app::now_unix();
    let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    let lines: String = readings
        .iter()
        .map(|r| {
            format!(
                "{when},{},{},{},{}\r\n",
                quote(&r.id),
                quote(&r.label),
                r.value,
                r.kind.unit()
            )
        })
        .collect();
    let written = rig_report::open_file(path, std::fs::OpenOptions::new().append(true))
        .and_then(|mut f| f.write_all(lines.as_bytes()));
    if let Err(e) = written {
        app.sensors.csv = None;
        app.toast(Tone::Bad, format!("Logging stopped: {e}"));
    }
}

fn start_log(app: &mut App) {
    app.background(|| {
        let path = rfd::FileDialog::new()
            .set_file_name("sensors.csv")
            .save_file()?;
        let made = rig_report::write_file(&path, b"time_unix,id,label,value,unit\r\n");
        Some(Box::new(move |app: &mut App| match made {
            Ok(()) => app.sensors.csv = Some(path),
            Err(e) => app.toast(Tone::Bad, format!("Could not create the log: {e}")),
        }) as app::Action)
    });
}

pub fn group_name(kind: ReadingKind) -> &'static str {
    match kind {
        ReadingKind::Temperature => "Temperatures",
        ReadingKind::Load => "Load",
        ReadingKind::Clock => "Clocks",
        ReadingKind::Power => "Power",
        ReadingKind::Voltage => "Voltages",
        ReadingKind::Fan => "Fans",
    }
}

const ORDER: [ReadingKind; 6] = [
    ReadingKind::Temperature,
    ReadingKind::Load,
    ReadingKind::Clock,
    ReadingKind::Power,
    ReadingKind::Voltage,
    ReadingKind::Fan,
];

pub fn show(app: &mut App, ui: &mut Ui) {
    let context = if app.feed.latest.is_empty() {
        "Live values".to_owned()
    } else {
        format!(
            "{} sensors · every {} s{}",
            app.feed.latest.len(),
            app.settings.poll_seconds,
            if app.sensors.csv.is_some() {
                " · logging to a file"
            } else {
                ""
            }
        )
    };
    app.header(ui, &context, |app, ui| {
        let have = !app.feed.latest.is_empty();
        let blocked = (!have).then_some("No sensors to show");
        if widgets::button_if(
            ui,
            blocked,
            Kind::Secondary,
            icon::PICTURE_IN_PICTURE,
            if app.sensors.popout {
                "Close pop-out"
            } else {
                "Pop out"
            },
        )
        .clicked()
        {
            app.sensors.popout = !app.sensors.popout;
        }
        if widgets::button_if(
            ui,
            blocked,
            Kind::Secondary,
            icon::ARROW_COUNTER_CLOCKWISE,
            "Reset min and max",
        )
        .clicked()
        {
            app.feed.reset();
        }
        if app.sensors.csv.is_some() {
            if widgets::button(ui, Kind::Secondary, icon::STOP, "Stop logging").clicked() {
                app.sensors.csv = None;
            }
        } else if widgets::button_if(ui, blocked, Kind::Secondary, icon::FILE_CSV, "Log to CSV")
            .clicked()
        {
            start_log(app);
        }
    });
    if app.feed.latest.is_empty() {
        widgets::empty(ui, icon::THERMOMETER, "No sensor values yet. Temperatures and voltages may need administrator rights: see System, Access.", None);
        return;
    }
    widgets::page_scroll(ui, "sensors", |ui| {
        pinned_charts(app, ui);
        let readings = app.feed.latest.clone();
        for kind in ORDER {
            let group: Vec<&Reading> = readings.iter().filter(|r| r.kind == kind).collect();
            if !group.is_empty() {
                widgets::card(ui, |ui| rows(app, ui, group_name(kind), &group));
                ui.add_space(4.0);
            }
        }
    });
    alerts::dialog(app, ui.ctx());
}

/// Opens the rule editor for this one sensor; the limit is left to type.
fn alert_on(app: &mut App, r: &Reading, back: egui::Id) {
    let rule = Rule {
        name: r.label.clone(),
        enabled: true,
        when: When::Reading {
            id: r.id.clone(),
            above: None,
            below: None,
            for_seconds: 30,
        },
    };
    let fahrenheit = app.settings.fahrenheit;
    app.alerts.editing = Some(alerts::draft(rule, None, Some(back), fahrenheit));
}

fn pinned_charts(app: &mut App, ui: &mut Ui) {
    let pinned: Vec<Reading> = app
        .settings
        .pinned
        .iter()
        .filter_map(|id| app.feed.get(id).cloned())
        .collect();
    if pinned.is_empty() {
        return;
    }
    widgets::row(ui, |ui| {
        widgets::section_title(ui, "Pinned");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            widgets::segmented(
                ui,
                "Chart time",
                &mut app.sensors.minutes,
                &[(1, "1 min"), (10, "10 min"), (60, "60 min")],
            );
        });
    });
    let kinds: Vec<ReadingKind> = ORDER
        .into_iter()
        .filter(|k| pinned.iter().any(|r| r.kind == *k))
        .collect();
    let columns = if ui.available_width() >= 760.0 && kinds.len() > 1 {
        2
    } else {
        1
    };
    for chunk in kinds.chunks(columns) {
        ui.columns(columns, |cols| {
            for (ui, kind) in cols.iter_mut().zip(chunk) {
                let fahrenheit = *kind == ReadingKind::Temperature && app.settings.fahrenheit;
                let unit = if fahrenheit { "°F" } else { kind.unit() };
                let series: Vec<Series> = pinned
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| r.kind == *kind)
                    .map(|(i, r)| {
                        let mut points = app.feed.series(&r.id);
                        if fahrenheit {
                            points.iter_mut().for_each(|p| p.1 = p.1 * 1.8 + 32.0);
                        }
                        Series {
                            name: r.label.clone(),
                            color: theme::pal(ui).series[i % 6],
                            points,
                        }
                    })
                    .collect();
                widgets::card(ui, |ui| {
                    let title = if series.len() == 1 {
                        series[0].name.clone()
                    } else {
                        group_name(*kind).to_owned()
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{title}, {unit}")).font(theme::semi(14.0)),
                        )
                        .truncate(),
                    );
                    let chart = Chart {
                        height: 150.0,
                        window: f64::from(app.sensors.minutes) * 60.0,
                        unit,
                        range: (*kind == ReadingKind::Load).then_some((0.0, 100.0)),
                        limit: None,
                        name: group_name(*kind),
                    };
                    charts::line_chart(ui, &chart, &series);
                });
            }
        });
    }
    ui.add_space(4.0);
}

const VALUE: f32 = 84.0;

fn rows(app: &mut App, ui: &mut Ui, title: &str, readings: &[&Reading]) {
    let p = pal(ui);
    let width = ui.available_width();
    let with_average = width >= 640.0;
    let spark = if width >= 760.0 { 130.0 } else { 80.0 };
    let columns: &[&str] = if with_average {
        &["Value", "Min", "Max", "Average"]
    } else {
        &["Value", "Min", "Max"]
    };
    // Two buttons at the end of each row.
    let fixed = VALUE * columns.len() as f32 + spark + 72.0;
    ui.spacing_mut().item_spacing.y = 0.0;
    let (head, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
    ui.painter().text(
        pos2(head.left(), head.center().y - 2.0),
        Align2::LEFT_CENTER,
        title,
        theme::semi(theme::SECTION),
        p.text,
    );
    for (i, c) in columns.iter().enumerate() {
        let right = head.right() - fixed + VALUE * (i + 1) as f32;
        ui.painter().text(
            pos2(right, head.center().y),
            Align2::RIGHT_CENTER,
            c,
            theme::body(CAPTION),
            p.muted,
        );
    }
    ui.add_space(4.0);
    for r in readings {
        let (row, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
        let show = |v: f64| app::reading(r.kind, v, app.settings.fahrenheit);
        response.widget_info(|| {
            WidgetInfo::labeled(Role::Label, true, format!("{} {}", r.label, show(r.value)))
        });
        if !ui.is_rect_visible(row) {
            continue;
        }
        ui.painter().hline(
            row.x_range(),
            row.top(),
            Stroke::new(1.0, p.line.gamma_multiply(0.55)),
        );
        let label = widgets::elided(
            ui,
            &r.label,
            theme::body(14.0),
            p.text,
            width - fixed - 12.0,
        );
        ui.painter().galley(
            pos2(row.left(), row.center().y - label.size().y / 2.0),
            label,
            p.text,
        );
        let stat = app.feed.stats.get(&r.id);
        let values = [
            Some(r.value),
            stat.map(|s| s.min).filter(|v| v.is_finite()),
            stat.map(|s| s.max).filter(|v| v.is_finite()),
            stat.map(Stat::average),
        ];
        for (i, v) in values.iter().take(columns.len()).enumerate() {
            let right = row.right() - fixed + VALUE * (i + 1) as f32;
            let text = v.map_or_else(|| "–".to_owned(), show);
            let color = if i == 0 { p.text } else { p.muted };
            ui.painter().text(
                pos2(right, row.center().y),
                Align2::RIGHT_CENTER,
                text,
                theme::mono(13.0),
                color,
            );
        }
        if let Some(s) = stat {
            let area = egui::Rect::from_min_size(
                pos2(row.right() - spark - 60.0, row.top() + 5.0),
                vec2(spark - 12.0, 20.0),
            );
            let skip = s.history.len().saturating_sub(120);
            charts::sparkline(ui, area, s.history.iter().skip(skip).map(|h| h.1), p.accent);
        }
        let buttons =
            egui::Rect::from_min_size(pos2(row.right() - 56.0, row.top() + 1.0), vec2(56.0, 28.0));
        let mut over = ui.new_child(
            UiBuilder::new()
                .max_rect(buttons)
                .layout(egui::Layout::right_to_left(egui::Align::Center))
                .id_salt(("pin", &r.id)),
        );
        let ui = &mut over;
        ui.spacing_mut().item_spacing.x = 0.0;
        let on = app.settings.pinned.contains(&r.id);
        let name = format!("{} {}", if on { "Unpin" } else { "Pin" }, r.label);
        let glyph = if on {
            icon::PUSH_PIN_SIMPLE_SLASH
        } else {
            icon::PUSH_PIN_SIMPLE
        };
        if widgets::toggle_button(ui, glyph, &name, on).clicked() {
            if on {
                app.settings.pinned.retain(|p| p != &r.id);
            } else {
                app.settings.pinned.push(r.id.clone());
            }
        }
        let bell = widgets::icon_button(ui, icon::BELL, &format!("Alert me about {}", r.label));
        if bell.clicked() {
            alert_on(app, r, bell.id);
        }
    }
}

/// A small window that stays on top with the pinned values.
pub fn popout(app: &mut App, ctx: &Context) {
    if !app.sensors.popout {
        return;
    }
    let rows: Vec<(String, String)> = app
        .settings
        .pinned
        .iter()
        .filter_map(|id| app.feed.get(id))
        .map(|r| {
            (
                r.label.clone(),
                app::reading(r.kind, r.value, app.settings.fahrenheit),
            )
        })
        .collect();
    let height = 24.0 + 26.0 * rows.len().max(1) as f32;
    let builder = egui::ViewportBuilder::default()
        .with_title("Rigscope sensors")
        .with_inner_size([300.0, height])
        .with_resizable(true)
        .with_window_level(egui::WindowLevel::AlwaysOnTop);
    let close = ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("popout"),
        builder,
        |ui, _| {
            let p = pal(ui);
            egui::CentralPanel::default()
                .frame(Frame::new().fill(p.surface).inner_margin(12))
                .show(ui, |ui| {
                    if rows.is_empty() {
                        widgets::muted(ui, "Pin sensors to see them here.");
                    }
                    for (label, value) in &rows {
                        ui.horizontal(|ui| {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(RichText::new(value).font(theme::mono(14.0)));
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(label).color(p.muted),
                                                )
                                                .truncate(),
                                            );
                                        },
                                    );
                                },
                            );
                        });
                    }
                });
            ui.input(|i| i.viewport().close_requested())
        },
    );
    if close {
        app.sensors.popout = false;
    }
}
