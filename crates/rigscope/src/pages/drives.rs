//! Read-only surface scan of a drive or a file, shown as a block map.
use crate::app::{self, App, Heavy};
use crate::charts::{self, Chart, Series};
use crate::demo;
use crate::jobs::Job;
use crate::pages::{benchmarks, stress};
use crate::theme::{self, pal, CAPTION};
use crate::widgets::{self, Kind, Tone};
use eframe::egui::{self, pos2, vec2, Rect, RichText, Role, Sense, Stroke, Ui, WidgetInfo};
use egui_phosphor::regular as icon;
use rig_bench::ScanProgress;
use rig_core::Reading;
use rig_report::Load;
use std::path::PathBuf;
use std::time::Duration;

/// Cells in the block map.
pub const CELLS: usize = 2000;
/// A block read at less than this share of the average speed counts as slow.
const SLOW: f64 = 0.5;

pub enum Msg {
    Progress(ScanProgress),
    Done(Result<ScanProgress, String>),
}

#[derive(Clone, Copy, PartialEq, PartialOrd, Debug)]
pub enum Block {
    Todo,
    Read,
    Slow,
    Bad,
}

pub struct Scan {
    pub path: PathBuf,
    pub progress: ScanProgress,
    pub cells: Vec<Block>,
    /// (seconds since the start, MiB/s), about one a second.
    pub speed: Vec<(f64, f64)>,
    speed_sum: f64,
    speed_count: u32,
    pub elapsed: Duration,
    pub finished: Option<Result<(), String>>,
    /// The reading that stopped the scan.
    pub too_hot: Option<String>,
}

/// The map cell that holds `offset`.
pub fn cell_of(offset: u64, total: u64) -> usize {
    ((u128::from(offset) * CELLS as u128 / u128::from(total.max(1))) as usize).min(CELLS - 1)
}

impl Scan {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            progress: ScanProgress::default(),
            cells: vec![Block::Todo; CELLS],
            speed: Vec::new(),
            speed_sum: 0.0,
            speed_count: 0,
            elapsed: Duration::ZERO,
            finished: None,
            too_hot: None,
        }
    }

    pub fn update(&mut self, p: ScanProgress, elapsed: Duration) {
        let total = p.total_bytes;
        if p.done_bytes > self.progress.done_bytes {
            let average = self.speed_sum / f64::from(self.speed_count.max(1));
            let slow = self.speed_count >= 3 && p.mib_per_s < average * SLOW;
            let kind = if slow { Block::Slow } else { Block::Read };
            for i in cell_of(self.progress.done_bytes, total)
                ..=cell_of(p.done_bytes.saturating_sub(1), total)
            {
                if self.cells[i] < kind {
                    self.cells[i] = kind;
                }
            }
            self.speed_sum += p.mib_per_s;
            self.speed_count += 1;
        }
        for offset in p.bad_offsets.iter().skip(self.progress.bad_offsets.len()) {
            self.cells[cell_of(*offset, total)] = Block::Bad;
        }
        let t = elapsed.as_secs_f64();
        if self.speed.last().is_none_or(|l| t - l.0 >= 1.0) && p.mib_per_s > 0.0 {
            self.speed.push((t, p.mib_per_s));
            if self.speed.len() > 1200 {
                let mut keep = false;
                self.speed.retain(|_| {
                    keep = !keep;
                    keep
                });
            }
        }
        self.elapsed = elapsed;
        self.progress = p;
    }

    /// Time still needed at the speed of the last 60 samples, about a minute. None when the scan
    /// is over or there is not enough to go by yet.
    pub fn left(&self) -> Option<Duration> {
        let recent = &self.speed[self.speed.len().saturating_sub(60)..];
        if self.finished.is_some() || recent.len() < 5 {
            return None;
        }
        let mib_per_s = recent.iter().map(|s| s.1).sum::<f64>() / recent.len() as f64;
        let bytes = self.progress.total_bytes - self.progress.done_bytes;
        Duration::try_from_secs_f64(bytes as f64 / (mib_per_s * 1_048_576.0)).ok()
    }

    fn fraction(&self) -> f64 {
        self.progress.done_bytes as f64 / self.progress.total_bytes.max(1) as f64
    }
}

/// Time in the running strip and the share done.
pub fn timing(app: &App, ran: Duration) -> (String, Option<f32>) {
    let mut time = app::clock(ran);
    let Some(scan) = &app.drives.scan else {
        return (time, None);
    };
    if let Some(left) = scan.left() {
        time = format!("{time}, about {} left", app::span(left));
    }
    (time, Some(scan.fraction() as f32))
}

/// Text of the running strip: which drive or file is being read.
pub fn progress(app: &App) -> String {
    let Some(scan) = &app.drives.scan else {
        return "Drive scan".to_owned();
    };
    let drive = benchmarks::drives(app)
        .into_iter()
        .find(|d| d.1 == scan.path)
        .map(|d| d.0);
    let name = drive.unwrap_or_else(|| {
        let file = scan.path.file_name().unwrap_or(scan.path.as_os_str());
        file.to_string_lossy().into_owned()
    });
    format!("Scanning {name}")
}

pub struct State {
    /// Index into the drive list, then the chosen file.
    pub target: usize,
    pub file: Option<PathBuf>,
    /// The "Stop at" field, in °C.
    pub max_temp: f64,
    pub scan: Option<Scan>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            target: 0,
            file: None,
            max_temp: 80.0,
            scan: None,
        }
    }
}

/// Stops a running scan when a drive reaches the temperature limit.
pub fn sample(app: &mut App, readings: &[Reading]) {
    if !matches!(app.heavy, Some(Heavy::Scan(_))) {
        return;
    }
    let Some(scan) = &mut app.drives.scan else {
        return;
    };
    let Some(r) = rig_report::drive_too_hot(readings, app.drives.max_temp) else {
        return;
    };
    let now = app::reading(r.kind, r.value, app.settings.fahrenheit);
    scan.too_hot.get_or_insert(format!("{now} ({})", r.label));
    app.cancel_heavy();
}

fn start(app: &mut App, path: PathBuf) {
    if app.heavy.is_some() {
        return;
    }
    app.drives.scan = Some(Scan::new(path.clone()));
    let demo = app.demo;
    app.heavy = Some(Heavy::Scan(Job::spawn(&app.ctx, move |send, cancel| {
        if demo {
            return demo::scan(send, cancel);
        }
        let result =
            rig_bench::surface_scan(&path, cancel, &mut |p| send(Msg::Progress(p.clone())));
        send(Msg::Done(result));
    })));
}

pub fn message(app: &mut App, msg: Msg) {
    let elapsed = match &app.heavy {
        Some(Heavy::Scan(j)) => j.started.elapsed(),
        // The job is out of `heavy` while its messages are handled.
        _ => app
            .drives
            .scan
            .as_ref()
            .map_or(Duration::ZERO, |s| s.elapsed + Duration::from_millis(100)),
    };
    let Some(scan) = &mut app.drives.scan else {
        return;
    };
    match msg {
        Msg::Progress(p) => scan.update(p, elapsed),
        Msg::Done(Ok(p)) => {
            scan.update(p, elapsed);
            scan.finished = Some(Ok(()));
        }
        Msg::Done(Err(e)) => scan.finished = Some(Err(e)),
    }
}

pub fn finished(app: &mut App, crashed: bool) {
    let Some(scan) = &mut app.drives.scan else {
        return;
    };
    if crashed {
        scan.finished = Some(Err(
            "The scan stopped unexpectedly. Details are in crash.log.".into(),
        ));
    }
    scan.finished.get_or_insert(Ok(()));
}

/// Decimal units, as drives are sold.
pub fn size(bytes: u64) -> String {
    let b = bytes as f64;
    let (v, unit) = match bytes {
        1_000_000_000_000.. => (b / 1e12, "TB"),
        1_000_000_000.. => (b / 1e9, "GB"),
        _ => (b / 1e6, "MB"),
    };
    format!("{} {unit}", app::number(v))
}

fn target(app: &mut App, ui: &mut Ui) {
    let drives = benchmarks::drives(app);
    let mut names: Vec<String> = drives
        .iter()
        .map(|(n, p)| format!("{n} ({})", p.display()))
        .collect();
    if let Some(f) = &app.drives.file {
        names.push(format!("File: {}", f.display()));
    }
    app.drives.target = app.drives.target.min(names.len().saturating_sub(1));
    let chosen = drives
        .get(app.drives.target)
        .map(|d| d.1.clone())
        .or_else(|| app.drives.file.clone());
    let is_drive = app.drives.target < drives.len();
    let busy = app.heavy.is_some();
    widgets::card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if !names.is_empty() {
                let width = (ui.available_width() - 290.0).clamp(220.0, 460.0);
                widgets::select(
                    ui,
                    "scan-target",
                    "Drive or file",
                    &mut app.drives.target,
                    &names,
                    width,
                );
            }
            if widgets::button(ui, Kind::Secondary, icon::FILE, "Choose file").clicked() {
                app.background(|| {
                    let file = rfd::FileDialog::new()
                        .set_title("File to read")
                        .pick_file()?;
                    Some(Box::new(move |app: &mut App| {
                        app.drives.file = Some(file);
                        app.drives.target = usize::MAX;
                    }) as app::Action)
                });
            }
            let blocked = if busy {
                Some("Another test is running. Wait for it or cancel it.")
            } else if chosen.is_none() {
                Some("Choose a drive or a file")
            } else if is_drive && !app.elevated && !app.demo {
                Some("Reading a raw drive needs administrator rights")
            } else {
                None
            };
            if widgets::button_if(ui, blocked, Kind::Primary, icon::PLAY, "Start scan").clicked() {
                if let Some(path) = chosen.clone() {
                    start(app, path);
                }
            }
        });
        limit_field(app, ui);
        if is_drive && !app.elevated && !app.demo {
            let path = chosen
                .as_ref()
                .map_or_else(String::new, |p| p.display().to_string());
            let command = format!("sudo rigscope-cli scan {path}");
            app.admin_offer(
                ui,
                "Reading a raw drive needs administrator rights.",
                &command,
            );
        }
    });
}

/// The temperature limit, or why there is none.
fn limit_field(app: &mut App, ui: &mut Ui) {
    let readings = &app.feed.latest;
    ui.horizontal_wrapped(|ui| {
        if !readings.iter().any(|r| r.id.starts_with("disk/temp/")) {
            widgets::badge(ui, Tone::Warn, "No temperature limit");
            widgets::caption(ui, "No drive temperature sensor.");
            return;
        }
        let drive = Load {
            disk: true,
            ..Load::default()
        };
        stress::temperature_limit(
            ui,
            "scan-max-temp",
            &mut app.drives.max_temp,
            drive,
            readings,
            app.settings.fahrenheit,
        );
    });
}

fn map(ui: &mut Ui, scan: &Scan) {
    let p = pal(ui);
    let count = |b: Block| scan.cells.iter().filter(|c| **c == b).count();
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "Block map");
        let each = scan.progress.total_bytes / CELLS as u64;
        widgets::caption(
            ui,
            format!("One square is about {}.", size(each.max(1_000_000))),
        );
        let width = ui.available_width();
        let step = 11.0;
        let columns = ((width / step) as usize).max(10);
        let lines = CELLS.div_ceil(columns);
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, lines as f32 * step), Sense::hover());
        response.widget_info(|| {
            WidgetInfo::labeled(
                Role::Image,
                true,
                format!(
                    "Block map: {} read, {} slow, {} unreadable of {CELLS}",
                    count(Block::Read),
                    count(Block::Slow),
                    count(Block::Bad)
                ),
            )
        });
        let left = rect.left() + (width - columns as f32 * step) / 2.0;
        for (i, block) in scan.cells.iter().enumerate() {
            let at = pos2(
                left + (i % columns) as f32 * step,
                rect.top() + (i / columns) as f32 * step,
            );
            square(ui, Rect::from_min_size(at, vec2(9.0, 9.0)), *block);
        }
        if let Some(at) = response.hover_pos() {
            let column = ((at.x - left) / step) as usize;
            let i = ((at.y - rect.top()) / step) as usize * columns + column;
            if column < columns && i < CELLS {
                let word = ["not read yet", "read", "slow", "unreadable"][scan.cells[i] as usize];
                response.on_hover_text_at_pointer(format!("At {}: {word}", size(i as u64 * each)));
            }
        }
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (block, name) in [
                (Block::Read, "Read"),
                (Block::Slow, "Slow"),
                (Block::Bad, "Unreadable"),
                (Block::Todo, "Not read yet"),
            ] {
                let (dot, _) = ui.allocate_exact_size(vec2(11.0, 14.0), Sense::hover());
                square(
                    ui,
                    Rect::from_center_size(dot.center(), vec2(10.0, 10.0)),
                    block,
                );
                ui.label(
                    RichText::new(format!(
                        "{name}  {}",
                        app::thousands(count(block) as f64, 0)
                    ))
                    .size(CAPTION)
                    .color(p.muted),
                );
                ui.add_space(12.0);
            }
        });
    });
}

/// Shape as well as colour: slow squares have a notch, unreadable ones a cross.
fn square(ui: &Ui, r: Rect, block: Block) {
    let p = pal(ui);
    let fill = match block {
        Block::Todo => p.raised,
        Block::Read => p.good.gamma_multiply(0.75),
        Block::Slow => p.warn,
        Block::Bad => p.bad,
    };
    ui.painter().rect_filled(r, 2.0, fill);
    if block == Block::Slow {
        ui.painter().rect_filled(
            Rect::from_min_max(r.center_top(), r.right_center()),
            0.0,
            p.surface,
        );
    }
    if block == Block::Bad {
        let cross = Stroke::new(1.5, p.surface);
        let s = r.shrink(2.0);
        ui.painter()
            .line_segment([s.left_top(), s.right_bottom()], cross);
        ui.painter()
            .line_segment([s.right_top(), s.left_bottom()], cross);
    }
}

fn result(app: &mut App, ui: &mut Ui) {
    let Some(scan) = &app.drives.scan else {
        widgets::empty(ui, icon::HARD_DRIVE, "Pick a drive or a file and start a scan to see which blocks read slowly or not at all.", None);
        return;
    };
    let p = pal(ui);
    let pr = &scan.progress;
    let fraction = scan.fraction();
    let bad = pr.bad_offsets.len();
    // Said on its own, so that bad blocks do not hide why the scan stopped.
    let hot = scan
        .too_hot
        .as_ref()
        .filter(|_| scan.finished.is_some() && pr.done_bytes < pr.total_bytes);
    if let Some(why) = hot {
        let at = fraction * 100.0;
        let text = format!("Stopped at {at:.0} % by the temperature limit: {why}");
        widgets::banner(ui, Tone::Warn, &text);
    }
    match &scan.finished {
        Some(Err(e)) => widgets::banner(ui, Tone::Bad, &format!("Scan failed: {e}")),
        Some(Ok(())) if bad > 0 => widgets::banner(
            ui,
            Tone::Bad,
            &format!(
                "{} blocks could not be read. Back up this drive now.",
                app::thousands(bad as f64, 0)
            ),
        ),
        Some(Ok(())) if pr.done_bytes < pr.total_bytes && hot.is_none() => {
            widgets::banner(
                ui,
                Tone::Neutral,
                &format!(
                    "Stopped at {:.0} %, no unreadable blocks so far",
                    fraction * 100.0
                ),
            );
        }
        Some(Ok(())) if hot.is_none() => {
            widgets::banner(ui, Tone::Good, "Every block was read.");
        }
        Some(Ok(())) => {}
        None => {}
    }
    widgets::card(ui, |ui| {
        ui.add(
            egui::Label::new(
                RichText::new(scan.path.display().to_string()).font(theme::mono(13.0)),
            )
            .truncate(),
        );
        widgets::progress(
            ui,
            fraction as f32,
            Tone::Info,
            "Scanned",
            ui.available_width(),
        );
        ui.horizontal_wrapped(|ui| {
            let speed = format!("{} MiB/s", app::number(pr.mib_per_s));
            let mut text = format!(
                "{:.0} %  ·  {} of {}  ·  {speed}  ·  {} unreadable  ·  {}",
                fraction * 100.0,
                size(pr.done_bytes),
                size(pr.total_bytes),
                app::thousands(bad as f64, 0),
                app::span(scan.elapsed).replace(' ', "\u{a0}")
            );
            if let Some(left) = scan.left() {
                let left = format!("about {} left", app::span(left)).replace(' ', "\u{a0}");
                text = format!("{text}  ·  {left}");
            }
            ui.label(RichText::new(text).font(theme::mono(13.0)).color(p.muted));
        });
    });
    map(ui, scan);
    widgets::card(ui, |ui| {
        ui.label(RichText::new("Read speed, MiB/s").font(theme::semi(14.0)));
        let now = scan.speed.last().map_or(0.0, |s| s.0);
        let data = [Series {
            name: "Speed".into(),
            color: p.series[0],
            points: scan.speed.iter().map(|s| (now - s.0, s.1)).collect(),
        }];
        let chart = Chart {
            height: 130.0,
            window: now.max(60.0),
            unit: "MiB/s",
            range: None,
            limit: None,
            name: "Read speed",
        };
        charts::line_chart(ui, &chart, &data);
    });
    if bad > 0 {
        widgets::card(ui, |ui| {
            widgets::row(ui, |ui| {
                widgets::section_title(ui, "Unreadable blocks");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button(ui, Kind::Secondary, icon::COPY, "Copy offsets").clicked() {
                        let all: Vec<String> = pr.bad_offsets.iter().map(u64::to_string).collect();
                        ui.ctx().copy_text(all.join("\n"));
                    }
                });
            });
            egui::ScrollArea::vertical()
                .id_salt("bad")
                .max_height(220.0)
                .show_rows(ui, 20.0, bad, |ui, rows| {
                    for offset in &pr.bad_offsets[rows] {
                        let line = format!(
                            "byte {}   at {}",
                            app::thousands(*offset as f64, 0),
                            size(*offset)
                        );
                        ui.add(
                            egui::Label::new(RichText::new(line).font(theme::mono(13.0)))
                                .selectable(true),
                        );
                    }
                });
        });
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    app.header(ui, "Read only: nothing is written to the drive", |_, _| {});
    ui.spacing_mut().item_spacing.y = 10.0;
    target(app, ui);
    widgets::page_scroll(ui, "drives", |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        result(app, ui);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_index_stays_in_range() {
        assert_eq!(cell_of(0, 8_000), 0);
        assert_eq!(cell_of(4_000, 8_000), 1000);
        assert_eq!(cell_of(8_000, 8_000), CELLS - 1);
        assert_eq!(cell_of(u64::MAX - 1, u64::MAX), CELLS - 1);
        assert_eq!(cell_of(5, 0), CELLS - 1);
    }

    #[test]
    fn time_left_comes_from_the_bytes_left_and_the_recent_speed() {
        let mut s = Scan::new("x".into());
        let step = |done: u64| ScanProgress {
            done_bytes: done << 20,
            total_bytes: 1000 << 20,
            mib_per_s: 2.0,
            bad_offsets: vec![],
        };
        for i in 1..=4 {
            s.update(step(i * 2), Duration::from_secs(i));
        }
        assert_eq!(s.left(), None, "too soon to say");
        s.update(step(10), Duration::from_secs(5));
        assert_eq!(s.left(), Some(Duration::from_secs(495)));
        s.finished = Some(Ok(()));
        assert_eq!(s.left(), None);
    }

    #[test]
    fn marks_read_slow_and_bad() {
        let mut s = Scan::new("x".into());
        let p = |done: u64, mib: f64, bad: Vec<u64>| ScanProgress {
            done_bytes: done,
            total_bytes: 2000,
            mib_per_s: mib,
            bad_offsets: bad,
        };
        for i in 1..=4 {
            s.update(p(i * 100, 100.0, vec![]), Duration::from_secs(i));
        }
        s.update(p(500, 10.0, vec![450]), Duration::from_secs(5));
        assert_eq!(
            (s.cells[0], s.cells[420], s.cells[450], s.cells[500]),
            (Block::Read, Block::Slow, Block::Bad, Block::Todo)
        );
    }
}
