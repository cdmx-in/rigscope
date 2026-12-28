//! This PC at a glance.
use crate::app::{self, App, Page};
use crate::charts;
use crate::decor;
use crate::theme::{self, pal, CAPTION};
use crate::widgets::{self, Kind, Tone};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, vec2, RichText, Sense, Ui, WidgetText};
use egui_phosphor::regular as icon;
use rig_report::{AlertConfig, Format, When};

pub const FORMATS: [&str; 5] = ["HTML page", "CSV table", "JSON data", "XML", "Plain text"];

pub fn show(app: &mut App, ui: &mut Ui) {
    let context = if app.taken > 0 {
        format!("{} · read {}", app.host, rig_report::local_time(app.taken))
    } else {
        app.host.clone()
    };
    app.header(ui, &context, |app, ui| {
        let blocked = app
            .sections
            .is_empty()
            .then_some("Nothing has been read yet");
        if let Some(i) = widgets::menu_button(
            ui,
            blocked,
            Kind::Primary,
            icon::EXPORT,
            "Export report",
            &FORMATS,
        ) {
            app.export_report(Format::ALL[i]);
        }
        let reading = app.inventory_job.is_some();
        if widgets::refresh_button(ui, "Read again (F5)", reading).clicked() {
            app.refresh();
        }
    });
    widgets::page_scroll(ui, "overview", |ui| {
        ui.spacing_mut().item_spacing = vec2(12.0, 12.0);
        refresh_failed(app, ui);
        tiles(app, ui);
        if ui.available_width() >= 1250.0 {
            ui.columns(3, |cols| {
                for col in cols.iter_mut() {
                    col.spacing_mut().item_spacing.y = 12.0;
                }
                computer(app, &mut cols[0]);
                health(app, &mut cols[1]);
                volumes(app, &mut cols[1]);
                places(app, &mut cols[2]);
            });
            return;
        }
        if ui.available_width() >= 720.0 {
            ui.columns(2, |cols| {
                cols[0].spacing_mut().item_spacing.y = 12.0;
                cols[1].spacing_mut().item_spacing.y = 12.0;
                computer(app, &mut cols[0]);
                health(app, &mut cols[1]);
                volumes(app, &mut cols[1]);
            });
        } else {
            computer(app, ui);
            health(app, ui);
            volumes(app, ui);
        }
        places(app, ui);
    });
}

/// A later read that failed leaves the older data on screen: say so.
pub fn refresh_failed(app: &App, ui: &mut Ui) {
    if app.inventory_crashed && !app.sections.is_empty() {
        let at = rig_report::local_time(app.taken);
        let text = format!("Could not refresh. Showing data from {at}.");
        widgets::banner(ui, Tone::Warn, &text);
    }
}

fn tiles(app: &mut App, ui: &mut Ui) {
    // Title, reading, what to say without one, colour, and the gauge's scale.
    let tiles = [
        (
            "CPU load",
            app.feed.get("cpu/load/total"),
            "No load sensor",
            decor::BLUE,
            (0.0, 100.0),
        ),
        (
            if rig_report::cpu_temperature_is_acpi(&app.feed.latest) {
                "ACPI zone temperature"
            } else {
                "CPU temperature"
            },
            rig_report::cpu_temperature(&app.feed.latest),
            "No sensor. See System, Access.",
            decor::RED,
            (20.0, 100.0),
        ),
        (
            "GPU load",
            app.feed.get("gpu/load/0"),
            "No GPU sensor",
            decor::PINK,
            (0.0, 100.0),
        ),
        (
            "Memory in use",
            app.feed.get("memory/load"),
            "No memory sensor",
            decor::ORANGE,
            (0.0, 100.0),
        ),
    ];
    let columns = if ui.available_width() >= 720.0 { 4 } else { 2 };
    // The arcs run up as the page opens.
    let since = decor::opened(ui.ctx(), Page::Overview);
    let grow = decor::progress_since(ui.ctx(), since, 0.5);
    let mut open = false;
    for chunk in tiles.chunks(columns) {
        ui.columns(columns, |cols| {
            for (ui, (title, reading, missing, hue, scale)) in cols.iter_mut().zip(chunk) {
                let p = pal(ui);
                let dark = ui.visuals().dark_mode;
                widgets::card(ui, |ui| {
                    ui.set_height(102.0);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    widgets::caption(ui, *title);
                    let Some(r) = reading else {
                        let missing = if app.feed.received {
                            *missing
                        } else {
                            "Reading…"
                        };
                        ui.label(RichText::new("–").font(theme::mono(30.0)).color(p.muted));
                        ui.add(
                            egui::Label::new(RichText::new(missing).size(CAPTION).color(p.muted))
                                .truncate(),
                        )
                        .on_hover_text(missing);
                        return;
                    };
                    let value = app::reading(r.kind, r.value, app.settings.fahrenheit);
                    // Load is never a fault; heat is, so a hot part turns amber, then red.
                    let hot = scale.0 > 0.0;
                    let colors = if hot && r.value >= 95.0 {
                        [p.bad, p.bad]
                    } else if hot && r.value >= 85.0 {
                        [p.warn, p.warn]
                    } else {
                        hue.arc(dark)
                    };
                    ui.horizontal(|ui| {
                        let fraction = ((r.value - scale.0) / (scale.1 - scale.0)) as f32;
                        let gauge = decor::gauge(
                            ui,
                            84.0,
                            fraction * grow,
                            colors,
                            &format!("{title}: {value}"),
                        );
                        ui.painter().text(
                            gauge.rect.center(),
                            egui::Align2::CENTER_CENTER,
                            &value,
                            theme::mono(if value.chars().count() > 5 {
                                14.0
                            } else {
                                16.0
                            }),
                            p.text,
                        );
                        let (rect, response) = ui
                            .allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::click());
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::Button,
                                true,
                                format!("{title}: open Sensors"),
                            )
                        });
                        if let Some(s) = app.feed.stats.get(&r.id) {
                            let skip = s.history.len().saturating_sub(120);
                            charts::sparkline(
                                ui,
                                rect.shrink2(vec2(0.0, 8.0)),
                                s.history.iter().skip(skip).map(|h| h.1),
                                hue.ink(dark),
                            );
                        }
                        widgets::focus_ring(ui, &response, rect, 4);
                        open |= response.on_hover_text("Open Sensors").clicked();
                    });
                });
            }
        });
    }
    if open {
        app.page = Page::Sensors;
    }
}

fn computer(app: &mut App, ui: &mut Ui) {
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "This computer");
        match app.section("summary") {
            Some(s) => {
                let rows = s.rows.iter().filter_map(|r| {
                    Some((r.first()?.as_str(), WidgetText::from(r.get(1)?.as_str())))
                });
                widgets::definitions(ui, rows, 130.0);
            }
            None if app.inventory_crashed => {
                widgets::badge(ui, Tone::Bad, "Reading failed");
                if widgets::button(ui, Kind::Secondary, icon::ARROW_CLOCKWISE, "Retry").clicked() {
                    app.refresh();
                }
            }
            None => {
                let text = if app.inventory_job.is_some() {
                    "Reading this computer, about 10 s…"
                } else {
                    "Not read yet."
                };
                widgets::muted(ui, text);
            }
        }
    });
}

fn health_tone(word: &str) -> Tone {
    match word {
        "Good" => Tone::Good,
        "Caution" => Tone::Warn,
        "Bad" => Tone::Bad,
        _ => Tone::Neutral,
    }
}

/// The first inventory is still on its way: nothing has been found missing yet.
fn reading_inventory(app: &App) -> bool {
    app.sections.is_empty() && app.inventory_job.is_some()
}

/// Above this a drive is warm: the user's drive temperature rule, else 65 °C.
fn drive_limit(alerts: &AlertConfig) -> f64 {
    alerts
        .rules
        .iter()
        .find_map(|r| match &r.when {
            When::Reading {
                id, above: Some(a), ..
            } if id == "disk/temp/" => Some(*a),
            _ => None,
        })
        .unwrap_or(65.0)
}

fn health(app: &mut App, ui: &mut Ui) {
    let p = pal(ui);
    let limit = drive_limit(&app.settings.alerts);
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "Drive health");
        let Some(s) = app.section("hardware/smart").filter(|s| !s.rows.is_empty()) else {
            let text = if reading_inventory(app) {
                "Reading drive health…"
            } else {
                "No drive health was read."
            };
            widgets::muted(ui, text);
            return;
        };
        let column = |name: &str| s.columns.iter().position(|c| c == name);
        let (health, temp, life) = (column("Health"), column("Temperature"), column("Life left"));
        let reason = column("Reason");
        for row in &s.rows {
            let get = |c: Option<usize>| c.and_then(|c| row.get(c)).map_or("", String::as_str);
            let word = get(health);
            ui.horizontal(|ui| {
                ui.set_min_height(24.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let word = match word {
                        "" => "Unknown",
                        crate::table::NEEDS_ADMIN => "Needs admin",
                        w => w,
                    };
                    widgets::badge(ui, health_tone(word), word);
                    // "41 °C", as the inventory words it.
                    let celsius = get(temp).split_whitespace().next();
                    let hot = celsius
                        .and_then(|t| t.parse().ok())
                        .is_some_and(|t: f64| t > limit);
                    let mut extra = LayoutJob::default();
                    let mut add = |text: &str, color| {
                        let format = TextFormat::simple(theme::mono(CAPTION), color);
                        extra.append(text, 0.0, format);
                    };
                    if hot {
                        add(&format!("{} {}", icon::WARNING, get(temp)), p.warn);
                    } else {
                        add(get(temp), p.muted);
                    }
                    if !get(life).is_empty() {
                        let dot = if get(temp).is_empty() { "" } else { " · " };
                        add(&format!("{dot}{} life", get(life)), p.muted);
                    }
                    ui.label(extra);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(row.first().map_or("", String::as_str)).truncate());
                    });
                });
            });
            // Why it is rated so: a "Good" without thresholds is weaker than one with them.
            if !get(reason).is_empty() {
                widgets::caption(ui, get(reason));
            }
        }
    });
}

fn volumes(app: &mut App, ui: &mut Ui) {
    let volumes: Vec<(String, f64)> = app
        .feed
        .latest
        .iter()
        .filter(|r| r.id.starts_with("volume/used/"))
        .map(|r| (r.id["volume/used/".len()..].to_owned(), r.value))
        .collect();
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "Volume use");
        if volumes.is_empty() {
            let text = if app.feed.received {
                "No volumes were read."
            } else {
                "Reading volumes…"
            };
            widgets::muted(ui, text);
        }
        let p = pal(ui);
        // The name column fits the longest mount point, up to 45 % of the card.
        let font = egui::TextStyle::Body.resolve(ui.style());
        let longest = volumes
            .iter()
            .map(|(mount, _)| {
                ui.painter()
                    .layout_no_wrap(mount.clone(), font.clone(), p.text)
                    .size()
                    .x
            })
            .fold(0.0, f32::max);
        let name_w = (longest + 4.0).clamp(48.0, (ui.available_width() * 0.45).max(48.0));
        for (mount, used) in volumes {
            ui.horizontal(|ui| {
                ui.set_min_height(20.0);
                ui.allocate_ui_with_layout(
                    vec2(name_w, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(name_w);
                        ui.add(egui::Label::new(&mount).truncate());
                    },
                );
                let tone = if used > 95.0 {
                    Tone::Bad
                } else if used > 90.0 {
                    Tone::Warn
                } else {
                    Tone::Info
                };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{used:.0} % used"))
                            .font(theme::mono(CAPTION))
                            .color(p.muted),
                    );
                    let width = ui.available_width();
                    widgets::progress(ui, used as f32 / 100.0, tone, &mount, width);
                });
            });
        }
    });
}

fn places(app: &mut App, ui: &mut Ui) {
    let p = pal(ui);
    let mut open = None;
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "Last benchmark results");
        // Past results are read with the inventory.
        if reading_inventory(app) && app.latest.is_empty() {
            widgets::muted(ui, "Reading past results…");
            return;
        }
        let mut done: Vec<_> = app
            .benches
            .iter()
            .filter_map(|b| Some((b, &app.latest.get(b.id)?.1)))
            .collect();
        if done.is_empty() {
            widgets::muted(ui, "No benchmarks have been run on this PC.");
            if widgets::button(ui, Kind::Secondary, icon::GAUGE, "Open benchmarks").clicked() {
                open = Some(None);
            }
            return;
        }
        done.truncate(8);
        ui.spacing_mut().item_spacing.y = 2.0;
        for (b, r) in done {
            let place = app.rankings.get(b.id).and_then(|r| r.place);
            let place = place.map_or_else(String::new, |(n, of)| format!("{} of {of}", ordinal(n)));
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
            let value = format!("{} {}", app::number(r.value), r.unit);
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::Role::Button,
                    true,
                    format!("{}: {value} {place}", b.name),
                )
            });
            if response.hovered() {
                ui.painter().rect_filled(rect, 4.0, p.raised);
            }
            let y = rect.center().y;
            let at = |x: f32| egui::pos2(rect.left() + x, y);
            let name_w = (rect.width() - 260.0).clamp(160.0, 300.0);
            let name = widgets::elided(ui, b.name, theme::body(14.0), p.text, name_w - 8.0);
            ui.painter()
                .galley(at(4.0) - vec2(0.0, name.size().y / 2.0), name, p.text);
            ui.painter().text(
                at(name_w + 130.0),
                egui::Align2::RIGHT_CENTER,
                value,
                theme::mono(13.0),
                p.text,
            );
            ui.painter().text(
                at(name_w + 150.0),
                egui::Align2::LEFT_CENTER,
                place,
                theme::body(13.5),
                p.muted,
            );
            widgets::focus_ring(ui, &response, rect, 4);
            if response.clicked() {
                open = Some(Some(b.id));
            }
        }
    });
    if let Some(id) = open {
        app.page = Page::Benchmarks;
        if let Some(id) = id {
            app.bench.selected = id.to_owned();
        }
    }
}

pub fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (1, x) if x != 11 => "st",
        (2, x) if x != 12 => "nd",
        (3, x) if x != 13 => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_is_warm_above_the_users_own_rule() {
        let mut alerts = AlertConfig::default();
        assert_eq!(drive_limit(&alerts), 65.0);
        for rule in &mut alerts.rules {
            if let When::Reading { id, above, .. } = &mut rule.when {
                if id == "disk/temp/" {
                    *above = Some(55.0);
                }
            }
        }
        assert_eq!(drive_limit(&alerts), 55.0);
        alerts.rules.clear();
        assert_eq!(drive_limit(&alerts), 65.0);
    }
}
