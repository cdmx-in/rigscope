use crate::NEEDS_ADMIN;
use rig_core::{Section, Snapshot};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    pub column: String,
    pub old: String,
    pub new: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Difference {
    pub section_id: String,
    pub section: String,
    pub key: String,
    pub change: Change,
    pub cells: Vec<Cell>,
}

fn value(row: &[String], i: usize) -> &str {
    row.get(i).map_or("", String::as_str)
}

fn comparable(v: &str) -> bool {
    !v.is_empty() && v != NEEDS_ADMIN
}

/// Differences between two snapshots, in the section order of `new`.
pub fn diff(old: &Snapshot, new: &Snapshot) -> Vec<Difference> {
    let mut before: HashMap<&str, &Section> = HashMap::new();
    for s in &old.sections {
        before.entry(&s.id).or_insert(s);
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for n in new.sections.iter().filter(|n| seen.insert(&n.id)) {
        let Some(o) = before.get(n.id.as_str()) else {
            continue;
        };
        // ponytail: a list that became empty looks like one we could not read, so "last printer
        // removed" is missed. Look the section up in system/access if someone needs it.
        if !(n.volatile || o.volatile || n.rows.is_empty() || o.rows.is_empty()) {
            section_diff(o, n, &mut out);
        }
    }
    out
}

fn section_diff(old: &Section, new: &Section, out: &mut Vec<Difference>) {
    let Some(key_name) = new.columns.first() else {
        return;
    };
    let Some(old_key) = old.columns.iter().position(|c| c == key_name) else {
        return;
    };
    // Columns present on both sides, by name: (old index, new index).
    let common: Vec<(usize, usize)> = new
        .columns
        .iter()
        .enumerate()
        .filter_map(|(j, c)| Some((old.columns.iter().position(|x| x == c)?, j)))
        .collect();

    type Rows<'a> = Vec<&'a Vec<String>>;
    let mut order: Vec<&str> = Vec::new();
    let mut groups: HashMap<&str, (Rows, Rows)> = HashMap::new();
    for row in &new.rows {
        let key = value(row, 0);
        let group = groups.entry(key).or_insert_with(|| {
            order.push(key);
            Default::default()
        });
        group.1.push(row);
    }
    for row in &old.rows {
        let key = value(row, old_key);
        let group = groups.entry(key).or_insert_with(|| {
            order.push(key);
            Default::default()
        });
        group.0.push(row);
    }

    for key in order {
        let Some((olds, news)) = groups.remove(key) else {
            continue;
        };
        // Identical rows cancel out first, so duplicate keys do not pair at random.
        let mut same: HashMap<Vec<&str>, VecDeque<usize>> = HashMap::new();
        for (i, row) in olds.iter().enumerate() {
            same.entry(common.iter().map(|c| value(row, c.0)).collect())
                .or_default()
                .push_back(i);
        }
        let mut used = vec![false; olds.len()];
        let mut news_left = Vec::new();
        for row in news {
            let projected: Vec<&str> = common.iter().map(|c| value(row, c.1)).collect();
            match same.get_mut(&projected).and_then(VecDeque::pop_front) {
                Some(i) => used[i] = true,
                None => news_left.push(row),
            }
        }
        let mut olds_left = olds
            .iter()
            .zip(used)
            .filter(|(_, used)| !used)
            .map(|(row, _)| *row);
        let mut news_left = news_left.into_iter();
        loop {
            let (change, cells) = match (olds_left.next(), news_left.next()) {
                (None, None) => break,
                (Some(o), Some(n)) => {
                    let cells: Vec<Cell> = common
                        .iter()
                        .filter_map(|&(i, j)| {
                            let (a, b) = (value(o, i), value(n, j));
                            (comparable(a) && comparable(b) && a != b).then(|| Cell {
                                column: new.columns[j].clone(),
                                old: a.into(),
                                new: b.into(),
                            })
                        })
                        .collect();
                    if cells.is_empty() {
                        continue;
                    }
                    (Change::Changed, cells)
                }
                (Some(o), None) => {
                    let cells = old.columns.iter().enumerate();
                    (
                        Change::Removed,
                        cells
                            .map(|(i, c)| Cell {
                                column: c.clone(),
                                old: value(o, i).into(),
                                new: String::new(),
                            })
                            .collect(),
                    )
                }
                (None, Some(n)) => {
                    let cells = new.columns.iter().enumerate();
                    (
                        Change::Added,
                        cells
                            .map(|(j, c)| Cell {
                                column: c.clone(),
                                old: String::new(),
                                new: value(n, j).into(),
                            })
                            .collect(),
                    )
                }
            };
            out.push(Difference {
                section_id: new.id.clone(),
                section: new.title.clone(),
                key: key.into(),
                change,
                cells,
            });
        }
    }
}
