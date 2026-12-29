//! What each command does. `Ok(true)` = done and something was found.
use crate::Command;
use clap::Args;
use rig_bench::{Bench, Options, ScanProgress, Stress, StressConfig};
use rig_core::{BenchResult, Reading, Section, Snapshot};
use rig_report::*;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, ErrorKind, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

#[derive(Args)]
pub struct BenchArgs {
    /// Benchmark ids; none = all
    ids: Vec<String>,
    #[arg(long, value_parser = ["cpu", "fpu", "memory", "disk", "gpu"])]
    group: Option<String>,
    /// List the benchmarks and stop
    #[arg(long)]
    list: bool,
    /// Target run time of one benchmark
    #[arg(long, value_parser = positive)]
    seconds: Option<f64>,
    /// Folder for the temporary file of the disk tests
    #[arg(long, value_name = "DIR")]
    disk_dir: Option<PathBuf>,
    /// Raw drive for the read-only drive-* tests (needs administrator)
    #[arg(long, value_name = "PATH")]
    drive: Option<PathBuf>,
    #[arg(long)]
    json: bool,
    /// Results folder: rank against it and save the results there
    #[arg(long, value_name = "DIR")]
    share: Option<PathBuf>,
    /// Imported reference results (repeatable)
    #[arg(long, value_name = "FILE")]
    reference: Vec<PathBuf>,
}

#[derive(Args)]
#[group(required = true, multiple = true)]
struct Targets {
    #[arg(long)]
    cpu: bool,
    #[arg(long)]
    fpu: bool,
    #[arg(long)]
    cache: bool,
    /// Memory to test, in MiB
    #[arg(long, value_name = "MIB", value_parser = clap::value_parser!(u32).range(1..))]
    memory: Option<u32>,
    /// Folder for the temporary file of the disk test
    #[arg(long, value_name = "DIR")]
    disk: Option<PathBuf>,
    #[arg(long)]
    gpu: bool,
}

#[derive(Args)]
pub struct StressArgs {
    #[command(flatten)]
    targets: Targets,
    /// A render-* benchmark id
    #[arg(long, value_name = "ID", requires = "gpu")]
    scene: Option<String>,
    /// Video memory to test, in MiB
    #[arg(long, value_name = "MIB", requires = "gpu")]
    vram: Option<u32>,
    /// Stop after this long; default: until Ctrl+C
    #[arg(long, value_parser = positive)]
    minutes: Option<f64>,
    /// Stop when any temperature reaches this, in °C
    #[arg(long, value_name = "C", value_parser = positive, default_value_t = 100.0)]
    max_temp: f64,
}

#[derive(Args)]
pub struct WatchArgs {
    /// Alert rules, as printed by the rules command
    #[arg(long, value_name = "FILE")]
    rules: Option<PathBuf>,
    /// Seconds between sensor readings
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=3600))]
    interval: u64,
    /// Minutes between inventory checks; 0 = never
    #[arg(long, default_value_t = 60)]
    inventory_minutes: u32,
    /// Sensor log, one column per sensor
    #[arg(long, value_name = "FILE.csv")]
    log: Option<PathBuf>,
    /// Results folder: keep live/<HOST>.json up to date
    #[arg(long, value_name = "DIR")]
    share: Option<PathBuf>,
    /// Stop after this long
    #[arg(long, value_parser = positive)]
    minutes: Option<f64>,
}

pub(crate) fn positive(text: &str) -> Result<f64, String> {
    text.parse()
        .ok()
        .filter(|v| *v > 0.0 && *v <= 1e7)
        .ok_or_else(|| "a number above 0".into())
}

/// Ctrl+C asks a long command to stop; a second one, later, ends the process. `timeout -s INT`
/// signals the program and then its group, so the same request can arrive twice at once.
fn cancel() -> &'static AtomicBool {
    static CANCEL: AtomicBool = AtomicBool::new(false);
    static FIRST: OnceLock<Instant> = OnceLock::new();
    static HANDLER: Once = Once::new();
    HANDLER.call_once(|| {
        let _ = ctrlc::set_handler(|| {
            let first = *FIRST.get_or_init(Instant::now);
            if CANCEL.swap(true, SeqCst) && is_second_request(first.elapsed()) {
                std::process::exit(2);
            }
        });
    });
    &CANCEL
}

/// Whether a signal this long after the first one is a new request, not an echo of the first.
fn is_second_request(since_first: Duration) -> bool {
    since_first >= Duration::from_millis(500)
}

/// Writes to standard output. A closed pipe (`| head`) is not an error.
fn print(text: &str) -> Result<(), String> {
    match std::io::stdout().write_all(text.as_bytes()) {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// A line that overwrites itself, only when someone is watching.
fn progress(text: std::fmt::Arguments) {
    if std::io::stderr().is_terminal() {
        eprint!("\r{text}\x1b[K");
    }
}

fn inventory(only: &[String]) -> Vec<Section> {
    let mut sections = rig_info::inventory();
    sections.retain(|s| only.is_empty() || only.iter().any(|p| s.id.starts_with(p.as_str())));
    sections
}

/// `new`: the name carries a time, so nothing may be there already.
fn write_output(path: &Path, text: &str, new: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent); // a failure shows up in the write
    }
    let write = if new { create_file } else { write_file };
    write(path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// Host and time as `file_name` writes them, safe in a path.
fn host_and_time(s: &Snapshot) -> (String, String) {
    let name = file_name(s, "x");
    let (host, time) = name
        .trim_end_matches(".x")
        .rsplit_once('_')
        .unwrap_or_default();
    (host.into(), time.into())
}

/// `-`, a folder (gets `file_name`) or a file; `{host}` and `{time}` are replaced.
fn save(out: &str, format: Option<Format>, s: &Snapshot) -> Result<(), String> {
    if out == "-" {
        return print(&export(s, format.unwrap_or(Format::Json)));
    }
    let (host, time) = host_and_time(s);
    let mut path = PathBuf::from(out.replace("{host}", &host).replace("{time}", &time));
    let folder = path.is_dir() || out.ends_with(['/', '\\']);
    let format = if folder {
        let format = format.unwrap_or(Format::Json);
        path.push(file_name(s, format.ext()));
        format
    } else {
        format.or_else(|| Format::from_path(&path)).ok_or_else(|| {
            format!("{out}: end the name in .html, .csv, .json, .xml or .txt, or give --format")
        })?
    };
    write_output(&path, &export(s, format), folder || out.contains("{time}"))?;
    eprintln!("Wrote {}", path.display());
    Ok(())
}

fn load(path: &Path) -> Result<Snapshot, String> {
    load_snapshot(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn references(paths: &[PathBuf]) -> Result<Vec<Reference>, String> {
    paths
        .iter()
        .map(|p| load_reference(p).map_err(|e| format!("{}: {e}", p.display())))
        .collect()
}

fn fleet(dir: &Path, days: u32) -> Result<Fleet, String> {
    let fleet = load_fleet(dir, days, cancel(), &mut |done, total| {
        progress(format_args!("Reading {done} of {total} files"))
    })?;
    progress(format_args!(""));
    Ok(fleet)
}

/// Runs benchmarks in order; the flag says whether one failed.
fn run_benchmarks(
    benches: &[Bench],
    options: &Options,
    mut each: impl FnMut(&BenchResult) -> Result<(), String>,
) -> Result<(Vec<BenchResult>, bool), String> {
    let cancel = cancel();
    let (mut results, mut failed) = (Vec::new(), false);
    for (i, bench) in benches.iter().enumerate() {
        if bench.id.starts_with("drive-") && options.drive.is_none() {
            eprintln!("{}: skipped, it needs --drive", bench.id);
            continue;
        }
        progress(format_args!(
            "{} of {}: {}",
            i + 1,
            benches.len(),
            bench.name
        ));
        let outcome = rig_bench::run(bench.id, options, cancel);
        progress(format_args!(""));
        if cancel.load(SeqCst) {
            return Err("cancelled".into());
        }
        match outcome {
            Ok(result) => {
                each(&result)?;
                results.push(result);
            }
            Err(e) => {
                eprintln!("{}: {}", bench.id, clean(&e));
                failed = true;
            }
        }
    }
    Ok((results, failed))
}

/// Every test gets a preview slot: drawing it costs speed and the window does it, so scores compare.
fn bench_options() -> Options {
    Options {
        preview: Some(Default::default()),
        ..Options::default()
    }
}

fn select(ids: &[String], group: Option<&str>) -> Result<Vec<Bench>, String> {
    let all = rig_bench::list();
    let mut chosen = Vec::new();
    for id in ids {
        chosen.push(
            *all.iter()
                .find(|b| b.id == id)
                .ok_or_else(|| format!("unknown benchmark: {id} (see bench --list)"))?,
        );
    }
    if ids.is_empty() {
        chosen = all;
    }
    chosen.retain(|b| group.is_none_or(|g| format!("{:?}", b.group).eq_ignore_ascii_case(g)));
    if chosen.is_empty() {
        return Err("no such benchmarks (see bench --list)".into());
    }
    Ok(chosen)
}

fn bench(args: BenchArgs) -> Result<bool, String> {
    if args.list {
        for b in rig_bench::list() {
            let group = format!("{:?}", b.group).to_lowercase();
            print(&format!(
                "{:<24} {group:<7} {:<9} {}\n",
                b.id, b.unit, b.name
            ))?;
        }
        return Ok(false);
    }
    let benches = select(&args.ids, args.group.as_deref())?;
    let references = references(&args.reference)?;
    let mut options = bench_options();
    options.seconds = args.seconds.unwrap_or(options.seconds);
    options.disk_dir = args.disk_dir.unwrap_or(options.disk_dir);
    options.drive = args.drive;
    // Read before the tests, so it does not disturb them.
    let sections = if args.json && args.share.is_none() {
        Vec::new()
    } else {
        rig_info::inventory()
    };
    let others = args
        .share
        .as_deref()
        .filter(|_| !args.json)
        .and_then(|dir| {
            fleet(dir, 0)
                .map_err(|e| eprintln!("Cannot compare with other machines: {}", clean(&e)))
                .ok()
        });
    let mut compared = false;
    let (results, failed) = run_benchmarks(&benches, &options, |r| {
        if args.json {
            return Ok(());
        }
        let ranking = rank(r, &sections, &[], others.as_ref(), &references);
        compared |= ranking.place.is_some();
        print(&format!(
            "{}: {:.2} {} ({}; {})\n",
            r.name,
            r.value,
            r.unit,
            clean(&r.device),
            clean(&r.detail),
        ))?;
        match ranking.place {
            Some(_) => print(&format!("  {}\n", ranking.summary)),
            None => Ok(()),
        }
    })?;
    if results.is_empty() && !failed {
        return Err("nothing was run".into());
    }
    if args.json {
        print(&format!(
            "{}\n",
            serde_json::to_string_pretty(&results).map_err(|e| e.to_string())?
        ))?;
    }
    if !args.json && !compared && !results.is_empty() {
        eprintln!("{}", nothing_to_compare(args.share.is_some()));
    }
    if let Some(dir) = &args.share {
        let snapshot = new_snapshot(sections, Vec::new(), results);
        let path = dir.join(file_name(&snapshot, "json"));
        write_output(&path, &export(&snapshot, Format::Json), true)?;
        eprintln!("Wrote {}", path.display());
    }
    Ok(failed)
}

fn nothing_to_compare(with_folder: bool) -> &'static str {
    if with_folder {
        "No other machine in the results folder has these results yet."
    } else {
        "Only this PC has been measured. --share DIR compares with your other machines."
    }
}

fn show_rankings(
    snapshot: &Path,
    share: Option<&Path>,
    reference: &[PathBuf],
) -> Result<bool, String> {
    let s = load(snapshot)?;
    let others = share.map(|dir| fleet(dir, 0)).transpose()?;
    let references = references(reference)?;
    if s.results.is_empty() {
        eprintln!("No benchmark results in this snapshot.");
    }
    let mut compared = false;
    for result in &s.results {
        let ranking = rank_for(
            &s.host,
            result,
            &s.sections,
            &[],
            others.as_ref(),
            &references,
        );
        compared |= ranking.place.is_some();
        let summary = match ranking.place {
            Some(_) => format!(": {}", ranking.summary),
            None => String::new(),
        };
        print(&format!(
            "{} ({}){summary}\n",
            clean(&result.name),
            clean(&result.id),
        ))?;
        for e in &ranking.entries {
            let value = match e.low {
                Some(low) => format!("{low:.2}-{:.2}", e.value),
                None => format!("{:.2}", e.value),
            };
            let line = format!(
                "  {value:>17} {:<6} {:<18} {}  {}",
                clean(&result.unit),
                e.source.label(),
                clean(&e.label),
                clean(&e.note)
            );
            print(&format!("{}\n", line.trim_end()))?;
        }
    }
    if !compared && !s.results.is_empty() {
        eprintln!("{}", nothing_to_compare(share.is_some()));
    }
    Ok(false)
}

fn stress(args: StressArgs) -> Result<bool, String> {
    let t = args.targets;
    let timed = args.minutes.is_some();
    let writes_disk = t.disk.is_some();
    let config = StressConfig {
        cpu: t.cpu,
        fpu: t.fpu,
        cache: t.cache,
        memory_mib: t.memory.unwrap_or(0) as usize,
        disk_dir: t.disk,
        disk_mib: 1024,
        gpu: t.gpu,
        gpu_scene: args.scene,
        vram_mib: args.vram.unwrap_or(0) as usize,
        duration: args.minutes.map(|m| Duration::from_secs_f64(m * 60.0)),
        ..StressConfig::default()
    };
    let cancel = cancel();
    let mut sensors = rig_info::Sensors::new();
    std::thread::sleep(Duration::from_millis(300));
    // The limit is for the parts under test only.
    let load = Load {
        cpu: config.cpu || config.fpu || config.cache || config.memory_mib > 0,
        gpu: config.gpu,
        disk: config.disk_dir.is_some(),
    };
    let first = sensors.read();
    for part in missing_temperatures(load.cpu, load.gpu, &first) {
        eprintln!(
            "Warning: no {part} temperature sensor, so --max-temp cannot protect the {part}."
        );
    }
    if load.cpu && cpu_temperature_is_acpi(&first) {
        eprintln!(
            "Note: no processor temperature sensor. --max-temp watches the ACPI zone for the CPU, \
             which may not be the processor itself."
        );
    }
    if writes_disk {
        eprintln!("Long disk write tests wear out an SSD.");
    }
    let mut test = Stress::start(config)?;
    let mut too_hot = None;
    let mut next = Instant::now() + Duration::from_secs(1);
    while test.status().running {
        if cancel.load(SeqCst) {
            test.stop();
        }
        std::thread::sleep(Duration::from_millis(100));
        if Instant::now() < next {
            continue;
        }
        next += Duration::from_secs(1);
        let readings = sensors.read();
        let hot = watched_temperatures(load, &readings).max_by(|a, b| a.value.total_cmp(&b.value));
        if let Some(r) = hot.filter(|r| r.value >= args.max_temp && too_hot.is_none()) {
            too_hot = Some(format!("{} reached {:.0} °C", clean(&r.label), r.value));
            test.stop();
        }
        let status = test.status();
        progress(format_args!(
            "{} s, {} passes, {} errors{}{}",
            status.elapsed.as_secs(),
            status.passes,
            status.errors,
            hot.map_or(String::new(), |r| format!(", {:.0} °C", r.value)),
            status
                .gpu_fps
                .map_or(String::new(), |fps| format!(", {fps:.0} fps")),
        ));
    }
    let status = test.status();
    drop(test);
    progress(format_args!(""));
    for line in &status.log {
        print(&format!("{}\n", clean(line)))?;
    }
    let stopped = cancel.load(SeqCst);
    let (passed, verdict) = if status.errors > 0 {
        (
            false,
            format!(
                "FAILED: {} errors, {} of them on the GPU",
                status.errors, status.gpu_errors
            ),
        )
    } else if let Some(why) = too_hot {
        (false, format!("STOPPED: {why}"))
    } else if status.incomplete || status.passes == 0 {
        (false, "NOT COMPLETE: see the log".into())
    } else if stopped {
        // Without a time limit, Ctrl+C is the normal way to end.
        (!timed, "Stopped by you, no errors so far".into())
    } else {
        (true, "PASSED".into())
    };
    print(&format!(
        "{verdict}\n{} s, {} verified passes\n",
        status.elapsed.as_secs(),
        status.passes
    ))?;
    Ok(!passed)
}

fn scan(path: &Path, max_temp: f64) -> Result<bool, String> {
    let cancel = cancel();
    let mut sensors = rig_info::Sensors::new();
    let drive = Load {
        disk: true,
        ..Load::default()
    };
    if watched_temperatures(drive, &sensors.read())
        .next()
        .is_none()
    {
        eprintln!("Warning: no drive temperature sensor, so --max-temp cannot protect the drive.");
    }
    let mut too_hot = None;
    let mut next = Instant::now();
    let done = rig_bench::surface_scan(path, cancel, &mut |p: &ScanProgress| {
        if Instant::now() >= next {
            next = Instant::now() + Duration::from_secs(1);
            if let Some(r) = drive_too_hot(&sensors.read(), max_temp) {
                too_hot.get_or_insert(format!("{} reached {:.0} °C", clean(&r.label), r.value));
                cancel.store(true, SeqCst);
            }
        }
        let percent = p.done_bytes as f64 * 100.0 / p.total_bytes.max(1) as f64;
        progress(format_args!(
            "{percent:.1}%, {:.0} MiB/s, {} unreadable blocks",
            p.mib_per_s,
            p.bad_offsets.len()
        ));
    })?;
    progress(format_args!(""));
    for offset in &done.bad_offsets {
        print(&format!("Unreadable block at byte {offset}\n"))?;
    }
    print(&format!(
        "Read {} of {} bytes, {} unreadable blocks\n",
        done.done_bytes,
        done.total_bytes,
        done.bad_offsets.len()
    ))?;
    if done.done_bytes < done.total_bytes {
        let why = match &too_hot {
            Some(hot) => format!("stopped before the end: {hot}"),
            None => "cancelled before the end".into(),
        };
        if done.bad_offsets.is_empty() {
            return Err(why);
        }
        eprintln!("{why}");
    }
    Ok(!done.bad_offsets.is_empty())
}

/// The sensor log is wide: `time`, then one column per sensor seen at the first reading.
struct Log {
    file: File,
    columns: Vec<String>,
}

impl Log {
    fn open(path: &Path, readings: &[Reading]) -> Result<Self, String> {
        let fail = |e: std::io::Error| format!("{}: {e}", path.display());
        let columns: Vec<String> = readings.iter().map(|r| r.id.clone()).collect();
        let header = csv_line(std::iter::once("time").chain(columns.iter().map(String::as_str)));
        let mut file = open_file(
            path,
            OpenOptions::new().read(true).append(true).create(true),
        )
        .map_err(fail)?;
        let mut first = String::new();
        BufReader::new(&file).read_line(&mut first).map_err(fail)?;
        if first.is_empty() {
            write!(file, "\u{feff}{header}").map_err(fail)?;
        } else if first.trim_start_matches('\u{feff}') != header {
            return Err(format!(
                "{} has other columns; choose another file",
                path.display()
            ));
        }
        Ok(Log { file, columns })
    }

    fn add(&mut self, s: &Snapshot) -> std::io::Result<()> {
        let values: Vec<String> = self
            .columns
            .iter()
            .map(|id| {
                s.readings
                    .iter()
                    .find(|r| &r.id == id)
                    .map_or(String::new(), |r| format!("{:.2}", r.value))
            })
            .collect();
        let time = iso_time(s.taken_unix);
        let line =
            csv_line(std::iter::once(time.as_str()).chain(values.iter().map(String::as_str)));
        self.file.write_all(line.as_bytes())
    }
}

fn report(config: &AlertConfig, alerts: Vec<Alert>) -> Result<(), String> {
    for alert in alerts {
        print(&format!(
            "{} {}: {}\n",
            local_time(alert.unix),
            clean(&alert.rule),
            clean(&alert.message)
        ))?;
        if let Err(e) = deliver(config, &alert) {
            eprintln!("Alert not delivered: {}", clean(&e));
        }
    }
    Ok(())
}

fn watch(args: WatchArgs) -> Result<bool, String> {
    let config: AlertConfig = match &args.rules {
        None => AlertConfig::default(),
        Some(path) => read_text(path, 1 << 20)
            .and_then(|text| serde_json::from_str(&text).map_err(|e| e.to_string()))
            .map_err(|e| format!("{}: {e}", path.display()))?,
    };
    let mut watcher = Watcher::new(config.clone());
    let cancel = cancel();
    let end = args
        .minutes
        .map(|m| Instant::now() + Duration::from_secs_f64(m * 60.0));
    let over = || cancel.load(SeqCst) || end.is_some_and(|end| Instant::now() >= end);
    let mut sensors = rig_info::Sensors::new();
    std::thread::sleep(Duration::from_millis(300));
    let mut log = None;
    let mut previous = None;
    let mut next_inventory = (args.inventory_minutes > 0).then(Instant::now);
    // Reading the inventory takes seconds; sampling goes on meanwhile.
    let mut inventory: Option<std::thread::JoinHandle<Snapshot>> = None;
    loop {
        let next = Instant::now() + Duration::from_secs(args.interval);
        let now = new_snapshot(Vec::new(), sensors.read(), Vec::new());
        let mut alerts = watcher.readings(now.taken_unix, &now.readings);
        if let Some(path) = &args.log {
            if log.is_none() {
                log = Some(Log::open(path, &now.readings)?);
            }
            if let Some(Err(e)) = log.as_mut().map(|l| l.add(&now)) {
                eprintln!("{}: {e}", path.display());
            }
        }
        if let Some(dir) = &args.share {
            // A share may be away for a while: say so and carry on.
            if let Err(e) = write_live(dir, &now) {
                eprintln!("{}", clean(&e));
            }
        }
        if inventory.is_none() && next_inventory.is_some_and(|at| Instant::now() >= at) {
            inventory = Some(std::thread::spawn(|| {
                new_snapshot(rig_info::inventory(), Vec::new(), Vec::new())
            }));
        }
        report(&config, std::mem::take(&mut alerts))?;
        loop {
            let done = over();
            // On the way out, wait for an inventory still being read: its alerts count too.
            if inventory.as_ref().is_some_and(|i| done || i.is_finished()) {
                if let Some(Ok(current)) = inventory.take().map(|i| i.join()) {
                    let found = watcher.inventory(current.taken_unix, previous.as_ref(), &current);
                    report(&config, found)?;
                    previous = Some(current);
                }
                next_inventory = Some(
                    Instant::now() + Duration::from_secs(u64::from(args.inventory_minutes) * 60),
                );
            }
            if done {
                return Ok(false);
            }
            if Instant::now() >= next {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

pub fn run(command: Command) -> Result<bool, String> {
    match command {
        Command::Info { only, format } => {
            let snapshot = new_snapshot(inventory(&only), Vec::new(), Vec::new());
            print(&export(&snapshot, format))?;
        }
        Command::Report {
            out,
            format,
            only,
            bench,
        } => {
            let sections = inventory(&only);
            let (results, failed) = if bench {
                run_benchmarks(&rig_bench::list(), &bench_options(), |_| Ok(()))?
            } else {
                Default::default()
            };
            save(&out, format, &new_snapshot(sections, Vec::new(), results))?;
            return Ok(failed);
        }
        Command::Sensors { json } => {
            let mut sensors = rig_info::Sensors::new();
            std::thread::sleep(Duration::from_secs(1));
            let readings = sensors.read();
            if json {
                print(&format!(
                    "{}\n",
                    serde_json::to_string_pretty(&readings).map_err(|e| e.to_string())?
                ))?;
            } else {
                print(&export(
                    &new_snapshot(Vec::new(), readings, Vec::new()),
                    Format::Text,
                ))?;
            }
        }
        Command::Bench(args) => return bench(args),
        Command::Rank {
            snapshot,
            share,
            reference,
        } => return show_rankings(&snapshot, share.as_deref(), &reference),
        Command::Stress(args) => return stress(args),
        Command::Scan { path, max_temp } => return scan(&path, max_temp),
        Command::Compare { old, new, format } => {
            let (old, new) = (load(&old)?, load(&new)?);
            let differences = diff(&old, &new);
            print(&export_diff(&old, &new, &differences, format))?;
            return Ok(!differences.is_empty());
        }
        Command::Convert { input, out, format } => save(&out, format, &load(&input)?)?,
        Command::Fleet { dir, out, days } => {
            let format = match &out {
                Some(path) => Format::from_path(path)
                    .ok_or("end the name in .html, .csv, .json, .xml or .txt")?,
                None => Format::Text,
            };
            let text = export_fleet(&fleet(&dir, days)?, format);
            match out {
                Some(path) => write_output(&path, &text, false)?,
                None => print(&text)?,
            }
        }
        Command::Watch(args) => return watch(args),
        Command::Rules => {
            let rules =
                serde_json::to_string_pretty(&AlertConfig::default()).map_err(|e| e.to_string())?;
            print(&format!("{rules}\n"))?;
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_right_after_the_first_is_the_same_request() {
        assert!(!is_second_request(Duration::ZERO));
        assert!(!is_second_request(Duration::from_millis(20)));
        assert!(is_second_request(Duration::from_secs(1)));
    }

    #[test]
    fn saving_keeps_time_stamped_reports_and_refuses_devices() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../target/rigscope-cli-test/save-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = new_snapshot(Vec::new(), Vec::new(), Vec::new());
        let to = |name: &str| format!("{}/{name}", dir.display());

        // A fixed name is replaced; a folder or {time} gives a name that is never written over.
        for _ in 0..2 {
            save(&to("report.json"), None, &s).unwrap();
        }
        for out in [to(""), to("{host}-{time}.json")] {
            save(&out, None, &s).unwrap();
            assert!(save(&out, None, &s).is_err(), "{out}");
        }
        // Refused by the path alone: on Unix this is an ordinary relative name, nothing is opened.
        assert!(save(r"\\.\PhysicalDrive9", Some(Format::Json), &s).is_err());
        assert!(!Path::new(r"\\.\PhysicalDrive9").exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("report.json"), dir.join("link.json")).unwrap();
            assert!(save(&to("link.json"), None, &s).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
