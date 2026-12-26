//! Tokens, fonts and the two egui styles. Every colour in the app comes from `Pal`.
use eframe::egui::{
    self, style::ScrollStyle, Color32, Context, CornerRadius, FontData, FontDefinitions,
    FontFamily, FontId, Margin, Shadow, Stroke, TextStyle, Theme, Visuals,
};
use std::sync::Arc;

pub struct Pal {
    pub nav: Color32,
    pub bg: Color32,
    pub surface: Color32,
    pub raised: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    /// Other machines in a ranking.
    pub bar: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub series: [Color32; 6],
}

const fn c(h: u32) -> Color32 {
    Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8)
}

pub const DARK: Pal = Pal {
    nav: c(0x0A0E11),
    bg: c(0x0E1317),
    surface: c(0x141A1F),
    raised: c(0x1B242B),
    line: c(0x26313A),
    text: c(0xE6ECEF),
    muted: c(0x9AA8B1),
    accent: c(0x38BDD6),
    on_accent: c(0x07171B),
    bar: c(0x5F707B),
    good: c(0x4FBF7B),
    warn: c(0xE5B03C),
    bad: c(0xF0655F),
    series: [
        c(0x3987C9),
        c(0xD9772F),
        c(0x1FA98A),
        c(0xC99412),
        c(0xD65A93),
        c(0x8F83EA),
    ],
};

pub const LIGHT: Pal = Pal {
    nav: c(0xE9EDEF),
    bg: c(0xF4F6F7),
    surface: c(0xFFFFFF),
    raised: c(0xE4E9EC),
    line: c(0xD5DCE0),
    text: c(0x14202A),
    muted: c(0x55646E),
    accent: c(0x0A7C93),
    on_accent: c(0xFFFFFF),
    bar: c(0x7F8E98),
    good: c(0x1B7A43),
    warn: c(0x8A5A00),
    bad: c(0xC3352F),
    series: [
        c(0x2370B8),
        c(0xD9661F),
        c(0x0E9A7C),
        c(0xB98200),
        c(0xC94C85),
        c(0x6A54D6),
    ],
};

pub fn pal(ui: &egui::Ui) -> &'static Pal {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn body(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
pub fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semi".into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub const TITLE: f32 = 24.0;
pub const SECTION: f32 = 16.0;
pub const BODY: f32 = 14.5;
pub const TABLE: f32 = 13.5;
pub const CAPTION: f32 = 12.5;

pub fn install(ctx: &Context) {
    let mut f = FontDefinitions::default();
    for (name, bytes) in [
        (
            "plex",
            include_bytes!("../assets/fonts/IBMPlexSansCondensed-Regular.ttf").as_slice(),
        ),
        (
            "plex-semi",
            include_bytes!("../assets/fonts/IBMPlexSansCondensed-SemiBold.ttf").as_slice(),
        ),
        (
            "plex-mono",
            include_bytes!("../assets/fonts/IBMPlexMono-Medium.ttf").as_slice(),
        ),
    ] {
        f.font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    egui_phosphor::add_to_fonts(&mut f, egui_phosphor::Variant::Regular);
    f.families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "plex".into());
    let mono = f.families.entry(FontFamily::Monospace).or_default();
    mono.insert(0, "plex-mono".into());
    mono.insert(1, "phosphor".into());
    let mut semi = f.families[&FontFamily::Proportional].clone();
    semi.insert(0, "plex-semi".into());
    f.families.insert(FontFamily::Name("semi".into()), semi);
    ctx.set_fonts(f);

    for (theme, p) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
        ctx.style_mut_of(theme, |s| style(s, theme, p));
    }
}

fn style(s: &mut egui::Style, theme: Theme, p: &Pal) {
    s.text_styles = [
        (TextStyle::Heading, semi(TITLE)),
        (TextStyle::Body, body(BODY)),
        (TextStyle::Button, body(BODY)),
        (TextStyle::Small, body(CAPTION)),
        (TextStyle::Monospace, mono(13.0)),
    ]
    .into();
    s.animation_time = 0.12;
    s.interaction.selectable_labels = false;
    s.interaction.tooltip_delay = 0.35;
    let sp = &mut s.spacing;
    sp.item_spacing = egui::vec2(8.0, 8.0);
    sp.button_padding = egui::vec2(12.0, 6.0);
    sp.interact_size = egui::vec2(32.0, 20.0);
    sp.menu_margin = Margin::same(4);
    sp.tooltip_width = 360.0;
    sp.scroll = ScrollStyle {
        floating_allocated_width: 8.0,
        ..ScrollStyle::thin()
    };

    let dark = theme == Theme::Dark;
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let radius = CornerRadius::same(6);
    let line = Stroke::new(1.0, p.line);
    // Controls that wait for a running test must stay readable.
    v.disabled_alpha = 0.65;
    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.window_stroke = line;
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(8);
    v.extreme_bg_color = p.bg;
    v.faint_bg_color = p.raised.gamma_multiply(0.45);
    v.selection.bg_fill = if dark {
        p.raised
    } else {
        Color32::from_rgb(0xD3, 0xE7, 0xEC)
    };
    v.selection.stroke = Stroke::new(1.0, p.text);
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.bad;
    v.weak_text_color = Some(p.muted);
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(if dark { 110 } else { 40 }),
    };
    v.window_shadow = v.popup_shadow;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = radius;
        w.fg_stroke = Stroke::new(1.0, p.text);
        w.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_fill = p.surface;
    v.widgets.noninteractive.weak_bg_fill = p.surface;
    v.widgets.noninteractive.bg_stroke = line;
    v.widgets.inactive.bg_fill = p.line;
    v.widgets.inactive.weak_bg_fill = p.raised;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.bg_fill = p.raised;
    v.widgets.hovered.weak_bg_fill = p.raised;
    v.widgets.hovered.bg_stroke = line;
    v.widgets.active.bg_fill = p.accent;
    v.widgets.active.weak_bg_fill = p.raised;
    v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
    v.table.header_fill = p.surface;
    v.table.header_stroke = line;
    v.table.row_stroke = Stroke::new(1.0, p.line.gamma_multiply(0.55));
    v.table.striped = false;
    v.table.resize_stroke = Some(Stroke::new(1.0, p.line.gamma_multiply(0.55)));
    v.table.hovered_row_fill = Some(p.raised.gamma_multiply(0.6));
    v.table.cell_margin = Margin::symmetric(8, 0);
    s.visuals = v;
}
