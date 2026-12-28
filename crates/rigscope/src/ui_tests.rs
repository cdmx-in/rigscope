//! The window driven through kittest: no display, no real measurements.
//! With `RIGSCOPE_UI_DUMP=DIR` every test also saves what it rendered.
use crate::app::{App, Heavy, Page};
use crate::jobs::{Job, JobState};
use crate::shots;
use crate::store::{Settings, ThemeChoice};
use eframe::egui::{self, accesskit::Role, Key};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use rig_core::{Reading, ReadingKind};

fn app(demo: bool) -> Harness<'static, App> {
    let mut harness = Harness::builder()
        .with_size([900.0, 600.0])
        .wgpu()
        .build_eframe(move |cc| {
            let mut app = App::new(&cc.egui_ctx, true, None);
            if !demo {
                app.sections = Default::default();
                app.latest.clear();
                app.history.clear();
                app.rankings.clear();
                app.references.clear();
                app.feed = Default::default();
                app.audit = Default::default();
                app.compare = Default::default();
                app.alert_log.clear();
                app.gpu.adapters = Some(Vec::new());
                app.settings.results_dir = None;
            }
            app
        });
    harness.ctx.all_styles_mut(|s| s.animation_time = 0.0);
    harness.run_steps(4);
    harness
}

fn dump(harness: &mut Harness<'_, App>, name: &str) {
    let Some(dir) = std::env::var_os("RIGSCOPE_UI_DUMP").map(std::path::PathBuf::from) else {
        return;
    };
    // Relative paths are meant from the workspace, not from this crate.
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(dir);
    std::fs::create_dir_all(&dir).expect("dump folder");
    harness
        .render()
        .expect("render")
        .save(dir.join(format!("{name}.png")))
        .expect("save");
}

#[test]
fn every_page_draws_at_the_smallest_size_with_and_without_data() {
    for demo in [true, false] {
        let mut h = app(demo);
        for page in Page::ALL {
            h.state_mut().page = page;
            h.run_steps(3);
            assert!(
                h.query_all_by_label(page.title()).next().is_some(),
                "{page:?}"
            );
            dump(
                &mut h,
                &format!("{}-{}", page.arg(), if demo { "demo" } else { "empty" }),
            );
        }
    }
}

#[test]
fn every_shot_state_draws() {
    let mut h = app(true);
    for shot in shots::SHOTS {
        let ctx = h.ctx.clone();
        shots::apply(h.state_mut(), &ctx, shot);
        h.run_steps(3);
        dump(&mut h, &format!("state-{}", shot.name));
    }
}

#[test]
fn a_running_benchmark_can_be_cancelled_and_blocks_other_runs() {
    let mut h = app(true);
    h.state_mut().page = Page::Benchmarks;
    h.run_steps(3);
    let run = h.get_by_label("Run all");
    assert!(!run.accesskit_node().is_disabled());
    run.click();
    h.run_steps(4);
    assert!(matches!(h.state().heavy, Some(Heavy::Bench(_))));
    for label in ["Run all", "Run"] {
        assert!(
            h.get_by_label(label).accesskit_node().is_disabled(),
            "{label}"
        );
    }
    dump(&mut h, "benchmark-running");
    h.get_by_label("Cancel").click();
    for _ in 0..200 {
        h.run_steps(2);
        if h.state().heavy.is_none() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(h.state().heavy.is_none());
    assert!(!h.get_by_label("Run all").accesskit_node().is_disabled());
}

#[test]
fn escape_closes_a_dialog_and_focus_returns() {
    let mut h = app(true);
    h.state_mut().page = Page::Alerts;
    h.run_steps(3);
    let name = h.state().settings.alerts.rules[0].name.clone();
    let edit = format!("Edit {name}");
    h.get_by_label(&edit).focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
    assert!(h.state().alerts.editing.is_some(), "Enter opens the dialog");
    h.get_by_label("Save rule");
    h.key_press(Key::Escape);
    h.run_steps(4);
    assert!(h.state().alerts.editing.is_none());
    assert!(
        h.get_by_label(&edit).is_focused(),
        "focus goes back to the button"
    );
}

#[test]
fn a_job_that_panics_is_reported_and_the_page_offers_retry() {
    let mut h = app(true);
    let ctx = h.ctx.clone();
    let mut job: Job<u32> = Job::spawn(&ctx, |send, _| {
        send(7);
        panic!("expected by this test");
    });
    let mut got = Vec::new();
    for _ in 0..500 {
        got.extend(job.drain());
        if job.state() != JobState::Running {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!((got, job.state()), (vec![7], JobState::Crashed));
    let app = h.state_mut();
    app.page = Page::Hardware;
    app.sections = Default::default();
    app.inventory_crashed = true;
    h.run_steps(3);
    h.get_by_label("Retry");
}

#[test]
fn table_header_sorts_and_the_filter_narrows() {
    let mut h = app(true);
    let app = h.state_mut();
    app.page = Page::Software;
    h.run_steps(3);
    h.get_by_label("Sort by Name").click();
    h.run_steps(3);
    assert_eq!(h.state().inventory.table.sort, Some((0, false)));
    h.get_by_role_and_label(Role::TextInput, "Filter").focus();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Filter")
        .type_text("Runtime 1");
    h.run_steps(3);
    assert_eq!(h.state().inventory.filter, "Runtime 1");
    h.get_by_label("Sample Runtime 1");
    assert!(h.query_by_label("Sample Program 2").is_none());
}

#[test]
fn keyboard_switches_pages() {
    let mut h = app(true);
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::Num6);
    h.run_steps(2);
    assert_eq!(h.state().page, Page::Benchmarks);
}

#[test]
fn settings_from_an_older_version_keep_what_they_have() {
    let old = Settings::parse(r#"{"fahrenheit": true, "gone": 1}"#).unwrap();
    assert!(old.fahrenheit && old.theme == ThemeChoice::System && old.poll_seconds == 1);
    assert_eq!(old.alerts, Settings::default().alerts);
    assert!(Settings::parse("not json").is_err());
}

#[test]
fn each_part_without_a_temperature_sensor_is_named_before_a_stress_test() {
    let mut h = app(true);
    let sensor = |id: &str| Reading {
        id: id.into(),
        label: id.into(),
        kind: ReadingKind::Temperature,
        value: 40.0,
    };
    let warnings = |h: &Harness<'_, App>| {
        ["CPU not protected", "GPU not protected"].map(|label| h.query_by_label(label).is_some())
    };
    // Only the graphics card reports one: a processor test is not covered.
    let app = h.state_mut();
    app.page = Page::Stability;
    app.stress.gpu = true;
    app.feed.latest = vec![sensor("gpu/temp/0")];
    h.run_steps(3);
    assert_eq!(warnings(&h), [true, false]);
    h.state_mut().feed.latest = vec![sensor("cpu/temp/package")];
    h.run_steps(3);
    assert_eq!(warnings(&h), [false, true]);
    // The graphics page, with a processor sensor only.
    let app = h.state_mut();
    app.page = Page::Gpu;
    app.gpu.stress_mode = true;
    h.run_steps(3);
    assert_eq!(warnings(&h), [false, true]);
}

#[test]
fn the_overview_says_why_a_drive_is_rated_as_it_is() {
    let mut h = app(true);
    let long = "Windows summary only, details need administrator";
    let app = h.state_mut();
    app.page = Page::Overview;
    let sections = std::sync::Arc::make_mut(&mut app.sections);
    let smart = sections.iter_mut().find(|s| s.id == "hardware/smart");
    smart.expect("sample drives").rows[0][2] = long.into();
    h.run_steps(3);
    let width = h.ctx.content_rect().right();
    for text in [long, "8 reallocated sectors"] {
        let drawn = h.get_by_label(text).rect();
        assert!(drawn.right() <= width, "{text}: {drawn:?}");
    }
    h.get_by_label("8 reallocated sectors").scroll_to_me();
    h.run_steps(4);
    dump(&mut h, "overview-drive-reason");
}

fn shot(h: &mut Harness<'_, App>, name: &str) {
    let ctx = h.ctx.clone();
    shots::apply(h.state_mut(), &ctx, shots::select(name, true)[0]);
    h.run_steps(3);
}

#[test]
fn nothing_is_called_missing_before_it_was_read() {
    let mut h = app(true);
    let missing = [
        "No load sensor",
        "No GPU sensor",
        "No memory sensor",
        "No drive health was read.",
        "No volumes were read.",
        "No benchmarks have been run on this PC.",
    ];
    shot(&mut h, "overview-loading");
    for text in missing {
        assert!(h.query_by_label(text).is_none(), "{text}");
    }
    shot(&mut h, "overview-empty");
    for text in missing {
        assert!(h.query_by_label(text).is_some(), "{text}");
    }
}

#[test]
fn a_warm_drive_is_marked_on_the_overview() {
    let mut h = app(true);
    let sections = std::sync::Arc::make_mut(&mut h.state_mut().sections);
    let smart = sections.iter_mut().find(|s| s.id == "hardware/smart");
    smart.expect("sample drives").rows[0][3] = "74 °C".into();
    h.run_steps(3);
    let warm = format!("{} 74 °C · 97 % life", egui_phosphor::regular::WARNING);
    h.get_by_label(&warm);
    h.get_by_label("36 °C");
    h.get_by_label(&warm).scroll_to_me();
    h.run_steps(4);
    dump(&mut h, "overview-warm-drive");
}

#[test]
fn a_rule_that_no_sensor_matches_says_so() {
    let mut h = app(true);
    let app = h.state_mut();
    app.page = Page::Alerts;
    app.feed.stats.retain(|id, _| !id.starts_with("cpu/temp/"));
    app.settings.fahrenheit = true;
    h.run_steps(3);
    assert_eq!(h.query_all_by_label("No sensor").count(), 1);
    dump(&mut h, "alerts-no-sensor");
}

#[test]
fn start_test_stays_in_view_at_the_smallest_size() {
    let mut h = app(true);
    let app = h.state_mut();
    app.page = Page::Stability;
    (app.stress.memory, app.stress.disk, app.stress.gpu) = (true, true, true);
    app.feed.latest.clear();
    h.run_steps(3);
    let button = h.get_by_label("Start test").rect();
    // Whole, above the page's bottom margin.
    assert!(button.bottom() <= 588.0, "{button:?}");
    // What the badges in the scrolled part say is repeated next to it.
    h.get_by_label("Full load with no CPU or GPU temperature limit. Save your work first.");
    dump(&mut h, "stability-everything");
}
