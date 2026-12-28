//! The one data table: filtered, sortable, resizable, virtual rows, copy and CSV.
use crate::theme::{self, pal, TABLE};
use crate::widgets;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, vec2, Align, Color32, Layout, RichText, Role, Sense, Ui, WidgetInfo};
use egui_extras::{Column, TableBuilder};
use egui_phosphor::regular as icon;
use rig_core::Section;
use std::cmp::Ordering;
use std::ops::Range;

pub const NEEDS_ADMIN: &str = "Needs administrator";
/// A column with this name marks what it lists as a warning.
pub const PROBLEMS: &str = "Problems";
const ROW: f32 = 30.0;

#[derive(Default)]
pub struct State {
    /// Column and descending.
    pub sort: Option<(usize, bool)>,
    /// Index into the section's rows.
    pub selected: Option<usize>,
    menu_column: usize,
}

/// A number with an optional unit, scaled so "900 GB" sorts below "1 TB".
fn quantity(s: &str) -> Option<f64> {
    let s = s.trim();
    let end = s
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',' | '-')))
        .unwrap_or(s.len());
    let (number, unit) = s.split_at(end);
    let v: f64 = number.replace(',', "").parse().ok()?;
    if unit.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let scale = match unit.trim() {
        "KB" => 1e3,
        "KiB" => 1024.0,
        "MB" => 1e6,
        "MiB" => 1_048_576.0,
        "GB" => 1e9,
        "GiB" => 1_073_741_824.0,
        "TB" => 1e12,
        "TiB" => 1_099_511_627_776.0,
        _ => 1.0,
    };
    Some(v * scale)
}

/// Text compare in which digit runs count as numbers: "disk 9" before "disk 10".
fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let (Some(&x), Some(&y)) = (a.peek(), b.peek()) else {
            return a.peek().is_some().cmp(&b.peek().is_some());
        };
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let run = |it: &mut std::iter::Peekable<std::str::Chars>| {
                let mut s = String::new();
                while let Some(c) = it.next_if(char::is_ascii_digit) {
                    s.push(c);
                }
                s.trim_start_matches('0').to_owned()
            };
            let (m, n) = (run(&mut a), run(&mut b));
            m.len().cmp(&n.len()).then(m.cmp(&n))
        } else {
            a.next();
            b.next();
            x.to_lowercase().cmp(y.to_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

pub fn compare(a: &str, b: &str) -> Ordering {
    match (quantity(a), quantity(b)) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        _ => natural(a, b),
    }
}

fn cell(row: &[String], c: usize) -> &str {
    row.get(c).map_or("", String::as_str)
}

pub fn matches(row: &[String], filter: &str) -> bool {
    filter.is_empty() || {
        let f = filter.to_lowercase();
        row.iter().any(|c| c.to_lowercase().contains(&f))
    }
}

/// Row indexes after filtering and sorting. Empty cells always go last.
pub fn order(section: &Section, filter: &str, sort: Option<(usize, bool)>) -> Vec<usize> {
    // ponytail: recomputed each repaint; cache by (section, filter, sort) if lists pass ~10k rows.
    let mut rows: Vec<usize> = (0..section.rows.len())
        .filter(|i| matches(&section.rows[*i], filter))
        .collect();
    if let Some((c, descending)) = sort {
        rows.sort_by(|a, b| {
            let (a, b) = (cell(&section.rows[*a], c), cell(&section.rows[*b], c));
            match (a.is_empty(), b.is_empty()) {
                (false, false) if descending => compare(b, a),
                (false, false) => compare(a, b),
                (x, y) => x.cmp(&y),
            }
        });
    }
    rows
}

/// The shown rows as a spreadsheet grid.
pub fn csv(section: &Section, rows: &[usize]) -> String {
    let line =
        |cells: &[String]| rig_report::csv_line((0..section.columns.len()).map(|c| cell(cells, c)));
    std::iter::once(format!("\u{feff}{}", line(&section.columns)))
        .chain(rows.iter().map(|i| line(&section.rows[*i])))
        .collect()
}

/// The largest cap between `low` and `high` that still fits; `low` must.
fn largest(mut low: f32, mut high: f32, fits: impl Fn(f32) -> bool) -> f32 {
    for _ in 0..20 {
        let mid = (low + high) / 2.0;
        if fits(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    low
}

/// Column widths that fit `room`, and whether they needed a horizontal scroll bar. The first
/// column, which names the row, and the longest one (a name, a message) are cut last.
fn fit(natural: &[f32], room: f32) -> (Vec<f32>, bool) {
    let longest = (0..natural.len()).max_by(|&a, &b| natural[a].total_cmp(&natural[b]));
    // `kept` caps those two, `rest` every other column.
    let with = |kept: f32, rest: f32| -> Vec<f32> {
        let cap = |c: usize| {
            if c == 0 || Some(c) == longest {
                kept
            } else {
                rest
            }
        };
        natural
            .iter()
            .enumerate()
            .map(|(c, w)| w.min(cap(c)))
            .collect()
    };
    let fits = |kept: f32, rest: f32| with(kept, rest).iter().sum::<f32>() <= room;
    if fits(f32::MAX, 420.0) {
        return (with(f32::MAX, 420.0), false);
    }
    // A long column that is not the name (a message, a command) takes the cut alone,
    // while that still leaves it room to be read.
    if let Some(long) = longest.filter(|&c| c != 0) {
        let mut widths: Vec<f32> = natural.iter().map(|w| w.min(420.0)).collect();
        widths[long] = 0.0;
        let left = room - widths.iter().sum::<f32>();
        if left >= 220.0 {
            widths[long] = left;
            return (widths, false);
        }
    }
    // Many columns scroll sooner than they cut their dates and names short.
    let (lo, least) = if natural.len() > 4 {
        (150.0, 150.0)
    } else {
        (80.0, 96.0)
    };
    if !fits(least, lo) {
        return (with((room * 0.7).clamp(220.0, 420.0), 220.0), true);
    }
    // The others give way first. Then the two share, so a short one (a time) stays whole.
    if fits(f32::MAX, lo) {
        let rest = largest(lo, 420.0, |cap| fits(f32::MAX, cap));
        return (with(f32::MAX, rest), false);
    }
    let widest = natural.iter().copied().fold(least, f32::max);
    let kept = largest(least, widest, |cap| fits(cap, lo));
    (with(kept, lo), false)
}

/// The characters of `text` that the filter matched.
fn hit(text: &str, filter: &str) -> Option<Range<usize>> {
    if filter.is_empty() {
        return None;
    }
    let filter = filter.to_lowercase();
    // Lower case can be longer, so remember which character each byte came from.
    let (mut lower, mut from) = (String::new(), Vec::new());
    for (i, c) in text.chars().enumerate() {
        lower.extend(c.to_lowercase());
        from.resize(lower.len(), i);
    }
    let at = lower.find(&filter)?;
    Some(from[at]..from[at + filter.len() - 1] + 1)
}

/// The first character to draw of a cut cell, so that the match can be read. `x[i]` is where
/// character `i` starts and the last entry is the full width; `dots` is the width of "…".
fn window(x: &[f32], hit: Range<usize>, room: f32, dots: f32) -> usize {
    let width = x[x.len() - 1];
    if width <= room || x[hit.end] <= room - dots {
        return 0;
    }
    // A little of what comes before, all of the match, and no further than the end needs.
    let left = (x[hit.start] - room * 0.25)
        .max(x[hit.end] - (room - 2.0 * dots))
        .min(x[hit.start])
        .min(width - (room - dots));
    // Right-to-left text does not run in character order: never start past the match.
    x.iter()
        .position(|&at| at >= left)
        .unwrap_or(0)
        .min(hit.start)
}

fn header_cell(ui: &mut Ui, name: &str, c: usize, sort: &mut Option<(usize, bool)>) {
    let p = pal(ui);
    let rect = ui.max_rect();
    let r = ui.interact(rect, ui.scope_id().with(("sort", c)), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Sort by {name}")));
    let active = sort.filter(|s| s.0 == c);
    let color = if active.is_some() || r.hovered() {
        p.text
    } else {
        p.muted
    };
    let arrow = active.map(|s| {
        if s.1 {
            icon::CARET_DOWN
        } else {
            icon::CARET_UP
        }
    });
    let room = rect.width() - if arrow.is_some() { 16.0 } else { 0.0 };
    let galley = widgets::elided(ui, name, theme::semi(13.0), color, room);
    let width = galley.size().x;
    ui.painter().galley(
        egui::pos2(rect.left(), rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    if let Some(a) = arrow {
        ui.painter().text(
            egui::pos2(rect.left() + width + 4.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            a,
            theme::body(12.0),
            p.accent,
        );
    }
    widgets::focus_ring(ui, &r, rect, 4);
    if r.clicked() {
        *sort = match active {
            Some((_, false)) => Some((c, true)),
            Some((_, true)) => None,
            None => Some((c, false)),
        };
    }
}

/// One table cell: an icon where the state needs one, and the filter's match marked.
fn value(ui: &mut Ui, text: &str, filter: &str, warn: bool) -> egui::Response {
    let p = pal(ui);
    let (glyph, color) = if text == NEEDS_ADMIN {
        (icon::LOCK, p.muted)
    } else if warn && !text.is_empty() {
        (icon::WARNING, p.warn)
    } else {
        ("", Color32::PLACEHOLDER)
    };
    let font = theme::body(TABLE);
    let mut job = LayoutJob::default();
    let mut add = |part: &str, background: Color32| {
        let format = TextFormat {
            font_id: font.clone(),
            color,
            background,
            valign: Align::Center,
            ..Default::default()
        };
        job.append(part, 0.0, format);
    };
    if !glyph.is_empty() {
        add(&format!("{glyph} "), Color32::TRANSPARENT);
    }
    let mut start = 0;
    if let Some(found) = hit(text, filter) {
        let layout = |s: &str| {
            ui.painter()
                .layout_no_wrap(s.to_owned(), font.clone(), color)
        };
        let chars: Vec<char> = text.chars().collect();
        let whole = layout(text);
        let mut x: Vec<f32> = whole
            .rows
            .first()
            .map_or_else(Vec::new, |row| row.glyphs.iter().map(|g| g.pos.x).collect());
        x.push(whole.size().x);
        if x.len() == chars.len() + 1 {
            let used = if glyph.is_empty() { 0.0 } else { 18.0 };
            let room = ui.available_width() - used;
            start = window(&x, found.clone(), room, layout("…").size().x);
        }
        let part = |r: Range<usize>| chars[r].iter().collect::<String>();
        if start > 0 {
            add("…", Color32::TRANSPARENT);
        }
        add(&part(start..found.start), Color32::TRANSPARENT);
        add(&part(found.clone()), p.accent.gamma_multiply(0.35));
        add(&part(found.end..chars.len()), Color32::TRANSPARENT);
    } else {
        add(text, Color32::TRANSPARENT);
    }
    // egui's own hover text shows what was drawn, which lacks the start of a windowed cell.
    let label = egui::Label::new(job)
        .truncate()
        .sense(Sense::click())
        .show_tooltip_when_elided(start == 0);
    let response = ui.add(label);
    if start == 0 {
        return response;
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    response.on_hover_text(text)
}

/// Draws the table into the remaining space. Returns the index of a clicked row.
pub fn show(
    ui: &mut Ui,
    salt: &str,
    section: &Section,
    filter: &str,
    state: &mut State,
) -> Option<usize> {
    let p = pal(ui);
    let rows = order(section, filter, state.sort);
    let mut clicked = None;
    widgets::card_frame(p)
        .inner_margin(egui::Margin::symmetric(4, 4))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let n = section.columns.len().max(1);
            let measure = |ui: &Ui, text: &str, semi: bool| {
                let font = if semi {
                    theme::semi(13.0)
                } else {
                    theme::body(TABLE)
                };
                ui.painter()
                    .layout_no_wrap(text.to_owned(), font, p.text)
                    .size()
                    .x
                    .ceil()
            };
            let problems = section.columns.iter().position(|c| c == PROBLEMS);
            let natural: Vec<f32> = (0..n)
                .map(|c| {
                    let head = section
                        .columns
                        .get(c)
                        .map_or(0.0, |t| measure(ui, t, true) + 18.0);
                    let glyph = |t: &str| {
                        let warns = problems == Some(c) && !t.is_empty();
                        if warns || t == NEEDS_ADMIN {
                            18.0
                        } else {
                            0.0
                        }
                    };
                    // The longest name counts wherever it is in the list.
                    let longest = (c == 0)
                        .then(|| section.rows.iter().max_by_key(|r| cell(r, 0).len()))
                        .flatten();
                    section
                        .rows
                        .iter()
                        .take(100)
                        .chain(longest)
                        .map(|r| measure(ui, cell(r, c), false) + glyph(cell(r, c)) + 2.0)
                        .fold(head.max(40.0), f32::max)
                })
                .collect();
            // Each column has 8 px of margin on both sides.
            let room =
                ui.available_width() - 17.0 * n as f32 - ui.spacing().scroll.allocated_width();
            let (widths, overflow) = fit(&natural, room);
            let mut table = |ui: &mut Ui| {
                let height = ui.available_height();
                let mut t = TableBuilder::new(ui)
                    .id_salt((salt, (room / 40.0) as i32))
                    .sense(Sense::click())
                    .cell_layout(Layout::left_to_right(Align::Center))
                    .auto_shrink(false)
                    .min_scrolled_height(0.0)
                    .max_scroll_height(height);
                for (c, w) in widths.iter().enumerate() {
                    t = t.column(if c + 1 == n && !overflow {
                        Column::remainder().at_least(w.min(120.0)).clip(true)
                    } else {
                        Column::initial(*w)
                            .at_least(40.0)
                            .clip(true)
                            .resizable(true)
                    });
                }
                t.header(ROW, |mut h| {
                    for (c, name) in section.columns.iter().enumerate() {
                        h.col(|ui| header_cell(ui, name, c, &mut state.sort));
                    }
                })
                .body(|body| {
                    body.rows(ROW, rows.len(), |mut row| {
                        let i = rows[row.index()];
                        let data = &section.rows[i];
                        row.set_selected(state.selected == Some(i));
                        let mut pressed = false;
                        for c in 0..n {
                            let (_, cell_response) = row.col(|ui| {
                                let warn = problems == Some(c);
                                let label = value(ui, cell(data, c), filter, warn);
                                pressed |= label.clicked();
                                if label.secondary_clicked() {
                                    state.menu_column = c;
                                }
                            });
                            if cell_response.secondary_clicked() {
                                state.menu_column = c;
                            }
                        }
                        let response = row.response();
                        if response.clicked() || pressed {
                            state.selected = Some(i);
                            clicked = Some(i);
                        }
                        egui::Popup::context_menu(&response)
                            .frame(widgets::popup_frame(p))
                            .show(|ui| {
                                ui.set_width(150.0);
                                if widgets::menu_item(ui, "Copy cell", false).clicked() {
                                    ui.ctx().copy_text(cell(data, state.menu_column).to_owned());
                                }
                                if widgets::menu_item(ui, "Copy row", false).clicked() {
                                    ui.ctx().copy_text(data.join("\t"));
                                }
                            });
                    });
                });
            };
            if overflow {
                egui::ScrollArea::horizontal().show(ui, table);
            } else {
                table(ui);
            }
            if rows.is_empty() {
                let text = if section.rows.is_empty() {
                    "Nothing to list."
                } else {
                    "No rows match the filter."
                };
                ui.put(
                    egui::Rect::from_min_size(
                        ui.min_rect().min + vec2(12.0, 40.0),
                        vec2(260.0, 24.0),
                    ),
                    egui::Label::new(RichText::new(text).color(p.muted)),
                );
            }
        });
    clicked
}

/// Two-column `Field, Value` sections read better as a list.
pub fn definitions(ui: &mut Ui, section: &Section, filter: &str) {
    let p = pal(ui);
    widgets::card(ui, |ui| {
        ui.set_min_height(ui.available_height());
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let label_width = (ui.available_width() * 0.3).clamp(130.0, 240.0);
                let rows = section.rows.iter().filter(|r| matches(r, filter)).map(|r| {
                    let v = cell(r, 1);
                    let text = if v == NEEDS_ADMIN {
                        RichText::new(format!("{} {v}", icon::LOCK)).color(p.muted)
                    } else {
                        RichText::new(v)
                    };
                    (cell(r, 0), text.into())
                });
                widgets::definitions(ui, rows, label_width);
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section() -> Section {
        let row = |a: &str, b: &str| vec![a.to_owned(), b.to_owned()];
        Section {
            id: "x".into(),
            columns: vec!["Name".into(), "Size".into()],
            rows: vec![
                row("disk 10", "1 TB"),
                row("disk 9", "900 GB"),
                row("Alpha", ""),
                row("beta", "1.02 TB"),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn sorts_numbers_as_numbers_and_filters() {
        let s = section();
        assert_eq!(order(&s, "", Some((0, false))), [2, 3, 1, 0]);
        assert_eq!(order(&s, "", Some((1, false))), [1, 0, 3, 2]);
        assert_eq!(order(&s, "", Some((1, true))), [3, 0, 1, 2]);
        assert_eq!(order(&s, "DISK", None), [0, 1]);
        assert_eq!(compare("1.9.0", "1.10.0"), Ordering::Less);
    }

    #[test]
    fn many_columns_scroll_before_they_cut_dates() {
        let natural = [75.0, 145.0, 140.0, 150.0, 65.0, 420.0];
        let (widths, scrolls) = fit(&natural, 542.0);
        assert!(scrolls && widths[1] == 145.0);
        assert!(!fit(&natural, 900.0).1);
    }

    #[test]
    fn the_name_column_is_cut_last() {
        let natural = [520.0, 60.0, 140.0, 80.0];
        let (widths, scrolls) = fit(&natural, 400.0);
        assert!(!scrolls && widths[1..] == [60.0, 80.0, 80.0]);
        assert!((widths[0] - 180.0).abs() < 0.1, "{widths:?}");
        // With room for the whole name it is not capped like the rest.
        assert_eq!(fit(&natural, 900.0).0[0], 520.0);
        // No room for a readable name: scroll instead.
        assert!(fit(&natural, 300.0).1);
    }

    #[test]
    fn a_long_column_gets_the_width_wherever_it_is() {
        // Fired alerts at the smallest window: time, computer, rule, message.
        let (widths, scrolls) = fit(&[132.0, 73.0, 104.0, 320.0], 566.0);
        assert!(!scrolls);
        // The message alone is cut.
        assert_eq!(widths, [132.0, 73.0, 104.0, 257.0]);
        // Too narrow for that: the others give way too.
        assert_eq!(fit(&[132.0, 73.0, 104.0, 320.0], 500.0).0[2], 80.0);
        // A long middle column is not held to the common cap while there is room.
        let startup = [100.0, 600.0, 80.0, 110.0];
        assert_eq!(fit(&startup, 900.0).0, startup);
    }

    #[test]
    fn a_cut_cell_shows_the_match() {
        assert_eq!(hit("Sample Suite", "SUITE"), Some(7..12));
        assert_eq!(hit("İstanbul suite", "suite"), Some(9..14));
        assert_eq!(hit("Sample", "suite"), None);
        // 40 characters, 10 wide each.
        let x: Vec<f32> = (0..=40u8).map(|i| f32::from(i) * 10.0).collect();
        // Readable as it is.
        assert_eq!(window(&x, 2..5, 200.0, 10.0), 0);
        assert_eq!(window(&x, 30..35, 500.0, 10.0), 0);
        // In the middle: a little of what comes before is kept.
        assert_eq!(window(&x, 22..25, 200.0, 10.0), 17);
        // At the end: the end of the text is shown.
        assert_eq!(window(&x, 37..40, 200.0, 10.0), 21);
        // Positions that run backwards must not put the start after the match.
        let backwards: Vec<f32> = x.iter().rev().copied().chain([400.0]).collect();
        assert!(window(&backwards, 22..25, 200.0, 10.0) <= 22);
    }

    #[test]
    fn csv_guards_formulas() {
        let mut s = section();
        s.rows[0] = vec!["=HYPERLINK(\"x\")".into(), "-5".into()];
        let out = csv(&s, &[0]);
        assert!(out.contains("\"'=HYPERLINK(\"\"x\"\")\",\"-5\""), "{out}");
    }
}
