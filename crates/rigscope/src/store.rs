//! Settings, the history folder and reference files. With no data folder (demo, tests) nothing
//! is read or written.
use rig_core::{BenchResult, Snapshot};
use rig_report::{AlertConfig, Format, Reference};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub enum ThemeChoice {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    pub fahrenheit: bool,
    pub poll_seconds: u32,
    /// The fleet folder: audit reads it, "Share result" writes into it.
    pub results_dir: Option<PathBuf>,
    pub disk_dir: Option<PathBuf>,
    pub pinned: Vec<String>,
    pub alerts: AlertConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::System,
            fahrenheit: false,
            poll_seconds: 1,
            results_dir: None,
            disk_dir: None,
            pinned: vec![
                "cpu/temp/package".into(),
                "gpu/temp/0".into(),
                "cpu/load/total".into(),
            ],
            alerts: AlertConfig::default(),
        }
    }
}

impl Settings {
    pub fn parse(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or_default()
    }

    pub fn load(data: Option<&Path>) -> Self {
        data.and_then(|d| std::fs::read_to_string(d.join("settings.json")).ok())
            .map_or_else(Self::default, |s| Self::parse(&s))
    }

    pub fn save(&self, data: Option<&Path>) -> Result<(), String> {
        let Some(d) = data else { return Ok(()) };
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(d)
            .and_then(|()| std::fs::write(d.join("settings.json"), json))
            .map_err(|e| e.to_string())
    }

    /// The folder for disk tests.
    pub fn disk_dir(&self, data: Option<&Path>) -> PathBuf {
        self.disk_dir
            .clone()
            .or_else(|| data.map(Path::to_path_buf))
            .unwrap_or_else(std::env::temp_dir)
    }
}

/// Writes a snapshot as JSON into `dir` under its standard name.
pub fn write_snapshot(dir: &Path, s: &Snapshot) -> Result<PathBuf, String> {
    let path = dir.join(rig_report::file_name(s, "json"));
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&path, rig_report::export(s, Format::Json)))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Snapshot files in the history folder, newest first.
pub fn history_files(data: Option<&Path>) -> Vec<PathBuf> {
    list_json(data.map(|d| d.join("history")).as_deref())
}

fn list_json(dir: Option<&Path>) -> Vec<PathBuf> {
    let Some(entries) = dir.and_then(|d| std::fs::read_dir(d).ok()) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    files.reverse();
    files
}

/// Every earlier result on this PC.
pub fn history_results(data: Option<&Path>) -> Vec<(u64, BenchResult)> {
    history_files(data)
        .iter()
        .filter_map(|p| rig_report::load_snapshot(p).ok())
        .flat_map(|s| s.results.into_iter().map(move |r| (s.taken_unix, r)))
        .collect()
}

pub fn reference_files(data: Option<&Path>) -> Vec<PathBuf> {
    list_json(data.map(|d| d.join("reference")).as_deref())
}

pub fn references(data: Option<&Path>) -> Vec<Reference> {
    reference_files(data)
        .iter()
        .filter_map(|p| rig_report::load_reference(p).ok())
        .collect()
}

/// Checks the file first, then copies it into the data folder.
pub fn import_reference(data: Option<&Path>, from: &Path) -> Result<(), String> {
    rig_report::load_reference(from)?;
    let dir = data.ok_or("Demo data: nothing is saved")?.join("reference");
    let name = from.file_name().ok_or("not a file")?;
    let mut to = dir.join(name);
    to.set_extension("json");
    std::fs::create_dir_all(&dir)
        .and_then(|()| std::fs::copy(from, to))
        .map_err(|e| e.to_string())?;
    Ok(())
}
