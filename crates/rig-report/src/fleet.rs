use crate::{diff, load_snapshot, local_time, now_unix, Difference, MAX_SNAPSHOT, NEEDS_ADMIN};
use rig_core::{BenchResult, Snapshot};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChangeSet {
    pub from_unix: u64,
    pub to_unix: u64,
    pub differences: Vec<Difference>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub host: String,
    pub latest: Snapshot,
    pub live: Option<Snapshot>,
    pub changes: Vec<ChangeSet>,
    pub results: Vec<(u64, BenchResult)>,
}

impl Machine {
    /// None without a live file. Current means written within a minute of `now`, on either side:
    /// clocks differ by a little, and a file dated further ahead is not live.
    pub fn is_live(&self, now: u64) -> Option<bool> {
        self.live.as_ref().map(|l| now.abs_diff(l.taken_unix) <= 60)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Fleet {
    pub machines: Vec<Machine>,
    pub errors: Vec<(PathBuf, String)>,
}

/// Upper bounds of one audit: any computer can write into the folder.
pub(crate) struct Limits {
    /// Bytes read from all files.
    pub read: u64,
    /// What stays in memory: the files of the snapshots kept, plus the text of results and changes.
    pub held: u64,
    pub machines: usize,
    pub results: usize,
}

const LIMITS: Limits = Limits {
    read: 32 << 30,
    held: 1 << 30,
    machines: 10_000,
    results: 500_000,
};
/// Longest list of errors; what follows is only counted.
pub(crate) const MAX_ERRORS: usize = 1000;

/// Regular `*.json` files directly in `dir`, by name. Links are skipped: they could point anywhere.
fn json_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
        })
        .collect();
    files.sort();
    Ok(files)
}

fn result_bytes(r: &BenchResult) -> u64 {
    (100 + r.id.len() + r.name.len() + r.unit.len() + r.device.len() + r.detail.len()) as u64
}

fn difference_bytes(d: &Difference) -> u64 {
    let cells: usize = d
        .cells
        .iter()
        .map(|c| 80 + c.column.len() + c.old.len() + c.new.len())
        .sum();
    (100 + d.section_id.len() + d.section.len() + d.key.len() + cells) as u64
}

/// Adds the results of `s` while there is room. False when some were left out.
fn add_results(m: &mut Machine, s: &Snapshot, held: &mut u64, count: &mut usize) -> bool {
    for r in &s.results {
        let bytes = result_bytes(r);
        if *count == 0 || bytes > *held {
            return false;
        }
        *count -= 1;
        *held -= bytes;
        m.results.push((s.taken_unix, r.clone()));
    }
    true
}

fn machine(s: Snapshot) -> Machine {
    Machine {
        host: s.host.clone(),
        results: Vec::new(),
        latest: s,
        live: None,
        changes: Vec::new(),
    }
}

/// Reads a results folder. Memory use is one snapshot per machine, not per file.
pub fn load_fleet(
    dir: &Path,
    days: u32,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Fleet, String> {
    load_within(&LIMITS, dir, days, cancel, progress)
}

pub(crate) fn load_within(
    limits: &Limits,
    dir: &Path,
    days: u32,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Fleet, String> {
    // With our file names, name order is oldest first per host.
    let files = json_files(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let live_dir = dir.join("live");
    let live = if live_dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        json_files(&live_dir).unwrap_or_default()
    } else {
        Vec::new()
    };
    let now = now_unix();
    let oldest = if days == 0 {
        0
    } else {
        now.saturating_sub(u64::from(days) * 86_400)
    };

    let mut fleet = Fleet::default();
    let mut index: HashMap<String, usize> = HashMap::new();
    // File bytes of each machine's `latest` and `live`.
    let mut sizes: Vec<[u64; 2]> = Vec::new();
    // What is left of the limits.
    let (mut read, mut held, mut results) = (limits.read, limits.held, limits.results);
    let mut errors = Vec::new();
    let mut unlisted = 0usize;
    let mut skip = |path: &Path, why: &str| {
        if errors.len() < MAX_ERRORS {
            // A parse error quotes the file, which can be large.
            errors.push((path.to_path_buf(), why.chars().take(300).collect()));
        } else {
            unlisted += 1;
        }
    };
    const NO_MEMORY: &str = "skipped: the audit is at its memory limit";
    const NO_RESULTS: &str = "some results left out: the audit is at its limit";

    let total = files.len() + live.len();
    for (i, path) in files.iter().chain(&live).enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        progress(i, total);
        let size = std::fs::metadata(path).map_or(0, |m| m.len().min(MAX_SNAPSHOT));
        if size > read {
            skip(path, "not read: the audit is at its limit of bytes read");
            continue;
        }
        read -= size;
        let s = match load_snapshot(path) {
            Ok(s) => s,
            Err(e) => {
                skip(path, &e);
                continue;
            }
        };
        // It would stay the latest report, or look live, for ever.
        if s.taken_unix > now + 86_400 {
            let when = local_time(s.taken_unix);
            skip(path, &format!("skipped: dated in the future ({when})"));
            continue;
        }
        let key = s.host.to_lowercase();
        let is_live = i >= files.len();
        let Some(&at) = index.get(&key) else {
            if fleet.machines.len() >= limits.machines {
                skip(path, "skipped: the audit is at its limit of computers");
                continue;
            }
            // A machine with only a live file is still worth showing; it is held twice then.
            let size = [size, if is_live { size } else { 0 }];
            if size[0] + size[1] > held {
                skip(path, NO_MEMORY);
                continue;
            }
            held -= size[0] + size[1];
            let mut m = machine(s.clone());
            if !add_results(&mut m, &s, &mut held, &mut results) {
                skip(path, NO_RESULTS);
            }
            m.live = is_live.then_some(s);
            index.insert(key, fleet.machines.len());
            fleet.machines.push(m);
            sizes.push(size);
            continue;
        };
        let m = &mut fleet.machines[at];
        let replaces = if is_live {
            m.live.as_ref().is_none_or(|l| l.taken_unix < s.taken_unix)
        } else if s.taken_unix < oldest {
            m.latest.taken_unix < s.taken_unix
        } else {
            m.latest.taken_unix < oldest || m.latest.taken_unix <= s.taken_unix
        };
        if replaces {
            let slot = &mut sizes[at][usize::from(is_live)];
            if size > held + *slot {
                skip(path, NO_MEMORY);
                continue;
            }
            held = held + *slot - size;
            *slot = size;
        }
        if is_live {
            if replaces {
                m.live = Some(s);
            }
        } else if s.taken_unix < oldest || m.latest.taken_unix < oldest {
            // Too old: kept only while it is all we have of this machine.
            if replaces {
                results += m.results.len();
                held += m.results.iter().map(|r| result_bytes(&r.1)).sum::<u64>();
                *m = machine(s.clone());
                if !add_results(m, &s, &mut held, &mut results) {
                    skip(path, NO_RESULTS);
                }
            }
        } else {
            if !add_results(m, &s, &mut held, &mut results) {
                skip(path, NO_RESULTS);
            }
            // ponytail: a file older than `latest` is skipped for changes; sort by content if people rename files.
            if replaces {
                let mut differences = diff(&m.latest, &s);
                let fit = differences.iter().position(|d| {
                    let bytes = difference_bytes(d);
                    let over = bytes > held;
                    held -= if over { 0 } else { bytes };
                    over
                });
                if let Some(fit) = fit {
                    differences.truncate(fit);
                    differences.shrink_to_fit();
                    skip(
                        path,
                        "some changes left out: the audit is at its memory limit",
                    );
                }
                if !differences.is_empty() {
                    m.changes.push(ChangeSet {
                        from_unix: m.latest.taken_unix,
                        to_unix: s.taken_unix,
                        differences,
                    });
                }
                m.latest = s;
            }
        }
    }
    progress(total, total);
    if unlisted > 0 {
        let more = format!("{unlisted} more problems are not listed");
        errors.push((dir.to_path_buf(), more));
    }
    fleet.errors = errors;
    Ok(fleet)
}

/// Machines per distinct value of a column, most first. For `Field, Value` sections like `summary`,
/// `column` may name a field.
pub fn counts(fleet: &Fleet, section_id: &str, column: &str) -> Vec<(String, usize)> {
    let mut machines: HashMap<&str, usize> = HashMap::new();
    for m in &fleet.machines {
        let Some(s) = m.latest.sections.iter().find(|s| s.id == section_id) else {
            continue;
        };
        let values: HashSet<&str> = match s.columns.iter().position(|c| c == column) {
            Some(i) => s
                .rows
                .iter()
                .filter_map(|r| r.get(i))
                .map(String::as_str)
                .collect(),
            None if s.columns.first().is_some_and(|c| c == "Field") => s
                .rows
                .iter()
                .filter(|r| r.first().is_some_and(|f| f == column))
                .filter_map(|r| r.get(1))
                .map(String::as_str)
                .collect(),
            None => HashSet::new(),
        };
        for value in values
            .into_iter()
            .filter(|v| !v.is_empty() && *v != NEEDS_ADMIN)
        {
            *machines.entry(value).or_default() += 1;
        }
    }
    let mut out: Vec<(String, usize)> = machines
        .into_iter()
        .map(|(v, n)| (v.to_string(), n))
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out
}
