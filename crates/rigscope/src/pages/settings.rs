//! Preferences, reference files, alert delivery and version information.
use crate::app::{self, App};
use crate::store::{self, ThemeChoice};
use crate::theme;
use crate::widgets::{self, Kind, Tone};
use eframe::egui::{self, Id, RichText, Ui};
use egui_phosphor::regular as icon;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct State {
    /// The alert command as typed.
    command: Option<String>,
}

/// A labelled row: the name on the left, controls after it.
fn row(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(widgets::HEIGHT);
        ui.allocate_ui_with_layout(
            egui::vec2(150.0, 32.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(150.0);
                ui.add(egui::Label::new(name).wrap());
            },
        );
        add(ui);
    });
}

fn path_text(ui: &mut Ui, path: Option<&Path>) {
    match path {
        Some(p) => {
            let width = (ui.available_width() - 220.0).max(100.0);
            ui.scope(|ui| {
                ui.set_max_width(width);
                ui.add(
                    egui::Label::new(
                        RichText::new(p.display().to_string()).font(theme::mono(13.0)),
                    )
                    .truncate(),
                );
            });
        }
        None => {
            widgets::muted(ui, "Not set");
        }
    }
}

fn open_folder(dir: &Path) -> std::io::Result<()> {
    let program = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(dir)
        .spawn()
        .map(drop)
}

pub fn show(app: &mut App, ui: &mut Ui) {
    app.header(ui, "Saved as you change them", |_, _| {});
    widgets::page_scroll(ui, "settings", |ui| {
        ui.set_max_width(ui.available_width().min(820.0));
        ui.spacing_mut().item_spacing.y = 12.0;
        general(app, ui);
        folders(app, ui);
        references(app, ui);
        alerts(app, ui);
        about(ui);
    });
}

fn general(app: &mut App, ui: &mut Ui) {
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "General");
        let s = &mut app.settings;
        row(ui, "Theme", |ui| {
            let options = [
                (ThemeChoice::System, "System"),
                (ThemeChoice::Dark, "Dark"),
                (ThemeChoice::Light, "Light"),
            ];
            widgets::segmented(ui, "Theme", &mut s.theme, &options);
        });
        row(ui, "Temperature", |ui| {
            widgets::segmented(
                ui,
                "Temperature",
                &mut s.fahrenheit,
                &[(false, "°C"), (true, "°F")],
            );
        });
        row(ui, "Read sensors every", |ui| {
            widgets::segmented(
                ui,
                "Read sensors every",
                &mut s.poll_seconds,
                &[(1, "1 s"), (2, "2 s"), (5, "5 s")],
            );
        });
    });
}

fn folders(app: &mut App, ui: &mut Ui) {
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "Folders");
        row(ui, "Results folder", |ui| {
            path_text(ui, app.settings.results_dir.as_deref());
            if widgets::button(ui, Kind::Secondary, icon::FOLDER_OPEN, "Choose").clicked() {
                app.choose_results_dir();
            }
            if app.settings.results_dir.is_some()
                && widgets::button(ui, Kind::Ghost, "", "Clear").clicked()
            {
                app.settings.results_dir = None;
                app.audit = Default::default();
                app.rerank();
            }
        });
        widgets::caption(
            ui,
            "The Audit page reads it, and Share result on the Benchmarks page writes into it.",
        );
        row(ui, "Data folder", |ui| {
            path_text(ui, app.data.as_deref());
            let blocked = app.data.is_none().then_some("Demo data is not saved");
            if widgets::button_if(ui, blocked, Kind::Secondary, icon::ARROW_SQUARE_OUT, "Open")
                .clicked()
            {
                if let Some(d) = app.data.clone() {
                    let _ = std::fs::create_dir_all(&d);
                    if let Err(e) = open_folder(&d) {
                        app.toast(Tone::Bad, format!("Could not open {}: {e}", d.display()));
                    }
                }
            }
        });
        widgets::caption(ui, "Settings, history and crash.log. Saved snapshots contain serial numbers and installed software.");
    });
}

fn references(app: &mut App, ui: &mut Ui) {
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "Reference files");
        widgets::muted(
            ui,
            "Your own comparison values. They appear in ranking charts as Imported.",
        );
        let files: Vec<PathBuf> = store::reference_files(app.data.as_deref());
        for file in &files {
            ui.horizontal(|ui| {
                let name = file
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                ui.add(egui::Label::new(RichText::new(&name).font(theme::mono(13.0))).truncate());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::icon_button(ui, icon::TRASH, &format!("Remove {name}")).clicked() {
                        match std::fs::remove_file(file) {
                            Ok(()) => {
                                app.references = store::references(app.data.as_deref());
                                app.rerank();
                            }
                            Err(e) => app.toast(Tone::Bad, format!("Could not remove {name}: {e}")),
                        }
                    }
                });
            });
        }
        if widgets::button(ui, Kind::Secondary, icon::DOWNLOAD_SIMPLE, "Import file").clicked() {
            let data = app.data.clone();
            app.background(move || {
                let from = rfd::FileDialog::new()
                    .add_filter("Reference", &["json"])
                    .pick_file()?;
                let result = store::import_reference(data.as_deref(), &from);
                Some(Box::new(move |app: &mut App| match result {
                    Ok(()) => {
                        app.references = store::references(app.data.as_deref());
                        app.rerank();
                        app.toast(Tone::Good, "Reference file imported.");
                    }
                    Err(e) => app.toast(Tone::Bad, format!("Not imported: {e}")),
                }) as app::Action)
            });
        }
    });
}

fn alerts(app: &mut App, ui: &mut Ui) {
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "Alert delivery");
        let text = app
            .settings_view
            .command
            .get_or_insert_with(|| app.settings.alerts.command.join(" "));
        let mut changed = false;
        row(ui, "Command", |ui| {
            let width = ui.available_width();
            changed = widgets::text_field(
                ui,
                Id::unique("alert-command"),
                "Command",
                text,
                "Program and arguments",
                "",
                width,
            )
            .changed();
        });
        widgets::caption(ui, "Run for every alert, without a shell, with RIGSCOPE_HOST, RIGSCOPE_RULE and RIGSCOPE_MESSAGE set. Arguments are split at spaces.");
        if changed {
            app.settings.alerts.command = text.split_whitespace().map(str::to_owned).collect();
        }
        row(ui, "Log file", |ui| {
            path_text(ui, app.settings.alerts.log_file.as_deref());
            if widgets::button(ui, Kind::Secondary, icon::FILE, "Choose").clicked() {
                app.background(|| {
                    let file = rfd::FileDialog::new()
                        .set_file_name("rigscope-alerts.log")
                        .save_file()?;
                    Some(
                        Box::new(move |app: &mut App| app.settings.alerts.log_file = Some(file))
                            as app::Action,
                    )
                });
            }
            if app.settings.alerts.log_file.is_some()
                && widgets::button(ui, Kind::Ghost, "", "Clear").clicked()
            {
                app.settings.alerts.log_file = None;
            }
        });
    });
}

fn about(ui: &mut Ui) {
    widgets::card(ui, |ui| {
        widgets::section_title(ui, "About");
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), egui::Sense::hover());
            app::logo(ui, rect);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(
                    RichText::new(format!("Rigscope {}", env!("CARGO_PKG_VERSION")))
                        .font(theme::semi(14.5)),
                );
                widgets::caption(ui, "Scores are not comparable with those of other tools.");
            });
        });
        widgets::caption(ui, "Fonts: IBM Plex Sans Condensed and IBM Plex Mono, SIL Open Font License 1.1. Icons: Phosphor, MIT.");
    });
}
