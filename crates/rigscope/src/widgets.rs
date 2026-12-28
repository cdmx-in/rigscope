//! Our own controls. Each has rest, hover, pressed, disabled and a focus ring, works with the
//! keyboard and names itself for screen readers. Pages use these, never bare egui widgets.
use crate::decor;
use crate::theme::{self, pal, Pal, BODY, CAPTION, SECTION};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, Frame, Id, Margin, Rect, Response, RichText, Role, Sense,
    Stroke, StrokeKind, Ui, Vec2, WidgetInfo, WidgetText,
};
use egui_phosphor::regular as icon;

pub const HEIGHT: f32 = 32.0;

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Good,
    Warn,
    Bad,
    Info,
    Neutral,
}

impl Tone {
    pub fn color(self, p: &Pal) -> Color32 {
        match self {
            Self::Good => p.good,
            Self::Warn => p.warn,
            Self::Bad => p.bad,
            Self::Info => p.accent,
            Self::Neutral => p.muted,
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Good => icon::CHECK_CIRCLE,
            Self::Warn => icon::WARNING,
            Self::Bad => icon::X_CIRCLE,
            Self::Info => icon::INFO,
            Self::Neutral => icon::MINUS_CIRCLE,
        }
    }
}

pub fn focus_ring(ui: &Ui, r: &Response, rect: Rect, radius: u8) {
    if r.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(1.0),
            radius + 1,
            Stroke::new(2.0, pal(ui).accent),
            StrokeKind::Outside,
        );
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t)
}

/// `blocked`: why the button cannot be used now; shown on hover.
pub fn button_if(
    ui: &mut Ui,
    blocked: Option<&str>,
    kind: Kind,
    icon: &str,
    label: &str,
) -> Response {
    let p = pal(ui);
    let font = if kind == Kind::Primary {
        theme::semi(BODY)
    } else {
        theme::body(BODY)
    };
    let fg = match kind {
        _ if blocked.is_some() => p.muted,
        Kind::Primary => p.on_accent,
        Kind::Danger => p.bad,
        _ => p.text,
    };
    let text = ui.painter().layout_no_wrap(label.to_owned(), font, fg);
    let glyph = (!icon.is_empty()).then(|| {
        ui.painter()
            .layout_no_wrap(icon.to_owned(), theme::body(16.0), fg)
    });
    let gw = glyph.as_ref().map_or(0.0, |g| {
        g.size().x + if label.is_empty() { 0.0 } else { 6.0 }
    });
    let width = (text.size().x + gw + 24.0).max(HEIGHT);
    let sense = if blocked.is_some() {
        Sense::hover()
    } else {
        Sense::click()
    };
    let (rect, r) = ui.allocate_exact_size(vec2(width, HEIGHT), sense);
    let name = if label.is_empty() { icon } else { label };
    r.widget_info(|| WidgetInfo::labeled(Role::Button, blocked.is_none() && ui.is_enabled(), name));
    if ui.is_rect_visible(rect) {
        let hover = ui
            .ctx()
            .animate_bool(r.id, r.hovered() && blocked.is_none());
        let down = r.is_pointer_button_down_on();
        let (mut fill, stroke) = match kind {
            Kind::Primary => (mix(p.accent, p.text, hover * 0.16), Stroke::NONE),
            Kind::Secondary => (mix(p.surface, p.raised, hover), Stroke::new(1.0, p.line)),
            Kind::Danger => (
                mix(p.surface, p.raised, hover),
                Stroke::new(1.0, mix(p.line, p.bad, 0.6)),
            ),
            Kind::Ghost => (mix(Color32::TRANSPARENT, p.raised, hover), Stroke::NONE),
        };
        if down {
            fill = mix(fill, p.bg, 0.3);
        }
        let stroke = if blocked.is_some() {
            fill = if kind == Kind::Ghost {
                Color32::TRANSPARENT
            } else {
                p.raised.gamma_multiply(0.5)
            };
            Stroke::new(1.0, p.line.gamma_multiply(0.6))
        } else {
            stroke
        };
        if kind == Kind::Primary && blocked.is_none() {
            let lift = if ui.visuals().dark_mode { 0.35 } else { 0.14 };
            let end = mix(fill, Color32::WHITE, lift);
            decor::gradient(ui.painter(), rect, 8.0, fill, end, 0.0);
        } else {
            ui.painter()
                .rect(rect, 8.0, fill, stroke, StrokeKind::Inside);
        }
        let mut x = rect.center().x - (text.size().x + gw) / 2.0;
        if let Some(g) = glyph {
            ui.painter()
                .galley(pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
            x += gw;
        }
        ui.painter()
            .galley(pos2(x, rect.center().y - text.size().y / 2.0), text, fg);
        focus_ring(ui, &r, rect, 6);
    }
    match blocked {
        Some(why) => r.on_hover_text(why),
        None => r,
    }
}

pub fn button(ui: &mut Ui, kind: Kind, icon: &str, label: &str) -> Response {
    button_if(ui, None, kind, icon, label)
}

/// Icon only: `name` is the tooltip and the accessible name.
pub fn icon_button(ui: &mut Ui, icon: &str, name: &str) -> Response {
    toggle_button(ui, icon, name, false)
}

pub fn toggle_button(ui: &mut Ui, icon: &str, name: &str, on: bool) -> Response {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), on, name));
    if ui.is_rect_visible(rect) {
        let hover = ui.ctx().animate_bool(r.id, r.hovered());
        let fill = if r.is_pointer_button_down_on() {
            p.line
        } else {
            mix(Color32::TRANSPARENT, p.raised, hover)
        };
        ui.painter().rect_filled(rect, 6.0, fill);
        let fg = if on {
            p.accent
        } else if r.hovered() {
            p.text
        } else {
            p.muted
        };
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            icon,
            theme::body(16.0),
            fg,
        );
        focus_ring(ui, &r, rect, 6);
    }
    r.on_hover_text(name)
}

/// The read-again button. Its arrow turns while a read is running.
pub fn refresh_button(ui: &mut Ui, name: &str, busy: bool) -> Response {
    if !busy {
        return icon_button(ui, icon::ARROW_CLOCKWISE, name);
    }
    let r = icon_button(ui, "", "Reading…");
    let color = pal(ui).accent;
    let arrow = icon::ARROW_CLOCKWISE.to_owned();
    let galley = ui.painter().layout_no_wrap(arrow, theme::body(16.0), color);
    let turn = (ui.input(|i| i.time) % 1.0) as f32 * std::f32::consts::TAU;
    let at = r.rect.center() - galley.size() / 2.0;
    ui.painter().add(
        egui::epaint::TextShape::new(at, galley, color)
            .with_angle_and_anchor(turn, Align2::CENTER_CENTER),
    );
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(33));
    r
}

pub fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    name: &str,
    value: &mut T,
    options: &[(T, &str)],
) -> bool {
    let p = pal(ui);
    let mut changed = false;
    let galleys: Vec<_> = options
        .iter()
        .map(|(v, label)| {
            let (font, fg) = if v == value {
                (theme::semi(BODY), p.text)
            } else {
                (theme::body(BODY), p.muted)
            };
            ui.painter().layout_no_wrap((*label).to_owned(), font, fg)
        })
        .collect();
    // Segments give up padding before they would be cut off.
    let words: f32 = galleys.iter().map(|g| g.size().x).sum();
    let pad = ((ui.available_width() - 4.0 - words) / options.len() as f32).clamp(8.0, 24.0);
    let total: f32 = words + pad * options.len() as f32 + 4.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, HEIGHT), Sense::hover());
    ui.painter().rect(
        rect,
        6.0,
        p.bg,
        Stroke::new(1.0, p.line),
        StrokeKind::Inside,
    );
    let mut x = rect.left() + 2.0;
    for ((v, label), galley) in options.iter().zip(galleys) {
        let seg = Rect::from_min_size(
            pos2(x, rect.top() + 2.0),
            vec2(galley.size().x + pad, HEIGHT - 4.0),
        );
        x = seg.right();
        let r = ui.interact(seg, ui.scope_id().with((name, *label)), Sense::click());
        let selected = *v == *value;
        r.widget_info(|| {
            WidgetInfo::selected(Role::RadioButton, ui.is_enabled(), selected, *label)
        });
        let hover = ui.ctx().animate_bool(r.id, r.hovered());
        if selected {
            ui.painter()
                .rect_filled(seg, 4.0, p.accent.gamma_multiply(0.20));
            ui.painter().hline(
                seg.x_range().shrink(8.0),
                seg.bottom() - 1.0,
                Stroke::new(2.0, p.accent),
            );
        } else if hover > 0.0 {
            ui.painter()
                .rect_filled(seg, 4.0, p.raised.gamma_multiply(hover * 0.6));
        }
        ui.painter()
            .galley(seg.center() - galley.size() / 2.0, galley, p.text);
        focus_ring(ui, &r, seg, 4);
        if r.clicked() && !selected {
            *value = *v;
            changed = true;
        }
    }
    changed
}

/// An on/off switch with its label to the right. The whole row is clickable.
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let p = pal(ui);
    let text = (!label.is_empty()).then(|| {
        ui.painter()
            .layout_no_wrap(label.to_owned(), theme::body(BODY), p.text)
    });
    let width = 36.0 + text.as_ref().map_or(0.0, |t| t.size().x + 10.0);
    let (rect, mut r) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    r.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, label));
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool(r.id, *on);
        let track =
            Rect::from_min_size(pos2(rect.left(), rect.center().y - 10.0), vec2(36.0, 20.0));
        let border = if r.hovered() { p.muted } else { p.bar };
        ui.painter().rect(
            track,
            10.0,
            mix(p.bg, p.accent, t),
            Stroke::new(1.0, mix(border, p.accent, t)),
            StrokeKind::Inside,
        );
        let knob = pos2(
            egui::lerp(track.left() + 10.0..=track.right() - 10.0, t),
            track.center().y,
        );
        ui.painter()
            .circle_filled(knob, 7.0, mix(p.muted, p.on_accent, t));
        if let Some(text) = text {
            ui.painter().galley(
                pos2(track.right() + 10.0, rect.center().y - text.size().y / 2.0),
                text,
                p.text,
            );
        }
        focus_ring(ui, &r, track, 10);
    }
    r
}

/// A row in a menu or a list: full width, selected rows are marked by a bar and a check.
pub fn menu_item(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let p = pal(ui);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), theme::body(BODY), p.text);
    let width = (galley.size().x + 44.0).max(ui.available_width());
    let (rect, r) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), selected, label));
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 4.0, p.raised);
    }
    ui.painter().galley(
        pos2(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0),
        galley,
        p.text,
    );
    if selected {
        ui.painter().text(
            rect.right_center() - vec2(10.0, 0.0),
            Align2::RIGHT_CENTER,
            icon::CHECK,
            theme::body(15.0),
            p.accent,
        );
    }
    focus_ring(ui, &r, rect.shrink(1.0), 4);
    r
}

pub fn popup_frame(p: &Pal) -> Frame {
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(8)
        .inner_margin(4)
        .shadow(egui::Shadow {
            offset: [0, 4],
            blur: 16,
            spread: 0,
            color: Color32::from_black_alpha(80),
        })
}

/// The id of the popup a `select` with this salt opens (for screenshots).
pub fn select_popup_id(salt: &str) -> Id {
    Id::unique(("select", salt))
}

/// Drop-down with one choice. `name` is its accessible name.
pub fn select(
    ui: &mut Ui,
    salt: &str,
    name: &str,
    value: &mut usize,
    options: &[String],
    width: f32,
) -> bool {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::click());
    let current = options.get(*value).map_or("", String::as_str);
    r.widget_info(|| {
        WidgetInfo::labeled(
            Role::ComboBox,
            ui.is_enabled(),
            format!("{name}: {current}"),
        )
    });
    let popup = select_popup_id(salt);
    let open = egui::Popup::is_id_open(ui.ctx(), popup);
    let hover = ui.ctx().animate_bool(r.id, r.hovered() || open);
    ui.painter().rect(
        rect,
        6.0,
        mix(p.surface, p.raised, hover),
        Stroke::new(1.0, if open { p.accent } else { p.line }),
        StrokeKind::Inside,
    );
    let inner = Rect::from_min_max(rect.min + vec2(10.0, 0.0), rect.max - vec2(30.0, 0.0));
    let galley = elided(ui, current, theme::body(BODY), p.text, inner.width());
    let cut = galley.elided;
    ui.painter().galley(
        pos2(inner.left(), rect.center().y - galley.size().y / 2.0),
        galley,
        p.text,
    );
    ui.painter().text(
        rect.right_center() - vec2(10.0, 0.0),
        Align2::RIGHT_CENTER,
        icon::CARET_DOWN,
        theme::body(14.0),
        p.muted,
    );
    focus_ring(ui, &r, rect, 6);
    let r = if cut && !open {
        r.on_hover_text(current)
    } else {
        r
    };
    let mut changed = false;
    egui::Popup::from_toggle_button_response(&r)
        .id(popup)
        .frame(popup_frame(p))
        .gap(4.0)
        .width(width - 10.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            ui.set_min_width(width - 10.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::ScrollArea::vertical()
                .max_height(280.0)
                .show(ui, |ui| {
                    for (i, o) in options.iter().enumerate() {
                        let item = menu_item(ui, o, i == *value);
                        if r.clicked() && i == *value {
                            item.request_focus();
                        }
                        if item.clicked() {
                            changed = i != *value;
                            *value = i;
                        }
                    }
                });
        });
    changed
}

/// A button that opens a menu; returns the chosen item.
pub fn menu_button(
    ui: &mut Ui,
    blocked: Option<&str>,
    kind: Kind,
    icon: &str,
    label: &str,
    items: &[&str],
) -> Option<usize> {
    let p = pal(ui);
    let r = button_if(ui, blocked, kind, icon, label);
    let mut chosen = None;
    egui::Popup::from_toggle_button_response(&r)
        .frame(popup_frame(p))
        .gap(4.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            ui.set_min_width(180.0);
            ui.set_max_width(220.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, item) in items.iter().enumerate() {
                if menu_item(ui, item, false).clicked() {
                    chosen = Some(i);
                }
            }
        });
    chosen
}

pub fn text_field(
    ui: &mut Ui,
    id: Id,
    name: &str,
    text: &mut String,
    hint: &str,
    icon: &str,
    width: f32,
) -> Response {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
    let focused = ui.memory(|m| m.has_focus(id));
    let stroke = if focused {
        Stroke::new(2.0, p.accent)
    } else {
        Stroke::new(1.0, p.line)
    };
    ui.painter()
        .rect(rect, 6.0, p.bg, stroke, StrokeKind::Inside);
    let mut left = rect.left() + 10.0;
    if !icon.is_empty() {
        ui.painter().text(
            pos2(left, rect.center().y),
            Align2::LEFT_CENTER,
            icon,
            theme::body(15.0),
            p.muted,
        );
        left += 22.0;
    }
    // A filter can be emptied with one click.
    let clear = icon == icon::MAGNIFYING_GLASS && !text.is_empty();
    let right = if clear { 32.0 } else { 8.0 };
    let inner = Rect::from_min_max(pos2(left, rect.top()), rect.max - vec2(right, 0.0));
    let r = ui.place(
        inner,
        egui::TextEdit::singleline(text)
            .id(id)
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .hint_text(RichText::new(hint).color(p.muted))
            .align(egui::Align2::LEFT_CENTER)
            .desired_width(inner.width()),
    );
    r.widget_info(|| WidgetInfo::labeled(Role::TextInput, ui.is_enabled(), name));
    if clear {
        let at = Rect::from_center_size(rect.right_center() - vec2(17.0, 0.0), Vec2::splat(28.0));
        if ui
            .place(at, |ui: &mut Ui| icon_button(ui, icon::X, "Clear filter"))
            .clicked()
        {
            text.clear();
            ui.memory_mut(|m| m.request_focus(id));
        }
    }
    r
}

/// A number typed into a small field; keeps the old value while the text is not a number in
/// `range`. True once the field was left like that, so the caller can say what is allowed.
pub fn number_field(
    ui: &mut Ui,
    id: Id,
    name: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
) -> bool {
    let mut text = ui
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| format!("{value}"));
    let r = text_field(ui, id, name, &mut text, "", "", 72.0);
    let typed = text.trim().parse::<f64>().ok();
    let typed = typed.filter(|n| range.contains(n));
    if let Some(n) = typed {
        *value = n;
    }
    let refused = id.with("refused");
    if r.has_focus() {
        ui.data_mut(|d| {
            d.insert_temp(id, text);
            d.insert_temp(refused, typed.is_none());
        });
        false
    } else {
        ui.data_mut(|d| d.remove::<String>(id));
        ui.data(|d| d.get_temp(refused)).unwrap_or(false)
    }
}

pub fn card_frame(p: &Pal) -> Frame {
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(12)
        .inner_margin(16)
        .shadow(egui::Shadow {
            offset: [0, 4],
            blur: 16,
            spread: 0,
            color: p.shadow,
        })
}

/// A card that fills the available width.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let shown = card_frame(pal(ui)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        add(ui)
    });
    accent_bar(ui, shown.response.rect);
    shown.inner
}

/// A short bar of the page's colour on the top edge of a card.
pub fn accent_bar(ui: &Ui, card: Rect) {
    let [from, to] = decor::page_hue(ui).arc(ui.visuals().dark_mode);
    let bar = Rect::from_min_size(pos2(card.left() + 16.0, card.top()), vec2(56.0, 3.0));
    decor::gradient(ui.painter(), bar, 1.5, from, to, 0.0);
}

pub fn section_title(ui: &mut Ui, text: &str) -> Response {
    ui.horizontal(|ui| {
        if let Some((glyph, hue)) = decor::of_title(text) {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
            decor::tile(ui.painter(), rect, hue, glyph);
        }
        ui.label(RichText::new(text).font(theme::semi(SECTION)))
    })
    .inner
}

pub fn caption(ui: &mut Ui, text: impl Into<String>) -> Response {
    let p = pal(ui);
    ui.add(egui::Label::new(RichText::new(text).size(CAPTION).color(p.muted)).wrap())
}

pub fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    let p = pal(ui);
    ui.add(egui::Label::new(RichText::new(text).color(p.muted)).wrap())
}

/// Text on one line, cut with "…" at `width`.
pub fn elided(
    ui: &Ui,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Status is always an icon and a word, never colour alone.
pub fn badge(ui: &mut Ui, tone: Tone, text: &str) -> Response {
    let p = pal(ui);
    let color = tone.color(p);
    let galley = ui.painter().layout_no_wrap(
        format!("{} {text}", tone.icon()),
        theme::semi(CAPTION),
        color,
    );
    let (rect, r) = ui.allocate_exact_size(galley.size() + vec2(14.0, 6.0), Sense::hover());
    r.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    ui.painter().rect(
        rect,
        11.0,
        color.gamma_multiply(0.10),
        Stroke::new(1.0, color.gamma_multiply(0.45)),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
    r
}

/// A result line with icon, word and explanation across the full width.
pub fn banner(ui: &mut Ui, tone: Tone, text: &str) {
    let p = pal(ui);
    let color = tone.color(p);
    Frame::new()
        .fill(p.surface.lerp_to_gamma(color, 0.10))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.55)))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tone.icon()).size(20.0).color(color));
                ui.add(egui::Label::new(RichText::new(text).font(theme::semi(SECTION))).wrap());
            });
        });
}

pub fn progress(ui: &mut Ui, fraction: f32, tone: Tone, name: &str, width: f32) -> Response {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(width, 10.0), Sense::hover());
    r.widget_info(|| {
        WidgetInfo::labeled(
            Role::ProgressIndicator,
            true,
            format!("{name}: {:.0}%", fraction * 100.0),
        )
    });
    ui.painter().rect_filled(rect, 5.0, p.track);
    if fraction > 0.0 {
        let fill = Rect::from_min_size(
            rect.min,
            vec2(rect.width() * fraction.min(1.0), rect.height()),
        );
        // Information takes the page's colour; a warning keeps its own.
        let [from, to] = if tone == Tone::Info {
            decor::page_hue(ui).arc(ui.visuals().dark_mode)
        } else {
            [mix(tone.color(p), p.track, 0.25), tone.color(p)]
        };
        decor::gradient(ui.painter(), fill, 5.0, from, to, 0.0);
    }
    r
}

/// Icon, one sentence, at most one action. Returns true when the action is used.
pub fn empty(ui: &mut Ui, icon: &str, sentence: &str, action: Option<&str>) -> bool {
    let p = pal(ui);
    let mut used = false;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.18).clamp(16.0, 120.0));
        ui.label(RichText::new(icon).size(40.0).color(p.muted));
        ui.add_space(4.0);
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(440.0));
            ui.add(egui::Label::new(RichText::new(sentence).size(SECTION).color(p.muted)).wrap());
        });
        if let Some(action) = action {
            ui.add_space(8.0);
            used = button(ui, Kind::Secondary, "", action).clicked();
        }
    });
    used
}

/// Named steps, shown only after 300 ms so fast loads do not flash.
pub fn loading(ui: &mut Ui, text: &str, elapsed: std::time::Duration) {
    if elapsed.as_millis() < 300 {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(300));
        return;
    }
    let p = pal(ui);
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.18).clamp(16.0, 120.0));
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            icon::HOURGLASS_MEDIUM,
            theme::body(36.0),
            p.accent,
        );
        ui.add_space(4.0);
        ui.label(RichText::new(text).size(SECTION).color(p.muted));
    });
}

/// What failed, the message, what to do, Retry.
pub fn error(ui: &mut Ui, what: &str, message: &str, todo: &str) -> bool {
    let p = pal(ui);
    let mut retry = false;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.18).clamp(16.0, 120.0));
        ui.label(RichText::new(icon::WARNING_OCTAGON).size(40.0).color(p.bad));
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(520.0));
            ui.label(RichText::new(what).font(theme::semi(SECTION)));
            ui.add(
                egui::Label::new(
                    RichText::new(message)
                        .font(theme::mono(13.0))
                        .color(p.muted),
                )
                .wrap(),
            );
            ui.add(egui::Label::new(RichText::new(todo).color(p.muted)).wrap());
        });
        ui.add_space(8.0);
        retry = button(ui, Kind::Secondary, icon::ARROW_CLOCKWISE, "Retry").clicked();
    });
    retry
}

/// A centred dialog over a dimmed window. Returns true when it should close (Esc, outside, ×).
pub fn modal(ctx: &egui::Context, title: &str, width: f32, add: impl FnOnce(&mut Ui)) -> bool {
    let p = if ctx.theme() == egui::Theme::Dark {
        &theme::DARK
    } else {
        &theme::LIGHT
    };
    let width = width.min(ctx.content_rect().width() - 64.0);
    let response = egui::Modal::new(Id::unique(("modal", title)))
        .backdrop_color(Color32::from_black_alpha(140))
        .frame(popup_frame(p).inner_margin(20))
        .show(ctx, |ui| {
            ui.set_width(width);
            let mut close = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).font(theme::semi(18.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = icon_button(ui, icon::X, "Close").clicked();
                });
            });
            ui.add_space(4.0);
            add(ui);
            if close {
                ui.close();
            }
        });
    response.should_close()
}

/// Field and value in two columns, values wrap.
pub fn definitions<'a>(
    ui: &mut Ui,
    rows: impl Iterator<Item = (&'a str, WidgetText)>,
    label_width: f32,
) {
    let p = pal(ui);
    ui.spacing_mut().item_spacing.y = 6.0;
    for (i, (name, value)) in rows.enumerate() {
        let tint = ui.painter().add(egui::Shape::Noop);
        let row = ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2(label_width, 20.0),
                egui::Layout::left_to_right(egui::Align::Min),
                |ui| {
                    ui.set_width(label_width);
                    ui.add(egui::Label::new(RichText::new(name).color(p.muted)).wrap());
                },
            );
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(value).wrap().selectable(true));
            });
        });
        if i % 2 == 0 {
            let band = row.response.rect.expand2(vec2(6.0, 3.0));
            let shape = egui::Shape::rect_filled(band, 4.0, p.raised.gamma_multiply(0.45));
            ui.painter().set(tint, shape);
        }
    }
}

/// A short note in a filled pill, only as tall as its text.
pub fn pill(ui: &mut Ui, text: &str) {
    let p = pal(ui);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), theme::semi(CAPTION), p.accent);
    let (rect, r) = ui.allocate_exact_size(galley.size() + vec2(20.0, 8.0), Sense::hover());
    r.widget_info(|| WidgetInfo::labeled(Role::Label, true, text));
    ui.painter()
        .rect_filled(rect, rect.height() / 2.0, p.raised);
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, p.accent);
}

/// A label and a control on one line, centred on each other.
pub fn row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = vec2(ui.available_width(), HEIGHT);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), add)
        .inner
}

/// The scrolling part of a page. The bar sits in the margin to the right, so what scrolls stays
/// as wide as the header above it.
pub fn page_scroll(
    ui: &mut Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    add: impl FnOnce(&mut Ui),
) {
    const BAR: f32 = 18.0;
    let mut rect = ui.available_rect_before_wrap();
    let width = rect.width();
    rect.max.x += BAR;
    let mut outer = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    let mut clip = outer.clip_rect();
    clip.max.x += BAR;
    outer.set_clip_rect(clip);
    egui::ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink(false)
        .show(&mut outer, |ui| {
            ui.set_max_width(width);
            add(ui);
        });
}
