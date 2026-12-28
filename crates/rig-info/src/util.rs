//! Section builder, formatting and small Linux helpers.
use rig_core::Section;
use std::collections::HashSet;

/// Exact text for a value we may not read; the GUI offers a restart when it sees it.
pub const NEEDS_ADMIN: &str = "Needs administrator";

macro_rules! row {
    ($($v:expr),* $(,)?) => { vec![$($v.to_string()),*] };
}
pub(crate) use row;

/// A named collector; each runs on its own thread.
pub type Collector = (&'static str, fn(&mut Out));

/// What one collector produces.
#[derive(Default)]
pub struct Out {
    pub sections: Vec<Section>,
    /// [feature, why, how to unlock], shown in `system/access`.
    pub notes: Vec<[String; 3]>,
}

impl Out {
    /// Adds rows to section `id`, creating it first. Rows with an empty key are dropped.
    pub fn table(
        &mut self,
        id: &str,
        title: &str,
        columns: &[&str],
        mut rows: Vec<Vec<String>>,
    ) -> &mut Section {
        rows.retain(|r| r.first().is_some_and(|c| !c.is_empty()));
        let i = self
            .sections
            .iter()
            .position(|s| s.id == id)
            .unwrap_or_else(|| {
                let columns = columns.iter().map(|c| c.to_string()).collect();
                self.sections.push(Section {
                    id: id.into(),
                    title: title.into(),
                    columns,
                    ..Default::default()
                });
                self.sections.len() - 1
            });
        self.sections[i].rows.append(&mut rows);
        &mut self.sections[i]
    }

    /// A table whose values change on their own; comparison ignores it.
    pub fn volatile(&mut self, id: &str, title: &str, columns: &[&str], rows: Vec<Vec<String>>) {
        self.table(id, title, columns, rows).volatile = true;
    }

    /// A key/value page.
    pub fn fields<K: ToString>(
        &mut self,
        id: &str,
        title: &str,
        rows: impl IntoIterator<Item = (K, String)>,
    ) {
        let rows = rows
            .into_iter()
            .map(|(k, v)| vec![k.to_string(), v])
            .collect();
        self.table(id, title, &["Field", "Value"], rows);
    }

    pub fn note(&mut self, feature: &str, why: impl ToString, unlock: &str) {
        self.notes
            .push([feature.into(), why.to_string(), unlock.into()]);
    }
}

/// Appends " #2", " #3"... to repeated names.
pub fn dedupe<'a>(names: impl Iterator<Item = &'a mut String>) {
    let mut used = HashSet::new();
    for name in names {
        if !used.insert(name.clone()) {
            let mut i = 2;
            while !used.insert(format!("{name} #{i}")) {
                i += 1;
            }
            *name = format!("{name} #{i}");
        }
    }
}

fn trimmed(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    match s.contains('.') {
        true => s.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => s,
    }
}

/// Memory sizes, binary: "32 GiB". Empty for 0.
pub fn gib(bytes: u64) -> String {
    match bytes {
        0 => String::new(),
        b => format!("{} GiB", trimmed(b as f64 / (1u64 << 30) as f64, 1)),
    }
}

/// Drive sizes, decimal: "1.02 TB". Empty for 0.
pub fn size(bytes: u64) -> String {
    let b = bytes as f64;
    match bytes {
        0 => String::new(),
        _ if b >= 1e12 => format!("{:.2} TB", b / 1e12),
        _ if b >= 1e9 => format!("{} GB", trimmed(b / 1e9, 1)),
        _ => format!("{} MB", trimmed(b / 1e6, 1)),
    }
}

/// "YYYY-MM-DD HH:MM" in UTC.
pub fn date_time(unix: u64) -> String {
    // Howard Hinnant's civil_from_days.
    let z = (unix / 86400) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let secs = unix % 86400;
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        secs / 3600,
        secs % 3600 / 60
    )
}

/// WMI datetime "20261226143000.000000+060" to "2026-12-26 14:30"; anything else is returned as is.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn cim_date(s: &str) -> String {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    match digits {
        12.. => format!(
            "{}-{}-{} {}:{}",
            &s[..4],
            &s[4..6],
            &s[6..8],
            &s[8..10],
            &s[10..12]
        ),
        8..12 => format!("{}-{}-{}", &s[..4], &s[4..6], &s[6..8]),
        _ => s.to_string(),
    }
}

/// Trims a DMI string and drops firmware filler.
pub fn clean(s: &str) -> String {
    const FILLER: &[&str] = &[
        "to be filled by o.e.m.",
        "default string",
        "not specified",
        "unknown",
        "<out of spec>",
        "n/a",
        "not applicable",
        "system serial number",
        "system product name",
        "system manufacturer",
        "system version",
        "chassis serial number",
        "base board serial number",
        "o.e.m.",
    ];
    let s = s.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    let zeros = s.contains('0') && s.chars().all(|c| matches!(c, '0' | '-' | ':' | ' ' | '.'));
    match zeros || FILLER.iter().any(|f| s.eq_ignore_ascii_case(f)) {
        true => String::new(),
        false => s.to_string(),
    }
}

/// Snapshots land on shared folders: hide anything that looks like a secret.
pub fn env_value(name: &str, value: &str) -> String {
    let n = name.to_uppercase();
    let secret = n != "PWD"
        && n != "OLDPWD"
        && [
            "KEY",
            "TOKEN",
            "SECRET",
            "PASS",
            "PWD",
            "CREDENTIAL",
            "AUTH",
        ]
        .iter()
        .any(|w| n.contains(w));
    // scheme://user:password@host, and token@host
    let userinfo = value.split("://").skip(1).any(|rest| {
        rest.split(|c: char| c.is_whitespace() || "/?#".contains(c))
            .next()
            .is_some_and(|a| a.contains('@'))
    });
    if secret || userinfo {
        "(hidden)".into()
    } else {
        value.into()
    }
}

/// The program of a command line, without its arguments: service and autostart arguments often carry tokens.
pub fn program_only(command: &str) -> String {
    let command = command.trim();
    if let Some(quoted) = command.strip_prefix('"') {
        return quoted.split('"').next().unwrap_or("").to_string();
    }
    // Unquoted Windows paths may contain spaces.
    match command.to_ascii_lowercase().find(".exe") {
        Some(i) => command[..i + 4].to_string(),
        None => command.split_whitespace().next().unwrap_or("").to_string(),
    }
}

/// A D3DKMT clock in MHz. Documented as hertz, but an AMD integrated GPU (driver 31.0.12002.1002) gave values
/// that only make sense in units of 10 kHz, the unit of AMD's own ADL. That is inferred, not confirmed. The
/// two cannot be confused: no running clock is below 1 MHz, and none reaches 1,000,000 x 10 kHz = 10 GHz.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn d3dkmt_mhz(raw: u64) -> f64 {
    match raw < 1_000_000 {
        true => raw as f64 / 100.0,
        false => raw as f64 / 1e6,
    }
}

pub fn pcie_gen(generation: u32, width: u32) -> String {
    match (1..=6).contains(&generation) && (1..=32).contains(&width) {
        true => format!("PCIe {generation}.0 x{width}"),
        false => String::new(),
    }
}

/// From sysfs `*_link_speed` ("16.0 GT/s PCIe") and `*_link_width` ("4").
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn pcie_link(speed: &str, width: &str) -> String {
    let generation = match speed.split_whitespace().next().unwrap_or("") {
        "2.5" => 1,
        "5" | "5.0" => 2,
        "8" | "8.0" => 3,
        "16" | "16.0" => 4,
        "32" | "32.0" => 5,
        "64" | "64.0" => 6,
        _ => 0,
    };
    pcie_gen(generation, width.trim().parse().unwrap_or(0))
}

/// Trimmed file content, empty if unreadable.
#[cfg(target_os = "linux")]
pub fn read(path: impl AsRef<std::path::Path>) -> String {
    std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).trim().to_string())
        .unwrap_or_default()
}

/// Output of a fixed command, no shell, 5 s limit. None if missing, failed or too slow.
#[cfg(target_os = "linux")]
pub fn cmd(program: &str, args: &[&str]) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if pipe.read_to_end(&mut out).is_ok() {
            let _ = tx.send(out);
        }
    });
    let out = rx.recv_timeout(std::time::Duration::from_secs(5));
    if out.is_err() {
        let _ = child.kill();
    }
    let ok = child.wait().ok()?.success();
    ok.then(|| String::from_utf8_lossy(&out.unwrap_or_default()).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(gib(32 << 30), "32 GiB");
        assert_eq!(gib(8188 << 20), "8 GiB");
        assert_eq!(gib(0), "");
        assert_eq!(size(1_024_209_543_168), "1.02 TB");
        assert_eq!(size(512_000_000_000), "512 GB");
        assert_eq!(size(8_000_000), "8 MB");
        assert_eq!(date_time(0), "1970-01-01 00:00");
        assert_eq!(date_time(1_798_295_400), "2026-12-26 14:30");
        assert_eq!(cim_date("20261226143000.000000+060"), "2026-12-26 14:30");
        assert_eq!(cim_date("20261226"), "2026-12-26");
        assert_eq!(cim_date("12/21/2026"), "12/21/2026");
    }

    #[test]
    fn graphics_clocks() {
        assert_eq!(d3dkmt_mhz(1_500_000_000), 1500.0);
        assert_eq!(d3dkmt_mhz(40_000), 400.0);
        assert_eq!(d3dkmt_mhz(160_000), 1600.0);
        assert_eq!(d3dkmt_mhz(0), 0.0);
    }

    #[test]
    fn links_and_filler() {
        assert_eq!(pcie_link("16.0 GT/s PCIe", "4"), "PCIe 4.0 x4");
        assert_eq!(pcie_link("Unknown", "255"), "");
        assert_eq!(clean(" To Be Filled By O.E.M. "), "");
        assert_eq!(clean("Default string"), "");
        assert_eq!(clean("00000000"), "");
        assert_eq!(clean("00000000-0000-0000-0000-000000000000"), "");
        assert_eq!(clean("S0A1 "), "S0A1");
    }

    #[test]
    fn duplicate_keys() {
        let mut v = ["a", "a", "a #2", "a", "b"].map(String::from);
        dedupe(v.iter_mut());
        assert_eq!(v, ["a", "a #2", "a #2 #2", "a #3", "b"]);
    }

    #[test]
    fn arguments_are_dropped() {
        assert_eq!(
            program_only("\"C:\\Program Files\\x\\a.exe\" --token s3cret"),
            "C:\\Program Files\\x\\a.exe"
        );
        assert_eq!(
            program_only("C:\\Program Files\\b.EXE /key=1"),
            "C:\\Program Files\\b.EXE"
        );
        assert_eq!(
            program_only("/usr/libexec/agent --password x"),
            "/usr/libexec/agent"
        );
        assert_eq!(program_only(""), "");
    }

    #[test]
    fn secrets_are_hidden() {
        for name in [
            "API_KEY",
            "gh_token",
            "CLIENT_SECRET",
            "DB_PASSWORD",
            "MYSQL_PWD",
            "AWS_CREDENTIALS",
            "SSH_AUTH_SOCK",
        ] {
            assert_eq!(env_value(name, "x"), "(hidden)", "{name}");
        }
        assert_eq!(env_value("PWD", "/root"), "/root");
        assert_eq!(env_value("OLDPWD", "/tmp"), "/tmp");
        assert_eq!(
            env_value("DATABASE_URL", "postgres://u:p@db/app"),
            "(hidden)"
        );
        assert_eq!(
            env_value("REPO", "https://tok3n@github.com/a/b"),
            "(hidden)"
        );
        assert_eq!(
            env_value("SITE", "https://example.com/a@b"),
            "https://example.com/a@b"
        );
    }
}
