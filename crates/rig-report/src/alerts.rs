use crate::{diff, host_name, iso_time, Change};
use rig_core::{Reading, Snapshot};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "when", rename_all = "snake_case")]
pub enum When {
    /// `id` is one sensor's id, else a prefix: "cpu/temp/" matches all of them.
    Reading {
        id: String,
        above: Option<f64>,
        below: Option<f64>,
        #[serde(default)]
        for_seconds: u64,
    },
    /// Section id prefix.
    Changed { section: String },
    Cell {
        section: String,
        column: String,
        is: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub name: String,
    pub enabled: bool,
    #[serde(flatten)]
    pub when: When,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertConfig {
    pub rules: Vec<Rule>,
    pub repeat_minutes: u64,
    pub log_file: Option<PathBuf>,
    /// A program and its fixed arguments, started without a shell. Only ever from the local rules.
    pub command: Vec<String>,
}

impl Default for AlertConfig {
    fn default() -> Self {
        let rule = |name: &str, when| Rule {
            name: name.into(),
            enabled: true,
            when,
        };
        let over = |id: &str, above, for_seconds| When::Reading {
            id: id.into(),
            above: Some(above),
            below: None,
            for_seconds,
        };
        let mut rules = vec![
            rule("Processor temperature", over("cpu/temp/", 95.0, 30)),
            rule("GPU temperature", over("gpu/temp/", 95.0, 30)),
            rule("Drive temperature", over("disk/temp/", 65.0, 60)),
            rule("Volume almost full", over("volume/used/", 90.0, 60)),
            rule(
                "Drive health",
                When::Cell {
                    section: "hardware/smart".into(),
                    column: "Health".into(),
                    is: vec!["Caution".into(), "Bad".into()],
                },
            ),
        ];
        rules.extend(
            [
                ("Programs changed", "software/programs"),
                ("Startup entries changed", "software/startup"),
                ("Services changed", "system/services"),
                ("Shares changed", "system/shares"),
                ("PCI devices changed", "hardware/pci"),
                ("USB devices changed", "hardware/usb"),
                ("Memory modules changed", "hardware/memory"),
            ]
            .map(|(name, section)| {
                rule(
                    name,
                    When::Changed {
                        section: section.into(),
                    },
                )
            }),
        );
        Self {
            rules,
            repeat_minutes: 240,
            log_file: None,
            command: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Alert {
    pub unix: u64,
    pub host: String,
    pub rule: String,
    pub message: String,
}

#[derive(Default)]
struct State {
    since: Option<u64>,
    fired: Option<u64>,
}

pub struct Watcher {
    config: AlertConfig,
    /// Keyed by rule number and reading id or table row. Removed when the value is back inside.
    state: HashMap<(usize, String), State>,
}

impl Watcher {
    pub fn new(config: AlertConfig) -> Self {
        Self {
            config,
            state: HashMap::new(),
        }
    }

    pub fn readings(&mut self, now: u64, readings: &[Reading]) -> Vec<Alert> {
        let repeat = self.config.repeat_minutes.saturating_mul(60);
        let host = host_name();
        let mut out = Vec::new();
        for (i, rule) in self
            .config
            .rules
            .iter()
            .enumerate()
            .filter(|(_, r)| r.enabled)
        {
            let When::Reading {
                id,
                above,
                below,
                for_seconds,
            } = &rule.when
            else {
                continue;
            };
            // "cpu/load/1" is that thread alone, not also threads 10 to 19.
            let exact = readings.iter().any(|r| r.id == *id);
            let matches = |r: &&Reading| {
                if exact {
                    r.id == *id
                } else {
                    r.id.starts_with(id.as_str())
                }
            };
            for r in readings.iter().filter(matches) {
                let key = (i, r.id.clone());
                let limit = match (above, below) {
                    (Some(a), _) if r.value > *a => format!("above {a}"),
                    (_, Some(b)) if r.value < *b => format!("below {b}"),
                    _ => {
                        self.state.remove(&key);
                        continue;
                    }
                };
                let state = self.state.entry(key).or_default();
                let since = *state.since.get_or_insert(now);
                if now.saturating_sub(since) >= *for_seconds
                    && state.fired.is_none_or(|f| now.saturating_sub(f) >= repeat)
                {
                    state.fired = Some(now);
                    let unit = r.kind.unit();
                    let message = format!("{}: {:.1} {unit}, {limit} {unit}", r.label, r.value);
                    out.push(Alert {
                        unix: now,
                        host: host.clone(),
                        rule: rule.name.clone(),
                        message,
                    });
                }
            }
        }
        out
    }

    /// `Changed` rules compare with `previous`; `Cell` rules look at `current`.
    pub fn inventory(
        &mut self,
        now: u64,
        previous: Option<&Snapshot>,
        current: &Snapshot,
    ) -> Vec<Alert> {
        let repeat = self.config.repeat_minutes.saturating_mul(60);
        let changes = previous.map(|p| diff(p, current)).unwrap_or_default();
        let mut out = Vec::new();
        for (i, rule) in self
            .config
            .rules
            .iter()
            .enumerate()
            .filter(|(_, r)| r.enabled)
        {
            let mut fire = |message: String| {
                out.push(Alert {
                    unix: now,
                    host: current.host.clone(),
                    rule: rule.name.clone(),
                    message,
                })
            };
            match &rule.when {
                When::Reading { .. } => {}
                When::Changed { section } => {
                    let matching: Vec<_> = changes
                        .iter()
                        .filter(|d| d.section_id.starts_with(section.as_str()))
                        .collect();
                    // One alert per table, not one per row: an update touches hundreds.
                    for group in matching.chunk_by(|a, b| a.section_id == b.section_id) {
                        let count = |c| group.iter().filter(|d| d.change == c).count();
                        let names: Vec<&str> =
                            group.iter().take(5).map(|d| d.key.as_str()).collect();
                        fire(format!(
                            "{}: {} added, {} removed, {} changed ({}{})",
                            group[0].section,
                            count(Change::Added),
                            count(Change::Removed),
                            count(Change::Changed),
                            names.join(", "),
                            if group.len() > 5 { ", ..." } else { "" },
                        ));
                    }
                }
                When::Cell {
                    section,
                    column,
                    is,
                } => {
                    for s in current
                        .sections
                        .iter()
                        .filter(|s| s.id.starts_with(section.as_str()))
                    {
                        let Some(col) = s.columns.iter().position(|c| c == column) else {
                            continue;
                        };
                        for row in &s.rows {
                            let item = row.first().map_or("", String::as_str);
                            let key = (i, format!("{}/{item}", s.id));
                            match row.get(col).filter(|v| is.contains(v)) {
                                None => {
                                    self.state.remove(&key);
                                }
                                Some(value) => {
                                    let state = self.state.entry(key).or_default();
                                    if state.fired.is_none_or(|f| now.saturating_sub(f) >= repeat) {
                                        state.fired = Some(now);
                                        fire(format!("{item}: {column} is {value}"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }
}

/// Appends a line to the log file and starts the command. Does not wait for the command.
pub fn deliver(config: &AlertConfig, alert: &Alert) -> Result<(), String> {
    let (host, rule, message) = (
        crate::clean(&alert.host),
        crate::clean(&alert.rule),
        crate::clean(&alert.message),
    );
    let mut errors = Vec::new();
    if let Some(path) = &config.log_file {
        // One write, so lines from several machines on a share do not mix.
        let line = format!("{} {host} {rule}: {message}\n", iso_time(alert.unix));
        let written = crate::open_file(path, OpenOptions::new().append(true).create(true))
            .and_then(|mut f| f.write_all(line.as_bytes()));
        if let Err(e) = written {
            errors.push(format!("{}: {e}", path.display()));
        }
    }
    if let Some((program, arguments)) = config.command.split_first() {
        // These reach admin scripts. In a batch file they can end a quoted string, start another
        // command, redirect or expand a variable. `clean` has taken the control characters.
        let safe = |s: &str| {
            s.replace('%', "pct")
                .chars()
                .map(|c| match c {
                    '"' | '^' => '\'',
                    '&' => '+',
                    '|' => '/',
                    '<' => '[',
                    '>' => ']',
                    '!' => '.',
                    c => c,
                })
                .collect::<String>()
        };
        let mut command = Command::new(program);
        command
            .args(arguments)
            .env("RIGSCOPE_HOST", safe(&host))
            .env("RIGSCOPE_RULE", safe(&rule))
            .env("RIGSCOPE_MESSAGE", safe(&message))
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
        match command.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(e) => errors.push(format!("{program}: {e}")),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}
