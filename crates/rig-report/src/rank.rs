use crate::{host_name, local_date, read_text, Fleet};
use rig_core::{BenchResult, Section};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    ThisPc,
    History,
    Folder,
    Specification,
    MakerRating,
    Imported,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::ThisPc => "Measured now",
            Self::History => "Earlier on this PC",
            Self::Folder => "Results folder",
            Self::Specification => "Specification",
            Self::MakerRating => "Maker rating",
            Self::Imported => "Imported",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub label: String,
    pub value: f64,
    pub low: Option<f64>,
    pub source: Source,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ranking {
    pub result: BenchResult,
    pub entries: Vec<Entry>,
    pub place: Option<(usize, usize)>,
    pub faster_than: Option<f64>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reference {
    pub source: String,
    pub entries: Vec<ReferenceEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReferenceEntry {
    pub bench: String,
    pub label: String,
    pub value: f64,
    pub unit: String,
    #[serde(default)]
    pub note: String,
}

pub fn load_reference(path: &Path) -> Result<Reference, String> {
    let r: Reference = serde_json::from_str(&read_text(path, 5 << 20)?)
        .map_err(|e| format!("not a reference file: {e}"))?;
    if r.source.trim().is_empty() {
        return Err("the reference file names no source".into());
    }
    if r.entries.len() > 10_000 {
        return Err("more than 10,000 entries".into());
    }
    if let Some(bad) = r
        .entries
        .iter()
        .find(|e| !(e.value.is_finite() && e.value > 0.0))
    {
        return Err(format!(
            "the value of \"{}\" is not a number above 0",
            bad.label
        ));
    }
    Ok(r)
}

/// The benchmarks that get a specification limit.
pub const SPEC_IDS: [&str; 7] = [
    "ram-read",
    "ram-write",
    "ram-copy",
    "disk-seq1m-q8t1-read",
    "disk-seq1m-q8t1-write",
    "disk-seq1m-q1t1-read",
    "disk-seq1m-q1t1-write",
];

/// Sequential read ratings in MB/s: class, low, high, source. Every figure was read in the maker's
/// own document on 2026-12-26; these are the only performance numbers in the code.
const RATINGS: [(&str, Option<f64>, f64, &str); 5] = [
    ("Hard drive, 3.5 inch", Some(185.0), 220.0, "Seagate BarraCuda ST6000DM003 and ST2000DM008 data sheet: https://www.seagate.com/www-content/datasheets/pdfs/3-5-barracudaDS1900-12-1908US-en_CA.pdf"),
    ("SATA SSD", None, 560.0, "Samsung 870 EVO data sheet: https://download.semiconductor.samsung.com/resources/data-sheet/Samsung_SSD_870_EVO_Data_Sheet_Rev1.1_230509.pdf"),
    ("NVMe PCIe 3.0 SSD", None, 3500.0, "Samsung 970 EVO Plus data sheet: https://download.semiconductor.samsung.com/resources/data-sheet/Samsung_NVMe_SSD_970_EVO_Plus_Data_Sheet_Rev.3.0.pdf"),
    ("NVMe PCIe 4.0 SSD", Some(5000.0), 7450.0, "Samsung 990 EVO and 990 PRO data sheets: https://download.semiconductor.samsung.com/resources/data-sheet/samsung_nvme_ssd_990_evo_datasheet_rev.1.1.pdf https://download.semiconductor.samsung.com/resources/data-sheet/Samsung_NVMe_SSD_990_PRO_Datasheet_Rev.1.0.pdf"),
    ("NVMe PCIe 5.0 SSD", None, 14500.0, "Micron announcement of the Crucial T705: https://investors.micron.com/news/press-release/2024/Crucial-Pro-Series-Supercharges-Portfolio-with-DDR5-Overclocking-Memory-and-Worlds-Fastest-Gen5-SSD-02-20-2024/default.aspx"),
];

fn cell<'a>(s: &Section, row: &'a [String], column: &str) -> &'a str {
    s.columns
        .iter()
        .position(|c| c == column)
        .and_then(|i| row.get(i))
        .map_or("", |v| v.trim())
}

/// The memory channel of a slot name: "ChannelA-DIMM1", "P0 CHANNEL B", "DIMM_A2", "Controller1-ChannelA-DIMM0".
fn channel(slot: &str) -> Option<String> {
    let s = slot.to_ascii_uppercase();
    let separator = |c: char| " _-:".contains(c);
    let id = if let Some(i) = s.find("CHANNEL") {
        let rest = s[i + "CHANNEL".len()..].trim_start_matches(separator);
        match rest.chars().next()? {
            c if c.is_ascii_digit() => rest.chars().take_while(char::is_ascii_digit).collect(),
            c if c.is_ascii_alphabetic() => c.to_string(),
            _ => return None,
        }
    } else {
        let mut rest = s[s.find("DIMM")? + "DIMM".len()..]
            .trim_start_matches(separator)
            .chars();
        match (rest.next(), rest.next()) {
            (Some(letter @ 'A'..='P'), Some(digit)) if digit.is_ascii_digit() => letter.to_string(),
            _ => return None,
        }
    };
    // Every processor and memory controller has its own channel A.
    let owners: String = s
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| {
            ["P", "CPU", "NODE", "SOCKET", "CONTROLLER"]
                .iter()
                .any(|p| {
                    word.strip_prefix(p)
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                })
        })
        .collect();
    Some(format!("{owners}/{id}"))
}

/// Theoretical peak of the installed memory in bytes/s: MT/s x 8 bytes x channels.
fn memory_peak(sections: &[Section]) -> Option<Entry> {
    let s = sections.iter().find(|s| s.id == "hardware/memory")?;
    let kind = s
        .rows
        .first()
        .map(|r| cell(s, r, "Type"))
        .filter(|t| !t.is_empty())
        .unwrap_or("RAM");
    // LPDDR has a different channel width.
    if s.rows
        .iter()
        .any(|r| cell(s, r, "Type").starts_with("LPDDR"))
    {
        return None;
    }
    let speed = s
        .rows
        .iter()
        .filter_map(|r| cell(s, r, "Speed (MT/s)").parse::<u32>().ok())
        .filter(|v| *v > 0)
        .min()?;
    let found: HashSet<String> = s
        .rows
        .iter()
        .filter_map(|r| channel(cell(s, r, "Slot")))
        .collect();
    let (channels, note) = match found.len() {
        0 if s.rows.len() == 1 => (1, ""),
        0 => (2, "assumes dual channel"),
        n => (n, ""),
    };
    let plural = if channels == 1 { "" } else { "s" };
    Some(Entry {
        label: format!("{kind}-{speed} x {channels} channel{plural}, theoretical peak"),
        value: f64::from(speed) * 1e6 * 8.0 * channels as f64,
        low: None,
        source: Source::Specification,
        note: note.into(),
    })
}

/// "SATA 6 Gb/s" or "PCIe 4.0 x4" as MB/s.
fn link_mb(link: &str) -> Option<f64> {
    if let Some(rate) = link.strip_prefix("SATA ") {
        return match rate {
            "1.5 Gb/s" => Some(150.0),
            "3 Gb/s" | "3.0 Gb/s" => Some(300.0),
            "6 Gb/s" | "6.0 Gb/s" => Some(600.0),
            _ => None,
        };
    }
    let (generation, lanes) = link.strip_prefix("PCIe ")?.split_once(" x")?;
    let generation: usize = generation.split('.').next()?.parse().ok()?;
    let per_lane = [250.0, 500.0, 985.0, 1969.0, 3938.0, 7563.0].get(generation.checked_sub(1)?)?;
    let lanes: u32 = lanes.parse().ok().filter(|n| *n > 0)?;
    Some(per_lane * f64::from(lanes))
}

/// The `hardware/storage` row of the drive that was tested.
fn drive<'a>(sections: &'a [Section], model: &str) -> Option<(&'a Section, &'a Vec<String>)> {
    let s = sections.iter().find(|s| s.id == "hardware/storage")?;
    Some((
        s,
        s.rows
            .iter()
            .find(|r| cell(s, r, "Model") == model.trim())?,
    ))
}

/// Limits and ratings, with values in bytes/s.
fn limits(result: &BenchResult, sections: &[Section]) -> Vec<Entry> {
    let mut out = Vec::new();
    let tested = drive(sections, &result.device);
    match result.id.as_str() {
        "ram-read" | "ram-write" | "ram-copy" => out.extend(memory_peak(sections)),
        "disk-seq1m-q8t1-read"
        | "disk-seq1m-q8t1-write"
        | "disk-seq1m-q1t1-read"
        | "disk-seq1m-q1t1-write" => {
            out.extend(tested.and_then(|(s, row)| {
                let link = cell(s, row, "Link");
                Some(Entry {
                    label: format!("{link} link limit"),
                    value: link_mb(link)? * 1e6,
                    low: None,
                    source: Source::Specification,
                    note: String::new(),
                })
            }));
        }
        _ => {}
    }
    if result.id == "disk-seq1m-q8t1-read" {
        let class = tested.and_then(|(s, row)| {
            match (
                cell(s, row, "Media"),
                cell(s, row, "Bus"),
                cell(s, row, "Link"),
            ) {
                ("HDD", _, _) => Some(0),
                ("SSD", "SATA", _) => Some(1),
                (_, "NVMe", link) if link.starts_with("PCIe 3.") => Some(2),
                (_, "NVMe", link) if link.starts_with("PCIe 4.") => Some(3),
                (_, "NVMe", link) if link.starts_with("PCIe 5.") => Some(4),
                _ => None,
            }
        });
        out.extend(
            RATINGS
                .iter()
                .enumerate()
                .map(|(i, &(name, low, high, from))| Entry {
                    label: name.into(),
                    value: high * 1e6,
                    low: low.map(|v| v * 1e6),
                    source: Source::MakerRating,
                    note: if class == Some(i) {
                        format!("same type as this drive. {from}")
                    } else {
                        from.into()
                    },
                }),
        );
    }
    out
}

fn ordinal(n: usize) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// Where `result`, measured on this PC, fits.
pub fn rank(
    result: &BenchResult,
    sections: &[Section],
    history: &[(u64, BenchResult)],
    fleet: Option<&Fleet>,
    references: &[Reference],
) -> Ranking {
    rank_for(&host_name(), result, sections, history, fleet, references)
}

/// `rank` for a result measured on `own_host`, for example one out of a saved snapshot.
pub fn rank_for(
    own_host: &str,
    result: &BenchResult,
    sections: &[Section],
    history: &[(u64, BenchResult)],
    fleet: Option<&Fleet>,
    references: &[Reference],
) -> Ranking {
    let comparable =
        |r: &BenchResult| r.id == result.id && r.unit == result.unit && r.value.is_finite();
    let higher = result.higher_is_better;
    let better = |a: f64, b: f64| if higher { a > b } else { a < b };
    let best = |a: f64, b: f64| {
        if higher {
            b.total_cmp(&a)
        } else {
            a.total_cmp(&b)
        }
    };
    let measured = |label: String, value: f64, source: Source, note: &str| Entry {
        label,
        value,
        low: None,
        source,
        note: note.into(),
    };

    let mut entries = Vec::new();
    if result.value.is_finite() {
        entries.push(measured(
            "This PC".into(),
            result.value,
            Source::ThisPc,
            &result.device,
        ));
    }

    // Earlier runs: the best one and the last two. The current run may already be in the history.
    let mut earlier: Vec<&(u64, BenchResult)> = history
        .iter()
        .filter(|(_, r)| comparable(r) && r.device == result.device && r != result)
        .collect();
    earlier.sort_by_key(|(unix, _)| std::cmp::Reverse(*unix));
    let mut shown: Vec<&(u64, BenchResult)> = earlier.iter().take(2).copied().collect();
    if let Some(top) = earlier.iter().min_by(|a, b| best(a.1.value, b.1.value)) {
        if !shown.iter().any(|x| std::ptr::eq(*x, *top)) {
            shown.push(top);
        }
    }
    entries.extend(shown.iter().map(|(unix, r)| {
        measured(
            format!("This PC, {}", local_date(*unix)),
            r.value,
            Source::History,
            &r.device,
        )
    }));

    // The best run of every other machine in the folder.
    let mut others = Vec::new();
    for m in fleet
        .iter()
        .flat_map(|f| &f.machines)
        .filter(|m| !m.host.eq_ignore_ascii_case(own_host))
    {
        let top = m
            .results
            .iter()
            .map(|(_, r)| r)
            .filter(|r| comparable(r))
            .min_by(|a, b| best(a.value, b.value));
        if let Some(r) = top {
            others.push(r.value);
            entries.push(measured(m.host.clone(), r.value, Source::Folder, &r.device));
        }
    }

    let unit = match result.unit.as_str() {
        "MB/s" => Some(1e6),
        "GB/s" => Some(1e9),
        _ => None,
    };
    if let Some(unit) = unit {
        entries.extend(limits(result, sections).into_iter().map(|e| Entry {
            value: e.value / unit,
            low: e.low.map(|v| v / unit),
            ..e
        }));
    }

    for reference in references {
        let matching = reference
            .entries
            .iter()
            .filter(|e| e.bench == result.id && e.unit == result.unit && e.value.is_finite());
        entries.extend(matching.map(|e| {
            measured(
                e.label.clone(),
                e.value,
                Source::Imported,
                &reference.source,
            )
        }));
    }
    entries.sort_by(|a, b| best(a.value, b.value));

    // Only measured machines count: this PC once, each folder machine once.
    let machines = others.len() + 1;
    let place = (result.value.is_finite() && machines >= 2).then(|| {
        (
            1 + others.iter().filter(|v| better(**v, result.value)).count(),
            machines,
        )
    });
    let faster_than = place.filter(|_| others.len() >= 5).map(|_| {
        (others.iter().filter(|v| better(result.value, **v)).count() * 100 / others.len()) as f64
    });
    let summary = match (place, faster_than) {
        (Some((rank, of)), Some(percent)) => format!("{} of {of} machines, faster than {percent}% of the others.", ordinal(rank)),
        (Some((rank, of)), None) => format!("{} of {of} machines.", ordinal(rank)),
        _ if !result.value.is_finite() => "This result is not a number, so it cannot be ranked.".into(),
        _ if fleet.is_some() => "No other machine in the results folder has run this test yet.".into(),
        _ => "Only this PC has been measured. Set a results folder to see where it fits among your other machines.".into(),
    };
    Ranking {
        result: result.clone(),
        entries,
        place,
        faster_than,
        summary,
    }
}
