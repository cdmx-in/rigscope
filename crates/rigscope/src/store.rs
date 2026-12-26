//! Settings, the history folder and reference files. With no data folder (demo, tests) nothing
//! is read or written.
use rig_core::{BenchResult, Snapshot};
use rig_report::{AlertConfig, Format, Reference};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{ErrorKind, Write};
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
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| e.to_string())
    }

    /// The saved settings, or the defaults. A file that cannot be read is set aside as
    /// `settings.json.bad`, and the second value is what to tell the user.
    pub fn load(data: Option<&Path>) -> (Self, Option<String>) {
        let Some(d) = data else {
            return (Self::default(), None);
        };
        let path = d.join("settings.json");
        if path
            .symlink_metadata()
            .is_err_and(|e| e.kind() == ErrorKind::NotFound)
        {
            return (Self::default(), None);
        }
        match rig_report::read_text(&path, 1 << 20).and_then(|t| Self::parse(&t)) {
            Ok(settings) => (settings, None),
            Err(why) => {
                let kept = match std::fs::rename(&path, d.join("settings.json.bad")) {
                    Ok(()) => "The old file is now settings.json.bad in the data folder.".into(),
                    Err(e) => format!("It could not be set aside: {e}."),
                };
                let problem = format!(
                    "Settings could not be read, so the defaults are in use. {kept} ({why})"
                );
                (Self::default(), Some(problem))
            }
        }
    }

    /// Writes a new file and renames it over the old one: a crash leaves one of the two whole.
    pub fn save(&self, data: Option<&Path>) -> Result<(), String> {
        let Some(d) = data else { return Ok(()) };
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(d)?;
            let new = d.join("settings.json.tmp");
            let mut file = rig_report::open_file(
                &new,
                File::options().write(true).create(true).truncate(false),
            )?;
            file.set_len(0)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&new, d.join("settings.json"))
        };
        write().map_err(|e| e.to_string())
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
        .and_then(|()| {
            rig_report::create_file(&path, rig_report::export(s, Format::Json).as_bytes())
        })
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

/// Checks the file first, then copies it into the data folder. Never over another one.
pub fn import_reference(data: Option<&Path>, from: &Path) -> Result<(), String> {
    rig_report::load_reference(from)?;
    let dir = data.ok_or("Demo data: nothing is saved")?.join("reference");
    let name = from.file_name().ok_or("not a file")?;
    let mut to = dir.join(name);
    to.set_extension("json");
    let bytes = std::fs::read(from).map_err(|e| e.to_string())?;
    // The stored file itself was picked, or the same values again: nothing to do.
    if std::fs::read(&to).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    std::fs::create_dir_all(&dir)
        .and_then(|()| rig_report::create_file(&to, &bytes))
        .map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => format!(
                "{} is already imported with other values. Remove it first, or rename the new file.",
                name.to_string_lossy()
            ),
            _ => e.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scratch folder under `target/`, empty at the start.
    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
            "../../target/rigscope-test/{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn settings_are_replaced_whole_and_a_bad_file_is_kept() {
        let dir = scratch("settings");
        let data = Some(dir.as_path());
        assert_eq!(Settings::load(data), (Settings::default(), None));

        let mut mine = Settings {
            fahrenheit: true,
            ..Settings::default()
        };
        mine.save(data).unwrap();
        // Another name for the old file shows whether it was rewritten in place.
        std::fs::hard_link(dir.join("settings.json"), dir.join("old")).unwrap();
        let old = read(&dir.join("old"));
        mine.poll_seconds = 7;
        mine.save(data).unwrap();
        assert_eq!(read(&dir.join("old")), old);
        assert_eq!(Settings::load(data), (mine, None));
        assert!(!dir.join("settings.json.tmp").exists());

        std::fs::write(dir.join("settings.json"), "{half").unwrap();
        let (settings, problem) = Settings::load(data);
        assert_eq!(settings, Settings::default());
        assert!(problem.unwrap().contains("settings.json.bad"));
        assert_eq!(read(&dir.join("settings.json.bad")), "{half");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_snapshot_is_never_written_through_a_planted_link() {
        let dir = scratch("share");
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        let s = rig_report::new_snapshot(Vec::new(), Vec::new(), Vec::new());
        let name = dir.join(rig_report::file_name(&s, "json"));
        std::os::unix::fs::symlink(&victim, &name).unwrap();
        assert!(write_snapshot(&dir, &s).is_err());
        assert_eq!(read(&victim), "keep me");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn importing_a_reference_never_destroys_one() {
        let dir = scratch("reference");
        let data = dir.join("data");
        let file = |folder: &str, value: u32| {
            let path = dir.join(folder).join("mine.json");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let entry =
                format!(r#"{{"bench":"ram-read","label":"x","value":{value},"unit":"GB/s"}}"#);
            std::fs::write(&path, format!(r#"{{"source":"me","entries":[{entry}]}}"#)).unwrap();
            path
        };
        import_reference(Some(&data), &file("first", 1)).unwrap();
        let stored = data.join("reference/mine.json");
        let kept = read(&stored);
        // The stored file itself, picked in the dialog.
        import_reference(Some(&data), &stored).unwrap();
        assert_eq!(read(&stored), kept);
        // Another file of the same name.
        let e = import_reference(Some(&data), &file("second", 2)).unwrap_err();
        assert!(e.contains("already imported"), "{e}");
        assert_eq!(read(&stored), kept);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
