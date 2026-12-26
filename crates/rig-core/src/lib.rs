//! Types shared by every crate. UI, exports, diff and audit work on these shapes only.
use serde::{Deserialize, Serialize};

/// One inventory table. Every hardware/software page is one or more of these.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Section {
    /// Stable, slash separated: "hardware/cpu", "software/programs".
    pub id: String,
    pub title: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Changes on its own (uptime, processes, free space): comparison ignores it.
    #[serde(default)]
    pub volatile: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReadingKind {
    Temperature,
    Fan,
    Voltage,
    Power,
    Clock,
    Load,
}

impl ReadingKind {
    pub fn unit(self) -> &'static str {
        match self {
            Self::Temperature => "°C",
            Self::Fan => "RPM",
            Self::Voltage => "V",
            Self::Power => "W",
            Self::Clock => "MHz",
            Self::Load => "%",
        }
    }
}

/// One live sensor value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    /// Stable across polls, e.g. "cpu/load/0".
    pub id: String,
    pub label: String,
    pub kind: ReadingKind,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchResult {
    pub id: String,
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub higher_is_better: bool,
    /// What was tested: CPU brand string, GPU adapter, drive model or path.
    pub device: String,
    /// Extra figures for display, e.g. "1% low 48 fps". May be empty.
    pub detail: String,
}

/// Everything known about one machine at one moment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub schema: u32,
    pub host: String,
    pub taken_unix: u64,
    pub sections: Vec<Section>,
    pub readings: Vec<Reading>,
    pub results: Vec<BenchResult>,
}
