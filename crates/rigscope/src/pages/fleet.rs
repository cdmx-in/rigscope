//! Audit: every machine that reports into the results folder.
use crate::app::{self, App, Page};
use crate::jobs::{Job, JobState};
use crate::pages::overview::FORMATS;
use crate::table;
use crate::theme::{self, pal, CAPTION};
use crate::widgets::{self, Kind, Tone};
use eframe::egui::{self, Context, Id, RichText, Ui};
use egui_phosphor::regular as icon;
use rig_core::Section;
use rig_report::{Change, Fleet, Format, Machine};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub enum Msg {
    Progress(usize, usize),
    Done(Result<Fleet, String>),
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Tab {
    #[default]
    Machines,
    Distribution,
    Software,
    Changes,
    Unreadable,
}

#[derive(Default)]
pub struct State {
    job: Option<Job<Msg>>,
    pub progress: (usize, usize),
    pub error: Option<String>,
    pub fleet: Option<Arc<Fleet>>,
    /// Computers in `fleet` with something in the Problems column.
    with_problems: usize,
    pub tab: Tab,
    pub table: table::State,
    pub filter: String,
    /// The table of the current tab, built once per data set.
    built: Option<(Tab, Arc<Section>)>,
}

impl State {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn load(&mut self, ctx: &Context, dir: PathBuf) {
        self.error = None;
        self.progress = (0, 0);
        self.job = Some(Job::spawn(ctx, move |send, cancel| {
            let result = rig_report::load_fleet(&dir, 0, cancel, &mut |done, total| {
                send(Msg::Progress(done, total))
            });
            send(Msg::Done(result));
        }));
    }

    pub fn set(&mut self, fleet: Fleet) {
        let bad = fleet.machines.iter().filter(|m| !problems(m).is_empty());
        self.with_problems = bad.count();
        self.fleet = Some(Arc::new(fleet));
        self.built = None;
    }
}

pub fn poll(app: &mut App) {
    let Some(job) = &mut app.audit.job else {
        return;
    };
    let got = job.drain();
    let state = job.state();
    for m in got {
        match m {
            Msg::Progress(done, total) => app.audit.progress = (done, total),
            Msg::Done(Ok(fleet)) => {
                app.audit.set(fleet);
                app.rerank();
            }
            Msg::Done(Err(e)) => app.audit.error = Some(e),
        }
    }
    if state != JobState::Running {
        if state == JobState::Crashed {
            app.audit.error = Some("Reading the folder stopped unexpectedly.".into());
        }
        app.audit.job = None;
    }
}

fn section(id: &str, columns: &[&str], rows: Vec<Vec<String>>) -> Section {
    Section {
        id: id.into(),
        title: id.into(),
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        rows,
        volatile: false,
    }
}

fn summary<'a>(m: &'a Machine, name: &str) -> &'a str {
    app::field_of(m.latest.sections.iter().find(|s| s.id == "summary"), name)
}

fn problems(m: &Machine) -> String {
    let find = |id: &str| m.latest.sections.iter().find(|s| s.id == id);
    let drives = find("hardware/smart").map_or(0, |s| {
        let health = s.columns.iter().position(|c| c == "Health");
        s.rows
            .iter()
            .filter(|r| {
                health
                    .and_then(|i| r.get(i))
                    .is_some_and(|h| h == "Caution" || h == "Bad")
            })
            .count()
    });
    let devices = find("hardware/problems").map_or(0, |s| s.rows.len());
    let count = |n: usize, what: &str| {
        (n > 0).then(|| format!("{n} {what}{}", if n == 1 { "" } else { "s" }))
    };
    [
        count(drives, "drive warning"),
        count(devices, "device problem"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ")
}

/// "18 computers, 2 with problems"
fn counted(computers: usize, with_problems: usize) -> String {
    let s = if computers == 1 { "" } else { "s" };
    let bad = match with_problems {
        0 => String::new(),
        n => format!(", {n} with problems"),
    };
    format!("{computers} computer{s}{bad}")
}

/// How current the live readings are. A dash without a live file, which is optional.
fn live(m: &Machine, now: u64) -> String {
    let Some(at) = m.live.as_ref().map(|l| l.taken_unix) else {
        return "–".into();
    };
    if m.is_live(now) == Some(true) {
        return "Live".into();
    }
    match now.checked_sub(at) {
        None => "Clock ahead".into(),
        Some(s @ 0..86_400) => format!("Live {} ago", app::span(Duration::from_secs(s))),
        Some(s @ 86_400..172_800) => format!("Live {} day ago", s / 86_400),
        Some(s) => format!("Live {} days ago", s / 86_400),
    }
}

/// One row per computer, those with problems first.
fn machines(fleet: &Fleet, now: u64) -> Section {
    let mut list: Vec<(&Machine, String)> =
        fleet.machines.iter().map(|m| (m, problems(m))).collect();
    // Stable: the folder's order stays within each half.
    list.sort_by_key(|(_, found)| found.is_empty());
    let any_live = fleet.machines.iter().any(|m| m.live.is_some());
    let mut columns = vec!["Computer", table::PROBLEMS];
    columns.extend(any_live.then_some("Live"));
    columns.extend(["Last seen", "Operating system", "Processor", "Memory"]);
    let rows = list.into_iter().map(|(m, found)| {
        let mut row = vec![m.host.clone(), found];
        row.extend(any_live.then(|| live(m, now)));
        row.extend([
            rig_report::local_time(m.latest.taken_unix),
            summary(m, "Operating system").into(),
            summary(m, "Processor").into(),
            summary(m, "Memory").into(),
        ]);
        row
    });
    section("machines", &columns, rows.collect())
}

fn build(fleet: &Fleet, tab: Tab, now: u64) -> Section {
    match tab {
        Tab::Machines | Tab::Distribution => machines(fleet, now),
        Tab::Software => {
            let column = fleet
                .machines
                .iter()
                .find_map(|m| {
                    m.latest
                        .sections
                        .iter()
                        .find(|s| s.id == "software/programs")?
                        .columns
                        .first()
                        .cloned()
                })
                .unwrap_or_else(|| "Name".into());
            section(
                "fleet-software",
                &["Program", "Computers"],
                rig_report::counts(fleet, "software/programs", &column)
                    .into_iter()
                    .map(|(p, n)| vec![p, n.to_string()])
                    .collect(),
            )
        }
        Tab::Changes => {
            let mut rows: Vec<(u64, Vec<String>)> = Vec::new();
            for m in &fleet.machines {
                for set in &m.changes {
                    for d in &set.differences {
                        let word = match d.change {
                            Change::Added => "Added",
                            Change::Removed => "Removed",
                            Change::Changed => "Changed",
                        };
                        let details: Vec<String> = match d.change {
                            Change::Changed => d
                                .cells
                                .iter()
                                .map(|c| format!("{}: {} → {}", c.column, c.old, c.new))
                                .collect(),
                            _ => d
                                .cells
                                .iter()
                                .map(|c| if c.new.is_empty() { &c.old } else { &c.new })
                                .filter(|v| !v.is_empty() && **v != d.key)
                                .cloned()
                                .collect(),
                        };
                        let row = vec![
                            m.host.clone(),
                            rig_report::local_time(set.to_unix),
                            d.section.clone(),
                            d.key.clone(),
                            word.into(),
                            details.join(", "),
                        ];
                        rows.push((set.to_unix, row));
                    }
                }
            }
            rows.sort_by_key(|r| std::cmp::Reverse(r.0));
            section(
                "fleet-changes",
                &["Computer", "When", "Section", "Item", "Change", "Details"],
                rows.into_iter().map(|r| r.1).collect(),
            )
        }
        Tab::Unreadable => section(
            "fleet-unreadable",
            &["File", "Problem"],
            fleet
                .errors
                .iter()
                .map(|(p, e)| vec![p.display().to_string(), e.clone()])
                .collect(),
        ),
    }
}

fn distribution(ui: &mut Ui, fleet: &Fleet) {
    let p = pal(ui);
    widgets::page_scroll(ui, "distribution", |ui| {
        for field in ["Operating system", "Processor", "Memory"] {
            widgets::card(ui, |ui| {
                widgets::section_title(ui, field);
                let counts = rig_report::counts(fleet, "summary", field);
                if counts.is_empty() {
                    widgets::muted(ui, "No computer reported this.");
                }
                let total = fleet.machines.len().max(1);
                let label_w = (ui.available_width() * 0.42).clamp(180.0, 380.0);
                for (value, n) in counts {
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(label_w, 18.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_width(label_w);
                                ui.add(egui::Label::new(&value).truncate());
                            },
                        );
                        let width = (ui.available_width() - 80.0).max(60.0);
                        widgets::progress(ui, n as f32 / total as f32, Tone::Info, &value, width);
                        ui.label(
                            RichText::new(format!("{n} of {total}"))
                                .font(theme::mono(CAPTION))
                                .color(p.muted),
                        );
                    });
                }
            });
            ui.add_space(4.0);
        }
    });
}

fn filter_field(app: &mut App, ui: &mut Ui, width: f32) {
    let id = Id::unique("audit-filter");
    widgets::text_field(
        ui,
        id,
        "Filter",
        &mut app.audit.filter,
        "Filter",
        icon::MAGNIFYING_GLASS,
        width,
    );
    if std::mem::take(&mut app.focus_filter) {
        ui.memory_mut(|m| m.request_focus(id));
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let dir = app.settings.results_dir.clone();
    let fleet = app.audit.fleet.clone();
    let context = match (&dir, &fleet) {
        (Some(d), Some(f)) => format!(
            "{} · {}",
            counted(f.machines.len(), app.audit.with_problems),
            d.display()
        ),
        (Some(d), None) => d.display().to_string(),
        (None, _) => "Every computer that reports into one folder".to_owned(),
    };
    app.header(ui, &context, |app, ui| {
        let blocked = fleet.is_none().then_some("Nothing to export yet");
        if let Some(i) =
            widgets::menu_button(ui, blocked, Kind::Primary, icon::EXPORT, "Export", &FORMATS)
        {
            if let Some(f) = fleet.clone() {
                let format = Format::ALL[i];
                app.save_text(format!("audit.{}", format.ext()), move || {
                    rig_report::export_fleet(&f, format)
                });
            }
        }
        if dir.is_some() {
            if widgets::button(ui, Kind::Secondary, icon::FOLDER_OPEN, "Change folder").clicked() {
                app.choose_results_dir();
            }
            let busy = app.audit.busy();
            if widgets::refresh_button(ui, "Read the folder again (F5)", busy).clicked() {
                app.load_fleet();
            }
        }
    });
    if dir.is_none() {
        let text = "Choose the results folder your computers report into, usually a network share.";
        if widgets::empty(ui, icon::LIST_CHECKS, text, Some("Choose results folder")) {
            app.choose_results_dir();
        }
        return;
    }
    if let Some(e) = app.audit.error.clone() {
        if widgets::error(
            ui,
            "Could not read the results folder",
            &e,
            "Check that the share is reachable.",
        ) {
            app.load_fleet();
        }
        return;
    }
    let Some(fleet) = app.audit.fleet.clone() else {
        let (done, total) = app.audit.progress;
        let since = app
            .audit
            .job
            .as_ref()
            .map(|j| j.started.elapsed())
            .unwrap_or_default();
        widgets::loading(ui, &format!("Reading snapshots, {done} of {total}"), since);
        return;
    };
    if fleet.machines.is_empty() && fleet.errors.is_empty() {
        let text =
            "No snapshots in this folder yet. Run rigscope-cli report --out on your computers.";
        if widgets::empty(ui, icon::LIST_CHECKS, text, Some("Read again")) {
            app.load_fleet();
        }
        return;
    }
    let unreadable = format!("Unreadable files ({})", fleet.errors.len());
    let beside = ui.horizontal(|ui| {
        let tabs = [
            (Tab::Machines, "Computers"),
            (Tab::Distribution, "Distribution"),
            (Tab::Software, "Software"),
            (Tab::Changes, "Changes"),
            (Tab::Unreadable, unreadable.as_str()),
        ];
        if widgets::segmented(ui, "Audit view", &mut app.audit.tab, &tabs) {
            app.audit.table = Default::default();
        }
        let beside = ui.available_width() > 180.0;
        if beside && app.audit.tab != Tab::Distribution {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let width = ui.available_width().min(220.0);
                filter_field(app, ui, width);
            });
        }
        beside
    });
    // Never hidden: what it holds still narrows the list. Without room it gets its own line.
    if !beside.inner && app.audit.tab != Tab::Distribution {
        filter_field(app, ui, 220.0);
    }
    ui.add_space(4.0);
    let tab = app.audit.tab;
    if tab == Tab::Distribution {
        distribution(ui, &fleet);
        return;
    }
    if app.audit.built.as_ref().is_none_or(|b| b.0 != tab) {
        let now = if app.demo { app.taken } else { app::now_unix() };
        app.audit.built = Some((tab, Arc::new(build(&fleet, tab, now))));
    }
    let Some((_, section)) = app.audit.built.clone() else {
        return;
    };
    if tab == Tab::Machines {
        widgets::caption(ui, "Select a computer to open its inventory.");
    }
    if let Some(row) = table::show(
        ui,
        &section.id,
        &section,
        &app.audit.filter,
        &mut app.audit.table,
    ) {
        let host = (tab == Tab::Machines)
            .then(|| section.rows.get(row)?.first())
            .flatten();
        if let Some(m) = host.and_then(|h| fleet.machines.iter().find(|m| &m.host == h)) {
            app.viewing = Some(Arc::new(m.latest.clone()));
            app.page = Page::Hardware;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computers_with_problems_come_first() {
        let now = crate::demo::NOW;
        let fleet = crate::demo::fleet(8);
        let table = machines(&fleet, now);
        assert_eq!(table.columns[..3], ["Computer", "Problems", "Live"]);
        let hosts: Vec<&str> = table.rows.iter().map(|r| r[0].as_str()).collect();
        assert_eq!(hosts[..3], ["SAMPLE-01", "SAMPLE-04", "SAMPLE-02"]);
        let live: Vec<&str> = table.rows[..4].iter().map(|r| r[2].as_str()).collect();
        assert_eq!(
            live,
            ["Live", "Live 2 h 00 min ago", "Live 2 h 00 min ago", "–"]
        );
        // A folder that only collects reports has no use for the column.
        let mut quiet = fleet;
        quiet.machines.iter_mut().for_each(|m| m.live = None);
        assert!(!machines(&quiet, now).columns.iter().any(|c| c == "Live"));
        assert_eq!(counted(1, 0), "1 computer");
        assert_eq!(counted(18, 2), "18 computers, 2 with problems");
    }
}
