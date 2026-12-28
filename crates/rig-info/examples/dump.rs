//! Prints every section and three sensor polls one second apart.
use std::time::{Duration, Instant};

fn main() {
    let start = Instant::now();
    let sections = rigscope_info::inventory();
    let inventory = start.elapsed();
    for s in &sections {
        println!(
            "\n== {} \"{}\"{}",
            s.id,
            s.title,
            if s.volatile { " (volatile)" } else { "" }
        );
        println!("{}", s.columns.join(" | "));
        for row in &s.rows {
            println!("{}", row.join(" | "));
        }
    }
    let start = Instant::now();
    let mut sensors = rigscope_info::Sensors::new();
    println!(
        "\ninventory {inventory:?}, Sensors::new {:?}",
        start.elapsed()
    );
    for poll in 1..=3 {
        std::thread::sleep(Duration::from_secs(1));
        let start = Instant::now();
        let readings = sensors.read();
        println!(
            "\n== poll {poll}: {} readings in {:?}",
            readings.len(),
            start.elapsed()
        );
        for r in readings {
            println!("{} | {} | {:.2} {}", r.id, r.label, r.value, r.kind.unit());
        }
    }
}
