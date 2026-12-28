//! Line chart, sparkline and ranking bars, all drawn with the painter.
use crate::app::{number, thousands};
use crate::theme::{self, pal, CAPTION};
use crate::widgets;
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, Rect, RichText, Role, Sense, Shape, Stroke,
    StrokeKind, Ui, WidgetInfo,
};
use egui_phosphor::regular as icon;
use rig_report::{Entry, Ranking, Source};

pub struct Series {
    pub name: String,
    pub color: Color32,
    /// (seconds before now, value), oldest first.
    pub points: Vec<(f64, f64)>,
}

/// A step of 1, 2 or 5 times a power of ten, giving about `count` intervals.
pub fn nice_step(span: f64, count: f64) -> f64 {
    let raw = (span / count).max(1e-9);
    let base = 10f64.powf(raw.log10().floor());
    let lead = raw / base;
    base * if lead <= 1.0 {
        1.0
    } else if lead <= 2.0 {
        2.0
    } else if lead <= 5.0 {
        5.0
    } else {
        10.0
    }
}

/// Rounded axis bounds and step around the data.
pub fn scale(min: f64, max: f64) -> (f64, f64, f64) {
    let (min, max) = if min.is_finite() && max.is_finite() {
        (min, max)
    } else {
        (0.0, 1.0)
    };
    let span = (max - min).max(max.abs().max(1.0) * 0.1);
    let step = nice_step(span, 3.0);
    let lo = ((min - span * 0.05) / step).floor() * step;
    let lo = if min >= 0.0 { lo.max(0.0) } else { lo };
    let hi = ((max + span * 0.05) / step).ceil() * step;
    (lo, hi.max(lo + step), step)
}

fn ago(seconds: f64) -> String {
    if seconds < 1.0 {
        "now".into()
    } else if seconds < 120.0 {
        format!("{seconds:.0} s ago")
    } else {
        format!("{:.0} min ago", seconds / 60.0)
    }
}

pub struct Chart<'a> {
    pub height: f32,
    /// Seconds shown.
    pub window: f64,
    pub unit: &'a str,
    /// A fixed axis, such as 0 to 100 for load.
    pub range: Option<(f64, f64)>,
    /// Drawn dashed.
    pub limit: Option<f64>,
    pub name: &'a str,
}

pub fn line_chart(ui: &mut Ui, c: &Chart, series: &[Series]) {
    let p = pal(ui);
    if series.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
            for s in series {
                let (dot, _) = ui.allocate_exact_size(vec2(12.0, 14.0), Sense::hover());
                ui.painter()
                    .hline(dot.x_range(), dot.center().y, Stroke::new(3.0, s.color));
                ui.label(RichText::new(&s.name).size(CAPTION).color(p.muted));
                ui.add_space(8.0);
            }
        });
    }
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), c.height), Sense::hover());
    r.widget_info(|| {
        let last: Vec<String> = series
            .iter()
            .filter_map(|s| {
                s.points
                    .last()
                    .map(|l| format!("{} {} {}", s.name, number(l.1), c.unit))
            })
            .collect();
        WidgetInfo::labeled(
            Role::Image,
            true,
            format!("{} chart: {}", c.name, last.join(", ")),
        )
    });
    if !ui.is_rect_visible(rect) {
        return;
    }
    let values = series
        .iter()
        .flat_map(|s| s.points.iter().filter(|p| p.0 <= c.window).map(|p| p.1));
    let (mut min, mut max) = values.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
        (a.min(v), b.max(v))
    });
    let empty = min > max;
    if let Some(l) = c.limit {
        // Keep the limit in view only when the data come near it.
        if max > l * 0.75 {
            min = min.min(l);
            max = max.max(l);
        }
    }
    let (lo, hi, step) = c.range.map_or_else(
        || scale(min, max),
        |(lo, hi)| (lo, hi, nice_step(hi - lo, 4.0)),
    );
    let decimals = if step < 0.1 {
        2
    } else if step < 1.0 {
        1
    } else {
        0
    };
    let ticks: Vec<f64> = (0..)
        .map(|i| lo + step * i as f64)
        .take_while(|v| *v <= hi + step * 0.01)
        .collect();
    let font = theme::mono(12.0);
    let labels: Vec<_> = ticks
        .iter()
        .map(|v| {
            ui.painter()
                .layout_no_wrap(thousands(*v, decimals), font.clone(), p.muted)
        })
        .collect();
    let gutter = labels.iter().map(|g| g.size().x).fold(0.0, f32::max) + 8.0;
    let plot = Rect::from_min_max(rect.min + vec2(gutter, 6.0), rect.max - vec2(2.0, 20.0));
    let y = |v: f64| plot.bottom() - ((v - lo) / (hi - lo)) as f32 * plot.height();
    let x = |ago: f64| plot.right() - (ago / c.window) as f32 * plot.width();
    for (v, label) in ticks.iter().zip(labels) {
        ui.painter()
            .hline(plot.x_range(), y(*v), Stroke::new(1.0, p.line));
        ui.painter().galley(
            pos2(
                plot.left() - 8.0 - label.size().x,
                y(*v) - label.size().y / 2.0,
            ),
            label,
            p.muted,
        );
    }
    for (at, align) in [
        (c.window, Align2::LEFT_BOTTOM),
        (c.window / 2.0, Align2::CENTER_BOTTOM),
        (0.0, Align2::RIGHT_BOTTOM),
    ] {
        ui.painter().text(
            pos2(x(at), rect.bottom()),
            align,
            ago(at),
            theme::body(CAPTION),
            p.muted,
        );
    }
    if empty {
        ui.painter().text(
            plot.center(),
            Align2::CENTER_CENTER,
            "No data yet",
            theme::body(CAPTION),
            p.muted,
        );
    }
    let painter = ui.painter().with_clip_rect(plot.expand(2.0));
    if let Some(l) = c.limit.filter(|l| *l <= hi && *l >= lo) {
        painter.extend(Shape::dashed_line(
            &[pos2(plot.left(), y(l)), pos2(plot.right(), y(l))],
            Stroke::new(1.5, p.bad),
            6.0,
            4.0,
        ));
        painter.text(
            pos2(plot.right() - 2.0, y(l) - 2.0),
            Align2::RIGHT_BOTTOM,
            format!("Limit {} {}", thousands(l, 0), c.unit),
            theme::body(CAPTION),
            p.bad,
        );
    }
    for s in series {
        let points: Vec<_> = s
            .points
            .iter()
            .filter(|p| p.0 <= c.window * 1.02)
            .map(|(t, v)| pos2(x(*t), y(*v)))
            .collect();
        if points.len() == 1 {
            painter.circle_filled(points[0], 2.0, s.color);
        }
        under(&painter, &points, plot.bottom(), s.color);
        painter.line(points, Stroke::new(2.0, s.color));
    }
    let Some(pointer) = r
        .hover_pos()
        .filter(|at| plot.expand(4.0).contains(*at) && !empty)
    else {
        return;
    };
    let at = f64::from((plot.right() - pointer.x) / plot.width()) * c.window;
    painter.vline(pointer.x, plot.y_range(), Stroke::new(1.0, p.muted));
    let rows: Vec<(Color32, String)> = series
        .iter()
        .filter_map(|s| {
            let near = s
                .points
                .iter()
                .min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs()))?;
            painter.circle_filled(pos2(x(near.0), y(near.1)), 3.5, s.color);
            Some((
                s.color,
                format!("{}  {} {}", s.name, number(near.1), c.unit),
            ))
        })
        .collect();
    r.on_hover_ui_at_pointer(|ui| {
        ui.label(RichText::new(ago(at.max(0.0))).size(CAPTION).color(p.muted));
        for (color, text) in &rows {
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(10.0, 14.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, *color);
                ui.label(text);
            });
        }
    });
}

/// A small trend line without axes.
pub fn sparkline(ui: &Ui, rect: Rect, values: impl Iterator<Item = f64>, color: Color32) {
    let values: Vec<f64> = values.collect();
    if values.len() < 2 {
        return;
    }
    let (min, max) = values
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
            (a.min(*v), b.max(*v))
        });
    let span = (max - min).max(max.abs().max(1.0) * 0.08);
    let mid = (max + min) / 2.0;
    let n = (values.len() - 1) as f32;
    let points: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            pos2(
                rect.left() + rect.width() * i as f32 / n,
                rect.center().y - ((v - mid) / span) as f32 * (rect.height() - 3.0),
            )
        })
        .collect();
    under(ui.painter(), &points, rect.bottom(), color);
    ui.painter().line(points, Stroke::new(1.8, color));
}

/// The area under a trace, fading out downwards, and a soft glow along it.
fn under(painter: &egui::Painter, points: &[egui::Pos2], floor: f32, color: Color32) {
    let top = color.gamma_multiply(0.26);
    let mut mesh = egui::Mesh::default();
    for pair in points.windows(2) {
        let i = mesh.vertices.len() as u32;
        mesh.colored_vertex(pair[0], top);
        mesh.colored_vertex(pair[1], top);
        mesh.colored_vertex(pos2(pair[1].x, floor), Color32::TRANSPARENT);
        mesh.colored_vertex(pos2(pair[0].x, floor), Color32::TRANSPARENT);
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i, i + 2, i + 3);
    }
    painter.add(Shape::mesh(mesh));
    painter.line(
        points.to_vec(),
        Stroke::new(5.0, color.gamma_multiply(0.18)),
    );
}

fn outlined(source: Source) -> bool {
    matches!(source, Source::Specification | Source::MakerRating)
}

/// Which entries to show when the list is long: the top 5, this PC with 3 neighbours each
/// side and every limit. `None` marks a gap.
pub fn visible_rows(entries: &[Entry]) -> Vec<Option<usize>> {
    if entries.len() <= 14 {
        return (0..entries.len()).map(Some).collect();
    }
    let me = entries
        .iter()
        .position(|e| e.source == Source::ThisPc)
        .unwrap_or(0);
    let mut out = Vec::new();
    let mut last = None;
    for (i, e) in entries.iter().enumerate() {
        if i < 5 || i.abs_diff(me) <= 3 || outlined(e.source) {
            if last.is_some_and(|l| l + 1 != i) {
                out.push(None);
            }
            out.push(Some(i));
            last = Some(i);
        }
    }
    if last != Some(entries.len() - 1) {
        out.push(None);
    }
    out
}

/// Where a result fits: one row per entry, best on top, bars from zero.
pub fn ranking_bars(ui: &mut Ui, ranking: &Ranking, show_all: &mut bool) {
    let p = pal(ui);
    let r = &ranking.result;
    if !ranking.summary.is_empty() {
        ui.add(egui::Label::new(RichText::new(&ranking.summary).font(theme::semi(14.5))).wrap());
    }
    if !r.higher_is_better {
        widgets::caption(ui, "Lower is better.");
    }
    let entries = &ranking.entries;
    if entries.is_empty() {
        return;
    }
    let rows = if *show_all {
        (0..entries.len()).map(Some).collect()
    } else {
        visible_rows(entries)
    };
    let max = entries
        .iter()
        .map(|e| e.value)
        .fold(0.0, f64::max)
        .max(1e-12);
    let width = ui.available_width();
    let compact = width < 560.0;
    ui.spacing_mut().item_spacing.y = 2.0;
    // The name column fits the longest name, up to 45 % of the chart.
    let longest = entries
        .iter()
        .map(|e| {
            ui.painter()
                .layout_no_wrap(e.label.clone(), theme::semi(14.0), p.text)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    let label_w = (longest + 30.0).clamp(150.0, (width * 0.45).max(150.0));
    for row in rows {
        let Some(i) = row else {
            let (gap, _) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
            ui.painter().text(
                gap.left_center() + vec2(22.0, 0.0),
                Align2::LEFT_CENTER,
                icon::DOTS_THREE_VERTICAL,
                theme::body(14.0),
                p.muted,
            );
            continue;
        };
        entry_row(ui, &entries[i], r, max, (!compact).then_some(label_w));
    }
    if !*show_all && entries.len() > 14 {
        ui.add_space(6.0);
        let label = format!("Show all {}", entries.len());
        if widgets::button(ui, widgets::Kind::Ghost, icon::CARET_DOWN, &label).clicked() {
            *show_all = true;
        }
    }
}

/// `column` is the width of the name column, or None for the two-line layout.
fn entry_row(ui: &mut Ui, e: &Entry, r: &rig_core::BenchResult, max: f64, column: Option<f32>) {
    let compact = column.is_none();
    let p = pal(ui);
    let me = e.source == Source::ThisPc;
    let width = ui.available_width();
    let url = e.note.find("http").map(|at| {
        e.note[at..]
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_end_matches(['.', ')'])
    });
    let height = if compact { 42.0 } else { 28.0 };
    let sense = if url.is_some() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), sense);
    let value = e.low.map_or_else(
        || format!("{} {}", number(e.value), r.unit),
        |low| format!("{} to {} {}", number(low), number(e.value), r.unit),
    );
    resp.widget_info(|| {
        WidgetInfo::labeled(
            Role::Label,
            true,
            format!("{}: {value}, {}", e.label, e.source.label()),
        )
    });
    if !ui.is_rect_visible(rect) {
        return;
    }
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 4.0, p.raised.gamma_multiply(0.6));
    }
    let fg = if me { p.text } else { p.muted };
    let font = if me {
        theme::semi(14.0)
    } else {
        theme::body(14.0)
    };
    let source_w = if compact { 0.0 } else { 140.0 };
    let value_w = if compact {
        0.0
    } else {
        ui.painter()
            .layout_no_wrap(value.clone(), theme::mono(13.0), p.text)
            .size()
            .x
            .max(96.0)
            + 8.0
    };
    let label_w = column.unwrap_or(width - 20.0);
    let (label_y, bar_y) = if compact {
        (rect.top() + 11.0, rect.top() + 30.0)
    } else {
        (rect.center().y, rect.center().y)
    };
    if me {
        ui.painter().text(
            pos2(rect.left() + 2.0, label_y),
            Align2::LEFT_CENTER,
            icon::CARET_RIGHT,
            theme::body(14.0),
            p.accent,
        );
    }
    let value_galley =
        ui.painter()
            .layout_no_wrap(value, theme::mono(13.0), if me { p.text } else { p.muted });
    let label_room = if compact {
        width - 24.0 - value_galley.size().x
    } else {
        label_w - 26.0
    };
    let label = widgets::elided(ui, &e.label, font, fg, label_room);
    let cut = label.elided;
    ui.painter().galley(
        pos2(rect.left() + 18.0, label_y - label.size().y / 2.0),
        label,
        fg,
    );
    let x0 = if compact {
        rect.left() + 18.0
    } else {
        rect.left() + label_w
    };
    let room = if compact {
        rect.right() - x0 - 6.0
    } else {
        rect.right() - x0 - value_w - source_w - 12.0
    };
    let at = |v: f64| x0 + (v / max) as f32 * room.max(0.0);
    let bar = |from: f32, to: f32| {
        Rect::from_min_max(
            pos2(from, bar_y - 6.0),
            pos2(to.max(from + 1.0), bar_y + 6.0),
        )
    };
    let round = CornerRadius {
        nw: 0,
        sw: 0,
        ne: 4,
        se: 4,
    };
    let end = at(e.value);
    let tone = if me { p.accent } else { p.bar };
    if outlined(e.source) {
        let shape = e.low.map_or_else(|| bar(x0, end), |low| bar(at(low), end));
        ui.painter()
            .rect_stroke(shape, round, Stroke::new(1.5, p.muted), StrokeKind::Inside);
        if e.low.is_some() {
            ui.painter()
                .hline(x0..=shape.left(), bar_y, Stroke::new(1.0, p.line));
        }
    } else {
        ui.painter().rect_filled(bar(x0, end), round, tone);
    }
    if compact {
        ui.painter().galley(
            pos2(
                rect.right() - 4.0 - value_galley.size().x,
                label_y - value_galley.size().y / 2.0,
            ),
            value_galley,
            p.text,
        );
    } else {
        let right = rect.right() - source_w;
        ui.painter().galley(
            pos2(
                right - value_galley.size().x,
                label_y - value_galley.size().y / 2.0,
            ),
            value_galley,
            p.text,
        );
        let link = url.is_some();
        let source = if link {
            format!("{} {}", e.source.label(), icon::ARROW_SQUARE_OUT)
        } else {
            e.source.label().to_owned()
        };
        let source = widgets::elided(
            ui,
            &source,
            theme::body(CAPTION),
            if link { p.accent } else { p.muted },
            source_w - 14.0,
        );
        ui.painter().galley(
            pos2(
                rect.right() - source_w + 14.0,
                label_y - source.size().y / 2.0,
            ),
            source,
            p.muted,
        );
    }
    widgets::focus_ring(ui, &resp, rect, 4);
    let mut tip = e.note.clone();
    if cut {
        tip = format!("{}\n{tip}", e.label);
    }
    if compact {
        tip = format!("{}\n{tip}", e.source.label());
    }
    let clicked = resp.clicked();
    let tip = tip.trim().to_owned();
    if !tip.is_empty() {
        resp.on_hover_text(tip);
    }
    if let (true, Some(url)) = (clicked, url) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_is_round_and_holds_the_data() {
        for (min, max) in [
            (0.0, 97.0),
            (41.0, 68.0),
            (1.21, 1.24),
            (3000.0, 5600.0),
            (50.0, 50.0),
        ] {
            let (lo, hi, step) = scale(min, max);
            assert!(lo <= min && hi >= max, "{min} {max} -> {lo} {hi}");
            let n = (hi - lo) / step;
            assert!(
                (n - n.round()).abs() < 1e-6 && (1.0..=8.0).contains(&n),
                "{min} {max} -> {n}"
            );
        }
        assert_eq!(nice_step(100.0, 4.0), 50.0);
        assert_eq!(nice_step(7.0, 3.0), 5.0);
    }

    fn entry(i: usize, source: Source) -> Entry {
        Entry {
            label: format!("M{i}"),
            value: 100.0 - i as f64,
            low: None,
            source,
            note: String::new(),
        }
    }

    #[test]
    fn long_ranking_keeps_top_neighbours_and_limits() {
        let mut e: Vec<Entry> = (0..30).map(|i| entry(i, Source::Folder)).collect();
        e[20].source = Source::ThisPc;
        e[28].source = Source::Specification;
        let shown: Vec<usize> = visible_rows(&e).into_iter().flatten().collect();
        assert_eq!(shown, [0, 1, 2, 3, 4, 17, 18, 19, 20, 21, 22, 23, 28]);
        assert_eq!(visible_rows(&e).iter().filter(|r| r.is_none()).count(), 3);
        assert_eq!(visible_rows(&e[..14]).len(), 14);
    }
}
