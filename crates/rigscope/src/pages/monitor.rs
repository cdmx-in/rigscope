//! Full screen test patterns for the monitor the window is on.
use crate::app::App;
use crate::theme::{self, pal, CAPTION};
use crate::widgets::{self, Kind};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, ColorImage, Context, Key, Mesh, Painter, Pos2, Rect,
    RichText, Role, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions,
    TextureWrapMode, Ui, ViewportCommand, WidgetInfo,
};
use egui_phosphor::regular as icon;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pattern {
    Solid(u8, u8, u8),
    Grid,
    Crosshatch,
    Border,
    NearBlack,
    NearWhite,
    Ramp(bool, bool, bool),
    GreySteps,
    ColourBars,
    Checker,
    Lines,
    Text,
    /// Background grey level.
    Motion(u8),
}

use Pattern::{
    Border, Checker, ColourBars, Crosshatch, GreySteps, Grid, Lines, Motion, NearBlack, NearWhite,
    Ramp, Solid, Text,
};

pub const GROUPS: [&str; 6] = [
    "Pixels",
    "Geometry",
    "Tone",
    "Sharpness",
    "Uniformity",
    "Motion",
];

/// Pattern, group, name, what to look for.
pub const PATTERNS: [(Pattern, usize, &str, &str); 24] = [
    (Solid(0, 0, 0), 0, "Black", "Look for lit or coloured dots."),
    (
        Solid(255, 255, 255),
        0,
        "White",
        "Look for dark dots and tinted patches.",
    ),
    (
        Solid(255, 0, 0),
        0,
        "Red",
        "Every pixel should be the same red.",
    ),
    (
        Solid(0, 255, 0),
        0,
        "Green",
        "Every pixel should be the same green.",
    ),
    (
        Solid(0, 0, 255),
        0,
        "Blue",
        "Every pixel should be the same blue.",
    ),
    (
        Grid,
        1,
        "Grid and circles",
        "Circles should be round and lines straight.",
    ),
    (
        Crosshatch,
        1,
        "Crosshatch",
        "Lines should be even, without colour fringes.",
    ),
    (
        Border,
        1,
        "Border and corners",
        "All four edges and corners should be visible.",
    ),
    (
        NearBlack,
        2,
        "Near black",
        "You should tell every step from black.",
    ),
    (
        NearWhite,
        2,
        "Near white",
        "You should tell every step from white.",
    ),
    (
        Ramp(true, true, true),
        2,
        "Grey ramp",
        "Smooth, without bands or colour casts.",
    ),
    (
        GreySteps,
        2,
        "32 grey steps",
        "Every step should be a different shade.",
    ),
    (
        Ramp(true, false, false),
        2,
        "Red ramp",
        "Smooth, without bands.",
    ),
    (
        Ramp(false, true, false),
        2,
        "Green ramp",
        "Smooth, without bands.",
    ),
    (
        Ramp(false, false, true),
        2,
        "Blue ramp",
        "Smooth, without bands.",
    ),
    (
        ColourBars,
        2,
        "Colour bars",
        "Eight clearly different colours.",
    ),
    (
        Checker,
        3,
        "1 pixel checkerboard",
        "An even grey. Moire means scaling or a wrong signal.",
    ),
    (
        Lines,
        3,
        "1 pixel lines",
        "Every line should be separate and sharp.",
    ),
    (
        Text,
        3,
        "Text",
        "Small text should be crisp, without halos.",
    ),
    (
        Solid(128, 128, 128),
        4,
        "50 % grey",
        "Look for bright or dark areas and tints.",
    ),
    (
        Solid(26, 26, 26),
        4,
        "10 % grey",
        "Look for backlight bleed and clouds.",
    ),
    (
        Motion(0),
        5,
        "Motion on black",
        "Trails and halos behind the blocks are smearing.",
    ),
    (
        Motion(128),
        5,
        "Motion on grey",
        "Compare the three speeds for ghosting.",
    ),
    (
        Motion(255),
        5,
        "Motion on white",
        "Look for dark or bright edges that lag.",
    ),
];

pub struct Running {
    /// Indexes into PATTERNS.
    pub list: Vec<usize>,
    pub at: usize,
    pub hint: bool,
    since: Instant,
}

pub struct State {
    pub groups: [bool; 6],
    /// Seconds between screens; 0 = by hand.
    pub auto: u32,
    pub running: Option<Running>,
    textures: Option<[TextureHandle; 3]>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            groups: [true; 6],
            auto: 0,
            running: None,
            textures: None,
        }
    }
}

/// 2x2 textures repeated over the screen, one texel per physical pixel.
fn textures(ctx: &Context, state: &mut State) -> [TextureHandle; 3] {
    state
        .textures
        .get_or_insert_with(|| {
            let options = TextureOptions {
                magnification: egui::TextureFilter::Nearest,
                minification: egui::TextureFilter::Nearest,
                wrap_mode: TextureWrapMode::Repeat,
                mipmap_mode: None,
            };
            let (w, b) = (Color32::WHITE, Color32::BLACK);
            [[w, b, b, w], [w, b, w, b], [w, w, b, b]]
                .map(|px| ctx.load_texture("pixels", ColorImage::new([2, 2], px.to_vec()), options))
        })
        .clone()
}

fn repeat(painter: &Painter, t: &TextureHandle, r: Rect) {
    let uv = r.size() * painter.pixels_per_point() / 2.0;
    painter.image(
        t.id(),
        r,
        Rect::from_min_size(Pos2::ZERO, uv),
        Color32::WHITE,
    );
}

fn gradient(painter: &Painter, r: Rect, from: Color32, to: Color32) {
    let mut m = Mesh::default();
    for (at, color) in [
        (r.left_top(), from),
        (r.right_top(), to),
        (r.right_bottom(), to),
        (r.left_bottom(), from),
    ] {
        m.colored_vertex(at, color);
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(m));
}

/// Vertical bar `i` of `n`.
fn bar(r: Rect, i: usize, n: usize) -> Rect {
    let w = r.width() / n as f32;
    Rect::from_min_max(
        pos2(r.left() + w * i as f32, r.top()),
        pos2(r.left() + w * (i + 1) as f32, r.bottom()),
    )
}

fn draw(
    painter: &Painter,
    pattern: Pattern,
    r: Rect,
    time: f64,
    textures: &[TextureHandle; 3],
    thumbnail: bool,
) {
    let fill = |r: Rect, c: Color32| {
        painter.rect_filled(r, 0.0, c);
    };
    let grey = Color32::from_gray;
    let line = Stroke::new(1.0, Color32::WHITE);
    match pattern {
        Solid(red, green, blue) => fill(r, Color32::from_rgb(red, green, blue)),
        Grid | Crosshatch => {
            fill(r, Color32::BLACK);
            let step = if pattern == Grid {
                r.width() / 16.0
            } else {
                (r.width() / 48.0).max(8.0)
            };
            let mut x = r.left() + 0.5;
            while x <= r.right() {
                painter.vline(x, r.y_range(), line);
                x += step;
            }
            let mut y = r.top() + 0.5;
            while y <= r.bottom() {
                painter.hline(r.x_range(), y, line);
                y += step;
            }
            if pattern == Grid {
                painter.circle_stroke(
                    r.center(),
                    r.height() * 0.45,
                    Stroke::new(2.0, Color32::WHITE),
                );
                for corner in [
                    r.left_top(),
                    r.right_top(),
                    r.left_bottom(),
                    r.right_bottom(),
                ] {
                    let inward = (r.center() - corner).normalized() * r.height() * 0.2;
                    painter.circle_stroke(
                        corner + inward,
                        r.height() * 0.12,
                        Stroke::new(1.5, Color32::WHITE),
                    );
                }
            }
        }
        Border => {
            fill(r, Color32::BLACK);
            for inset in [0.0, 0.05, 0.10] {
                let shrunk = r.shrink(r.height() * inset + 0.5);
                painter.rect_stroke(shrunk, 0.0, line, StrokeKind::Middle);
            }
            let k = r.height() * 0.08;
            for (corner, x, y) in [
                (r.left_top(), 1.0, 1.0),
                (r.right_top(), -1.0, 1.0),
                (r.left_bottom(), 1.0, -1.0),
                (r.right_bottom(), -1.0, -1.0),
            ] {
                let points = vec![corner, corner + vec2(x * k, 0.0), corner + vec2(0.0, y * k)];
                painter.add(Shape::convex_polygon(
                    points,
                    Color32::from_rgb(255, 0, 0),
                    Stroke::NONE,
                ));
            }
            painter.hline(r.center().x - k..=r.center().x + k, r.center().y, line);
            painter.vline(r.center().x, r.center().y - k..=r.center().y + k, line);
        }
        NearBlack | NearWhite => {
            let white = pattern == NearWhite;
            fill(
                r,
                if white {
                    Color32::WHITE
                } else {
                    Color32::BLACK
                },
            );
            let inner = r.shrink2(vec2(r.width() * 0.05, r.height() * 0.3));
            for i in 0..12u8 {
                let level = if white { 253 - i * 2 } else { 2 + i * 2 };
                let step = bar(inner, usize::from(i), 12).shrink2(vec2(r.width() * 0.006, 0.0));
                fill(step, grey(level));
                if !thumbnail {
                    let ink = if white { grey(150) } else { grey(100) };
                    painter.text(
                        step.center_bottom() + vec2(0.0, 18.0),
                        Align2::CENTER_CENTER,
                        level,
                        theme::mono(13.0),
                        ink,
                    );
                }
            }
        }
        Ramp(red, green, blue) => {
            let on = |b: bool| if b { 255 } else { 0 };
            fill(r, Color32::BLACK);
            gradient(
                painter,
                r,
                Color32::BLACK,
                Color32::from_rgb(on(red), on(green), on(blue)),
            );
        }
        GreySteps => (0..32).for_each(|i| fill(bar(r, i, 32), grey((i * 255 / 31) as u8))),
        ColourBars => {
            let colours = [
                (255, 255, 255),
                (255, 255, 0),
                (0, 255, 255),
                (0, 255, 0),
                (255, 0, 255),
                (255, 0, 0),
                (0, 0, 255),
                (0, 0, 0),
            ];
            for (i, (cr, cg, cb)) in colours.into_iter().enumerate() {
                fill(bar(r, i, 8), Color32::from_rgb(cr, cg, cb));
            }
        }
        Checker => repeat(painter, &textures[0], r),
        Lines => {
            let (left, right) = r.split_left_right_at_fraction(0.5);
            repeat(painter, &textures[1], left);
            repeat(painter, &textures[2], right);
        }
        Text => {
            let (left, right) = r.split_left_right_at_fraction(0.5);
            for (half, back, ink) in [
                (left, Color32::BLACK, Color32::WHITE),
                (right, Color32::WHITE, Color32::BLACK),
            ] {
                fill(half, back);
                if thumbnail {
                    painter.text(
                        half.center(),
                        Align2::CENTER_CENTER,
                        "Aa",
                        theme::semi(18.0),
                        ink,
                    );
                    continue;
                }
                let mut y = half.top() + half.height() * 0.2;
                for size in [9.0, 11.0, 14.0, 18.0, 26.0] {
                    let text = format!("{size} pt  Sharp text 0123456789 ilI1 O0");
                    painter.with_clip_rect(half).text(
                        pos2(half.center().x, y),
                        Align2::CENTER_CENTER,
                        text,
                        theme::body(size),
                        ink,
                    );
                    y += half.height() * 0.14;
                }
            }
        }
        Motion(level) => {
            fill(r, grey(level));
            let ink = if level > 128 {
                Color32::BLACK
            } else if level < 64 {
                Color32::WHITE
            } else {
                Color32::from_rgb(255, 230, 0)
            };
            let side = r.height() * 0.14;
            // Speeds in screen widths per second.
            for (i, speed) in [0.12, 0.25, 0.5].into_iter().enumerate() {
                let along = if thumbnail {
                    0.2 + 0.25 * i as f64
                } else {
                    (time * speed).fract()
                };
                let x = r.left() + (r.width() + side) * along as f32 - side;
                let y = r.top() + r.height() * (0.2 + 0.3 * i as f32);
                fill(
                    Rect::from_min_size(pos2(x, y - side / 2.0), vec2(side, side)).intersect(r),
                    ink,
                );
            }
        }
    }
}

pub fn begin(app: &mut App, ctx: &Context, from: usize) {
    let list: Vec<usize> = (0..PATTERNS.len())
        .filter(|i| app.monitor.groups[PATTERNS[*i].1] || *i == from)
        .collect();
    let at = list.iter().position(|i| *i >= from).unwrap_or(0);
    app.monitor.running = Some(Running {
        list,
        at,
        hint: true,
        since: Instant::now(),
    });
    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
}

pub fn fullscreen(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let auto = app.monitor.auto;
    let textures = textures(&ctx, &mut app.monitor);
    let Some(run) = &mut app.monitor.running else {
        return;
    };
    if run.list.is_empty() {
        app.monitor.running = None;
        return;
    }
    let (mut step, mut leave) = (0i32, false);
    ctx.input_mut(|i| {
        let mut key = |k| i.consume_key(egui::Modifiers::NONE, k);
        if key(Key::Space) || key(Key::ArrowRight) {
            step = 1;
        }
        if key(Key::ArrowLeft) {
            step = -1;
        }
        if key(Key::H) {
            run.hint = !run.hint;
        }
        leave = key(Key::Escape);
    });
    if auto > 0 {
        let wait = Duration::from_secs(u64::from(auto));
        if run.since.elapsed() >= wait {
            step = 1;
        }
        ctx.request_repaint_after(wait.saturating_sub(run.since.elapsed()));
    }
    let area = ctx.content_rect();
    let response = ui.interact(area, ui.scope_id().with("pattern"), Sense::click());
    if response.clicked() {
        step = 1;
    }
    if step != 0 {
        run.at = (run.at as i32 + step).rem_euclid(run.list.len() as i32) as usize;
        run.since = Instant::now();
    }
    let (pattern, group, name, look) = PATTERNS[run.list[run.at]];
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, format!("Pattern: {name}")));
    draw(
        ui.painter(),
        pattern,
        area,
        ctx.input(|i| i.time),
        &textures,
        false,
    );
    if matches!(pattern, Motion(_)) {
        ctx.request_repaint();
    }
    if run.hint {
        let text = format!("{} of {}  ·  {}: {name}\n{look}\nSpace or click: next  ·  Left: back  ·  H: hide this  ·  Esc: leave", run.at + 1, run.list.len(), GROUPS[group]);
        let galley =
            ui.painter()
                .layout(text, theme::body(15.0), Color32::WHITE, area.width() - 80.0);
        let size = galley.size() + vec2(32.0, 20.0);
        let chip = Rect::from_min_size(
            pos2(
                area.center().x - size.x / 2.0,
                area.bottom() - size.y - 40.0,
            ),
            size,
        );
        ui.painter().rect(
            chip,
            8.0,
            Color32::from_black_alpha(215),
            Stroke::new(1.0, Color32::from_gray(90)),
            StrokeKind::Inside,
        );
        ui.painter()
            .galley(chip.min + vec2(16.0, 10.0), galley, Color32::WHITE);
    }
    if leave {
        app.monitor.running = None;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
    }
}

fn thumbnail(ui: &mut Ui, index: usize, textures: &[TextureHandle; 3], width: f32) -> bool {
    let p = pal(ui);
    let (pattern, _, name, look) = PATTERNS[index];
    let (rect, r) = ui.allocate_exact_size(vec2(width, width * 9.0 / 16.0 + 22.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Show {name}")));
    let screen = Rect::from_min_size(rect.min, vec2(width, width * 9.0 / 16.0));
    if ui.is_rect_visible(rect) {
        draw(
            &ui.painter()
                .with_clip_rect(screen.intersect(ui.clip_rect())),
            pattern,
            screen,
            0.0,
            textures,
            true,
        );
        let stroke = if r.hovered() {
            Stroke::new(2.0, p.accent)
        } else {
            Stroke::new(1.0, p.line)
        };
        ui.painter()
            .rect_stroke(screen, 2.0, stroke, StrokeKind::Outside);
        let galley = widgets::elided(
            ui,
            name,
            theme::body(CAPTION),
            if r.hovered() { p.text } else { p.muted },
            width,
        );
        ui.painter()
            .galley(pos2(rect.left(), screen.bottom() + 5.0), galley, p.muted);
        widgets::focus_ring(ui, &r, screen, 2);
    }
    r.on_hover_text(look).clicked()
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let textures = textures(&ctx, &mut app.monitor);
    let shown = (0..PATTERNS.len())
        .filter(|i| app.monitor.groups[PATTERNS[*i].1])
        .count();
    app.header(
        ui,
        &format!("{shown} full screen patterns on this monitor"),
        |app, ui| {
            let blocked = (shown == 0).then_some("Turn on at least one group");
            if widgets::button_if(ui, blocked, Kind::Primary, icon::PLAY, "Start").clicked() {
                let first = (0..PATTERNS.len())
                    .find(|i| app.monitor.groups[PATTERNS[*i].1])
                    .unwrap_or(0);
                begin(app, &ui.ctx().clone(), first);
            }
        },
    );
    widgets::row(ui, |ui| {
        ui.label("Change screens");
        widgets::segmented(
            ui,
            "Change screens",
            &mut app.monitor.auto,
            &[(0, "By hand"), (3, "3 s"), (5, "5 s"), (10, "10 s")],
        );
    });
    ui.add_space(4.0);
    let mut start = None;
    widgets::page_scroll(ui, "monitor", |ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
        for (g, group) in GROUPS.iter().enumerate() {
            widgets::card(ui, |ui| {
                widgets::switch(ui, &mut app.monitor.groups[g], group);
                if *group == "Motion" {
                    let p = pal(ui);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(icon::WARNING).color(p.warn));
                        widgets::caption(ui, "These screens move blocks quickly. Leave them off if moving patterns bother you. Nothing flashes.");
                    });
                }
                let columns = ((ui.available_width() + 10.0) / 150.0).floor().max(5.0);
                let width =
                    ((ui.available_width() - 10.0 * (columns - 1.0)) / columns).floor() - 1.0;
                ui.add_enabled_ui(app.monitor.groups[g], |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for i in (0..PATTERNS.len()).filter(|i| PATTERNS[*i].1 == g) {
                            if thumbnail(ui, i, &textures, width) {
                                start = Some(i);
                            }
                        }
                    });
                });
            });
        }
    });
    if let Some(i) = start {
        begin(app, &ctx, i);
    }
}
