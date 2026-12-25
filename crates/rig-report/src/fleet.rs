use crate::{diff, load_snapshot, now_unix, Difference, NEEDS_ADMIN};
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

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Fleet {
    pub machines: Vec<Machine>,
    pub errors: Vec<(PathBuf, String)>,
}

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

fn results_of(s: &Snapshot) -> Vec<(u64, BenchResult)> {
    s.results
        .iter()
        .map(|r| (s.taken_unix, r.clone()))
        .collect()
}

fn machine(s: Snapshot) -> Machine {
    Machine {
        host: s.host.clone(),
        results: results_of(&s),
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
    // With our file names, name order is oldest first per host.
    let files = json_files(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let live_dir = dir.join("live");
    let live = if live_dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        json_files(&live_dir).unwrap_or_default()
    } else {
        Vec::new()
    };
    let oldest = if days == 0 {
        0
    } else {
        now_unix().saturating_sub(u64::from(days) * 86_400)
    };

    let mut fleet = Fleet::default();
    let mut index: HashMap<String, usize> = HashMap::new();
    let total = files.len() + live.len();
    for (i, path) in files.iter().chain(&live).enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        progress(i, total);
        let s = match load_snapshot(path) {
            Ok(s) => s,
            Err(e) => {
                fleet.errors.push((path.clone(), e));
                continue;
            }
        };
        let key = s.host.to_lowercase();
        let found = index.get(&key).map(|&i| &mut fleet.machines[i]);
        let is_live = i >= files.len();
        match found {
            None => {
                index.insert(key, fleet.machines.len());
                // A machine with only a live file is still worth showing.
                let mut m = machine(s);
                m.live = is_live.then(|| m.latest.clone());
                fleet.machines.push(m);
            }
            Some(m) if is_live => {
                if m.live.as_ref().is_none_or(|l| l.taken_unix < s.taken_unix) {
                    m.live = Some(s);
                }
            }
            // Too old: kept only while it is all we have of this machine.
            Some(m) if s.taken_unix < oldest => {
                if m.latest.taken_unix < s.taken_unix {
                    *m = machine(s);
                }
            }
            Some(m) if m.latest.taken_unix < oldest => *m = machine(s),
            Some(m) => {
                m.results.extend(results_of(&s));
                // ponytail: a file older than `latest` is skipped for changes; sort by content if people rename files.
                if s.taken_unix >= m.latest.taken_unix {
                    let differences = diff(&m.latest, &s);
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
    }
    progress(total, total);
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
