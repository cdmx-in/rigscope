//! Hardware, Software and System: a section list by id prefix, a table on the right.
use crate::app::{App, Page};
use crate::decor;
use crate::pages::overview;
use crate::table;
use crate::theme::{self, pal, BODY, CAPTION};
use crate::widgets::{self, Kind};
use eframe::egui::{
    self, pos2, vec2, Frame, Id, Margin, Panel, RichText, Role, Sense, Ui, WidgetInfo,
};
use egui_phosphor::regular as icon;
use rig_core::Section;
use std::collections::HashMap;

#[derive(Default)]
pub struct State {
    pub selected: HashMap<Page, String>,
    pub filter: String,
    pub table: table::State,
}

pub fn prefix(page: Page) -> &'static str {
    match page {
        Page::Software => "software/",
        Page::System => "system/",
        _ => "hardware/",
    }
}

/// The section shown: the chosen one, or the first that has filter hits.
fn current<'a>(list: &[&'a Section], chosen: Option<&String>, filter: &str) -> Option<&'a Section> {
    let hits = |s: &Section| filter.is_empty() || s.rows.iter().any(|r| table::matches(r, filter));
    list.iter()
        .find(|s| Some(&s.id) == chosen && hits(s))
        .or_else(|| list.iter().find(|s| hits(s)))
        .or_else(|| list.first())
        .copied()
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let viewing = app.viewing.clone();
    let own = app.sections.clone();
    let sections: &[Section] = viewing
        .as_deref()
        .map_or(own.as_slice(), |v| v.sections.as_slice());
    let list: Vec<&Section> = sections
        .iter()
        .filter(|s| s.id.starts_with(prefix(app.page)))
        .collect();
    let filter = app.inventory.filter.clone();
    let shown = current(&list, app.inventory.selected.get(&app.page), &filter);

    let context = match &viewing {
        Some(v) => format!("{} · read {}", v.host, rig_report::local_time(v.taken_unix)),
        None if app.taken > 0 => {
            format!("{} · read {}", app.host, rig_report::local_time(app.taken))
        }
        None => app.host.clone(),
    };
    let narrow = ui.available_width() < 760.0;
    app.header(ui, &context, |app, ui| {
        let reading = app.inventory_job.is_some();
        if viewing.is_none() && widgets::refresh_button(ui, "Read again (F5)", reading).clicked() {
            app.refresh();
        }
        let exportable = shown.filter(|s| !s.rows.is_empty());
        if narrow {
            let r = widgets::icon_button(ui, icon::EXPORT, "Export this table as CSV");
            if r.clicked() {
                export(app, exportable);
            }
        } else if widgets::button_if(
            ui,
            exportable.is_none().then_some("Nothing to export"),
            Kind::Secondary,
            icon::EXPORT,
            "Export CSV",
        )
        .clicked()
        {
            export(app, exportable);
        }
        let id = Id::unique("inventory-filter");
        widgets::text_field(
            ui,
            id,
            "Filter",
            &mut app.inventory.filter,
            "Filter all tables",
            icon::MAGNIFYING_GLASS,
            if narrow { 170.0 } else { 240.0 },
        );
        if std::mem::take(&mut app.focus_filter) {
            ui.memory_mut(|m| m.request_focus(id));
        }
    });

    if let Some(v) = &viewing {
        breadcrumb(app, ui, &v.host);
    } else {
        overview::refresh_failed(app, ui);
    }
    if list.is_empty() {
        if app.inventory_job.is_some() {
            let since = app
                .inventory_job
                .as_ref()
                .map(|j| j.started.elapsed())
                .unwrap_or_default();
            widgets::loading(
                ui,
                "Reading hardware, software and system, about 10 s",
                since,
            );
        } else if app.inventory_crashed {
            if widgets::error(
                ui,
                "Reading this PC failed",
                "The inventory task stopped unexpectedly.",
                "Details are in crash.log in the data folder.",
            ) {
                app.refresh();
            }
        } else if widgets::empty(
            ui,
            icon::PACKAGE,
            "Nothing was read for this page.",
            viewing.is_none().then_some("Read again"),
        ) {
            app.refresh();
        }
        return;
    }

    Panel::left("sections")
        .exact_size(if narrow { 208.0 } else { 232.0 })
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().inner_margin(Margin {
            right: 12,
            ..Margin::ZERO
        }))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for s in &list {
                        let count = if filter.is_empty() {
                            (s.columns != ["Field", "Value"]).then_some(s.rows.len())
                        } else {
                            Some(s.rows.iter().filter(|r| table::matches(r, &filter)).count())
                        };
                        let selected = shown.is_some_and(|c| c.id == s.id);
                        if side_item(
                            ui,
                            &s.title,
                            count,
                            selected,
                            !filter.is_empty() && count == Some(0),
                        )
                        .clicked()
                        {
                            app.inventory.selected.insert(app.page, s.id.clone());
                            app.inventory.table = Default::default();
                        }
                    }
                });
        });
    let Some(section) = shown else { return };
    egui::CentralPanel::default()
        .frame(Frame::NONE)
        .show(ui, |ui| {
            widgets::section_title(ui, &section.title);
            if section.columns == ["Field", "Value"] {
                table::definitions(ui, section, &filter);
            } else {
                table::show(ui, &section.id, section, &filter, &mut app.inventory.table);
            }
        });
}

/// Above another computer's inventory: the way back to the list, and which part is shown.
/// Audit keeps its tab, filter, sort and row.
fn breadcrumb(app: &mut App, ui: &mut Ui, host: &str) {
    ui.horizontal(|ui| {
        if widgets::button(ui, Kind::Ghost, icon::ARROW_LEFT, "Audit").clicked() {
            app.page = Page::Audit;
            app.viewing = None;
        }
        widgets::muted(ui, icon::CARET_RIGHT);
        ui.label(RichText::new(host).font(theme::semi(BODY)));
        ui.add_space(8.0);
        let parts = [Page::Hardware, Page::Software, Page::System].map(|p| (p, p.title()));
        if widgets::segmented(ui, "Part of this computer", &mut app.page, &parts) {
            app.inventory.table = Default::default();
        }
    });
    ui.add_space(4.0);
}

fn export(app: &mut App, section: Option<&Section>) {
    let Some(s) = section.cloned() else { return };
    let rows = table::order(&s, &app.inventory.filter, app.inventory.table.sort);
    let name = format!("{}.csv", s.id.replace('/', "-"));
    app.save_text(name, move || table::csv(&s, &rows));
}

/// A row of a list on the left of a page: title and a count.
pub fn side_item(
    ui: &mut Ui,
    title: &str,
    count: Option<usize>,
    selected: bool,
    faded: bool,
) -> egui::Response {
    let p = pal(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, title));
    let hover = ui.ctx().animate_bool(r.id, r.hovered());
    let (glyph, hue) = decor::of_title(title).unwrap_or((icon::LIST, decor::SLATE));
    let dark = ui.visuals().dark_mode;
    if selected {
        let strength = if dark { 0.45 } else { 0.24 };
        let from = p.bg.lerp_to_gamma(hue.mid, strength);
        let to = p.bg.lerp_to_gamma(hue.mid, strength * 0.25);
        decor::gradient(ui.painter(), rect, 8.0, from, to, 0.0);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(pos2(rect.left(), rect.center().y - 10.0), vec2(4.0, 20.0)),
            2.0,
            hue.ink(dark),
        );
    } else if hover > 0.0 {
        ui.painter()
            .rect_filled(rect, 6.0, p.raised.gamma_multiply(hover * 0.7));
    }
    let color = if faded {
        p.muted.gamma_multiply(0.6)
    } else if selected {
        p.text
    } else {
        p.muted
    };
    let tile = egui::Rect::from_center_size(
        pos2(rect.left() + 20.0, rect.center().y),
        egui::Vec2::splat(22.0),
    );
    decor::tile(ui.painter(), tile, hue, glyph);
    let mut room = rect.width() - 46.0;
    if let Some(n) = count {
        let g = ui.painter().layout_no_wrap(
            crate::app::thousands(n as f64, 0),
            theme::mono(CAPTION),
            p.muted,
        );
        room -= g.size().x + 6.0;
        ui.painter().galley(
            pos2(
                rect.right() - 8.0 - g.size().x,
                rect.center().y - g.size().y / 2.0,
            ),
            g,
            p.muted,
        );
    }
    let font = if selected {
        theme::semi(14.0)
    } else {
        theme::body(14.0)
    };
    let g = widgets::elided(ui, title, font, color, room);
    let cut = g.elided;
    ui.painter().galley(
        pos2(rect.left() + 38.0, rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    widgets::focus_ring(ui, &r, rect.shrink(1.0), 6);
    if cut {
        r.on_hover_text(title)
    } else {
        r
    }
}
