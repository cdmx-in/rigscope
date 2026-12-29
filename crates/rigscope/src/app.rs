//! App state, navigation, header, routing, background work and the close confirmation.
use crate::decor;
use crate::jobs::{Job, JobState};
use crate::pages::{
    alerts, benchmarks, compare, drives, fleet, gpu, inventory, monitor, overview, sensors,
    settings, stress,
};
use crate::store::{self, Settings, ThemeChoice};
use crate::theme::{self, pal, CAPTION, TITLE};
use crate::widgets::{self, Kind, Tone};
use crate::{demo, platform, shots};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, Frame, Key, Layout, Margin, Modifiers, Panel, Rect,
    RichText, Role, Sense, Stroke, Ui, Vec2, ViewportCommand, WidgetInfo,
};
use egui_phosphor::regular as icon;
use rig_core::{BenchResult, ReadingKind, Section, Snapshot};
use rig_report::{Alert, Format, Ranking, Reference, Watcher};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Page {
    Overview,
    Hardware,
    Software,
    System,
    Sensors,
    Benchmarks,
    Gpu,
    Stability,
    Drives,
    Monitor,
    Compare,
    Audit,
    Alerts,
    Settings,
}

impl Page {
    pub const ALL: [Page; 14] = [
        Self::Overview,
        Self::Hardware,
        Self::Software,
        Self::System,
        Self::Sensors,
        Self::Benchmarks,
        Self::Gpu,
        Self::Stability,
        Self::Drives,
        Self::Monitor,
        Self::Compare,
        Self::Audit,
        Self::Alerts,
        Self::Settings,
    ];

    /// The `--page` argument.
    pub fn arg(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Hardware => "hardware",
            Self::Software => "software",
            Self::System => "system",
            Self::Sensors => "sensors",
            Self::Benchmarks => "benchmarks",
            Self::Gpu => "gpu",
            Self::Stability => "stability",
            Self::Drives => "drives",
            Self::Monitor => "monitor",
            Self::Compare => "compare",
            Self::Audit => "audit",
            Self::Alerts => "alerts",
            Self::Settings => "settings",
        }
    }

    pub fn from_arg(s: &str) -> Option<Page> {
        Self::ALL.into_iter().find(|p| p.arg() == s)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Hardware => "Hardware",
            Self::Software => "Software",
            Self::System => "System",
            Self::Sensors => "Sensors",
            Self::Benchmarks => "Benchmarks",
            Self::Gpu => "GPU test",
            Self::Stability => "Stability",
            Self::Drives => "Drive scan",
            Self::Monitor => "Monitor test",
            Self::Compare => "Compare",
            Self::Audit => "Audit",
            Self::Alerts => "Alerts",
            Self::Settings => "Settings",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Overview => icon::SQUARES_FOUR,
            Self::Hardware => icon::CPU,
            Self::Software => icon::PACKAGE,
            Self::System => icon::DESKTOP_TOWER,
            Self::Sensors => icon::THERMOMETER,
            Self::Benchmarks => icon::GAUGE,
            Self::Gpu => icon::GRAPHICS_CARD,
            Self::Stability => icon::PULSE,
            Self::Drives => icon::HARD_DRIVE,
            Self::Monitor => icon::MONITOR,
            Self::Compare => icon::GIT_DIFF,
            Self::Audit => icon::LIST_CHECKS,
            Self::Alerts => icon::BELL,
            Self::Settings => icon::GEAR,
        }
    }
}

pub enum Heavy {
    Bench(Job<benchmarks::Msg>),
    Stress(Job<stress::Msg>),
    Scan(Job<drives::Msg>),
}

impl Heavy {
    pub fn cancel(&self) {
        match self {
            Self::Bench(j) => j.cancel(),
            Self::Stress(j) => j.cancel(),
            Self::Scan(j) => j.cancel(),
        }
    }
    fn started(&self) -> Instant {
        match self {
            Self::Bench(j) => j.started,
            Self::Stress(j) => j.started,
            Self::Scan(j) => j.started,
        }
    }
    pub fn cancelled(&self) -> bool {
        match self {
            Self::Bench(j) => j.cancelled(),
            Self::Stress(j) => j.cancelled(),
            Self::Scan(j) => j.cancelled(),
        }
    }
}

/// What a background task asks the window to do when it is finished.
pub type Action = Box<dyn FnOnce(&mut App) + Send>;

pub struct Inventory {
    sections: Vec<Section>,
    history: Vec<(u64, BenchResult)>,
    references: Vec<Reference>,
    previous: Option<Snapshot>,
}

/// Stopping a test that has run this long is asked about first.
const ASK_BEFORE_STOP: Duration = Duration::from_secs(180);

#[derive(Clone, Copy, PartialEq)]
enum Closing {
    No,
    Ask,
    Leaving(Instant),
    Now,
}

pub struct Toast {
    tone: Tone,
    text: String,
    at: Instant,
}

pub struct App {
    pub ctx: egui::Context,
    pub page: Page,
    pub demo: bool,
    pub elevated: bool,
    /// None in demo mode and tests: nothing is read or written.
    pub data: Option<PathBuf>,
    pub settings: Settings,
    saved: Settings,

    pub sections: Arc<Vec<Section>>,
    pub inventory_job: Option<Job<Inventory>>,
    pub inventory_crashed: bool,
    pub taken: u64,
    pub host: String,
    pub feed: sensors::Feed,
    pub benches: Vec<rig_bench::Bench>,
    /// Newest result per benchmark id, with the time it was taken.
    pub latest: HashMap<String, (u64, BenchResult)>,
    pub history: Vec<(u64, BenchResult)>,
    pub references: Vec<Reference>,
    pub rankings: HashMap<String, Ranking>,
    pub heavy: Option<Heavy>,
    /// A machine opened from the audit; inventory pages show it instead of this PC.
    pub viewing: Option<Arc<Snapshot>>,
    pub watcher: Watcher,
    pub alert_log: Vec<Alert>,
    pub actions: Vec<Job<Action>>,
    pub toasts: Vec<Toast>,
    pub focus_filter: bool,
    closing: Closing,
    /// The "Stop the test?" question is open.
    ask_stop: bool,

    pub inventory: inventory::State,
    pub sensors: sensors::State,
    pub bench: benchmarks::State,
    pub gpu: gpu::State,
    pub stress: stress::State,
    pub drives: drives::State,
    pub monitor: monitor::State,
    pub compare: compare::State,
    pub audit: fleet::State,
    pub alerts: alerts::State,
    pub settings_view: settings::State,
    pub shots: Option<shots::Run>,
    pub theme_override: Option<ThemeChoice>,
}

impl App {
    pub fn new(ctx: &egui::Context, demo: bool, data: Option<PathBuf>) -> Self {
        theme::install(ctx);
        let (settings, problem) = if demo {
            (demo::settings(), None)
        } else {
            Settings::load(data.as_deref())
        };
        let mut app = Self {
            ctx: ctx.clone(),
            page: Page::Overview,
            demo,
            elevated: !demo && platform::is_elevated(),
            data,
            saved: settings.clone(),
            watcher: Watcher::new(settings.alerts.clone()),
            settings,
            sections: Arc::default(),
            inventory_job: None,
            inventory_crashed: false,
            taken: 0,
            host: String::new(),
            feed: sensors::Feed::default(),
            benches: Vec::new(),
            latest: HashMap::new(),
            history: Vec::new(),
            references: Vec::new(),
            rankings: HashMap::new(),
            heavy: None,
            viewing: None,
            alert_log: Vec::new(),
            actions: Vec::new(),
            toasts: Vec::new(),
            focus_filter: false,
            closing: Closing::No,
            ask_stop: false,
            inventory: Default::default(),
            sensors: Default::default(),
            bench: Default::default(),
            gpu: Default::default(),
            stress: Default::default(),
            drives: Default::default(),
            monitor: Default::default(),
            compare: Default::default(),
            audit: Default::default(),
            alerts: Default::default(),
            settings_view: Default::default(),
            shots: None,
            theme_override: None,
        };
        app.apply_theme();
        if let Some(problem) = problem {
            app.toast(Tone::Bad, problem);
        }
        if demo {
            demo::fill(&mut app);
        } else {
            app.host = rig_report::host_name();
            app.benches = rig_bench::list();
            app.refresh();
            app.feed.start(ctx, app.settings.poll_seconds);
        }
        app
    }

    pub fn apply_theme(&self) {
        self.ctx
            .set_theme(match self.theme_override.unwrap_or(self.settings.theme) {
                ThemeChoice::System => egui::ThemePreference::System,
                ThemeChoice::Dark => egui::ThemePreference::Dark,
                ThemeChoice::Light => egui::ThemePreference::Light,
            });
    }

    /// Reads the inventory, history and results folder again.
    pub fn refresh(&mut self) {
        if self.demo {
            return;
        }
        if self.inventory_job.is_none() {
            let data = self.data.clone();
            self.inventory_crashed = false;
            self.inventory_job = Some(Job::spawn(&self.ctx, move |send, _| {
                let previous = store::history_files(data.as_deref())
                    .first()
                    .and_then(|p| rig_report::load_snapshot(p).ok());
                send(Inventory {
                    sections: rig_info::inventory(),
                    history: store::history_results(data.as_deref()),
                    references: store::references(data.as_deref()),
                    previous,
                });
            }));
        }
        self.load_fleet();
    }

    pub fn load_fleet(&mut self) {
        if let Some(dir) = self.settings.results_dir.clone() {
            if !self.demo {
                self.audit.load(&self.ctx, dir);
            }
        }
    }

    fn apply_inventory(&mut self, inv: Inventory) {
        self.sections = Arc::new(inv.sections);
        self.history = inv.history;
        self.references = inv.references;
        self.taken = now_unix();
        for (at, r) in &self.history {
            let newer = self.latest.get(&r.id).is_none_or(|(t, _)| t < at);
            if newer {
                self.latest.insert(r.id.clone(), (*at, r.clone()));
            }
        }
        self.rerank();
        let current = self.snapshot();
        let alerts = self
            .watcher
            .inventory(now_unix(), inv.previous.as_ref(), &current);
        self.raise(alerts);
    }

    /// Everything known about this PC now.
    pub fn snapshot(&self) -> Snapshot {
        let mut results: Vec<BenchResult> = self.latest.values().map(|(_, r)| r.clone()).collect();
        results.sort_by(|a, b| a.id.cmp(&b.id));
        let mut s =
            rig_report::new_snapshot(self.sections.to_vec(), self.feed.latest.clone(), results);
        if self.demo {
            s.host.clone_from(&self.host);
            s.taken_unix = self.taken;
        }
        s
    }

    /// Recompute where each latest result fits.
    pub fn rerank(&mut self) {
        let fleet = self.audit.fleet.as_deref();
        self.rankings = self
            .latest
            .iter()
            .map(|(id, (at, r))| {
                let earlier: Vec<_> = self
                    .history
                    .iter()
                    .filter(|(t, h)| h.id == *id && t != at)
                    .cloned()
                    .collect();
                (
                    id.clone(),
                    rig_report::rank_for(
                        &self.host,
                        r,
                        &self.sections,
                        &earlier,
                        fleet,
                        &self.references,
                    ),
                )
            })
            .collect();
    }

    pub fn section(&self, id: &str) -> Option<&Section> {
        self.sections.iter().find(|s| s.id == id)
    }

    pub fn background(&mut self, f: impl FnOnce() -> Option<Action> + Send + 'static) {
        self.actions.push(Job::spawn(&self.ctx, move |send, _| {
            if let Some(a) = f() {
                send(a);
            }
        }));
    }

    pub fn toast(&mut self, tone: Tone, text: impl Into<String>) {
        self.toasts.push(Toast {
            tone,
            text: text.into(),
            at: Instant::now(),
        });
        self.ctx.request_repaint();
    }

    pub fn raise(&mut self, alerts: Vec<Alert>) {
        for a in alerts {
            if !self.demo {
                if let Err(e) = rig_report::deliver(&self.settings.alerts, &a) {
                    self.toast(Tone::Bad, format!("Alert not delivered: {e}"));
                }
            }
            self.toast(Tone::Warn, a.message.clone());
            self.ctx
                .send_viewport_cmd(ViewportCommand::RequestUserAttention(
                    egui::UserAttentionType::Informational,
                ));
            self.alert_log.insert(0, a);
            self.alert_log.truncate(500);
            self.alerts.unread += 1;
        }
    }

    pub fn ask_to_close(&mut self) {
        self.closing = Closing::Ask;
    }

    /// Real work is still loading (screenshots wait for it).
    pub fn busy(&self) -> bool {
        !self.demo
            && (self.inventory_job.is_some()
                || self.audit.busy()
                || self.compare.busy()
                || self.gpu.job.is_some()
                || !self.actions.is_empty())
    }

    /// Why a heavy test cannot start now.
    pub fn blocked(&self) -> Option<&'static str> {
        self.heavy
            .as_ref()
            .map(|_| "Another test is running. Wait for it or cancel it.")
    }

    pub fn cancel_heavy(&mut self) {
        if let Some(h) = &self.heavy {
            h.cancel();
        }
    }

    fn poll(&mut self) {
        if let Some(job) = &mut self.inventory_job {
            let got = job.drain();
            let state = job.state();
            for inv in got {
                self.apply_inventory(inv);
            }
            if state != JobState::Running {
                self.inventory_crashed = state == JobState::Crashed;
                self.inventory_job = None;
            }
        }
        if let Some(readings) = self.feed.poll() {
            let alerts = self.watcher.readings(now_unix(), &readings);
            self.raise(alerts);
            stress::sample(self, &readings);
            drives::sample(self, &readings);
            sensors::log_csv(self, &readings);
        }
        fleet::poll(self);
        gpu::poll(self);
        compare::poll(self);
        let mut done = Vec::new();
        self.actions.retain_mut(|job| {
            done.extend(job.drain());
            job.state() == JobState::Running
        });
        for action in done {
            action(self);
        }
        self.poll_heavy();
    }

    fn poll_heavy(&mut self) {
        let Some(mut heavy) = self.heavy.take() else {
            return;
        };
        let state = match &mut heavy {
            Heavy::Bench(job) => {
                for m in job.drain() {
                    benchmarks::message(self, m);
                }
                job.state()
            }
            Heavy::Stress(job) => {
                let (msgs, state, cancelled) = (job.drain(), job.state(), job.cancelled());
                for m in msgs {
                    stress::message(self, m, cancelled);
                }
                state
            }
            Heavy::Scan(job) => {
                for m in job.drain() {
                    drives::message(self, m);
                }
                job.state()
            }
        };
        if state == JobState::Running {
            self.heavy = Some(heavy);
            return;
        }
        let crashed = state == JobState::Crashed;
        match heavy {
            Heavy::Bench(_) => benchmarks::finished(self, crashed),
            Heavy::Stress(job) => stress::finished(self, crashed, job.cancelled()),
            Heavy::Scan(_) => drives::finished(self, crashed),
        }
    }

    pub fn restart_as_admin(&mut self) {
        if platform::restart_elevated(self.page.arg()) {
            self.ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            self.toast(Tone::Warn, "Rigscope was not restarted as administrator.");
        }
    }

    /// The hint shown where administrator rights are needed.
    /// `command`: what to type instead where the window cannot restart itself with more rights.
    pub fn admin_offer(&mut self, ui: &mut Ui, why: &str, command: &str) {
        ui.horizontal_wrapped(|ui| {
            widgets::badge(ui, Tone::Warn, "Needs administrator");
            widgets::muted(ui, why);
        });
        if cfg!(windows) {
            if widgets::button(
                ui,
                Kind::Secondary,
                icon::SHIELD_CHECK,
                "Restart as administrator",
            )
            .clicked()
            {
                self.restart_as_admin();
            }
        } else {
            ui.add(
                egui::Label::new(RichText::new(command).font(theme::mono(13.0)))
                    .selectable(true)
                    .wrap(),
            );
        }
    }

    pub fn export_report(&mut self, format: Format) {
        let snapshot = self.snapshot();
        let name = rig_report::file_name(&snapshot, format.ext());
        self.save_text(name, move || rig_report::export(&snapshot, format));
    }

    /// Ask where to save, write off the UI thread, report the outcome.
    pub fn save_text(&mut self, name: String, content: impl FnOnce() -> String + Send + 'static) {
        self.background(move || {
            let path = rfd::FileDialog::new().set_file_name(name).save_file()?;
            let outcome = rig_report::write_file(&path, content().as_bytes());
            Some(Box::new(move |app: &mut App| match outcome {
                Ok(()) => app.toast(Tone::Good, format!("Saved {}", path.display())),
                Err(e) => app.toast(Tone::Bad, format!("Could not save {}: {e}", path.display())),
            }) as Action)
        });
    }

    pub fn choose_results_dir(&mut self) {
        self.background(|| {
            let dir = rfd::FileDialog::new()
                .set_title("Results folder")
                .pick_folder()?;
            Some(Box::new(move |app: &mut App| {
                app.settings.results_dir = Some(dir);
                app.load_fleet();
            }) as Action)
        });
    }

    // --- drawing ---

    pub fn show(&mut self, ui: &mut Ui) {
        if self.monitor.running.is_some() {
            monitor::fullscreen(self, ui);
            return;
        }
        if self.gpu.fullscreen {
            gpu::fullscreen(self, ui);
            return;
        }
        self.keys(ui.ctx());
        if self.page == Page::Alerts {
            self.alerts.unread = 0;
        }
        let narrow = ui.ctx().content_rect().width() < 900.0;
        let p = pal(ui);
        Panel::left("nav")
            .exact_size(if narrow { 56.0 } else { 216.0 })
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(p.nav)
                    .inner_margin(Margin::symmetric(8, 10)),
            )
            .show(ui, |ui| self.sidebar(ui, narrow));
        let hue = decor::of_page(self.page);
        decor::set_page_hue(ui.ctx(), hue);
        let margin = if narrow { 16 } else { 24 };
        // Colour behind the cards; the pages that judge a picture stay plain.
        let plain = matches!(self.page, Page::Gpu | Page::Monitor);
        let (area, dark) = (ui.available_rect_before_wrap(), ui.visuals().dark_mode);
        decor::backdrop(ui.painter(), area, hue, dark, plain);
        let since = decor::opened(ui.ctx(), self.page);
        egui::CentralPanel::default()
            .frame(Frame::new().inner_margin(Margin {
                left: margin,
                right: margin,
                top: 14,
                bottom: 12,
            }))
            .show(ui, |ui| {
                // A new page fades in.
                let shown = decor::progress_since(ui.ctx(), since, 0.2);
                ui.multiply_opacity(0.35 + 0.65 * shown);
                match self.page {
                    Page::Overview => overview::show(self, ui),
                    Page::Hardware | Page::Software | Page::System => inventory::show(self, ui),
                    Page::Sensors => sensors::show(self, ui),
                    Page::Benchmarks => benchmarks::show(self, ui),
                    Page::Gpu => gpu::show(self, ui),
                    Page::Stability => stress::show(self, ui),
                    Page::Drives => drives::show(self, ui),
                    Page::Monitor => monitor::show(self, ui),
                    Page::Compare => compare::show(self, ui),
                    Page::Audit => fleet::show(self, ui),
                    Page::Alerts => alerts::show(self, ui),
                    Page::Settings => settings::show(self, ui),
                }
            });
        sensors::popout(self, ui.ctx());
        self.close_dialog(ui.ctx());
        self.show_toasts(ui.ctx());
        if self.settings != self.saved {
            if self.settings.theme != self.saved.theme {
                self.apply_theme();
            }
            if self.settings.alerts != self.saved.alerts {
                self.watcher = Watcher::new(self.settings.alerts.clone());
            }
            if self.settings.poll_seconds != self.saved.poll_seconds && !self.demo {
                self.feed.start(ui.ctx(), self.settings.poll_seconds);
            }
            if let Err(e) = self.settings.save(self.data.as_deref()) {
                self.toast(Tone::Bad, format!("Settings not saved: {e}"));
            }
            self.saved = self.settings.clone();
        }
        if self.heavy.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
    }

    fn keys(&mut self, ctx: &egui::Context) {
        let digits = [
            Key::Num1,
            Key::Num2,
            Key::Num3,
            Key::Num4,
            Key::Num5,
            Key::Num6,
            Key::Num7,
            Key::Num8,
            Key::Num9,
        ];
        let (mut page, mut filter, mut refresh) = (None, false, false);
        ctx.input_mut(|i| {
            for (n, key) in digits.into_iter().enumerate() {
                if i.consume_key(Modifiers::COMMAND, key) {
                    page = Some(Page::ALL[n]);
                }
            }
            filter = i.consume_key(Modifiers::COMMAND, Key::F);
            refresh = i.consume_key(Modifiers::NONE, Key::F5);
        });
        if let Some(p) = page {
            self.page = p;
            self.viewing = None;
        }
        self.focus_filter |= filter;
        if refresh {
            self.refresh();
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, narrow: bool) {
        let p = pal(ui);
        let short = ui.ctx().content_rect().height() < 690.0;
        let item = if short { 30.0 } else { 34.0 };
        ui.spacing_mut().item_spacing = vec2(0.0, if short { 1.0 } else { 2.0 });
        let (brand, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        let mark = Rect::from_center_size(
            pos2(brand.left() + 20.0, brand.center().y),
            vec2(24.0, 24.0),
        );
        logo(ui, mark);
        if !narrow {
            ui.painter().text(
                pos2(mark.right() + 10.0, brand.center().y),
                Align2::LEFT_CENTER,
                "Rigscope",
                theme::semi(19.0),
                p.text,
            );
            let dark = ui.visuals().dark_mode;
            let (glyph, name, other) = if dark {
                (icon::SUN, "Switch to light mode", ThemeChoice::Light)
            } else {
                (icon::MOON, "Switch to dark mode", ThemeChoice::Dark)
            };
            let at = Rect::from_center_size(
                pos2(brand.right() - 16.0, brand.center().y),
                Vec2::splat(28.0),
            );
            if ui
                .place(at, |ui: &mut Ui| widgets::icon_button(ui, glyph, name))
                .clicked()
            {
                self.settings.theme = other;
                self.theme_override = None;
                self.apply_theme();
            }
        }
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let groups: [(&str, &[Page]); 3] = [
                    ("This PC", &Page::ALL[0..5]),
                    ("Tests", &Page::ALL[5..10]),
                    ("Fleet", &Page::ALL[10..13]),
                ];
                for (name, pages) in groups {
                    let (head, _) = ui.allocate_exact_size(
                        vec2(ui.available_width(), if short { 20.0 } else { 28.0 }),
                        Sense::hover(),
                    );
                    if narrow {
                        ui.painter().hline(
                            head.x_range().shrink(8.0),
                            head.center().y,
                            Stroke::new(1.0, p.line),
                        );
                    } else {
                        ui.painter().text(
                            head.left_bottom() + vec2(10.0, -3.0),
                            Align2::LEFT_BOTTOM,
                            name,
                            theme::semi(CAPTION),
                            p.muted,
                        );
                    }
                    for page in pages {
                        self.nav_item(ui, *page, narrow, item);
                    }
                }
                // The rest sits at the bottom.
                let used = item + 30.0 + 6.0;
                ui.add_space((ui.available_height() - used).max(6.0));
                self.nav_item(ui, Page::Settings, narrow, item);
                ui.add_space(4.0);
                let (chip, r) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
                let (glyph, text) = if self.elevated {
                    (icon::SHIELD_CHECK, "Administrator")
                } else {
                    (icon::USER, "Standard user")
                };
                r.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
                let color = if self.elevated { p.accent } else { p.muted };
                if narrow {
                    ui.painter().text(
                        chip.center(),
                        Align2::CENTER_CENTER,
                        glyph,
                        theme::body(16.0),
                        color,
                    );
                    r.on_hover_text(text);
                } else {
                    ui.painter().rect_stroke(
                        chip.shrink2(vec2(2.0, 0.0)),
                        13.0,
                        Stroke::new(1.0, p.line),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        chip.center(),
                        Align2::CENTER_CENTER,
                        format!("{glyph}  {text}"),
                        theme::body(CAPTION),
                        color,
                    );
                }
            });
    }

    fn nav_item(&mut self, ui: &mut Ui, page: Page, narrow: bool, height: f32) {
        let p = pal(ui);
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        // Another computer's inventory was opened from Audit and belongs to it.
        let selected = match self.page {
            Page::Hardware | Page::Software | Page::System if self.viewing.is_some() => {
                page == Page::Audit
            }
            current => page == current,
        };
        let unread = if page == Page::Alerts {
            self.alerts.unread
        } else {
            0
        };
        r.widget_info(|| {
            let name = match unread {
                0 => page.title().to_owned(),
                n => format!("{}, {n} new", page.title()),
            };
            WidgetInfo::selected(Role::Button, true, selected, name)
        });
        let hover = ui.ctx().animate_bool(r.id, r.hovered());
        let hue = decor::of_page(page);
        let dark = ui.visuals().dark_mode;
        if selected {
            let strength = if dark { 0.45 } else { 0.24 };
            let from = p.nav.lerp_to_gamma(hue.mid, strength);
            let to = p.nav.lerp_to_gamma(hue.mid, strength * 0.25);
            decor::gradient(ui.painter(), rect, 8.0, from, to, 0.0);
            let marker =
                Rect::from_min_size(pos2(rect.left(), rect.center().y - 10.0), vec2(4.0, 20.0));
            ui.painter().rect_filled(marker, 2.0, hue.ink(dark));
        } else if hover > 0.0 {
            ui.painter()
                .rect_filled(rect, 8.0, p.raised.gamma_multiply(hover * 0.8));
        }
        let x = if narrow {
            rect.center().x
        } else {
            rect.left() + 22.0
        };
        let tile = Rect::from_center_size(pos2(x, rect.center().y), Vec2::splat(height - 8.0));
        decor::tile(ui.painter(), tile, hue, page.icon());
        if !narrow {
            let font = if selected {
                theme::semi(15.0)
            } else {
                theme::body(15.0)
            };
            ui.painter().text(
                pos2(rect.left() + 44.0, rect.center().y),
                Align2::LEFT_CENTER,
                page.title(),
                font,
                p.text,
            );
        }
        if unread > 0 {
            // On the icon rail it sits on the icon's corner.
            let at = if narrow {
                pos2(rect.center().x + 10.0, rect.top() + 8.0)
            } else {
                pos2(rect.right() - 18.0, rect.center().y)
            };
            let count = if unread > 99 {
                "99+".to_owned()
            } else {
                unread.to_string()
            };
            let galley = ui
                .painter()
                .layout_no_wrap(count, theme::semi(11.0), p.on_accent);
            let pill = Rect::from_center_size(at, vec2((galley.size().x + 10.0).max(17.0), 17.0));
            ui.painter().rect_filled(pill, 8.5, p.accent);
            ui.painter()
                .galley(pill.center() - galley.size() / 2.0, galley, p.on_accent);
        }
        widgets::focus_ring(ui, &r, rect.shrink(1.0), 6);
        if r.clicked() {
            self.page = page;
            self.viewing = None;
        }
        if narrow {
            r.on_hover_text(page.title());
        }
    }

    /// Page title, one line of context, actions on the right, then the running-test strip.
    pub fn header(&mut self, ui: &mut Ui, context: &str, actions: impl FnOnce(&mut App, &mut Ui)) {
        let p = pal(ui);
        let title = self.page.title();
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 50.0),
            Layout::right_to_left(Align::Center),
            |ui| {
                actions(self, ui);
                if self.demo {
                    widgets::pill(ui, "Demo data");
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                    decor::tile(
                        ui.painter(),
                        rect,
                        decor::of_page(self.page),
                        self.page.icon(),
                    );
                    ui.add_space(4.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(
                            egui::Label::new(RichText::new(title).font(theme::semi(TITLE)))
                                .truncate(),
                        );
                        ui.add(egui::Label::new(RichText::new(context).color(p.muted)).truncate());
                    });
                });
            },
        );
        self.running_strip(ui);
        ui.add_space(12.0);
    }

    fn running_strip(&mut self, ui: &mut Ui) {
        let Some(heavy) = &self.heavy else { return };
        let p = pal(ui);
        let stopping = heavy.cancelled();
        let ran = heavy.started().elapsed();
        // What it is, the button, the page it belongs to, the time and the share done.
        let (name, action, page, (time, done)) = match heavy {
            Heavy::Bench(_) => {
                // The GPU page starts benchmarks too.
                // ponytail: the same GPU test run later from Benchmarks also leads to the GPU page.
                let page = if self.bench.queue == self.gpu.last {
                    Page::Gpu
                } else {
                    Page::Benchmarks
                };
                let name = benchmarks::progress(self);
                (name, "Cancel", page, (clock(ran), None))
            }
            Heavy::Stress(_) => {
                let run = self.stress.run.as_ref();
                let page = run.map_or(Page::Stability, |r| r.page);
                let timing = stress::timing(run.and_then(|r| r.planned), ran);
                (stress::progress(self), "Stop test", page, timing)
            }
            Heavy::Scan(_) => {
                let timing = drives::timing(self, ran);
                (drives::progress(self), "Cancel", Page::Drives, timing)
            }
        };
        ui.add_space(6.0);
        let strip = Frame::new()
            .fill(p.surface.lerp_to_gamma(p.accent, 0.10))
            .stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.55)))
            .corner_radius(8)
            .inner_margin(Margin {
                left: 12,
                right: 4,
                top: 3,
                bottom: 3,
            })
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 32.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        if stopping {
                            widgets::button_if(
                                ui,
                                Some("Waiting for the test to stop"),
                                Kind::Secondary,
                                "",
                                "Stopping",
                            );
                        } else if widgets::button(ui, Kind::Secondary, icon::STOP, action).clicked()
                        {
                            if ran < ASK_BEFORE_STOP {
                                self.cancel_heavy();
                            } else {
                                self.ask_stop = true;
                            }
                        }
                        ui.label(RichText::new(time).font(theme::mono(13.0)).color(p.muted));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            let rest = ui.max_rect();
                            ui.add(
                                egui::Label::new(
                                    RichText::new(icon::PULSE).size(16.0).color(p.accent),
                                )
                                .selectable(false),
                            );
                            ui.add(
                                egui::Label::new(RichText::new(name).font(theme::semi(14.5)))
                                    .selectable(false)
                                    .truncate(),
                            );
                            // Added last, so it is on top of the text and takes the click.
                            let id = ui.scope_id().with("open-test");
                            let open = ui.interact(rest, id, Sense::click());
                            let hint = format!("Open {}", page.title());
                            open.widget_info(|| WidgetInfo::labeled(Role::Link, true, &hint));
                            widgets::focus_ring(ui, &open, rest, 6);
                            let open = open
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(hint);
                            if open.clicked() {
                                self.page = page;
                                self.viewing = None;
                            }
                        });
                    },
                );
            });
        if let Some(done) = done {
            let frame = strip.response.rect;
            let track = Rect::from_min_max(
                pos2(frame.left() + 8.0, frame.bottom() - 3.0),
                pos2(frame.right() - 8.0, frame.bottom() - 1.0),
            );
            ui.painter()
                .rect_filled(track, 1.0, p.accent.gamma_multiply(0.25));
            let mut filled = track;
            filled.set_width(track.width() * done.clamp(0.0, 1.0));
            ui.painter().rect_filled(filled, 1.0, p.accent);
        }
    }

    /// Asks before a running test is ended, by closing the window or by the strip's button.
    fn close_dialog(&mut self, ctx: &egui::Context) {
        let closing = self.closing == Closing::Ask;
        if !closing && !self.ask_stop {
            return;
        }
        let Some(heavy) = &self.heavy else {
            self.ask_stop = false;
            if closing {
                self.closing = Closing::No;
            }
            return;
        };
        let (title, text, stop) = if closing {
            let text = "Closing stops the test. Its result is lost.".to_owned();
            ("A test is still running", text, "Stop and close")
        } else {
            let ran = span(heavy.started().elapsed());
            let text = format!("It has run for {ran}. A stopped test cannot be resumed.");
            ("Stop the test?", text, "Stop now")
        };
        let mut choice = None;
        let dismissed = widgets::modal(ctx, title, 380.0, |ui| {
            widgets::muted(ui, text);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if widgets::button(ui, Kind::Primary, "", "Keep running").clicked() {
                    choice = Some(false);
                }
                if widgets::button(ui, Kind::Danger, "", stop).clicked() {
                    choice = Some(true);
                }
            });
        });
        if choice == Some(true) {
            self.cancel_heavy();
            self.ask_stop = false;
            if closing {
                self.closing = Closing::Leaving(Instant::now());
            }
        } else if dismissed || choice == Some(false) {
            self.ask_stop = false;
            if closing {
                self.closing = Closing::No;
            }
        }
    }

    fn watch_close(&mut self, ctx: &egui::Context) {
        // A screenshot run closes itself, also after the shot of a running test.
        if self.shots.is_none()
            && ctx.input(|i| i.viewport().close_requested())
            && self.heavy.is_some()
            && self.closing != Closing::Now
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.closing == Closing::No {
                self.closing = Closing::Ask;
            }
        }
        if let Closing::Leaving(since) = self.closing {
            if self.heavy.is_none() || since.elapsed() > Duration::from_secs(3) {
                self.closing = Closing::Now;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        if self.shots.is_none() {
            self.toasts.retain(|t| {
                t.at.elapsed() < Duration::from_secs(if t.tone == Tone::Good { 5 } else { 12 })
            });
        }
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        let p = if ctx.theme() == egui::Theme::Dark {
            &theme::DARK
        } else {
            &theme::LIGHT
        };
        let mut closed = None;
        egui::Area::new(egui::Id::unique("toasts"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -16.0))
            .show(ctx, |ui| {
                for (i, t) in self.toasts.iter().enumerate().rev().take(4) {
                    widgets::popup_frame(p)
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(340.0);
                            ui.horizontal_top(|ui| {
                                ui.label(
                                    RichText::new(t.tone.icon())
                                        .size(18.0)
                                        .color(t.tone.color(p)),
                                );
                                ui.allocate_ui(vec2(270.0, 0.0), |ui| {
                                    ui.set_width(270.0);
                                    // Keep a number and its unit on one line.
                                    ui.add(
                                        egui::Label::new(t.text.replace(" %", "\u{a0}%")).wrap(),
                                    );
                                });
                                if widgets::icon_button(ui, icon::X, "Dismiss").clicked() {
                                    closed = Some(i);
                                }
                            });
                        });
                }
            });
        if let Some(i) = closed {
            self.toasts.remove(i);
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll();
        self.watch_close(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.show(ui);
        shots::step(self, ui.ctx());
    }

    /// Screenshots must not show hover states from wherever the pointer happens to be.
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        if self.shots.is_some() {
            input.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseMoved(_)
                )
            });
        }
    }

    fn persist_egui_memory(&self) -> bool {
        !self.demo && self.shots.is_none()
    }
}

/// The app mark: a scope screen with one trace.
pub fn logo(ui: &Ui, rect: Rect) {
    decor::gradient(
        ui.painter(),
        rect,
        6.0,
        decor::BLUE.mid,
        decor::VIOLET.deep,
        45.0,
    );
    let at = |x: f32, y: f32| {
        pos2(
            rect.left() + rect.width() * x,
            rect.top() + rect.height() * y,
        )
    };
    let trace = vec![
        at(0.14, 0.6),
        at(0.34, 0.6),
        at(0.45, 0.24),
        at(0.6, 0.78),
        at(0.7, 0.5),
        at(0.86, 0.5),
    ];
    ui.painter().line(trace, Stroke::new(1.8, Color32::WHITE));
}

pub fn field_of<'a>(section: Option<&'a Section>, name: &str) -> &'a str {
    section
        .and_then(|s| {
            s.rows
                .iter()
                .find(|r| r.first().is_some_and(|k| k == name))?
                .get(1)
        })
        .map_or("", String::as_str)
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// 0:42, 12:05, 1:02:09
pub fn clock(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// 45 s, 4 min, 1 h 05 min
pub fn span(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        _ => format!("{} h {:02} min", s / 3600, s / 60 % 60),
    }
}

/// Thousands separators and a fixed number of decimals.
pub fn thousands(v: f64, decimals: usize) -> String {
    let s = format!("{:.decimals$}", v.abs());
    let (int, frac) = s
        .split_once('.')
        .map_or((s.as_str(), None), |(a, b)| (a, Some(b)));
    let mut out = String::from(
        if v < 0.0 && s.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
            "-"
        } else {
            ""
        },
    );
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// About three significant figures.
pub fn number(v: f64) -> String {
    let a = v.abs();
    thousands(
        v,
        if a >= 100.0 {
            0
        } else if a >= 10.0 {
            1
        } else {
            2
        },
    )
}

pub fn reading(kind: ReadingKind, v: f64, fahrenheit: bool) -> String {
    match kind {
        ReadingKind::Temperature if fahrenheit => format!("{} °F", thousands(v * 1.8 + 32.0, 0)),
        ReadingKind::Voltage => format!("{v:.3} V"),
        ReadingKind::Power => format!("{} W", thousands(v, 1)),
        kind => format!("{} {}", thousands(v, 0), kind.unit()),
    }
}
