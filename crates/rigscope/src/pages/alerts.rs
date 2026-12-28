//! Alert rules and the alerts fired while the window is open.
use crate::app::{self, App};
use crate::pages::sensors;
use crate::table;
use crate::theme::{self, pal, CAPTION};
use crate::widgets::{self, Kind, Tone};
use eframe::egui::{self, Id, RichText, Ui};
use egui_phosphor::regular as icon;
use rig_core::{Reading, ReadingKind, Section};
use rig_report::{Alert, Rule, When};

/// Sensor id prefixes in words.
const SENSORS: [(&str, &str, ReadingKind); 14] = {
    use ReadingKind::{Clock, Fan, Load, Power, Temperature, Voltage};
    [
        ("cpu/temp/", "Processor temperature", Temperature),
        ("gpu/temp/", "GPU temperature", Temperature),
        ("disk/temp/", "Drive temperature", Temperature),
        ("acpi/temp/", "ACPI zone temperature", Temperature),
        ("cpu/load/", "Processor load", Load),
        ("gpu/load/", "GPU load", Load),
        ("memory/load", "Memory in use", Load),
        ("volume/used/", "Volume use", Load),
        ("cpu/clock/", "Processor clock", Clock),
        ("gpu/clock/", "GPU clock", Clock),
        ("cpu/power/", "Processor power", Power),
        ("gpu/power/", "GPU power", Power),
        ("cpu/voltage/", "Processor voltage", Voltage),
        ("gpu/fan/", "GPU fan speed", Fan),
    ]
};

/// Temperature ids are "cpu/temp/...", "board/x/temp1" and the like.
fn is_temperature(id: &str) -> bool {
    id.contains("/temp")
}

/// A saved limit as the settings show it. Rules are saved in °C.
fn shown(celsius: f64, fahrenheit: bool) -> f64 {
    if fahrenheit {
        ((celsius * 1.8 + 32.0) * 100.0).round() / 100.0
    } else {
        celsius
    }
}

/// A typed limit as it is saved.
fn saved(typed: f64, fahrenheit: bool) -> f64 {
    if fahrenheit {
        ((typed - 32.0) / 1.8 * 100.0).round() / 100.0
    } else {
        typed
    }
}

/// The unit of the sensors a rule's id stands for, if that is known.
fn unit(id: &str, readings: &[Reading], fahrenheit: bool) -> Option<&'static str> {
    if is_temperature(id) {
        return Some(if fahrenheit { "°F" } else { "°C" });
    }
    let found = readings
        .iter()
        .find(|r| r.id.starts_with(id))
        .map(|r| r.kind);
    let known = || SENSORS.iter().find(|s| id.starts_with(s.0)).map(|s| s.2);
    found.or_else(known).map(ReadingKind::unit)
}

/// The dialog's copy of a rule, with numbers as text.
pub struct Draft {
    /// None = a new rule.
    pub index: Option<usize>,
    pub rule: Rule,
    above: String,
    below: String,
    seconds: String,
    values: String,
    /// Temperature limits are typed in °F.
    fahrenheit: bool,
    /// Filters the sensor list.
    search: String,
    /// The raw sensor id is shown.
    advanced: bool,
    /// Focus goes back here when the dialog closes.
    back: Option<Id>,
}

#[derive(Default)]
pub struct State {
    pub editing: Option<Draft>,
    refocus: Option<Id>,
    pub table: table::State,
    /// Alerts fired since this page was last looked at.
    pub unread: usize,
}

pub fn draft(rule: Rule, index: Option<usize>, back: Option<Id>, fahrenheit: bool) -> Draft {
    let in_f = fahrenheit && matches!(&rule.when, When::Reading { id, .. } if is_temperature(id));
    let number = |v: &Option<f64>| v.map_or_else(String::new, |v| shown(v, in_f).to_string());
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
        fahrenheit,
        search: String::new(),
        advanced: false,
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
                let in_f = self.fahrenheit && is_temperature(id);
                let limit = |s| number(s).map(|v| v.map(|v| saved(v, in_f)));
                (*above, *below) = (limit(&self.above)?, limit(&self.below)?);
                *for_seconds = self
                    .seconds
                    .trim()
                    .parse()
                    .map_err(|_| "Seconds must be a whole number.")?;
                if id.trim().is_empty() {
                    return Err("Choose a sensor.");
                }
                if above.is_none() && below.is_none() {
                    return Err("Set a limit: above, below or both.");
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

/// A sensor's own name, a group's name, else the id as it is saved.
fn sensor_name<'a>(id: &'a str, readings: &'a [Reading]) -> &'a str {
    let sensor = readings.iter().find(|r| r.id == id);
    sensor
        .map(|r| r.label.as_str())
        .or_else(|| SENSORS.iter().find(|s| s.0 == id).map(|s| s.1))
        .unwrap_or(id)
}

/// A group is named apart from a single sensor in the editor.
fn choice_name(id: &str, readings: &[Reading]) -> String {
    let group = id.ends_with('/') && SENSORS.iter().any(|s| s.0 == id);
    let name = sensor_name(id, readings);
    if group {
        format!("{name} (any)")
    } else {
        name.to_owned()
    }
}

/// What the editor's list offers for `search`: the groups that have a sensor here, then every
/// sensor, as (id, name, value now).
fn choices(readings: &[Reading], search: &str, fahrenheit: bool) -> Vec<(String, String, String)> {
    let words: Vec<String> = search.split_whitespace().map(str::to_lowercase).collect();
    let found = |text: String| {
        let text = text.to_lowercase();
        words.iter().all(|w| text.contains(w))
    };
    let groups = SENSORS
        .iter()
        .filter(|s| s.0.ends_with('/') && readings.iter().any(|r| r.id.starts_with(s.0)))
        .filter(|s| found(format!("{} {} {}", s.0, s.1, sensors::group_name(s.2))))
        .map(|s| (s.0.to_owned(), choice_name(s.0, readings), String::new()));
    let each = readings
        .iter()
        .filter(|r| {
            found(format!(
                "{} {} {}",
                r.id,
                r.label,
                sensors::group_name(r.kind)
            ))
        })
        .map(|r| {
            let value = app::reading(r.kind, r.value, fahrenheit);
            (r.id.clone(), r.label.clone(), value)
        });
    groups.chain(each).collect()
}

/// The rule in words: the sensor's own name or its group's, limits with their unit, and the
/// inventory's titles for sections. What has no name is shown as it is saved.
fn describe(when: &When, readings: &[Reading], sections: &[Section], fahrenheit: bool) -> String {
    let title = |id: &str| {
        let found = sections.iter().find(|s| s.id == id);
        // Not read (yet): "system/shares" reads better as "shares".
        let fallback = || id.rsplit('/').next().unwrap_or(id).replace('-', " ");
        found.map_or_else(fallback, |s| s.title.clone())
    };
    match when {
        When::Reading {
            id,
            above,
            below,
            for_seconds,
        } => {
            let name = sensor_name(id, readings);
            let unit = unit(id, readings, fahrenheit).map_or_else(String::new, |u| format!(" {u}"));
            let in_f = fahrenheit && is_temperature(id);
            let limits: Vec<String> = [("above", above), ("below", below)]
                .into_iter()
                .filter_map(|(word, v)| Some(format!("{word} {}{unit}", shown((*v)?, in_f))))
                .collect();
            format!("{name} {} for {for_seconds} s", limits.join(" or "))
        }
        When::Changed { section } => format!("Anything in {} changes", title(section)),
        When::Cell {
            section,
            column,
            is,
        } => format!("{}: {column} is {}", title(section), is.join(" or ")),
    }
}

/// A sensor rule that nothing read on this PC so far matches: it cannot fire.
fn never_matches(when: &When, feed: &sensors::Feed) -> bool {
    let When::Reading { id, .. } = when else {
        return false;
    };
    feed.received && !feed.stats.keys().any(|k| k.starts_with(id.as_str()))
}

fn rules(app: &mut App, ui: &mut Ui) {
    let p = pal(ui);
    widgets::card(ui, |ui| {
        widgets::row(ui, |ui| {
            widgets::section_title(ui, "Rules");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let r = widgets::button(ui, Kind::Primary, icon::PLUS, "Add rule");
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
                        app.settings.fahrenheit,
                    ));
                }
            });
        });
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut edit = None;
        let fahrenheit = app.settings.fahrenheit;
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
                        edit = Some(draft(rule.clone(), Some(i), Some(r.id), fahrenheit));
                    }
                    if never_matches(&rule.when, &app.feed) {
                        widgets::badge(ui, Tone::Warn, "No sensor").on_hover_text(
                            "No sensor on this PC matches this rule, so it never fires.",
                        );
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(170.0, 20.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.set_width(170.0);
                                ui.add(egui::Label::new(&rule.name).truncate());
                            },
                        );
                        ui.add(
                            egui::Label::new(
                                RichText::new(describe(
                                    &rule.when,
                                    &app.feed.latest,
                                    &app.sections,
                                    fahrenheit,
                                ))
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

/// The sensor a rule watches, chosen from the ones this PC reports.
fn picker(ui: &mut Ui, d: &mut Draft, readings: &[Reading], height: f32) {
    let When::Reading { id, .. } = &mut d.rule.when else {
        return;
    };
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(110.0, 20.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(110.0);
                ui.label("Sensor");
            },
        );
        let name = choice_name(id, readings);
        ui.add(egui::Label::new(RichText::new(name).font(theme::semi(14.0))).truncate());
    });
    let width = ui.available_width();
    widgets::text_field(
        ui,
        Id::unique("rule-search"),
        "Search sensors",
        &mut d.search,
        "Search sensors",
        icon::MAGNIFYING_GLASS,
        width,
    );
    egui::ScrollArea::vertical()
        .id_salt("rule-sensors")
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            let offered = choices(readings, &d.search, d.fahrenheit);
            if offered.is_empty() {
                widgets::muted(ui, "No sensor matches.");
            }
            for (choice, name, value) in offered {
                let text = if value.is_empty() {
                    name
                } else {
                    format!("{name}  ·  {value}")
                };
                if widgets::menu_item(ui, &text, *id == choice).clicked() {
                    // A name taken from the sensor follows it.
                    if d.rule.name == sensor_name(id, readings) {
                        d.rule.name = sensor_name(&choice, readings).to_owned();
                    }
                    *id = choice;
                }
            }
        });
}

/// The rule editor, when it is open. The Sensors page opens it too.
pub fn dialog(app: &mut App, ctx: &egui::Context) {
    // A widget behind a dialog refuses the focus until the frame after the dialog is gone.
    if let Some(id) = app.alerts.refocus {
        if ctx.memory(|m| m.top_modal_layer().is_none()) {
            ctx.memory_mut(|m| m.request_focus(id));
            app.alerts.refocus = None;
        } else {
            ctx.request_repaint();
        }
    }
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
    let (readings, fahrenheit) = (&app.feed.latest, d.fahrenheit);
    // The list takes what a low window leaves it.
    let advanced = if d.advanced { 40.0 } else { 0.0 };
    let list = (ctx.content_rect().height() - 490.0 - advanced).clamp(64.0, 220.0);
    let dismissed = widgets::modal(ctx, title, 460.0, |ui| {
        field(ui, "Name", &mut d.rule.name);
        picker(ui, &mut d, readings, list);
        match &mut d.rule.when {
            When::Reading { id, .. } => {
                let unit = unit(id, readings, fahrenheit);
                let named =
                    |word: &str| unit.map_or_else(|| word.to_owned(), |u| format!("{word}, {u}"));
                field(ui, &named("Above"), &mut d.above);
                field(ui, &named("Below"), &mut d.below);
                field(ui, "For seconds", &mut d.seconds);
                let caret = if d.advanced {
                    icon::CARET_DOWN
                } else {
                    icon::CARET_RIGHT
                };
                if widgets::button(ui, Kind::Ghost, caret, "Advanced").clicked() {
                    d.advanced = !d.advanced;
                }
                if d.advanced {
                    field(ui, "Sensor id", id);
                    widgets::caption(ui, "An id ending in / matches every sensor below it.");
                }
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
        // Only as tall as its rows, up to six, so that the rules stay close below.
        let height = 48.0 + 33.0 * section.rows.len().min(6) as f32;
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            table::show(ui, "alert-log", &section, "", &mut app.alerts.table);
        });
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
        if widgets::button(ui, Kind::Ghost, icon::BELL_RINGING, "Test").clicked() {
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
    widgets::page_scroll(ui, "alerts", |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        log(app, ui);
        ui.label(RichText::new("For unattended use, save the rules file and run rigscope-cli watch --rules with it.").size(CAPTION).color(pal(ui).muted));
        rules(app, ui);
    });
    dialog(app, ui.ctx());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn over(id: &str, above: f64) -> When {
        When::Reading {
            id: id.into(),
            above: Some(above),
            below: None,
            for_seconds: 30,
        }
    }

    #[test]
    fn rules_read_in_words_with_units() {
        let text = |when: &When, f| describe(when, &[], &[], f);
        let cpu = over("cpu/temp/", 95.0);
        assert_eq!(
            text(&cpu, false),
            "Processor temperature above 95 °C for 30 s"
        );
        assert_eq!(
            text(&cpu, true),
            "Processor temperature above 203 °F for 30 s"
        );
        assert_eq!(
            text(&over("volume/used/", 90.0), true),
            "Volume use above 90 % for 30 s"
        );
        assert_eq!(
            text(&over("my/own", 1.5), false),
            "my/own above 1.5 for 30 s"
        );
    }

    #[test]
    fn the_sensor_list_is_searched_by_name_and_kind() {
        let reading = |id: &str, label: &str| Reading {
            id: id.into(),
            label: label.into(),
            kind: ReadingKind::Temperature,
            value: 40.0,
        };
        let all = [
            reading("cpu/temp/package", "CPU package"),
            reading("disk/temp/0", "Sample SSD"),
        ];
        let ids = |search| -> Vec<String> {
            choices(&all, search, false)
                .into_iter()
                .map(|c| c.0)
                .collect()
        };
        assert_eq!(
            ids(""),
            ["cpu/temp/", "disk/temp/", "cpu/temp/package", "disk/temp/0"]
        );
        assert_eq!(ids("ssd"), ["disk/temp/0"]);
        assert_eq!(ids("Temperature CPU"), ["cpu/temp/", "cpu/temp/package"]);
        assert_eq!(choices(&all, "package", false)[0].2, "40 °C");
        assert_eq!(
            choice_name("cpu/temp/", &all),
            "Processor temperature (any)"
        );
    }

    #[test]
    fn a_rule_typed_in_fahrenheit_is_saved_as_before() {
        for celsius in [65.0, 70.0, 95.0, 100.0, 72.5, -5.0] {
            let rule = Rule {
                name: "Hot".into(),
                enabled: true,
                when: over("disk/temp/", celsius),
            };
            let d = draft(rule.clone(), None, None, true);
            assert_eq!(d.above, shown(celsius, true).to_string());
            assert_eq!(d.finish(), Ok(rule), "{celsius}");
        }
    }
}
