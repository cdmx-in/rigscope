//! Colour and depth: a hue per page, gradients, icon tiles, gauges and the backdrop.
use crate::app::Page;
use crate::theme::{self, pal};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, Id, Mesh, Painter, Pos2, Rect, Response, Role, Sense,
    Stroke, Ui, Vec2, WidgetInfo,
};
use egui_phosphor::regular as icon;

/// Three steps of one colour: `deep` and `mid` carry a white icon, `bright` reads on dark.
#[derive(Clone, Copy)]
pub struct Hue {
    pub deep: Color32,
    pub mid: Color32,
    pub bright: Color32,
}

impl Hue {
    /// For a glyph or a line drawn straight on a surface.
    pub fn ink(self, dark: bool) -> Color32 {
        if dark {
            self.bright
        } else {
            self.deep
        }
    }

    /// Start and end of a gauge arc or a bar.
    pub fn arc(self, dark: bool) -> [Color32; 2] {
        if dark {
            [self.mid, self.bright]
        } else {
            [self.deep, self.mid]
        }
    }
}

const fn c(h: u32) -> Color32 {
    Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8)
}

const fn hue(deep: u32, mid: u32, bright: u32) -> Hue {
    Hue {
        deep: c(deep),
        mid: c(mid),
        bright: c(bright),
    }
}

pub const BLUE: Hue = hue(0x1C5FD0, 0x2F86EA, 0x74B8FF);
pub const VIOLET: Hue = hue(0x5B3FC4, 0x7C5CE6, 0xB4A0FF);
pub const ORANGE: Hue = hue(0xA94A08, 0xD46A18, 0xFFAD66);
pub const TEAL: Hue = hue(0x0B6E63, 0x12907F, 0x5FE0CA);
pub const RED: Hue = hue(0xB3322E, 0xDB524A, 0xFF9089);
pub const AMBER: Hue = hue(0x855C00, 0xAD790A, 0xFFCB57);
pub const PINK: Hue = hue(0xA81F63, 0xD0447F, 0xFF8FC0);
pub const GREEN: Hue = hue(0x1B7036, 0x2A8C47, 0x6FDB8C);
pub const CYAN: Hue = hue(0x0A6680, 0x1086A0, 0x5FD6F0);
pub const INDIGO: Hue = hue(0x3A46B8, 0x5663DB, 0xA0A9FF);
pub const SLATE: Hue = hue(0x4E5C67, 0x687883, 0xB6C4CF);

pub fn of_page(page: Page) -> Hue {
    match page {
        Page::Overview => BLUE,
        Page::Hardware => VIOLET,
        Page::Software => ORANGE,
        Page::System => TEAL,
        Page::Sensors => RED,
        Page::Benchmarks => AMBER,
        Page::Gpu => PINK,
        Page::Stability => GREEN,
        Page::Drives => CYAN,
        Page::Monitor => INDIGO,
        Page::Compare => BLUE,
        Page::Audit => GREEN,
        Page::Alerts => ORANGE,
        Page::Settings => SLATE,
    }
}

/// An icon and a hue for a card or a list entry, from the words in its title.
pub fn of_title(title: &str) -> Option<(&'static str, Hue)> {
    // The first match wins, so "processor" comes before "process".
    const WORDS: &[(&str, &str, Hue)] = &[
        ("processor", icon::CPU, VIOLET),
        ("this computer", icon::DESKTOP_TOWER, BLUE),
        ("graphics", icon::GRAPHICS_CARD, PINK),
        ("display", icon::MONITOR, INDIGO),
        ("monitor", icon::MONITOR, INDIGO),
        ("memory", icon::MEMORY, ORANGE),
        ("keyboard", icon::KEYBOARD, SLATE),
        ("board", icon::CIRCUITRY, GREEN),
        ("slot", icon::CIRCUITRY, GREEN),
        ("pci", icon::PLUGS_CONNECTED, TEAL),
        ("usb", icon::USB, CYAN),
        ("health", icon::SHIELD_CHECK, GREEN),
        ("smart", icon::SHIELD_CHECK, GREEN),
        ("volume", icon::DATABASE, CYAN),
        ("partition", icon::DATABASE, CYAN),
        ("driver", icon::CIRCUITRY, TEAL),
        ("storage", icon::HARD_DRIVE, CYAN),
        ("drive", icon::HARD_DRIVE, CYAN),
        ("block", icon::HARD_DRIVE, CYAN),
        ("audio", icon::SPEAKER_HIGH, PINK),
        ("input", icon::KEYBOARD, SLATE),
        ("printer", icon::PRINTER, SLATE),
        ("battery", icon::BATTERY_HIGH, GREEN),
        ("problem", icon::WARNING, AMBER),
        ("event", icon::WARNING, AMBER),
        ("fired", icon::BELL, RED),
        ("rules", icon::LIST_CHECKS, ORANGE),
        ("alert", icon::BELL, ORANGE),
        ("startup", icon::PLAY, GREEN),
        ("program", icon::PACKAGE, ORANGE),
        ("update", icon::ARROWS_CLOCKWISE, BLUE),
        ("task", icon::LIST_CHECKS, VIOLET),
        ("licen", icon::KEY, AMBER),
        ("benchmark", icon::GAUGE, AMBER),
        ("fits", icon::GAUGE, AMBER),
        ("history", icon::CLOCK_COUNTER_CLOCKWISE, SLATE),
        ("temperature", icon::THERMOMETER, RED),
        ("pinned", icon::PUSH_PIN_SIMPLE, RED),
        ("operating", icon::DESKTOP_TOWER, BLUE),
        ("uptime", icon::HOURGLASS_MEDIUM, SLATE),
        ("access", icon::LOCK, AMBER),
        ("process", icon::PULSE, RED),
        ("service", icon::GEAR, SLATE),
        ("user", icon::USERS, BLUE),
        ("session", icon::USER, BLUE),
        ("group", icon::USERS_THREE, VIOLET),
        ("share", icon::FOLDER_OPEN, AMBER),
        ("folder", icon::FOLDER_OPEN, AMBER),
        ("environment", icon::TERMINAL_WINDOW, SLATE),
        ("power", icon::POWER, GREEN),
        ("network", icon::NETWORK, TEAL),
        ("adapter", icon::NETWORK, TEAL),
        ("address", icon::NETWORK, TEAL),
        ("route", icon::NETWORK, TEAL),
        ("connection", icon::NETWORK, TEAL),
        ("security", icon::SHIELD_CHECK, GREEN),
        ("stress", icon::PULSE, GREEN),
        ("test", icon::PULSE, GREEN),
        ("reference", icon::FILES, INDIGO),
        ("general", icon::GEAR, SLATE),
        ("about", icon::INFO, BLUE),
    ];
    let title = title.to_lowercase();
    WORDS
        .iter()
        .find(|(word, ..)| title.contains(word))
        .map(|&(_, glyph, hue)| (glyph, hue))
}

fn hue_id() -> Id {
    Id::unique("page-hue")
}

/// The hue of the page being drawn, for widgets that are not told which page they are on.
pub fn page_hue(ui: &Ui) -> Hue {
    ui.data(|d| d.get_temp(hue_id())).unwrap_or(BLUE)
}

pub fn set_page_hue(ctx: &egui::Context, hue: Hue) {
    ctx.data_mut(|d| d.insert_temp(hue_id(), hue));
}

/// A rounded rectangle from `from` to `to`; 0 degrees runs left to right, 90 top to bottom.
pub fn gradient(p: &Painter, rect: Rect, radius: f32, from: Color32, to: Color32, angle: f32) {
    // A mesh has no smoothed edge. This rectangle has one; the mesh covers all but its rim.
    p.rect_filled(rect, radius, from.lerp_to_gamma(to, 0.5));
    let dir = Vec2::angled(angle.to_radians());
    let half = (rect.width() * dir.x.abs() + rect.height() * dir.y.abs()) / 2.0;
    let color = |q: Pos2| {
        let t = (q - rect.center()).dot(dir) / half.max(1.0) * 0.5 + 0.5;
        from.lerp_to_gamma(to, t.clamp(0.0, 1.0))
    };
    let r = (radius - 1.0)
        .min(rect.size().min_elem() / 2.0 - 1.0)
        .max(0.0);
    let inner = rect.shrink(1.0 + r);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), color(rect.center()));
    for (corner, start) in [
        (inner.right_bottom(), 0.0),
        (inner.left_bottom(), 90.0),
        (inner.left_top(), 180.0),
        (inner.right_top(), 270.0),
    ] {
        for i in 0..=6 {
            let a = (start + 15.0 * i as f32).to_radians();
            let q = corner + r * vec2(a.cos(), a.sin());
            mesh.colored_vertex(q, color(q));
        }
    }
    let n = mesh.vertices.len() as u32 - 1;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    p.add(egui::Shape::mesh(mesh));
}

/// A white icon on a gradient square.
pub fn tile(p: &Painter, rect: Rect, hue: Hue, glyph: &str) {
    gradient(p, rect, rect.height() * 0.28, hue.mid, hue.deep, 60.0);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        theme::body(rect.height() * 0.66),
        Color32::WHITE,
    );
}

/// 0 to 1, eased, over the `secs` after `start`; 1 at once when animations are off.
pub fn progress_since(ctx: &egui::Context, start: f64, secs: f32) -> f32 {
    if ctx.global_style().animation_time == 0.0 {
        return 1.0;
    }
    let t = ((ctx.input(|i| i.time) - start) as f32 / secs).clamp(0.0, 1.0);
    if t < 1.0 {
        ctx.request_repaint();
    }
    egui::emath::easing::cubic_out(t)
}

/// When the current page was opened, for what moves as a page appears.
pub fn opened(ctx: &egui::Context, page: Page) -> f64 {
    let id = Id::unique("page-opened");
    let now = ctx.input(|i| i.time);
    match ctx.data(|d| d.get_temp::<(Page, f64)>(id)) {
        Some((was, at)) if was == page => at,
        _ => {
            ctx.data_mut(|d| d.insert_temp(id, (page, now)));
            now
        }
    }
}

/// A 270 degree meter with scale ticks, filled to `fraction`. The caller writes the figure in it.
pub fn gauge(ui: &mut Ui, size: f32, fraction: f32, colors: [Color32; 2], name: &str) -> Response {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    r.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, name));
    if !ui.is_rect_visible(rect) {
        return r;
    }
    let (center, paint) = (rect.center(), ui.painter());
    let width = (size / 10.0).round().max(5.0);
    let radius = size / 2.0 - width / 2.0 - 2.0;
    let at = |t: f32, rad: f32| center + rad * Vec2::angled((135.0 + 270.0 * t).to_radians());
    let arc = |to: f32| -> Vec<Pos2> {
        let n = (to * 48.0).ceil().max(1.0) as usize;
        (0..=n)
            .map(|i| at(to * i as f32 / n as f32, radius))
            .collect()
    };
    let cap = |t: f32, color: Color32| {
        paint.circle_filled(at(t, radius), width / 2.0, color);
    };
    paint.line(arc(1.0), Stroke::new(width, p.track));
    cap(0.0, p.track);
    cap(1.0, p.track);
    let inner = radius - width / 2.0 - 2.0;
    for i in 0..=10 {
        let t = i as f32 / 10.0;
        let len = if i % 5 == 0 { 4.0 } else { 2.5 };
        paint.line_segment([at(t, inner), at(t, inner - len)], Stroke::new(1.0, p.bar));
    }
    let to = fraction.clamp(0.0, 1.0);
    if to > 0.0 {
        let [from, end] = colors;
        paint.line(arc(to), Stroke::new(width * 2.0, from.gamma_multiply(0.20)));
        paint.line(
            arc(to),
            egui::epaint::PathStroke::new_uv(width, move |_, q| {
                let degrees = (q - center).angle().to_degrees(); // 0 is right, 90 is down
                from.lerp_to_gamma(end, ((degrees - 135.0).rem_euclid(360.0) / 270.0).min(1.0))
            }),
        );
        cap(0.0, from);
        cap(to, from.lerp_to_gamma(end, to));
    }
    r
}

/// A soft spot of colour: full in the middle, nothing at the rim.
fn field(m: &mut Mesh, at: Pos2, reach: f32, color: Color32) {
    let first = m.vertices.len() as u32;
    m.colored_vertex(at, color);
    for i in 0..48u32 {
        let rim = at + reach * Vec2::angled(i as f32 / 48.0 * std::f32::consts::TAU);
        m.colored_vertex(rim, Color32::TRANSPARENT);
        m.add_triangle(first, first + 1 + i, first + 1 + (i + 1) % 48);
    }
}

/// What lies behind the cards: washes of colour, one in the page's own hue, and a dot grid.
/// `plain` leaves only the base colour, for pages that judge a picture.
pub fn backdrop(p: &Painter, rect: Rect, page: Hue, dark: bool, plain: bool) {
    let pal = if dark { &theme::DARK } else { &theme::LIGHT };
    let p = p.with_clip_rect(rect);
    p.rect_filled(rect, 0.0, pal.bg);
    if plain {
        return;
    }
    let (near, far) = if dark { (0.24, 0.16) } else { (0.16, 0.11) };
    let long = rect.size().max_elem();
    let mut m = Mesh::default();
    field(
        &mut m,
        rect.left_top() + vec2(0.12, 0.0) * long,
        0.46 * long,
        page.mid.gamma_multiply(near),
    );
    field(
        &mut m,
        rect.right_top(),
        0.40 * long,
        VIOLET.mid.gamma_multiply(far),
    );
    field(
        &mut m,
        pos2(
            rect.left() + 0.7 * rect.width(),
            rect.bottom() + 0.06 * long,
        ),
        0.46 * long,
        TEAL.mid.gamma_multiply(far),
    );
    let dot = if dark { c(0x9EC5FF) } else { c(0x2C5A96) };
    let mut y = rect.top() + 14.0;
    while y < rect.bottom() {
        let fade = 1.0 - (y - rect.top()) / rect.height();
        let color = dot.gamma_multiply(0.20 * fade);
        let mut x = rect.left() + 14.0;
        while x < rect.right() {
            m.add_colored_rect(Rect::from_min_size(pos2(x, y), Vec2::splat(2.0)), color);
            x += 28.0;
        }
        y += 28.0;
    }
    p.add(egui::Shape::mesh(m));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_finds_its_icon() {
        assert_eq!(of_title("Processor").map(|t| t.0), Some(icon::CPU));
        assert_eq!(of_title("Processes").map(|t| t.0), Some(icon::PULSE));
        assert_eq!(
            of_title("Drive health").map(|t| t.0),
            Some(icon::SHIELD_CHECK)
        );
        assert_eq!(of_title("Drivers").map(|t| t.0), Some(icon::CIRCUITRY));
        assert!(of_title("Xyz").is_none());
    }
}
