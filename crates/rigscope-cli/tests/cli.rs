//! Runs the built tool. Inventory and sensors are read only; no benchmark, stress test or scan runs.
use std::path::{Path, PathBuf};
use std::process::Command;

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_rigscope-cli"))
        .args(args)
        .output()
        .unwrap();
    let text = |b: Vec<u8>| String::from_utf8_lossy(&b).into_owned();
    (
        out.status.code().unwrap_or(-1),
        text(out.stdout),
        text(out.stderr),
    )
}

fn ok(args: &[&str]) -> String {
    let (code, stdout, stderr) = run(args);
    assert_eq!(code, 0, "{args:?}: {stderr}");
    stdout
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect()
}

#[test]
fn audit_from_report_to_fleet() {
    let dir = scratch("audit");
    let share = dir.join("share");
    std::fs::create_dir(&share).unwrap();
    let share = share.to_str().unwrap();
    assert!(!ok(&["info", "--only", "summary"]).is_empty());

    ok(&["report", "--out", share]);
    let saved = files(Path::new(share));
    assert_eq!(saved.len(), 1, "{saved:?}");
    let snapshot = saved[0].to_str().unwrap();
    let mut loaded = rig_report::load_snapshot(&saved[0]).unwrap();
    assert_eq!(loaded.schema, rig_report::SCHEMA);

    assert!(ok(&["compare", snapshot, snapshot]).contains("No differences."));
    let section = |version: &str| rig_core::Section {
        id: "software/programs".into(),
        title: "Programs".into(),
        columns: vec!["Name".into(), "Version".into()],
        rows: vec![vec!["app".into(), version.into()]],
        volatile: false,
    };
    loaded.sections = vec![section("1")];
    let save = |name: &str, s: &rig_core::Snapshot| {
        let path = dir.join(name);
        std::fs::write(&path, rig_report::export(s, rig_report::Format::Json)).unwrap();
        path.to_str().unwrap().to_string()
    };
    let old = save("old.json", &loaded);
    loaded.sections = vec![section("2")];
    let new = save("new.json", &loaded);
    let (code, stdout, _) = run(&["compare", &old, &new]);
    assert_eq!(code, 1);
    assert!(
        stdout.contains("Changed") && stdout.contains("app"),
        "{stdout}"
    );

    let named = dir.join("{host}-{time}.html");
    ok(&["convert", &new, "--out", named.to_str().unwrap()]);
    let html = files(&dir)
        .into_iter()
        .find(|p| p.extension().is_some_and(|x| x == "html"))
        .unwrap();
    assert!(!html.to_str().unwrap().contains('{'));
    assert!(std::fs::read_to_string(html)
        .unwrap()
        .starts_with("<!DOCTYPE html>"));
    assert!(ok(&["convert", &new, "--out", "-", "--format", "csv"]).contains("software/programs"));

    assert!(ok(&["fleet", share]).contains("1 machines"));
    let report = dir.join("fleet.html");
    ok(&["fleet", share, "--out", report.to_str().unwrap()]);
    assert!(report.is_file());
    ok(&["rank", snapshot]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn watch_logs_and_publishes() {
    let dir = scratch("watch");
    let (log, share) = (dir.join("log.csv"), dir.join("share"));
    let rules = dir.join("rules.json");
    std::fs::write(&rules, ok(&["rules"])).unwrap();
    let args = [
        "watch",
        "--interval",
        "1",
        "--minutes",
        "0.02",
        "--inventory-minutes",
        "0",
        "--rules",
        rules.to_str().unwrap(),
        "--log",
        log.to_str().unwrap(),
        "--share",
        share.to_str().unwrap(),
    ];
    ok(&args);
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(
        text.starts_with("\u{feff}\"time\"") && text.lines().count() >= 2,
        "{text}"
    );
    // A restart appends to the same log, without a second header.
    ok(&args);
    let again = std::fs::read_to_string(&log).unwrap();
    assert!(again.starts_with(&text) && again.len() > text.len());
    assert_eq!(again.matches("\"time\"").count(), 1);
    let live = files(&share.join("live"));
    assert_eq!(live.len(), 1);
    assert!(rig_report::load_snapshot(&live[0])
        .unwrap()
        .sections
        .is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn rules_and_exit_codes() {
    let rules: rig_report::AlertConfig = serde_json::from_str(&ok(&["rules"])).unwrap();
    assert_eq!(rules, rig_report::AlertConfig::default());
    ok(&["--help"]);
    for args in [
        &["nonsense"][..],
        &["stress"],
        &["stress", "--cpu", "--vram", "64"],
        &["stress", "--cpu", "--minutes", "0"],
        &["bench", "no-such-test"],
        &["compare", "/no/such/file", "/no/such/file"],
        &["fleet", "/no/such/folder"],
        &["report", "--out", "name-without-extension"],
    ] {
        assert_eq!(run(args).0, 2, "{args:?}");
    }
}

#[test]
fn every_rated_benchmark_exists() {
    let ids: Vec<&str> = rig_bench::list().iter().map(|b| b.id).collect();
    for id in rig_report::SPEC_IDS {
        assert!(ids.contains(&id), "{id}");
    }
    assert!(ok(&["bench", "--list"]).contains("ram-read"));
}
