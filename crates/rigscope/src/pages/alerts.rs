//! Alert rules and the alerts fired while the window is open.
use crate::app::{self, App};
use crate::table;
use crate::theme::{pal, CAPTION};
use crate::widgets::{self, Kind};
use eframe::egui::{self, Id, RichText, Ui};
use egui_phosphor::regular as icon;
use rig_core::Section;
use rig_report::{Alert, Rule, When};

/// The dialog's copy of a rule, with numbers as text.
pub struct Draft {
    /// None = a new rule.
    pub index: Option<usize>,
    pub rule: Rule,
    above: String,
    below: String,
    seconds: String,
    values: String,
    /// Focus goes back here when the dialog closes.
    back: Option<Id>,
}

#[derive(Default)]
pub struct State {
    pub editing: Option<Draft>,
    refocus: Option<Id>,
    pub table: table::State,
}

pub fn draft(rule: Rule, index: Option<usize>, back: Option<Id>) -> Draft {
    let number = |v: &Option<f64>| v.map_or_else(String::new, |v| v.to_string());
    let (above, below, seconds, values) = match &rule.when {
        When::Reading {
            above,
            below,
            for_seconds,
            ..
        } => (
            number(above),
            number(below),
            for_seconds.to_string(),
            String::new(),
        ),
        When::Cell { is, .. } => (String::new(), String::new(), String::new(), is.join(", ")),
        When::Changed { .. } => Default::default(),
    };
    Draft {
        index,
        above,
        below,
        seconds,
        values,
        back,
        rule,
    }
}

impl Draft {
    /// The rule as typed, or what is wrong with it.
    fn finish(&self) -> Result<Rule, &'static str> {
        let number = |s: &str| {
            let s = s.trim();
            if s.is_empty() {
                Ok(None)
            } else {
                s.parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .map(Some)
                    .ok_or("Limits must be numbers.")
            }
        };
        let mut rule = self.rule.clone();
        if rule.name.trim().is_empty() {
            return Err("Give the rule a name.");
        }
        match &mut rule.when {
            When::Reading {
                id,
                above,
                below,
                for_seconds,
            } => {
                (*above, *below) = (number(&self.above)?, number(&self.below)?);
                *for_seconds = self
                    .seconds
                    .trim()
                    .parse()
                    .map_err(|_| "Seconds must be a whole number.")?;
                if id.trim().is_empty() || (above.is_none() && below.is_none()) {
                    return Err("Name a sensor and at least one limit.");
                }
            }
            When::Changed { section } if section.trim().is_empty() => {
                return Err("Name a section.")
            }
            When::Cell {
                section,
                column,
                is,
            } => {
                *is = self
                    .values
                    .split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect();
                if section.trim().is_empty() || column.trim().is_empty() || is.is_empty() {
                    return Err("Fill in the section, the column and a value.");
                }
            }
            When::Changed { .. } => {}
        }
        Ok(rule)
    }
}

fn describe(when: &When) -> String {
    match when {
        When::Reading {
            id,
            above,
            below,
            for_seconds,
        } => {
            let limits: Vec<String> = [
                above.map(|v| format!("above {v}")),
                below.map(|v| format!("below {v}")),
            ]
            .into_iter()
            .flatten()
            .collect();
            format!("{id} {} for {for_seconds} s", limits.join(" or "))
        }
        When::Changed { section } => format!("Anything under {section} changes"),
        When::Cell {
            section,
            column,
            is,
        } => format!("{section}: {column} is {}", is.join(" or ")),
    }
}

fn rules(app: &mut App, ui: &mut Ui) {
    let p = pal(ui);
    widgets::card(ui, |ui| {
        widgets::row(ui, |ui| {
            widgets::section_title(ui, "Rules");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let r = widgets::button(ui, Kind::Ghost, icon::PLUS, "Add rule");
                if r.clicked() {
                    let when = When::Reading {
                        id: "cpu/temp/".into(),
                        above: Some(90.0),
                        below: None,
                        for_seconds: 30,
                    };
                    app.alerts.editing = Some(draft(
                        Rule {
                            name: "New rule".into(),
                            enabled: true,
                            when,
                        },
                        None,
                        Some(r.id),
                    ));
                }
            });
        });
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut edit = None;
        for (i, rule) in app.settings.alerts.rules.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.set_min_height(32.0);
                let toggle = widgets::switch(ui, &mut rule.enabled, "");
                toggle.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::CheckBox, true, rule.enabled, &rule.name)
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let r = widgets::icon_button(
                        ui,
                        icon::PENCIL_SIMPLE,
                        &format!("Edit {}", rule.name),
                    );
                    if r.clicked() {
                        edit = Some(draft(rule.clone(), Some(i), Some(r.id)));
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(200.0, 20.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_width(200.0);
                                ui.add(egui::Label::new(&rule.name).truncate());
                            },
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(describe(&rule.when))
                                    .size(CAPTION)
                                    .color(p.muted),
                            )
                            .truncate(),
                        );
                    });
                });
            });
        }
        if let Some(d) = edit {
            app.alerts.editing = Some(d);
        }
    });
}

fn field(ui: &mut Ui, name: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(110.0, 20.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(110.0);
                ui.label(name);
            },
        );
        let width = ui.available_width();
        widgets::text_field(ui, Id::unique(("rule", name)), name, value, "", "", width);
    });
}

fn dialog(app: &mut App, ctx: &egui::Context) {
    let Some(mut d) = app.alerts.editing.take() else {
        return;
    };
    let mut save = false;
    let mut delete = false;
    let mut cancel = false;
    let title = if d.index.is_some() {
        "Edit rule"
    } else {
        "New rule"
    };
    let error = d.finish().err();
    let dismissed = widgets::modal(ctx, title, 460.0, |ui| {
        field(ui, "Name", &mut d.rule.name);
        match &mut d.rule.when {
            When::Reading { id, .. } => {
                field(ui, "Sensor id", id);
                field(ui, "Above", &mut d.above);
                field(ui, "Below", &mut d.below);
                field(ui, "For seconds", &mut d.seconds);
                widgets::caption(ui, "An id ending in / matches every sensor below it.");
            }
            When::Changed { section } => field(ui, "Section", section),
            When::Cell {
                section, column, ..
            } => {
                field(ui, "Section", section);
                field(ui, "Column", column);
                field(ui, "Values", &mut d.values);
                widgets::caption(ui, "Separate several values with commas.");
            }
        }
        if let Some(e) = error {
            let p = pal(ui);
            ui.label(RichText::new(format!("{} {e}", icon::WARNING)).color(p.warn));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            save = widgets::button_if(ui, error, Kind::Primary, "", "Save rule").clicked();
            cancel = widgets::button(ui, Kind::Secondary, "", "Cancel").clicked();
            if d.index.is_some() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    delete =
                        widgets::button(ui, Kind::Danger, icon::TRASH, "Delete rule").clicked();
                });
            }
        });
    });
    let rules = &mut app.settings.alerts.rules;
    if save {
        if let Ok(rule) = d.finish() {
            match d.index.and_then(|i| rules.get_mut(i)) {
                Some(slot) => *slot = rule,
                None => rules.push(rule),
            }
        }
    }
    if delete {
        if let Some(i) = d.index.filter(|i| *i < rules.len()) {
            rules.remove(i);
        }
    }
    if save || delete || cancel || dismissed {
        app.alerts.refocus = d.back;
        ctx.request_repaint();
    } else {
        app.alerts.editing = Some(d);
    }
}

fn log(app: &mut App, ui: &mut Ui) {
    let rows = app
        .alert_log
        .iter()
        .map(|a| {
            vec![
                rig_report::local_time(a.unix),
                a.host.clone(),
                a.rule.clone(),
                a.message.clone(),
            ]
        })
        .collect();
    let section = Section {
        id: "alert-log".into(),
        title: "Fired alerts".into(),
        columns: ["Time", "Computer", "Rule", "Message"]
            .map(str::to_owned)
            .to_vec(),
        rows,
        volatile: true,
    };
    widgets::section_title(ui, "Fired alerts");
    if section.rows.is_empty() {
        widgets::muted(ui, "No alert has fired since Rigscope was opened.");
    } else {
        ui.allocate_ui(
            egui::vec2(ui.available_width(), ui.available_height().max(240.0)),
            |ui| {
                table::show(ui, "alert-log", &section, "", &mut app.alerts.table);
            },
        );
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let on = app
        .settings
        .alerts
        .rules
        .iter()
        .filter(|r| r.enabled)
        .count();
    let context = format!("{on} rules on · watched while this window is open");
    app.header(ui, &context, |app, ui| {
        if widgets::button(ui, Kind::Primary, icon::BELL_RINGING, "Test").clicked() {
            let alert = Alert {
                unix: app::now_unix(),
                host: app.host.clone(),
                rule: "Test".into(),
                message: "This is a test alert from Rigscope.".into(),
            };
            app.raise(vec![alert]);
        }
        if widgets::button(ui, Kind::Secondary, icon::FLOPPY_DISK, "Save rules file").clicked() {
            let config = app.settings.alerts.clone();
            app.save_text("rigscope-rules.json".into(), move || {
                serde_json::to_string_pretty(&config).unwrap_or_default()
            });
        }
    });
    // A widget behind a dialog refuses the focus until the frame after the dialog is gone.
    if let Some(id) = app.alerts.refocus {
        if ui.ctx().memory(|m| m.top_modal_layer().is_none()) {
            ui.ctx().memory_mut(|m| m.request_focus(id));
            app.alerts.refocus = None;
        } else {
            ui.ctx().request_repaint();
        }
    }
    widgets::page_scroll(ui, "alerts", |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.label(RichText::new("For unattended use, save the rules file and run rigscope-cli watch --rules with it.").size(CAPTION).color(pal(ui).muted));
        rules(app, ui);
        log(app, ui);
    });
    dialog(app, ui.ctx());
}
