//! Rigscope, the window. `rigscope-cli` is the command line.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod charts;
mod decor;
mod demo;
mod jobs;
mod pages;
mod platform;
mod shots;
mod store;
mod table;
mod theme;
#[cfg(test)]
mod ui_tests;
mod widgets;

use app::{App, Page};
use eframe::egui::{self, ViewportCommand};
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use store::ThemeChoice;

const USAGE: &str = "rigscope [--page NAME] [--demo] [--theme dark|light] [--size WxH] [--screenshot NAME|all PATH]";

#[derive(Debug, Default)]
struct Args {
    page: Option<Page>,
    demo: bool,
    theme: Option<ThemeChoice>,
    size: Option<[f32; 2]>,
    screenshot: Option<(String, PathBuf)>,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut out = Args::default();
    while let Some(a) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--demo" => out.demo = true,
            "--page" => {
                let v = value()?;
                out.page = Some(Page::from_arg(&v).ok_or_else(|| format!("unknown page: {v}"))?);
            }
            "--theme" => {
                out.theme = Some(match value()?.as_str() {
                    "dark" => ThemeChoice::Dark,
                    "light" => ThemeChoice::Light,
                    v => return Err(format!("unknown theme: {v}")),
                });
            }
            "--size" => {
                let v = value()?;
                let size = v
                    .split_once('x')
                    .and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]));
                out.size = Some(
                    size.filter(|s: &[f32; 2]| s.iter().all(|n| (200.0..=10_000.0).contains(n)))
                        .ok_or_else(|| format!("bad size: {v}"))?,
                );
            }
            "--screenshot" => {
                let what = value()?;
                let path = args.next().ok_or("--screenshot needs a name and a path")?;
                out.screenshot = Some((what, path.into()));
            }
            _ => return Err(format!("unknown argument: {a}")),
        }
    }
    Ok(out)
}

/// Points of the monitor's height a window cannot use: the taskbar (48) and its title bar (32).
const TASKBAR_AND_TITLE: f32 = 80.0;

/// Whether a window with this content can be shown whole above the taskbar. Both in points.
fn fits(content: egui::Vec2, monitor: egui::Vec2) -> bool {
    content.x <= monitor.x && content.y + TASKBAR_AND_TITLE <= monitor.y
}

/// Panics, also those of background jobs, end up in crash.log.
fn log_panics(dir: PathBuf) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        let _ = std::fs::create_dir_all(&dir)
            .and_then(|()| {
                rig_report::open_file(
                    &dir.join("crash.log"),
                    std::fs::OpenOptions::new().create(true).append(true),
                )
            })
            .and_then(|mut f| writeln!(f, "{} {info}", app::now_unix()));
    }));
}

fn main() -> ExitCode {
    let asked = |names: [&str; 2]| {
        std::env::args()
            .skip(1)
            .any(|a| names.contains(&a.as_str()))
    };
    if asked(["--help", "-h"]) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if asked(["--version", "-V"]) {
        println!("rigscope {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    let args = match parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let demo = args.demo;
    let data = (!demo).then(|| eframe::storage_dir("Rigscope")).flatten();
    if let Some(d) = &data {
        log_panics(d.clone());
    }

    let size_asked = args.size.unwrap_or([1200.0, 720.0]);
    let mut run = None;
    let mut expected = Vec::new();
    if let Some((what, path)) = &args.screenshot {
        let queue = shots::select(what, demo);
        if queue.is_empty() {
            eprintln!(
                "unknown screenshot: {what}{}",
                if demo { "" } else { " (some need --demo)" }
            );
            return ExitCode::from(2);
        }
        // A single shot may name the file itself.
        let single = (queue.len() == 1 && path.extension().is_some_and(|e| e == "png"))
            .then(|| path.clone());
        let dir = match &single {
            Some(p) => p
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or(std::path::Path::new("."))
                .to_path_buf(),
            None => path.clone(),
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            eprintln!("{}: {e}", dir.display());
            return ExitCode::from(2);
        }
        let r = shots::Run::new(dir, size_asked, queue.clone());
        expected = queue.iter().map(|s| r.file(s)).collect();
        for f in &expected {
            let _ = std::fs::remove_file(f);
        }
        run = Some((r, single));
    }

    let shooting = run.is_some();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Rigscope")
        .with_app_id("rigscope")
        .with_inner_size(size_asked)
        // Near the top: where Windows puts it, a window that fits can still reach under the
        // taskbar. A saved position replaces this one.
        .with_position([40.0, 20.0])
        .with_min_inner_size([900.0, 600.0])
        // Screenshot runners often have a small desktop.
        .with_clamp_size_to_monitor_size(!shooting);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon-256.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        persist_window: !demo && !shooting,
        ..Default::default()
    };

    let single = run.as_ref().and_then(|r| r.1.clone());
    let shot_run = run.map(|r| r.0);
    let (page, theme, size) = (args.page, args.theme, args.size);
    let started = eframe::run_native(
        "Rigscope",
        options,
        Box::new(move |cc| {
            // eframe restores the saved window here, also in runs that do not save it.
            let ctx = &cc.egui_ctx;
            if let Some(size) = size {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(size.into()));
            } else if shot_run.is_none() {
                let (window, monitor) =
                    ctx.input(|i| (i.viewport().inner_rect, i.viewport().monitor_size));
                if window.zip(monitor).is_some_and(|(w, m)| !fits(w.size(), m)) {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
                }
            }
            let mut app = App::new(&cc.egui_ctx, demo, data);
            app.theme_override = theme;
            app.apply_theme();
            if let Some(p) = page {
                app.page = p;
            }
            if shot_run.is_some() {
                cc.egui_ctx.all_styles_mut(|s| s.animation_time = 0.0);
            }
            app.shots = shot_run;
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = started {
        let text = format!("Rigscope could not open its window: {e}. The command line tool rigscope-cli works without graphics.");
        eprintln!("{text}");
        if !shooting {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("Rigscope")
                .set_description(text)
                .show();
        }
        return ExitCode::FAILURE;
    }
    if let (Some(to), Some(from)) = (&single, expected.first()) {
        if from != to && from.exists() {
            if let Err(e) = std::fs::rename(from, to) {
                eprintln!("{}: {e}", to.display());
            }
        }
        expected = vec![to.clone()];
    }
    let missing: Vec<_> = expected.iter().filter(|f| !f.exists()).collect();
    for f in &missing {
        eprintln!("missing screenshot: {}", f.display());
    }
    if missing.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_would_reach_under_the_taskbar_does_not_fit() {
        // 1920 x 1080 at 125 % and at 150 %, in points.
        let (at_125, at_150) = (egui::vec2(1536.0, 864.0), egui::vec2(1280.0, 720.0));
        let default = egui::vec2(1200.0, 720.0);
        assert!(fits(default, at_125));
        assert!(!fits(default, at_150));
        // The size 0.1.0 opened with and saved.
        assert!(!fits(egui::vec2(1280.0, 800.0), at_125));
        assert!(!fits(egui::vec2(1600.0, 700.0), at_125));
    }

    #[test]
    fn arguments() {
        let ok = |a: &str| parse(a.split_whitespace().map(str::to_owned));
        let a = ok("--demo --page gpu --size 900x600 --theme light --screenshot all out").unwrap();
        assert!(
            a.demo
                && a.page == Some(Page::Gpu)
                && a.size == Some([900.0, 600.0])
                && a.screenshot.is_some()
        );
        for bad in [
            "--what",
            "--page nowhere",
            "--size 1x1",
            "--theme pink",
            "--screenshot all",
        ] {
            assert!(ok(bad).is_err(), "{bad}");
        }
    }
}
