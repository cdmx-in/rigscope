use super::*;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

/// A scratch folder under `target/`, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../target/rig-report-test/{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }
    fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }
    fn save(&self, s: &Snapshot) -> PathBuf {
        self.write(&file_name(s, "json"), export(s, Format::Json))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn section(id: &str, columns: &[&str], rows: &[&[&str]]) -> Section {
    Section {
        id: id.into(),
        title: id.into(),
        columns: strings(columns),
        rows: rows.iter().map(|r| strings(r)).collect(),
        volatile: false,
    }
}

fn snapshot(host: &str, taken_unix: u64, sections: Vec<Section>) -> Snapshot {
    Snapshot {
        schema: SCHEMA,
        host: host.into(),
        taken_unix,
        sections,
        readings: Vec::new(),
        results: Vec::new(),
    }
}

fn result(id: &str, value: f64, unit: &str, device: &str) -> BenchResult {
    BenchResult {
        id: id.into(),
        name: id.into(),
        value,
        unit: unit.into(),
        higher_is_better: true,
        device: device.into(),
        detail: String::new(),
    }
}

const NASTY: [&str; 6] = [
    "<script>alert(1)</script>",
    "say \"hi\", then",
    "two\nlines",
    "=1+1",
    "bell\u{1}\u{1b}[31m",
    "a & b 'c'",
];

fn hostile() -> Snapshot {
    let mut s = snapshot(
        "<script>\"h\"",
        1_798_000_000,
        vec![section("software/<script>", &["<script>", "Value"], &[])],
    );
    s.sections[0].title = "<script>title".into();
    s.sections[0].rows = vec![
        strings(&NASTY[..2]),
        strings(&NASTY[2..3]),
        strings(&NASTY[3..]),
    ];
    s.sections.push(section(
        "summary",
        &["Field", "Value"],
        &[&["<script>", "<script>"]],
    ));
    s.results.push(result("x", 1.0, "<script>", "<script>"));
    s
}

/// Just enough of RFC 4180 to check what we write.
fn read_csv(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => field.push(chars.next().unwrap()),
            '"' => quoted = !quoted,
            ',' if !quoted => row.push(std::mem::take(&mut field)),
            '\r' if !quoted && chars.next_if_eq(&'\n').is_some() => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    rows
}

#[test]
fn every_format_escapes_hostile_values() {
    let s = hostile();
    let html = export(&s, Format::Html);
    assert!(!html.contains("<script"), "raw tag in HTML");
    assert!(html.contains("&lt;script&gt;alert(1)") && html.contains("default-src 'none'"));
    assert!(!html.contains(['\u{1}', '\u{1b}']));

    let xml = export(&s, Format::Xml);
    assert!(!xml.contains("<script") && !xml.contains(['\u{1}', '\u{1b}']));
    assert!(xml.contains("name=\"&lt;script&gt;\"") && xml.contains("a &amp; b &#39;c&#39;"));

    let text = export(&s, Format::Text);
    assert!(
        text.chars().all(|c| c == '\n' || !c.is_control()),
        "control character would reach the terminal"
    );

    let json: Snapshot = serde_json::from_str(&export(&s, Format::Json)).unwrap();
    assert_eq!(json, s);

    let csv = read_csv(&export(&s, Format::Csv));
    assert_eq!(
        csv[0],
        strings(&["host", "taken", "section", "row", "column", "value"])
    );
    let cells: Vec<&str> = csv[1..]
        .iter()
        .filter(|r| r[2] == "software/<script>")
        .map(|r| r[5].as_str())
        .collect();
    let mut expected = NASTY.to_vec();
    expected[3] = "'=1+1";
    assert_eq!(cells, expected);
}

#[test]
fn csv_neutralises_formulas_but_keeps_numbers() {
    let line = csv_line(["=1", "+1", "-5.5", "-1+1", "@x", "\tx", "-inf", ""]);
    assert_eq!(
        line,
        "\"'=1\",\"+1\",\"-5.5\",\"'-1+1\",\"'@x\",\"'\tx\",\"'-inf\",\"\"\r\n"
    );
}

#[test]
fn formats_from_paths() {
    for f in Format::ALL {
        assert_eq!(
            Format::from_path(&PathBuf::from(format!("a.{}", f.ext()))),
            Some(f)
        );
    }
    assert_eq!(Format::from_path(Path::new("a.HTM")), Some(Format::Html));
    assert_eq!(Format::from_path(Path::new("a")), None);
}

#[test]
fn file_names_cannot_leave_the_folder() {
    let name = |host: &str| file_name(&snapshot(host, 1_798_250_515, vec![]), "json");
    assert_eq!(name("PC-042"), "PC-042_20261226T020155Z.json");
    assert_eq!(
        name("../../etc/passwd"),
        "....etcpasswd_20261226T020155Z.json"
    );
    for host in ["", ".", "..", "///"] {
        assert_eq!(name(host), "unknown_20261226T020155Z.json");
    }
    assert!(name("CON").starts_with("_CON_") && name("lpt1.x").starts_with("_lpt1.x_"));
    assert!(name(&"a".repeat(1000)).len() < 100);
}

#[test]
fn times_are_twelve_hour() {
    let text = local_time(1_798_250_515);
    assert!(text.ends_with(" AM") || text.ends_with(" PM"), "{text}");
    assert!(text.contains("2026") && text.contains(':'), "{text}");
    assert_eq!(local_time(u64::MAX), u64::MAX.to_string());
}

#[test]
fn loading_has_limits() {
    let dir = Dir::new("load");
    let good = snapshot("A", 5, vec![section("a", &["k"], &[&["v", "extra"], &[]])]);
    assert_eq!(load_snapshot(&dir.save(&good)), Ok(good.clone()));
    // Short and long rows must not panic anywhere.
    Format::ALL
        .iter()
        .for_each(|f| assert!(!export(&good, *f).is_empty()));

    let refused = |name: &str, s: &Snapshot| {
        load_snapshot(&dir.write(name, export(s, Format::Json))).unwrap_err()
    };
    assert!(refused(
        "new",
        &Snapshot {
            schema: SCHEMA + 1,
            ..good.clone()
        }
    )
    .contains("newer version"));
    let mut wide = good.clone();
    wide.sections[0].columns = vec!["c".into(); 65];
    assert!(refused("wide", &wide).contains("columns"));
    let mut long = good.clone();
    long.sections[0].rows = vec![Vec::new(); 200_001];
    assert!(refused("long", &long).contains("rows"));

    let huge = dir.write("huge.json", "");
    std::fs::File::options()
        .write(true)
        .open(&huge)
        .unwrap()
        .set_len(65 << 20)
        .unwrap();
    assert!(load_snapshot(&huge)
        .unwrap_err()
        .contains("larger than 64 MiB"));
    assert!(load_snapshot(&dir.0).unwrap_err().contains("regular file"));
    let deep = dir.write("deep.json", "[".repeat(100_000));
    assert!(load_snapshot(&deep).is_err());
    // PowerShell 5 redirects as UTF-16.
    let utf16: Vec<u8> = format!("\u{feff}{}", export(&good, Format::Json))
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(
        load_snapshot(&dir.write("utf16.json", utf16)),
        Ok(good.clone())
    );
}

#[test]
fn diff_reports_changes_only() {
    let programs = |columns: &[&str], rows: &[&[&str]]| section("software/programs", columns, rows);
    let mut volatile = section("system/processes", &["PID"], &[&["1"]]);
    volatile.volatile = true;
    let old = snapshot(
        "A",
        1,
        vec![
            programs(
                &["Name", "Version", "Publisher"],
                &[
                    &["kept", "1", "x"],
                    &["upgraded", "1", "x"],
                    &["removed", "1", "x"],
                    &["twice", "1", "x"],
                    &["twice", "2", "x"],
                ],
            ),
            volatile.clone(),
            section(
                "system/security",
                &["Field", "Value"],
                &[&["TPM", "Needs administrator"], &["UAC", ""]],
            ),
            section("hardware/usb", &["Device"], &[&["stick"]]),
            section("hardware/pci", &["Device"], &[&["card"]]),
        ],
    );
    volatile.rows = vec![strings(&["2"])];
    let new = snapshot(
        "A",
        2,
        vec![
            // Columns reordered.
            programs(
                &["Name", "Publisher", "Version"],
                &[
                    &["twice", "x", "2"],
                    &["kept", "x", "1"],
                    &["added", "x", "9"],
                    &["upgraded", "x", "2"],
                    &["twice", "x", "3"],
                ],
            ),
            volatile,
            section(
                "system/security",
                &["Field", "Value"],
                &[&["TPM", "2.0"], &["UAC", "On"]],
            ),
            section("hardware/pci", &["Device"], &[]),
            section("new/section", &["Device"], &[&["x"]]),
        ],
    );
    let d = diff(&old, &new);
    let got: Vec<(&str, Change)> = d.iter().map(|d| (d.key.as_str(), d.change)).collect();
    assert_eq!(
        got,
        [
            ("twice", Change::Changed),
            ("added", Change::Added),
            ("upgraded", Change::Changed),
            ("removed", Change::Removed)
        ]
    );
    assert_eq!(
        d[2].cells,
        [Cell {
            column: "Version".into(),
            old: "1".into(),
            new: "2".into()
        }]
    );
    assert_eq!(
        (d[0].cells[0].old.as_str(), d[0].cells[0].new.as_str()),
        ("1", "3")
    );
    assert_eq!(d[1].cells.len(), 3);
    assert!(diff(&old, &old).is_empty());

    for f in Format::ALL {
        let out = export_diff(&old, &new, &d, f);
        assert!(out.contains("upgraded"), "{f:?}");
    }
    assert!(export_diff(&old, &old, &[], Format::Text).contains("No differences."));
    assert!(!export_diff(&hostile(), &hostile(), &[], Format::Html).contains("<script"));
}

fn memory(slots: &[&str], kind: &str) -> Vec<Section> {
    let rows = slots
        .iter()
        .map(|s| strings(&[s, "16 GiB", kind, "6000"]))
        .collect();
    let mut s = section(
        "hardware/memory",
        &["Slot", "Size", "Type", "Speed (MT/s)"],
        &[],
    );
    s.rows = rows;
    vec![s]
}

fn storage(media: &str, bus: &str, link: &str) -> Vec<Section> {
    vec![section(
        "hardware/storage",
        &["Drive", "Model", "Bus", "Media", "Size", "Link"],
        &[&["d", "Sample", bus, media, "1 TB", link]],
    )]
}

fn peak(slots: &[&str], kind: &str) -> Option<f64> {
    let r = rank_for(
        "me",
        &result("ram-read", 50.0, "GB/s", "cpu"),
        &memory(slots, kind),
        &[],
        None,
        &[],
    );
    r.entries
        .iter()
        .find(|e| e.source == Source::Specification)
        .map(|e| e.value)
}

#[test]
fn memory_peaks() {
    assert_eq!(
        peak(&["ChannelA-DIMM1", "ChannelB-DIMM1"], "DDR5"),
        Some(96.0)
    );
    assert_eq!(peak(&["DIMM_A2", "DIMM_B2"], "DDR5"), Some(96.0));
    assert_eq!(peak(&["P0 CHANNEL A", "P0 CHANNEL B"], "DDR5"), Some(96.0));
    assert_eq!(
        peak(
            &["Controller0-ChannelA-DIMM0", "Controller1-ChannelA-DIMM0"],
            "DDR5"
        ),
        Some(96.0)
    );
    assert_eq!(peak(&["DIMM_A1", "DIMM_A2"], "DDR5"), Some(48.0));
    assert_eq!(peak(&["DIMM 0"], "DDR5"), Some(48.0));
    assert_eq!(
        peak(&["DIMM 0", "DIMM 1", "DIMM 2", "DIMM 3"], "DDR5"),
        Some(96.0)
    );
    assert_eq!(peak(&["ChannelA-DIMM1"], "LPDDR5"), None);
}

fn folder(values: &[f64]) -> Fleet {
    let machines = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let latest = snapshot(&format!("PC-{i}"), 1, vec![]);
            let results = vec![
                (1, result("cpu-aes", *v, "GB/s", "cpu")),
                (2, result("cpu-aes", 1e9, "MB/s", "cpu")),
            ];
            Machine {
                host: latest.host.clone(),
                latest,
                live: None,
                changes: Vec::new(),
                results,
            }
        })
        .collect();
    Fleet {
        machines,
        errors: Vec::new(),
    }
}

#[test]
fn places_count_measured_machines_only() {
    let mine = result("cpu-aes", 50.0, "GB/s", "cpu");
    let alone = rank_for("me", &mine, &[], &[], None, &[]);
    assert_eq!((alone.place, alone.faster_than), (None, None));
    assert!(alone.summary.starts_with("Only this PC"));

    let imported = Reference {
        source: "Lab".into(),
        entries: vec![ReferenceEntry {
            bench: "cpu-aes".into(),
            label: "fast".into(),
            value: 999.0,
            unit: "GB/s".into(),
            note: String::new(),
        }],
    };
    let history = [
        (1, result("cpu-aes", 60.0, "GB/s", "cpu")),
        (2, result("cpu-aes", 55.0, "GB/s", "other cpu")),
        (3, mine.clone()),
    ];
    let three = rank_for(
        "pc-0",
        &mine,
        &[],
        &history,
        Some(&folder(&[999.0, 70.0, 40.0, f64::NAN])),
        &[imported],
    );
    assert_eq!((three.place, three.faster_than), (Some((2, 3)), None));
    assert_eq!(three.summary, "2nd of 3 machines.");
    let sources: Vec<Source> = three.entries.iter().map(|e| e.source).collect();
    assert_eq!(
        sources,
        [
            Source::Imported,
            Source::Folder,
            Source::History,
            Source::ThisPc,
            Source::Folder
        ]
    );

    let four = rank_for(
        "me",
        &mine,
        &[],
        &[],
        Some(&folder(&[70.0, 40.0, 30.0])),
        &[],
    );
    assert_eq!(four.summary, "2nd of 4 machines.");
    let values: Vec<f64> = (0..17)
        .map(|i| if i == 0 { 60.0 } else { i as f64 })
        .collect();
    let many = rank_for("me", &mine, &[], &[], Some(&folder(&values)), &[]);
    assert_eq!(
        many.summary,
        "2nd of 18 machines, faster than 94% of the others."
    );

    let latency = BenchResult {
        higher_is_better: false,
        ..mine.clone()
    };
    let lower = rank_for(
        "me",
        &latency,
        &[],
        &[],
        Some(&folder(&[70.0, 40.0, 30.0])),
        &[],
    );
    assert_eq!(lower.place, Some((3, 4)));
    assert_eq!(lower.entries[0].value, 30.0);

    let nan = rank_for(
        "me",
        &result("cpu-aes", f64::NAN, "GB/s", "cpu"),
        &[],
        &[],
        Some(&folder(&[1.0])),
        &[],
    );
    assert_eq!((nan.place, nan.entries.len()), (None, 1));
}

#[test]
fn drive_limits_and_ratings() {
    let read = result("disk-seq1m-q8t1-read", 6000.0, "MB/s", "Sample");
    let r = rank_for(
        "me",
        &read,
        &storage("SSD", "NVMe", "PCIe 4.0 x4"),
        &[],
        None,
        &[],
    );
    let spec = r
        .entries
        .iter()
        .find(|e| e.source == Source::Specification)
        .unwrap();
    assert_eq!(
        (spec.value, spec.label.as_str()),
        (7876.0, "PCIe 4.0 x4 link limit")
    );
    let ratings: Vec<&Entry> = r
        .entries
        .iter()
        .filter(|e| e.source == Source::MakerRating)
        .collect();
    assert_eq!(ratings.len(), 5);
    assert!(ratings.iter().all(|e| e.note.contains("https://")));
    let same: Vec<&str> = ratings
        .iter()
        .filter(|e| e.note.starts_with("same type as this drive"))
        .map(|e| e.label.as_str())
        .collect();
    assert_eq!(same, ["NVMe PCIe 4.0 SSD"]);
    assert_eq!(r.place, None, "ratings are not machines");

    let sata = rank_for(
        "me",
        &read,
        &storage("SSD", "SATA", "SATA 6 Gb/s"),
        &[],
        None,
        &[],
    );
    assert!(sata
        .entries
        .iter()
        .any(|e| e.source == Source::Specification && e.value == 600.0));
    let unknown = rank_for("me", &read, &storage("SSD", "NVMe", ""), &[], None, &[]);
    assert!(!unknown
        .entries
        .iter()
        .any(|e| e.source == Source::Specification));
    let odd = rank_for(
        "me",
        &result("disk-seq1m-q8t1-read", 1.0, "IOPS", "Sample"),
        &storage("HDD", "SATA", ""),
        &[],
        None,
        &[],
    );
    assert_eq!(odd.entries.len(), 1);

    // Every id that claims a specification gets one.
    let both = [
        memory(&["DIMM_A1"], "DDR4"),
        storage("SSD", "NVMe", "PCIe 3.0 x4"),
    ]
    .concat();
    for id in SPEC_IDS {
        let r = rank_for(
            "me",
            &result(id, 1.0, "GB/s", "Sample"),
            &both,
            &[],
            None,
            &[],
        );
        assert!(
            r.entries.iter().any(|e| e.source == Source::Specification),
            "{id}"
        );
    }
}

#[test]
fn reference_files_are_checked() {
    let dir = Dir::new("reference");
    let load = |text: &str| load_reference(&dir.write("r.json", text));
    let entry = |value: &str| {
        format!(
            r#"{{"source":"Lab","entries":[{{"bench":"nope","label":"l","value":{value},"unit":"GB/s"}}]}}"#
        )
    };
    assert_eq!(load(&entry("1.5")).unwrap().entries.len(), 1);
    for bad in ["0", "-1", "1e999"] {
        assert!(load(&entry(bad)).is_err(), "{bad}");
    }
    assert!(load(r#"{"source":" ","entries":[]}"#).is_err());
    let many = vec![r#"{"bench":"b","label":"l","value":1,"unit":"u"}"#; 10_001].join(",");
    assert!(load(&format!(r#"{{"source":"s","entries":[{many}]}}"#)).is_err());
    assert!(load(&" ".repeat((5 << 20) + 1))
        .unwrap_err()
        .contains("5 MiB"));
}

fn temperature(value: f64) -> Vec<Reading> {
    vec![Reading {
        id: "cpu/temp/package".into(),
        label: "CPU package".into(),
        kind: rig_core::ReadingKind::Temperature,
        value,
    }]
}

#[test]
fn reading_alerts_wait_repeat_and_rearm() {
    let mut w = Watcher::new(AlertConfig {
        repeat_minutes: 1,
        ..AlertConfig::default()
    });
    let mut at = |now, value| w.readings(now, &temperature(value)).len();
    assert_eq!(at(0, 96.0), 0);
    assert_eq!(at(29, 96.0), 0);
    assert_eq!(at(30, 96.0), 1);
    assert_eq!(at(60, 96.0), 0, "not before the repeat interval");
    assert_eq!(at(90, 96.0), 1);
    assert_eq!(at(91, 80.0), 0);
    assert_eq!(at(92, 96.0), 0, "waits again after it re-armed");
    assert_eq!(at(122, 96.0), 1);
}

#[test]
fn a_rule_on_one_sensor_leaves_its_longer_named_neighbours_alone() {
    let load = |n: u32| Reading {
        id: format!("cpu/load/{n}"),
        label: format!("CPU thread {n} load"),
        kind: rig_core::ReadingKind::Load,
        value: 99.0,
    };
    let fired = |id: &str| {
        let mut w = Watcher::new(AlertConfig {
            rules: vec![Rule {
                name: "Busy".into(),
                enabled: true,
                when: When::Reading {
                    id: id.into(),
                    above: Some(90.0),
                    below: None,
                    for_seconds: 0,
                },
            }],
            ..AlertConfig::default()
        });
        w.readings(0, &[load(1), load(10)]).len()
    };
    assert_eq!(fired("cpu/load/1"), 1);
    assert_eq!(fired("cpu/load/"), 2);
}

#[test]
fn inventory_alerts() {
    let smart = |health: &str| {
        section(
            "hardware/smart",
            &["Drive", "Health"],
            &[&["d0", health], &["d1", "Good"]],
        )
    };
    let programs = |rows: &[&[&str]]| section("software/programs", &["Name", "Version"], rows);
    let before = snapshot("A", 1, vec![smart("Good"), programs(&[&["a", "1"]])]);
    let after = snapshot(
        "A",
        2,
        vec![
            smart("Bad"),
            programs(&[&["a", "2"], &["b\r\nfake line", "1"]]),
        ],
    );
    let mut w = Watcher::new(AlertConfig::default());
    assert!(w.inventory(0, None, &before).is_empty());
    let alerts = w.inventory(1, Some(&before), &after);
    let messages: Vec<&str> = alerts.iter().map(|a| a.message.as_str()).collect();
    assert_eq!(messages[0], "d0: Health is Bad");
    assert!(
        messages[1].starts_with("software/programs: 1 added, 0 removed, 1 changed"),
        "{}",
        messages[1]
    );
    assert!(
        w.inventory(2, Some(&after), &after).is_empty(),
        "no repeat so soon"
    );
    assert!(w.inventory(3, None, &before).is_empty());
    assert_eq!(
        w.inventory(4, None, &after).len(),
        1,
        "re-armed after it was good"
    );
}

#[test]
fn rules_round_trip() {
    let config = AlertConfig::default();
    let text = serde_json::to_string(&config).unwrap();
    assert_eq!(serde_json::from_str::<AlertConfig>(&text).unwrap(), config);
    let small: AlertConfig = serde_json::from_str(
        r#"{"rules":[{"name":"n","enabled":true,"when":"reading","id":"cpu/","above":1}]}"#,
    )
    .unwrap();
    assert_eq!(small.repeat_minutes, 240);
}

#[test]
fn delivery_writes_one_line_and_runs_no_shell() {
    let dir = Dir::new("deliver");
    let log = dir.0.join("alerts.log");
    let seen = dir.0.join("seen");
    let mut config = AlertConfig {
        log_file: Some(log.clone()),
        ..AlertConfig::default()
    };
    if cfg!(unix) {
        let script = r#"printf %s "$RIGSCOPE_HOST,$RIGSCOPE_RULE,$RIGSCOPE_MESSAGE" > "$1.tmp" && mv "$1.tmp" "$1""#;
        config.command = strings(&["sh", "-c", script, "sh", seen.to_str().unwrap()]);
    }
    let alert = Alert {
        unix: 0,
        host: "h&h".into(),
        rule: "r|r".into(),
        message: "$(touch x) \"q\"\r\nsecond &|<>^%!\u{1}".into(),
    };
    deliver(&config, &alert).unwrap();
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        "1970-01-01T00:00:00Z h&h r|r: $(touch x) \"q\"  second &|<>^%! \n"
    );
    if cfg!(unix) {
        for _ in 0..500 {
            if seen.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            std::fs::read_to_string(&seen).unwrap(),
            "h+h,r/r,$(touch x) 'q'  second +/[]'pct. "
        );
    }
    config.command = strings(&["/no/such/program"]);
    assert!(deliver(&config, &alert)
        .unwrap_err()
        .contains("/no/such/program"));
}

#[test]
fn a_folder_of_snapshots() {
    let dir = Dir::new("fleet");
    let now = super::now_unix();
    let machine = |host: &str, age_days: u64, version: &str| {
        let mut s = snapshot(
            host,
            now - age_days * 86_400,
            vec![
                section(
                    "summary",
                    &["Field", "Value"],
                    &[
                        &["Operating system", "Sample OS"],
                        &["Processor", "Sample CPU"],
                    ],
                ),
                section(
                    "software/programs",
                    &["Name", "Version"],
                    &[&["app", version]],
                ),
            ],
        );
        s.results
            .push(result("cpu-aes", age_days as f64 + 1.0, "GB/s", "cpu"));
        s
    };
    for s in [
        machine("A", 2, "1"),
        machine("A", 1, "2"),
        machine("B", 400, "1"),
        machine("B", 300, "2"),
        machine("C", 200, "1"),
        machine("C", 1, "3"),
    ] {
        dir.save(&s);
    }
    dir.write("A_zz.json", "{\"schema\":1,\"host\":");
    // Windows forbids < and > in file names, so it gets the other characters HTML cares about.
    let hostile = if cfg!(windows) {
        "&'script.json"
    } else {
        "<script>.json"
    };
    dir.write(hostile, "<script>");
    dir.write("notes.txt", "ignored");
    let huge = dir.write("huge.json", "");
    std::fs::File::options()
        .write(true)
        .open(huge)
        .unwrap()
        .set_len(65 << 20)
        .unwrap();
    std::fs::create_dir(dir.0.join("live")).unwrap();
    let live = Snapshot {
        sections: Vec::new(),
        ..machine("a", 0, "")
    };
    dir.write("live/A.json", export(&live, Format::Json));
    dir.write(
        "live/D.json",
        export(&snapshot("D", now - 3600, vec![]), Format::Json),
    );

    let mut last = (0, 0);
    let fleet = load_fleet(&dir.0, 90, &AtomicBool::new(false), &mut |a, b| {
        last = (a, b)
    })
    .unwrap();
    assert_eq!(last.0, last.1);
    let hosts: Vec<&str> = fleet.machines.iter().map(|m| m.host.as_str()).collect();
    assert_eq!(hosts, ["A", "B", "C", "D"]);
    assert_eq!(fleet.errors.len(), 3);
    let (a, b, c) = (&fleet.machines[0], &fleet.machines[1], &fleet.machines[2]);
    assert_eq!(
        (a.changes.len(), a.results.len(), a.live.is_some()),
        (1, 2, true)
    );
    // Only old files: the newest is kept. Old then new: the old one does not count.
    assert_eq!(
        (b.changes.len(), b.results.len(), b.latest.taken_unix),
        (0, 1, now - 300 * 86_400)
    );
    assert_eq!((c.changes.len(), c.results.len()), (0, 1));

    assert_eq!(
        counts(&fleet, "summary", "Processor"),
        [("Sample CPU".to_string(), 3)]
    );
    assert_eq!(
        counts(&fleet, "software/programs", "Version"),
        [("2".to_string(), 2), ("3".to_string(), 1)]
    );

    for f in Format::ALL {
        let out = export_fleet(&fleet, f);
        assert!(!out.is_empty());
        if matches!(f, Format::Html | Format::Xml) {
            assert!(!out.contains("<script"), "{f:?}");
        }
    }
    let html = export_fleet(&fleet, Format::Html);
    assert!(
        html.contains("Stale since")
            && html.contains("Live")
            && html.contains("Version: 1 -&gt; 2")
    );
    let shown = if cfg!(windows) {
        "script.json"
    } else {
        "&lt;script&gt;.json"
    };
    assert!(
        html.contains("Unreadable files") && html.contains(shown) && !html.contains("<script>")
    );
    assert!(load_fleet(&dir.0, 0, &AtomicBool::new(true), &mut |_, _| {}).is_err());
    assert!(load_fleet(
        &dir.0.join("none"),
        0,
        &AtomicBool::new(false),
        &mut |_, _| {}
    )
    .is_err());
}

#[test]
fn devices_are_told_by_their_path() {
    for path in [
        r"\\.\PhysicalDrive0",
        "//./PhysicalDrive1",
        r"\\.\C:",
        r"\\.\pipe\x",
        r"\\?\PhysicalDrive0",
        r"\\?\GLOBALROOT\Device\Harddisk0\DR0",
        r"\\?\Volume{0000}\",
    ] {
        assert!(is_device_path(Path::new(path)), "{path}");
    }
    if cfg!(unix) {
        for path in ["/dev/sda", "/dev/nvme0n1", "/dev/disk/by-id/x"] {
            assert!(is_device_path(Path::new(path)), "{path}");
        }
    }
    for path in [
        "report.json",
        "/dev/shm/report.json",
        "/home/dev/report.json",
        r"C:\out\report.html",
        r"\\server\audit$\PC.json",
        r"\\?\C:\long\report.html",
        r"\\?\UNC\server\share\x.json",
    ] {
        assert!(!is_device_path(Path::new(path)), "{path}");
    }
}

#[test]
fn writing_replaces_plain_files_only() {
    let dir = Dir::new("write");
    let path = dir.0.join("a.json");
    write_file(&path, b"a longer text").unwrap();
    write_file(&path, b"short").unwrap();
    // A name with a time is never written over.
    let again = create_file(&path, b"x").unwrap_err();
    assert_eq!(again.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "short");
    create_file(&dir.0.join("new.json"), b"x").unwrap();
    assert!(write_file(&dir.0, b"x").is_err());
    // Refused by the path alone: on Unix this is an ordinary relative name, nothing is opened.
    let drive = Path::new(r"\\.\PhysicalDrive9");
    assert!(write_file(drive, b"x").is_err());
    assert!(create_file(drive, b"x").is_err());
    assert!(!drive.exists());
}

#[cfg(unix)]
#[test]
fn writing_never_goes_through_a_link() {
    use std::os::unix::fs::symlink;
    let dir = Dir::new("links");
    let victim = dir.write("victim", "keep me");
    let s = snapshot("PC", 1, vec![]);
    let live = dir.0.join("live");
    let file = live.join("PC.json");
    std::fs::create_dir(&live).unwrap();

    symlink(&victim, &file).unwrap();
    assert!(write_live(&dir.0, &s).is_err());
    assert!(write_file(&file, b"x").is_err());
    assert!(create_file(&file, b"x").is_err());
    let config = AlertConfig {
        log_file: Some(file.clone()),
        ..AlertConfig::default()
    };
    let alert = Alert {
        unix: 0,
        host: "h".into(),
        rule: "r".into(),
        message: "m".into(),
    };
    assert!(deliver(&config, &alert).is_err());

    std::fs::remove_file(&file).unwrap();
    std::fs::hard_link(&victim, &file).unwrap();
    assert!(write_live(&dir.0, &s).is_err());

    // A link to nothing must not create its target.
    std::fs::remove_file(&file).unwrap();
    symlink(dir.0.join("nowhere"), &file).unwrap();
    assert!(write_live(&dir.0, &s).is_err());
    assert!(!dir.0.join("nowhere").exists());

    // The folder itself as a link.
    std::fs::remove_file(&file).unwrap();
    std::fs::remove_dir(&live).unwrap();
    let elsewhere = dir.0.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    symlink(&elsewhere, &live).unwrap();
    assert!(write_live(&dir.0, &s).is_err());
    assert!(!elsewhere.join("PC.json").exists());
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");

    // The plain case: the folder is made, and the file is replaced each time.
    std::fs::remove_file(&live).unwrap();
    write_live(&dir.0, &s).unwrap();
    let path = write_live(&dir.0, &s).unwrap();
    assert_eq!(load_snapshot(&path), Ok(s));
}

#[test]
fn a_temperature_limit_needs_the_sensor_of_what_is_loaded() {
    let sensor = |id: &str| Reading {
        id: id.into(),
        ..temperature(50.0).remove(0)
    };
    let drive = [sensor("disk/temp/0")];
    assert_eq!(missing_temperatures(true, true, &drive), ["CPU", "GPU"]);
    let card = [sensor("gpu/temp/0")];
    assert_eq!(missing_temperatures(true, true, &card), ["CPU"]);
    let processor = [sensor("cpu/temp/package")];
    assert_eq!(missing_temperatures(false, true, &processor), ["GPU"]);
    assert!(missing_temperatures(true, false, &processor).is_empty());
    assert!(missing_temperatures(false, false, &[]).is_empty());
}

#[test]
fn a_report_from_the_future_is_listed_not_shown() {
    let dir = Dir::new("future");
    let now = super::now_unix();
    let month = 30 * 86_400;
    dir.save(&snapshot("A", now - 100, vec![]));
    dir.save(&snapshot("A", now + month, vec![]));
    dir.save(&snapshot("B", now + month, vec![]));
    std::fs::create_dir(dir.0.join("live")).unwrap();
    let live = |host: &str, at| export(&snapshot(host, at, vec![]), Format::Json);
    dir.write("live/A.json", live("A", now + 3600));
    dir.write("live/C.json", live("C", now + month));

    let fleet = load_fleet(&dir.0, 0, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
    let hosts: Vec<&str> = fleet.machines.iter().map(|m| m.host.as_str()).collect();
    assert_eq!(hosts, ["A"]);
    assert_eq!(fleet.machines[0].latest.taken_unix, now - 100);
    assert_eq!(fleet.errors.len(), 3);
    assert!(fleet.errors.iter().all(|e| e.1.contains("future")));
    assert_eq!(fleet.machines[0].is_live(now), Some(false));
    let rows = read_csv(&export_fleet(&fleet, Format::Csv));
    assert!(!rows.iter().flatten().any(|cell| cell == "Live"));
}

#[test]
fn a_flooded_folder_stops_at_the_limits() {
    use super::fleet::{load_within, Limits, MAX_ERRORS};
    let load = |dir: &Dir, limits: &Limits| {
        load_within(limits, &dir.0, 0, &AtomicBool::new(false), &mut |_, _| {}).unwrap()
    };
    let all = Limits {
        read: u64::MAX,
        held: u64::MAX,
        machines: 100,
        results: 100,
    };
    let listed =
        |fleet: &Fleet, what: &str| fleet.errors.iter().filter(|e| e.1.contains(what)).count();
    let results = |fleet: &Fleet| {
        fleet
            .machines
            .iter()
            .map(|m| m.results.len())
            .sum::<usize>()
    };

    let dir = Dir::new("flood");
    let now = super::now_unix();
    let mut size = 0;
    for host in ["A", "B", "C"] {
        let mut s = snapshot(host, now - 100, vec![]);
        s.results = vec![result("x", 1.0, "u", "d"); 3];
        size = std::fs::metadata(dir.save(&s)).unwrap().len();
    }
    let f = load(&dir, &Limits { machines: 2, ..all });
    assert_eq!((f.machines.len(), listed(&f, "computers")), (2, 1));
    let f = load(
        &dir,
        &Limits {
            read: 2 * size,
            ..all
        },
    );
    assert_eq!((f.machines.len(), listed(&f, "bytes read")), (2, 1));
    let held = size + 400;
    let f = load(&dir, &Limits { held, ..all });
    assert_eq!((f.machines.len(), listed(&f, "memory limit")), (1, 2));
    let f = load(&dir, &Limits { results: 4, ..all });
    assert_eq!((results(&f), listed(&f, "results left out")), (4, 2));

    let dir = Dir::new("flood-changes");
    let version = |at, v: &str| {
        let rows: &[&[&str]] = &[&["app", v]];
        let columns = ["Name", "Version"];
        dir.save(&snapshot(
            "A",
            at,
            vec![section("software/programs", &columns, rows)],
        ))
    };
    version(now - 200, "1");
    let size = std::fs::metadata(version(now - 100, "2")).unwrap().len();
    let f = load(
        &dir,
        &Limits {
            held: size + 10,
            ..all
        },
    );
    assert!(f.machines[0].changes.is_empty());
    assert_eq!(listed(&f, "changes left out"), 1);

    let dir = Dir::new("flood-errors");
    for i in 0..MAX_ERRORS + 5 {
        dir.write(&format!("{i}.json"), "x");
    }
    let f = load(&dir, &all);
    assert_eq!(f.errors.len(), MAX_ERRORS + 1);
    assert!(f.errors[MAX_ERRORS].1.starts_with("5 more"));
}

#[test]
fn a_temperature_limit_watches_only_what_is_under_load() {
    let sensor = |id: &str, value| rig_core::Reading {
        id: id.into(),
        label: id.into(),
        kind: rig_core::ReadingKind::Temperature,
        value,
    };
    // A laptop without a processor sensor: a hot ACPI zone, a card and a drive.
    let laptop = [
        sensor("acpi/temp/0", 94.0),
        sensor("gpu/temp/0", 60.0),
        sensor("disk/temp/0", 74.0),
    ];
    let ids = |cpu, gpu, disk, readings| {
        watched_temperatures(Load { cpu, gpu, disk }, readings)
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(false, false, true, &laptop), ["disk/temp/0"]);
    assert_eq!(ids(false, true, false, &laptop), ["gpu/temp/0"]);
    assert_eq!(ids(true, false, false, &laptop), ["acpi/temp/0"]);
    assert!(cpu_temperature_is_acpi(&laptop));
    assert!(missing_temperatures(true, true, &laptop).is_empty());

    // With a processor sensor the zone is left alone.
    let desktop = [
        sensor("acpi/temp/0", 101.0),
        sensor("cpu/temp/ccd1", 70.0),
        sensor("cpu/temp/package", 65.0),
    ];
    assert_eq!(
        ids(true, false, false, &desktop),
        ["cpu/temp/ccd1", "cpu/temp/package"]
    );
    assert!(!cpu_temperature_is_acpi(&desktop));
    assert_eq!(cpu_temperature(&desktop).unwrap().id, "cpu/temp/package");
}

#[test]
fn a_drive_scan_stops_for_a_hot_drive_only() {
    let at = |id: &str, value| Reading {
        id: id.into(),
        label: id.into(),
        kind: ReadingKind::Temperature,
        value,
    };
    let readings = [
        at("cpu/temp/package", 95.0),
        at("disk/temp/0", 79.0),
        at("disk/temp/1", 81.0),
    ];
    assert_eq!(drive_too_hot(&readings, 80.0).unwrap().id, "disk/temp/1");
    assert!(drive_too_hot(&readings, 82.0).is_none());
    assert!(drive_too_hot(&readings[..1], 40.0).is_none());
}
