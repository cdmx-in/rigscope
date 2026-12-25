//! What changed between two snapshots.
use crate::app::{self, App};
use crate::jobs::{Job, JobState};
use crate::pages::overview::FORMATS;
use crate::store;
use crate::theme::{self, pal, Pal, CAPTION};
use crate::widgets::{self, Kind};
use eframe::egui::{self, pos2, vec2, Color32, Id, Role, Sense, Stroke, Ui, WidgetInfo};
use egui_phosphor::regular as icon;
use rig_core::Snapshot;
use rig_report::{Change, Difference, Format};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Loaded {
    pub old: Snapshot,
    pub new: Snapshot,
    pub differences: Vec<Difference>,
}

#[derive(Default)]
pub struct State {
    pub files: Vec<PathBuf>,
    listed: bool,
    /// Index into `files`.
    pub old: usize,
    /// 0 = this PC now, then `files`.
    pub new: usize,
    chosen: Option<(usize, usize)>,
    job: Option<Job<Result<Loaded, String>>>,
    pub loaded: Option<Arc<Loaded>>,
    pub error: Option<String>,
    pub filter: String,
}

impl State {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

/// Seconds since 1970 from the "20261226T020155Z" at the end of our file names.
fn stamp_time(stem: &str) -> Option<(String, u64)> {
    let (host, stamp) = stem.rsplit_once('_')?;
    if stamp.len() != 16 || !stamp.is_ascii() {
        return None;
    }
    let n = |r: std::ops::Range<usize>| stamp.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(4..6)?, n(6..8)?);
    // Days from civil, Howard Hinnant.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let seconds = days * 86_400 + n(9..11)? * 3600 + n(11..13)? * 60 + n(13..15)?;
    Some((host.to_owned(), u64::try_from(seconds).ok()?))
}

fn file_label(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    match stamp_time(&stem) {
        Some((host, at)) => format!("{host}, {}", rig_report::local_time(at)),
        None => stem,
    }
}

pub fn poll(app: &mut App) {
    let Some(job) = &mut app.compare.job else {
        return;
    };
    let got = job.drain();
    let state = job.state();
    for result in got {
        match result {
            Ok(loaded) => app.compare.loaded = Some(Arc::new(loaded)),
            Err(e) => app.compare.error = Some(e),
        }
    }
    if state != JobState::Running {
        if state == JobState::Crashed {
            app.compare.error = Some("Comparing stopped unexpectedly.".into());
        }
        app.compare.job = None;
    }
}

fn load(app: &mut App) {
    let Some(old) = app.compare.files.get(app.compare.old).cloned() else {
        return;
    };
    let new = app
        .compare
        .new
        .checked_sub(1)
        .and_then(|i| app.compare.files.get(i))
        .cloned();
    let now = new.is_none().then(|| app.snapshot());
    app.compare.error = None;
    app.compare.loaded = None;
    app.compare.job = Some(Job::spawn(&app.ctx, move |send, _| {
        let run = || -> Result<Loaded, String> {
            let old = rig_report::load_snapshot(&old)?;
            let new = match (new, now) {
                (Some(path), _) => rig_report::load_snapshot(&path)?,
                (None, Some(now)) => now,
                (None, None) => return Err("Choose a newer snapshot.".into()),
            };
            let differences = rig_report::diff(&old, &new);
            Ok(Loaded {
                old,
                new,
                differences,
            })
        };
        send(run());
    }));
}

fn choose_file(app: &mut App, newer: bool) {
    app.background(move || {
        let path = rfd::FileDialog::new()
            .add_filter("Snapshot", &["json"])
            .pick_file()?;
        Some(Box::new(move |app: &mut App| {
            app.compare.files.push(path);
            let index = app.compare.files.len() - 1;
            if newer {
                app.compare.new = index + 1;
            } else {
                app.compare.old = index;
            }
            app.compare.chosen = None;
        }) as app::Action)
    });
}

enum Line<'a> {
    Section(&'a str, usize),
    /// The difference, the index of its cell and whether it is the first line of it.
    Cell(&'a Difference, usize),
}

fn lines<'a>(differences: &'a [Difference], filter: &str) -> Vec<Line<'a>> {
    let f = filter.to_lowercase();
    let hit = |d: &Difference| {
        f.is_empty()
            || d.key.to_lowercase().contains(&f)
            || d.section.to_lowercase().contains(&f)
            || d.cells
                .iter()
                .any(|c| c.old.to_lowercase().contains(&f) || c.new.to_lowercase().contains(&f))
    };
    let mut out = Vec::new();
    let mut header: Option<(usize, &str)> = None;
    for d in differences.iter().filter(|d| hit(d)) {
        if header.is_none_or(|h| h.1 != d.section_id) {
            header = Some((out.len(), &d.section_id));
            out.push(Line::Section(&d.section, 0));
        }
        if let Some((at, _)) = header {
            if let Line::Section(_, n) = &mut out[at] {
                *n += 1;
            }
        }
        // Added and removed rows repeat the key in their first cell.
        let cells: Vec<usize> = (0..d.cells.len())
            .filter(|i| {
                let c = &d.cells[*i];
                d.change == Change::Changed
                    || (c.old != d.key && c.new != d.key && !(c.old.is_empty() && c.new.is_empty()))
            })
            .take(6)
            .collect();
        if cells.is_empty() {
            out.push(Line::Cell(d, usize::MAX));
        }
        out.extend(cells.into_iter().map(|i| Line::Cell(d, i)));
    }
    out
}

fn mark(change: Change, p: &Pal) -> (&'static str, &'static str, Color32) {
    match change {
        Change::Added => (icon::PLUS_CIRCLE, "Added", p.good),
        Change::Removed => (icon::MINUS_CIRCLE, "Removed", p.bad),
        Change::Changed => (icon::ARROWS_CLOCKWISE, "Changed", p.warn),
    }
}

fn draw_line(ui: &mut Ui, line: &Line, first: bool) {
    let p = pal(ui);
    let width = ui.available_width();
    let (row, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let y = row.center().y;
    let put = |ui: &Ui, x: f32, room: f32, text: &str, font: egui::FontId, color: Color32| {
        let g = widgets::elided(ui, text, font, color, room);
        let cut = g.elided;
        ui.painter()
            .galley(pos2(row.left() + x, y - g.size().y / 2.0), g, color);
        cut
    };
    match line {
        Line::Section(name, count) => {
            response
                .widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{name}: {count}")));
            put(
                ui,
                0.0,
                width - 80.0,
                &format!("{name}   {count}"),
                theme::semi(15.0),
                p.text,
            );
            ui.painter()
                .hline(row.x_range(), row.bottom(), Stroke::new(1.0, p.line));
        }
        Line::Cell(d, i) => {
            let cell = d.cells.get(*i);
            let (glyph, word, color) = mark(d.change, p);
            let value = cell.map_or_else(String::new, |c| match d.change {
                Change::Added => c.new.clone(),
                Change::Removed => c.old.clone(),
                Change::Changed => format!("{}  {}  {}", c.old, icon::ARROW_RIGHT, c.new),
            });
            let column = cell.map_or("", |c| c.column.as_str());
            response.widget_info(|| {
                WidgetInfo::labeled(
                    Role::Label,
                    true,
                    format!("{word} {}: {column} {value}", d.key),
                )
            });
            let key_w = (width * 0.26).clamp(150.0, 320.0);
            let column_w = (width * 0.16).clamp(90.0, 150.0);
            let mut cut = false;
            if first {
                put(
                    ui,
                    4.0,
                    90.0,
                    &format!("{glyph} {word}"),
                    theme::semi(CAPTION),
                    color,
                );
                cut |= put(ui, 96.0, key_w - 10.0, &d.key, theme::semi(13.5), p.text);
            }
            cut |= put(
                ui,
                96.0 + key_w,
                column_w - 8.0,
                column,
                theme::body(13.0),
                p.muted,
            );
            cut |= put(
                ui,
                96.0 + key_w + column_w,
                width - 96.0 - key_w - column_w,
                &value,
                theme::body(13.5),
                p.text,
            );
            if cut {
                response.on_hover_text(format!("{}\n{column}: {value}", d.key));
            }
        }
    }
}

fn pickers(app: &mut App, ui: &mut Ui) {
    let p = pal(ui);
    let older: Vec<String> = app.compare.files.iter().map(|f| file_label(f)).collect();
    let newer: Vec<String> = std::iter::once("This PC now".to_owned())
        .chain(older.iter().cloned())
        .collect();
    widgets::card(ui, |ui| {
        let width = ((ui.available_width() - 40.0) / 2.0).min(460.0);
        ui.horizontal(|ui| {
            for (title, id, list) in [
                ("Older", "compare-old", &older),
                ("Newer", "compare-new", &newer),
            ] {
                let newer_side = id == "compare-new";
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.label(egui::RichText::new(title).font(theme::semi(14.0)));
                    ui.horizontal(|ui| {
                        let value = if newer_side {
                            &mut app.compare.new
                        } else {
                            &mut app.compare.old
                        };
                        if list.is_empty() {
                            widgets::muted(ui, "No snapshots saved yet.");
                        } else {
                            widgets::select(ui, id, title, value, list, width - 40.0);
                        }
                        if widgets::icon_button(
                            ui,
                            icon::FOLDER_OPEN,
                            &format!("Choose a file for the {} snapshot", title.to_lowercase()),
                        )
                        .clicked()
                        {
                            choose_file(app, newer_side);
                        }
                    });
                });
                if !newer_side {
                    ui.label(
                        egui::RichText::new(icon::ARROW_RIGHT)
                            .size(18.0)
                            .color(p.muted),
                    );
                }
            }
        });
    });
}

pub fn show(app: &mut App, ui: &mut Ui) {
    if !app.compare.listed && !app.demo {
        app.compare.listed = true;
        app.compare.files = store::history_files(app.data.as_deref());
    }
    let choice = (app.compare.old, app.compare.new);
    if !app.demo
        && app.compare.job.is_none()
        && app.compare.chosen != Some(choice)
        && !app.compare.files.is_empty()
        && app.inventory_job.is_none()
    {
        app.compare.chosen = Some(choice);
        load(app);
    }
    let loaded = app.compare.loaded.clone();
    let context = match &loaded {
        Some(l) => {
            let n = l.differences.len();
            format!("{n} difference{}", if n == 1 { "" } else { "s" })
        }
        None => "What changed between two snapshots".to_owned(),
    };
    app.header(ui, &context, |app, ui| {
        let blocked = loaded.is_none().then_some("Nothing to export yet");
        if let Some(i) =
            widgets::menu_button(ui, blocked, Kind::Primary, icon::EXPORT, "Export", &FORMATS)
        {
            if let Some(l) = loaded.clone() {
                let f = Format::ALL[i];
                let name = format!("changes.{}", f.ext());
                app.save_text(name, move || {
                    rig_report::export_diff(&l.old, &l.new, &l.differences, f)
                });
            }
        }
        let id = Id::unique("compare-filter");
        widgets::text_field(
            ui,
            id,
            "Filter",
            &mut app.compare.filter,
            "Filter changes",
            icon::MAGNIFYING_GLASS,
            200.0,
        );
        if std::mem::take(&mut app.focus_filter) {
            ui.memory_mut(|m| m.request_focus(id));
        }
    });
    pickers(app, ui);
    ui.add_space(4.0);
    if let Some(e) = app.compare.error.clone() {
        if widgets::error(ui, "Could not compare", &e, "Choose another snapshot.") {
            app.compare.chosen = None;
            app.compare.error = None;
        }
        return;
    }
    if let Some(job) = &app.compare.job {
        widgets::loading(ui, "Reading both snapshots", job.started.elapsed());
        return;
    }
    let Some(l) = loaded else {
        let text = "A snapshot is saved after every benchmark run, or export a report as JSON. Choose one to compare with.";
        if widgets::empty(ui, icon::GIT_DIFF, text, Some("Choose a file")) {
            choose_file(app, false);
        }
        return;
    };
    let lines = lines(&l.differences, &app.compare.filter);
    if lines.is_empty() {
        let text = if l.differences.is_empty() {
            "No differences."
        } else {
            "No changes match the filter."
        };
        widgets::empty(ui, icon::CHECK_CIRCLE, text, None);
        return;
    }
    widgets::card(ui, |ui| {
        ui.set_min_height(ui.available_height());
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            28.0,
            lines.len(),
            |ui, rows| {
                for i in rows {
                    let first = match (&lines[i], i.checked_sub(1).map(|j| &lines[j])) {
                        (Line::Cell(d, _), Some(Line::Cell(before, _))) => {
                            !std::ptr::eq(*d, *before)
                        }
                        _ => true,
                    };
                    draw_line(ui, &lines[i], first);
                }
            },
        );
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_time_in_a_file_name() {
        assert_eq!(
            super::stamp_time("PC-1_19700102T000001Z"),
            Some(("PC-1".into(), 86_401))
        );
        assert_eq!(
            super::stamp_time("PC_20261226T020155Z").map(|s| s.1),
            Some(1_798_250_515)
        );
        assert_eq!(super::stamp_time("notes"), None);
    }
}
