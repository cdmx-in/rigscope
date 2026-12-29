//! Snapshot export (HTML, CSV, JSON, XML, text), comparison, fleet audit, ranking and alerts.
//! Snapshot files and the fleet folder are treated as hostile: any machine can write there.
mod alerts;
mod diff;
mod export;
mod fleet;
mod rank;
mod write;

pub use alerts::{deliver, Alert, AlertConfig, Rule, Watcher, When};
pub use diff::{diff, Cell, Change, Difference};
pub use export::{clean, csv_line, export, export_diff, export_fleet, Format};
pub use fleet::{counts, load_fleet, ChangeSet, Fleet, Machine};
pub use rank::{
    load_reference, rank, rank_for, Entry, Ranking, Reference, ReferenceEntry, Source, SPEC_IDS,
};
pub use write::{create_file, is_device_path, open_file, write_file, write_live};

use rig_core::{BenchResult, Reading, ReadingKind, Section, Snapshot};
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA: u32 = 1;
const MAX_SNAPSHOT: u64 = 64 << 20;
const MAX_ROWS: usize = 200_000;
const MAX_COLUMNS: usize = 64;
/// What rig-info puts in a cell it may not read.
const NEEDS_ADMIN: &str = "Needs administrator";

pub fn host_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

pub(crate) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Non-finite values are dropped: JSON cannot hold them, so the saved file would not load again.
pub fn new_snapshot(
    sections: Vec<Section>,
    mut readings: Vec<Reading>,
    mut results: Vec<BenchResult>,
) -> Snapshot {
    readings.retain(|r| r.value.is_finite());
    results.retain(|r| r.value.is_finite());
    Snapshot {
        schema: SCHEMA,
        host: host_name(),
        taken_unix: now_unix(),
        sections,
        readings,
        results,
    }
}

/// Parts a stress test puts under load. `cpu` also stands for the FPU, cache and memory tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct Load {
    pub cpu: bool,
    pub gpu: bool,
    pub disk: bool,
}

fn temperatures<'a>(
    readings: &'a [Reading],
    prefix: &'static str,
) -> impl Iterator<Item = &'a Reading> {
    readings.iter().filter(move |r| {
        r.kind == ReadingKind::Temperature && r.id.starts_with(prefix) && r.value.is_finite()
    })
}

/// No sensor reads the processor and an ACPI zone is all there is to go by. A zone may sit next
/// to the processor rather than in it, so say where the figure comes from.
pub fn cpu_temperature_is_acpi(readings: &[Reading]) -> bool {
    temperatures(readings, "cpu/temp/").next().is_none()
        && temperatures(readings, "acpi/temp/").next().is_some()
}

/// The sensors that stand for the processor: its own, else the ACPI zones.
fn cpu_temperatures(readings: &[Reading]) -> impl Iterator<Item = &Reading> {
    let prefix = if cpu_temperature_is_acpi(readings) {
        "acpi/temp/"
    } else {
        "cpu/temp/"
    };
    temperatures(readings, prefix)
}

/// The processor temperature to show: the package sensor, else the hottest of what stands for it.
pub fn cpu_temperature(readings: &[Reading]) -> Option<&Reading> {
    cpu_temperatures(readings)
        .find(|r| r.id == "cpu/temp/package")
        .or_else(|| cpu_temperatures(readings).max_by(|a, b| a.value.total_cmp(&b.value)))
}

/// The temperatures a stress test's limit applies to: those of the parts under load, no others.
pub fn watched_temperatures(load: Load, readings: &[Reading]) -> impl Iterator<Item = &Reading> {
    let cpu = load.cpu.then(|| cpu_temperatures(readings));
    let gpu = load.gpu.then(|| temperatures(readings, "gpu/temp/"));
    let disk = load.disk.then(|| temperatures(readings, "disk/temp/"));
    cpu.into_iter()
        .flatten()
        .chain(gpu.into_iter().flatten())
        .chain(disk.into_iter().flatten())
}

/// The hottest drive at or past `limit` °C: a drive scan stops then.
// ponytail: any drive, not only the scanned one; map the path to its sensor if a hot neighbour
// gets in the way.
pub fn drive_too_hot(readings: &[Reading], limit: f64) -> Option<&Reading> {
    temperatures(readings, "disk/temp/")
        .filter(|r| r.value >= limit)
        .max_by(|a, b| a.value.total_cmp(&b.value))
}

/// Parts under load whose temperature no sensor reads, so a temperature limit cannot protect them.
pub fn missing_temperatures(cpu: bool, gpu: bool, readings: &[Reading]) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if cpu && cpu_temperature(readings).is_none() {
        missing.push("CPU");
    }
    if gpu && temperatures(readings, "gpu/temp/").next().is_none() {
        missing.push("GPU");
    }
    missing
}

fn format_time(unix: u64, zone: jiff::tz::TimeZone, format: &str) -> String {
    i64::try_from(unix)
        .ok()
        .and_then(|s| jiff::Timestamp::from_second(s).ok())
        .map_or_else(
            || unix.to_string(),
            |t| t.to_zoned_datetime(zone).strftime(format).to_string(),
        )
}

/// "26 Dec 2026, 7:31 AM" in the machine's zone.
pub fn local_time(unix: u64) -> String {
    format_time(unix, jiff::tz::TimeZone::system(), "%-d %b %Y, %-I:%M %p")
}

pub(crate) fn local_date(unix: u64) -> String {
    format_time(unix, jiff::tz::TimeZone::system(), "%-d %b %Y")
}

/// "2026-12-26T02:01:55Z", for files a program reads.
pub fn iso_time(unix: u64) -> String {
    format_time(unix, jiff::tz::TimeZone::UTC, "%Y-%m-%dT%H:%M:%SZ")
}

/// A host name as part of a file name: `[A-Za-z0-9._-]`, at most 64 characters, never empty,
/// "." or "..", never a Windows device name.
fn safe_host(host: &str) -> String {
    let s: String = host
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c))
        .take(64)
        .collect();
    let stem = s.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    match s.as_str() {
        "" | "." | ".." => "unknown".into(),
        _ if device => format!("_{s}"),
        _ => s,
    }
}

/// "PC-042_20261226T020155Z.json"
pub fn file_name(s: &Snapshot, ext: &str) -> String {
    format!(
        "{}_{}.{ext}",
        safe_host(&s.host),
        format_time(s.taken_unix, jiff::tz::TimeZone::UTC, "%Y%m%dT%H%M%SZ")
    )
}

/// Reads a regular text file of at most `max` bytes: UTF-8, or the UTF-16 that Windows
/// PowerShell 5 writes when output is redirected to a file.
pub fn read_text(path: &Path, max: u64) -> Result<String, String> {
    let too_large = || format!("larger than {} MiB", max >> 20);
    // Checked before opening: opening a pipe would block for ever.
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() > max {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(max + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max {
        return Err(too_large());
    }
    match bytes.strip_prefix(&[0xff, 0xfe]) {
        Some(rest) => {
            let units = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_le_bytes([p[0], p[1]]));
            Ok(char::decode_utf16(units)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect())
        }
        None => String::from_utf8(bytes)
            .map(|t| t.trim_start_matches('\u{feff}').to_string())
            .map_err(|_| "not UTF-8 text".into()),
    }
}

pub fn load_snapshot(path: &Path) -> Result<Snapshot, String> {
    let s: Snapshot = serde_json::from_str(&read_text(path, MAX_SNAPSHOT)?)
        .map_err(|e| format!("not a snapshot: {e}"))?;
    if s.schema > SCHEMA {
        return Err(format!(
            "made by a newer version (schema {}, this one reads {SCHEMA})",
            s.schema
        ));
    }
    if s.sections
        .iter()
        .any(|x| x.rows.len() > MAX_ROWS || x.columns.len() > MAX_COLUMNS)
    {
        return Err(format!(
            "a section has over {MAX_ROWS} rows or {MAX_COLUMNS} columns"
        ));
    }
    Ok(s)
}

#[cfg(test)]
mod tests;
