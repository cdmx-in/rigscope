use crate::{counts, iso_time, local_time, now_unix, Change, Difference, Fleet, Machine};
use rig_core::{BenchResult, Reading, Section, Snapshot};
use serde::{Deserialize, Serialize};
use std::fmt::Write;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Html,
    Csv,
    Json,
    Xml,
    Text,
}

impl Format {
    pub const ALL: [Format; 5] = [Self::Html, Self::Csv, Self::Json, Self::Xml, Self::Text];

    pub fn ext(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Xml => "xml",
            Self::Text => "txt",
        }
    }

    pub fn from_path(path: &Path) -> Option<Format> {
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "html" | "htm" => Some(Self::Html),
            "csv" => Some(Self::Csv),
            "json" => Some(Self::Json),
            "xml" => Some(Self::Xml),
            "txt" | "text" => Some(Self::Text),
            _ => None,
        }
    }
}

/// Control characters become spaces, so a value from a file cannot drive the terminal.
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Escaping for HTML and XML, without the characters XML 1.0 forbids.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\t' | '\n' | '\r' => out.push(c),
            '\0'..'\u{20}' | '\u{fffe}' | '\u{ffff}' => {}
            _ => out.push(c),
        }
    }
    out
}

/// One RFC 4180 line. A value a spreadsheet would run as a formula gets a leading apostrophe.
pub fn csv_line<'a>(fields: impl IntoIterator<Item = &'a str>) -> String {
    let mut line = String::new();
    for (i, field) in fields.into_iter().enumerate() {
        let formula = field.starts_with(['=', '+', '-', '@', '\t', '\r', '\n'])
            && !field.parse::<f64>().is_ok_and(f64::is_finite);
        let _ = write!(
            line,
            "{}\"{}{}\"",
            if i > 0 { "," } else { "" },
            if formula { "'" } else { "" },
            field.replace('"', "\"\"")
        );
    }
    line.push_str("\r\n");
    line
}

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn table(id: &str, title: &str, columns: &[&str], rows: Vec<Vec<String>>) -> Section {
    Section {
        id: id.into(),
        title: title.into(),
        columns: columns.iter().map(|c| c.to_string()).collect(),
        rows,
        volatile: false,
    }
}

fn number(v: f64) -> String {
    let text = format!("{v:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn readings_table(readings: &[Reading]) -> Section {
    let rows = readings
        .iter()
        .map(|r| {
            vec![
                r.id.clone(),
                r.label.clone(),
                format!("{:?}", r.kind),
                number(r.value),
                r.kind.unit().into(),
            ]
        })
        .collect();
    table(
        "readings",
        "Sensor readings",
        &["Sensor", "Label", "Kind", "Value", "Unit"],
        rows,
    )
}

fn results_table(results: &[BenchResult]) -> Section {
    let rows = results
        .iter()
        .map(|r| {
            let unit = if r.higher_is_better {
                r.unit.clone()
            } else {
                format!("{}, lower is better", r.unit)
            };
            vec![
                r.id.clone(),
                r.name.clone(),
                number(r.value),
                unit,
                r.device.clone(),
                r.detail.clone(),
            ]
        })
        .collect();
    table(
        "results",
        "Benchmark results",
        &["Benchmark", "Name", "Value", "Unit", "Device", "Detail"],
        rows,
    )
}

/// The inventory, readings and results of a snapshot as one list of tables.
fn all_sections(s: &Snapshot) -> Vec<Section> {
    let mut out = s.sections.clone();
    if !s.readings.is_empty() {
        out.push(readings_table(&s.readings));
    }
    if !s.results.is_empty() {
        out.push(results_table(&s.results));
    }
    out
}

const CSV_HEADER: &str = "\u{feff}host,taken,section,row,column,value\r\n";

/// Long form, one line per cell: what a database import wants.
fn csv_snapshot(out: &mut String, s: &Snapshot) {
    let taken = iso_time(s.taken_unix);
    for section in all_sections(s) {
        for (i, row) in section.rows.iter().enumerate() {
            let number = (i + 1).to_string();
            for (j, value) in row.iter().enumerate() {
                let column = section.columns.get(j).map_or("", String::as_str);
                out.push_str(&csv_line([
                    s.host.as_str(),
                    &taken,
                    &section.id,
                    &number,
                    column,
                    value,
                ]));
            }
        }
    }
}

fn xml(root: &str, attributes: &[(&str, &str)], sections: &[Section]) -> String {
    let mut out = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<{root}");
    for (name, value) in attributes {
        let _ = write!(out, " {name}=\"{}\"", esc(value));
    }
    out.push_str(">\n");
    for s in sections {
        let _ = writeln!(
            out,
            " <section id=\"{}\" title=\"{}\">",
            esc(&s.id),
            esc(&s.title)
        );
        for row in &s.rows {
            out.push_str("  <row>");
            for (j, value) in row.iter().enumerate() {
                let column = s.columns.get(j).map_or("", String::as_str);
                let _ = write!(out, "<cell name=\"{}\">{}</cell>", esc(column), esc(value));
            }
            out.push_str("</row>\n");
        }
        out.push_str(" </section>\n");
    }
    let _ = writeln!(out, "</{root}>");
    out
}

/// Aligned columns for a terminal.
fn text(sections: &[Section]) -> String {
    // ponytail: one huge value must not pad every row to its width; longer cells just overflow.
    const WIDEST: usize = 60;
    let mut out = String::new();
    for s in sections {
        let header: Vec<String> = s.columns.iter().map(|c| clean(c)).collect();
        let rows: Vec<Vec<String>> = s
            .rows
            .iter()
            .map(|r| r.iter().map(|v| clean(v)).collect())
            .collect();
        let lines = || std::iter::once(&header).chain(&rows);
        let mut widths = Vec::new();
        for line in lines() {
            widths.resize(widths.len().max(line.len()), 0);
            for (width, value) in widths.iter_mut().zip(line) {
                *width = value.chars().count().clamp(*width, WIDEST);
            }
        }
        let _ = writeln!(out, "\n{}", clean(&s.title));
        for line in lines() {
            for (j, value) in line.iter().enumerate() {
                if j + 1 == line.len() {
                    out.push_str(value);
                } else {
                    let _ = write!(out, "{value:<0$}  ", widths[j]);
                }
            }
            out.push('\n');
        }
    }
    out
}

/// A table of an HTML page; `bars` holds one fraction per row, drawn in column `bar_column`.
struct Block {
    section: Section,
    bar_column: usize,
    bars: Vec<f64>,
}

impl From<Section> for Block {
    fn from(section: Section) -> Self {
        Block {
            section,
            bar_column: 0,
            bars: Vec::new(),
        }
    }
}

const STYLE: &str = r#"
:root{color-scheme:light dark;--bg:#F4F6F7;--surface:#FFFFFF;--raised:#E4E9EC;--line:#D5DCE0;--text:#14202A;--muted:#55646E;--accent:#0A7C93}
@media screen and (prefers-color-scheme:dark){:root{--bg:#0E1317;--surface:#141A1F;--raised:#1B242B;--line:#26313A;--text:#E6ECEF;--muted:#9AA8B1;--accent:#38BDD6}}
*{box-sizing:border-box}
body{margin:0 auto;padding:24px 16px;max-width:1280px;background:var(--bg);color:var(--text);font:14.5px/1.45 "IBM Plex Sans Condensed","Segoe UI",system-ui,sans-serif}
h1{font-size:24px;margin:0;overflow-wrap:anywhere}
h2{font-size:16px;margin:24px 0 8px}
header p{color:var(--muted);margin:4px 0 16px}
dl{display:grid;grid-template-columns:max-content minmax(0,1fr);gap:4px 16px;margin:0;padding:16px;background:var(--surface);border:1px solid var(--line);border-radius:8px}
dt{color:var(--muted)}
dd{margin:0;overflow-wrap:anywhere}
nav ul{display:flex;flex-wrap:wrap;gap:4px 16px;list-style:none;padding:0;margin:16px 0}
a{color:var(--accent)}
table{width:100%;border-collapse:separate;border-spacing:0;background:var(--surface);border:1px solid var(--line);border-radius:8px;font-size:13.5px}
th,td{padding:6px 8px;text-align:left;vertical-align:top;border-bottom:1px solid var(--line)}
td{overflow-wrap:break-word}
td.long{overflow-wrap:anywhere}
th{position:sticky;top:0;background:var(--raised);font-weight:600}
tr:last-child td{border-bottom:0}
.bar{display:block;height:8px;min-width:2px;margin-top:4px;border-radius:0 4px 4px 0;background:var(--accent);-webkit-print-color-adjust:exact;print-color-adjust:exact}
.scroll{overflow-x:auto}
@media screen and (min-width:1000px){.scroll{overflow-x:visible}}
@media print{body{max-width:none;padding:0;background:none;font-size:11px}.scroll{overflow:visible}table{font-size:9.5px}th,td{padding:3px 4px}th{position:static}thead{display:table-header-group}tr{break-inside:avoid}h2{break-after:avoid}nav{display:none}}
"#;

fn html(title: &str, subtitle: &str, summary: Option<&Section>, blocks: &[Block]) -> String {
    let mut out =
        String::from("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    out.push_str("<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    let _ = write!(
        out,
        "<title>{}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n",
        esc(title)
    );
    let _ = writeln!(
        out,
        "<header>\n<h1>{}</h1>\n<p>{}</p>",
        esc(title),
        esc(subtitle)
    );
    if let Some(summary) = summary {
        out.push_str("<dl>\n");
        for row in &summary.rows {
            let value = |i: usize| esc(row.get(i).map_or("", String::as_str));
            let _ = writeln!(out, "<dt>{}</dt><dd>{}</dd>", value(0), value(1));
        }
        out.push_str("</dl>\n");
    }
    out.push_str("</header>\n<nav aria-label=\"Contents\">\n<ul>\n");
    for (n, b) in blocks.iter().enumerate() {
        let _ = writeln!(
            out,
            "<li><a href=\"#s{n}\">{}</a></li>",
            esc(&b.section.title)
        );
    }
    out.push_str("</ul>\n</nav>\n<main>\n");
    for (n, b) in blocks.iter().enumerate() {
        let s = &b.section;
        let _ = write!(
            out,
            "<section id=\"s{n}\">\n<h2>{}</h2>\n<div class=\"scroll\">\n<table>\n<thead><tr>",
            esc(&s.title)
        );
        for column in &s.columns {
            let _ = write!(out, "<th scope=\"col\">{}</th>", esc(column));
        }
        out.push_str("</tr></thead>\n<tbody>\n");
        for (i, row) in s.rows.iter().enumerate() {
            out.push_str("<tr>");
            for j in 0..s.columns.len().max(row.len()) {
                let value = row.get(j).map_or("", String::as_str);
                // Only a word too long for its column may break anywhere; short ones never split.
                let long = value.split_whitespace().any(|w| w.chars().count() > 24);
                let class = if long { " class=\"long\"" } else { "" };
                let _ = write!(out, "<td{class}>{}", esc(value));
                if let Some(fraction) = b.bars.get(i).filter(|_| j == b.bar_column) {
                    let _ = write!(
                        out,
                        "<span class=\"bar\" style=\"width:{:.1}%\"></span>",
                        fraction.clamp(0.0, 1.0) * 100.0
                    );
                }
                out.push_str("</td>");
            }
            out.push_str("</tr>\n");
        }
        out.push_str("</tbody>\n</table>\n</div>\n</section>\n");
    }
    out.push_str("</main>\n</body>\n</html>\n");
    out
}

fn html_snapshot(s: &Snapshot) -> String {
    let blocks: Vec<Block> = all_sections(s)
        .into_iter()
        .filter(|x| x.id != "summary")
        .map(|section| match section.id.as_str() {
            "results" => {
                // Each bar is relative to the largest value with the same unit.
                let bars = s
                    .results
                    .iter()
                    .map(|r| {
                        r.value
                            / s.results
                                .iter()
                                .filter(|o| o.unit == r.unit)
                                .fold(0.0_f64, |max, o| max.max(o.value))
                    })
                    .map(|f| if f.is_finite() { f } else { 0.0 })
                    .collect();
                Block {
                    section,
                    bar_column: 2,
                    bars,
                }
            }
            _ => section.into(),
        })
        .collect();
    let summary = s.sections.iter().find(|x| x.id == "summary");
    html(
        &format!("{} - Rigscope report", s.host),
        &local_time(s.taken_unix),
        summary,
        &blocks,
    )
}

pub fn export(s: &Snapshot, f: Format) -> String {
    match f {
        Format::Html => html_snapshot(s),
        Format::Json => json(s),
        Format::Csv => {
            let mut out = CSV_HEADER.to_string();
            csv_snapshot(&mut out, s);
            out
        }
        Format::Xml => {
            let (schema, taken) = (s.schema.to_string(), iso_time(s.taken_unix));
            xml(
                "snapshot",
                &[("schema", &schema), ("host", &s.host), ("taken", &taken)],
                &all_sections(s),
            )
        }
        Format::Text => format!(
            "{}, {}\n{}",
            clean(&s.host),
            local_time(s.taken_unix),
            text(&all_sections(s))
        ),
    }
}

pub(crate) fn change_word(c: Change) -> &'static str {
    match c {
        Change::Added => "Added",
        Change::Removed => "Removed",
        Change::Changed => "Changed",
    }
}

/// "Version: 1.0 -> 2.0; Publisher: A -> B", or the values of an added or removed row.
fn details(d: &Difference) -> String {
    let cells = d.cells.iter().filter_map(|c| match d.change {
        Change::Changed => Some(format!("{}: {} -> {}", c.column, c.old, c.new)),
        Change::Added if !c.new.is_empty() => Some(format!("{}: {}", c.column, c.new)),
        Change::Removed if !c.old.is_empty() => Some(format!("{}: {}", c.column, c.old)),
        _ => None,
    });
    cells.collect::<Vec<_>>().join("; ")
}

/// One table per section, one row per cell.
fn diff_sections(d: &[Difference]) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for difference in d {
        if out.last().is_none_or(|s| s.id != difference.section_id) {
            out.push(table(
                &difference.section_id,
                &difference.section,
                &["Change", "Item", "Column", "Before", "After"],
                Vec::new(),
            ));
        }
        if let Some(section) = out.last_mut() {
            section.rows.extend(difference.cells.iter().map(|c| {
                vec![
                    change_word(difference.change).into(),
                    difference.key.clone(),
                    c.column.clone(),
                    c.old.clone(),
                    c.new.clone(),
                ]
            }));
        }
    }
    out
}

pub fn export_diff(old: &Snapshot, new: &Snapshot, d: &[Difference], f: Format) -> String {
    let name = |s: &Snapshot| format!("{}, {}", s.host, local_time(s.taken_unix));
    let subtitle = format!("Before: {}. After: {}.", name(old), name(new));
    let none = if d.is_empty() { "No differences." } else { "" };
    match f {
        Format::Json => {
            let side =
                |s: &Snapshot| serde_json::json!({ "host": s.host, "taken_unix": s.taken_unix });
            json(&serde_json::json!({ "old": side(old), "new": side(new), "differences": d }))
        }
        Format::Csv => {
            let mut out = String::from("\u{feff}section,item,change,column,before,after\r\n");
            for x in d {
                for c in &x.cells {
                    out.push_str(&csv_line([
                        x.section_id.as_str(),
                        &x.key,
                        change_word(x.change),
                        &c.column,
                        &c.old,
                        &c.new,
                    ]));
                }
            }
            out
        }
        Format::Xml => xml(
            "differences",
            &[("before", &name(old)), ("after", &name(new))],
            &diff_sections(d),
        ),
        Format::Text if d.is_empty() => format!("{}\n{none}\n", clean(&subtitle)),
        Format::Text => format!("{}\n{}", clean(&subtitle), text(&diff_sections(d))),
        Format::Html => {
            let blocks: Vec<Block> = diff_sections(d).into_iter().map(Block::from).collect();
            html(
                "Rigscope comparison",
                &format!("{subtitle} {none}"),
                None,
                &blocks,
            )
        }
    }
}

fn summary<'a>(s: &'a Snapshot, field: &str) -> &'a str {
    s.sections
        .iter()
        .find(|x| x.id == "summary")
        .and_then(|x| {
            x.rows
                .iter()
                .find(|r| r.first().is_some_and(|f| f == field))
        })
        .and_then(|r| r.get(1))
        .map_or("", String::as_str)
}

/// A live file older than 60 s is stale.
fn live_state(m: &Machine, now: u64) -> String {
    match &m.live {
        None => String::new(),
        Some(live) if now.saturating_sub(live.taken_unix) <= 60 => "Live".into(),
        Some(live) => format!("Stale since {}", local_time(live.taken_unix)),
    }
}

fn machines_table(fleet: &Fleet) -> Section {
    let now = now_unix();
    let rows = fleet
        .machines
        .iter()
        .map(|m| {
            let mut row = vec![m.host.clone(), local_time(m.latest.taken_unix)];
            row.extend(
                ["Operating system", "Processor", "Memory"]
                    .map(|f| summary(&m.latest, f).to_string()),
            );
            row.push(live_state(m, now));
            row
        })
        .collect();
    table(
        "machines",
        "Machines",
        &[
            "Host",
            "Last seen",
            "Operating system",
            "Processor",
            "Memory",
            "Live state",
        ],
        rows,
    )
}

fn changes_table(fleet: &Fleet) -> Section {
    let mut changes: Vec<_> = fleet
        .machines
        .iter()
        .flat_map(|m| m.changes.iter().map(move |c| (c, &m.host)))
        .collect();
    changes.sort_by_key(|(c, _)| std::cmp::Reverse(c.to_unix));
    let rows = changes
        .iter()
        .flat_map(|(set, host)| {
            set.differences.iter().map(move |d| {
                vec![
                    local_time(set.to_unix),
                    host.to_string(),
                    d.section.clone(),
                    change_word(d.change).into(),
                    d.key.clone(),
                    details(d),
                ]
            })
        })
        .collect();
    table(
        "changes",
        "Changes, newest first",
        &["Seen", "Host", "Section", "Change", "Item", "Details"],
        rows,
    )
}

/// How many machines have each value, with bars.
fn distribution(fleet: &Fleet, title: &str, what: &str, section_id: &str, column: &str) -> Block {
    let counted = counts(fleet, section_id, column);
    let total = fleet.machines.len().max(1) as f64;
    let bars = counted.iter().map(|(_, n)| *n as f64 / total).collect();
    let rows = counted
        .into_iter()
        .map(|(value, n)| vec![value, n.to_string()])
        .collect();
    Block {
        section: table(title, title, &[what, "Machines"], rows),
        bar_column: 1,
        bars,
    }
}

fn html_fleet(fleet: &Fleet) -> String {
    let mut blocks = vec![
        Block::from(machines_table(fleet)),
        distribution(
            fleet,
            "Operating systems",
            "Operating system",
            "summary",
            "Operating system",
        ),
        distribution(fleet, "Processors", "Processor", "summary", "Processor"),
        distribution(fleet, "Memory sizes", "Memory", "summary", "Memory"),
    ];
    // The first column of the programs table is the program's name, whatever it is called.
    let name_column = fleet
        .machines
        .iter()
        .flat_map(|m| &m.latest.sections)
        .find(|s| s.id == "software/programs")
        .and_then(|s| s.columns.first());
    if let Some(column) = name_column {
        blocks.push(distribution(
            fleet,
            "Software",
            "Program",
            "software/programs",
            column,
        ));
    }
    blocks.push(changes_table(fleet).into());
    if !fleet.errors.is_empty() {
        let rows = fleet
            .errors
            .iter()
            .map(|(path, e)| vec![path.display().to_string(), e.clone()])
            .collect();
        blocks.push(table("errors", "Unreadable files", &["File", "Error"], rows).into());
    }
    let subtitle = format!(
        "{} machines, {}",
        fleet.machines.len(),
        local_time(now_unix())
    );
    html("Rigscope fleet", &subtitle, None, &blocks)
}

pub fn export_fleet(fleet: &Fleet, f: Format) -> String {
    let sections = || [machines_table(fleet), changes_table(fleet)];
    match f {
        Format::Html => html_fleet(fleet),
        Format::Json => json(fleet),
        Format::Csv => {
            let mut out = CSV_HEADER.to_string();
            fleet
                .machines
                .iter()
                .for_each(|m| csv_snapshot(&mut out, &m.latest));
            out
        }
        Format::Xml => xml("fleet", &[("taken", &iso_time(now_unix()))], &sections()),
        Format::Text => {
            let mut out = format!(
                "{} machines, {} unreadable files\n{}",
                fleet.machines.len(),
                fleet.errors.len(),
                text(&sections())
            );
            for (path, e) in &fleet.errors {
                let _ = writeln!(
                    out,
                    "Unreadable: {}: {}",
                    clean(&path.display().to_string()),
                    clean(e)
                );
            }
            out
        }
    }
}
