//! Rigscope on the command line: reports, benchmarks, stress tests, fleet audit and monitoring.
mod commands;

use clap::{Parser, Subcommand};
use rig_report::Format;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser)]
#[command(
    name = "rigscope-cli",
    version,
    about = "Hardware reports, benchmarks, stress tests and fleet audit"
)]
#[command(
    after_help = "Exit codes: 0 done; 1 done and something found (differences, a failed test, bad blocks); 2 could not run."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the hardware and software inventory
    Info {
        /// Only sections whose id starts with this, e.g. hardware/ (repeatable)
        #[arg(long, value_name = "PREFIX")]
        only: Vec<String>,
        #[arg(long, value_parser = format, default_value = "text")]
        format: Format,
    },
    /// Save a report
    Report {
        /// A file, a folder, or - for standard output; {host} and {time} are replaced
        #[arg(long, value_name = "PATH")]
        out: String,
        /// html, csv, json, xml or text; default from the file name, else json
        #[arg(long, value_parser = format)]
        format: Option<Format>,
        /// Only sections whose id starts with this (repeatable)
        #[arg(long, value_name = "PREFIX")]
        only: Vec<String>,
        /// Run all benchmarks and put the results in the report
        #[arg(long)]
        bench: bool,
    },
    /// Read all sensors once
    Sensors {
        #[arg(long)]
        json: bool,
    },
    /// Run benchmarks
    Bench(commands::BenchArgs),
    /// Show where the results in a saved snapshot fit
    Rank {
        snapshot: PathBuf,
        /// Results folder with other machines
        #[arg(long, value_name = "DIR")]
        share: Option<PathBuf>,
        /// Imported reference results (repeatable)
        #[arg(long, value_name = "FILE")]
        reference: Vec<PathBuf>,
    },
    /// Stress test with verification
    Stress(commands::StressArgs),
    /// Read every block of a file or drive; never writes
    Scan {
        path: PathBuf,
        /// Stop when any drive reaches this temperature, in °C
        #[arg(long, value_name = "C", value_parser = commands::positive, default_value_t = 80.0)]
        max_temp: f64,
    },
    /// Differences between two snapshots
    Compare {
        old: PathBuf,
        new: PathBuf,
        #[arg(long, value_parser = format, default_value = "text")]
        format: Format,
    },
    /// Save a JSON snapshot in another format
    Convert {
        input: PathBuf,
        #[arg(long, value_name = "PATH")]
        out: String,
        #[arg(long, value_parser = format)]
        format: Option<Format>,
    },
    /// Audit a folder of snapshots
    Fleet {
        dir: PathBuf,
        /// Default: a text summary on standard output
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// Ignore older snapshots; 0 = all
        #[arg(long, default_value_t = 90)]
        days: u32,
    },
    /// Log sensors, raise alerts and publish live readings until Ctrl+C
    Watch(commands::WatchArgs),
    /// Print the default alert rules, to edit and pass to watch --rules
    Rules,
}

fn format(name: &str) -> Result<Format, String> {
    Format::from_path(Path::new(&format!("x.{name}")))
        .ok_or_else(|| "use html, csv, json, xml or text".into())
}

fn main() -> ExitCode {
    match commands::run(Cli::parse().command) {
        Ok(false) => ExitCode::SUCCESS,
        Ok(true) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {}", rig_report::clean(&e));
            ExitCode::from(2)
        }
    }
}
