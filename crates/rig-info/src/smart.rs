//! Pure parsers for the NVMe health log and ATA SMART pages, and the health verdict.

/// One line of `hardware/smart-attributes`. NVMe fields have no value/worst/threshold.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attribute {
    pub id: u8,
    pub name: &'static str,
    pub value: Option<u8>,
    pub worst: Option<u8>,
    pub threshold: Option<u8>,
    pub raw: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Health {
    /// "Good", "Caution", "Bad", or empty when unknown.
    pub verdict: &'static str,
    pub reason: String,
    pub temperature: Option<i32>,
    pub power_on_hours: Option<u64>,
    pub power_cycles: Option<u64>,
    /// Bytes.
    pub data_written: Option<u64>,
    /// Percent.
    pub life_left: Option<u8>,
    pub attributes: Vec<Attribute>,
}

fn kelvin(k: u16) -> Option<i32> {
    (k != 0).then(|| i32::from(k) - 273)
}

/// NVMe SMART / Health Information log page (02h).
/// At or below this much rated life left a drive is "Caution", while it still works normally.
const LOW_LIFE: u8 = 10;

fn low_life(left: u8) -> String {
    format!("Only {left}% of rated write life left")
}

pub fn nvme(log: &[u8; 512]) -> Health {
    // u128 little endian counters, saturated: nothing real reaches u64::MAX.
    let count = |at: usize| {
        u64::try_from(u128::from_le_bytes(std::array::from_fn(|i| log[at + i]))).unwrap_or(u64::MAX)
    };
    let word = |at: usize| u16::from_le_bytes([log[at], log[at + 1]]);
    let (warning, spare, spare_min, used) = (log[0], log[3], log[4], log[5]);
    let (written, hours, cycles, media) = (count(48), count(128), count(112), count(160));

    let (verdict, reason) = if warning != 0 {
        ("Bad", format!("Critical warning 0x{warning:02X}"))
    } else if spare < spare_min {
        (
            "Bad",
            format!("Available spare {spare}% below threshold {spare_min}%"),
        )
    } else if used >= 100 {
        ("Caution", format!("Rated life used up ({used}%)"))
    } else if media > 0 {
        ("Caution", format!("{media} media errors"))
    } else if 100 - used <= LOW_LIFE {
        ("Caution", low_life(100 - used))
    } else {
        ("Good", String::new())
    };

    let mut attributes: Vec<Attribute> = [
        ("Critical warning", u64::from(warning)),
        ("Composite temperature (K)", u64::from(word(1))),
        ("Available spare (%)", u64::from(spare)),
        ("Available spare threshold (%)", u64::from(spare_min)),
        ("Percentage used", u64::from(used)),
        ("Data units read", count(32)),
        ("Data units written", written),
        ("Host read commands", count(64)),
        ("Host write commands", count(80)),
        ("Power cycles", cycles),
        ("Power-on hours", hours),
        ("Unsafe shutdowns", count(144)),
        ("Media errors", media),
        ("Error log entries", count(176)),
    ]
    .into_iter()
    .zip(1u8..)
    .map(|((name, raw), id)| Attribute {
        id,
        name,
        raw,
        ..Default::default()
    })
    .collect();
    for i in 0..8u8 {
        let k = word(200 + 2 * usize::from(i));
        if k != 0 {
            attributes.push(Attribute {
                id: 15 + i,
                name: "Temperature sensor (K)",
                raw: u64::from(k),
                ..Default::default()
            });
        }
    }

    Health {
        verdict,
        reason,
        temperature: kelvin(word(1)),
        power_on_hours: Some(hours),
        power_cycles: Some(cycles),
        data_written: Some(written.saturating_mul(512_000)),
        life_left: Some(100u8.saturating_sub(used)),
        attributes,
    }
}

const NAMES: &[(u8, &str)] = &[
    (1, "Read error rate"),
    (2, "Throughput performance"),
    (3, "Spin-up time"),
    (4, "Start/stop count"),
    (5, "Reallocated sectors"),
    (7, "Seek error rate"),
    (8, "Seek time performance"),
    (9, "Power-on hours"),
    (10, "Spin retry count"),
    (11, "Recalibration retries"),
    (12, "Power cycle count"),
    (170, "Available reserved space"),
    (171, "Program fail count"),
    (172, "Erase fail count"),
    (173, "Wear leveling count"),
    (174, "Unexpected power loss"),
    (175, "Power loss protection failure"),
    (177, "Wear range delta"),
    (179, "Used reserved blocks"),
    (181, "Program fail count total"),
    (182, "Erase fail count total"),
    (183, "Runtime bad blocks"),
    (184, "End-to-end errors"),
    (187, "Reported uncorrectable errors"),
    (188, "Command timeout"),
    (189, "High fly writes"),
    (190, "Airflow temperature"),
    (191, "G-sense error rate"),
    (192, "Power-off retract count"),
    (193, "Load cycle count"),
    (194, "Temperature"),
    (195, "Hardware ECC recovered"),
    (196, "Reallocation events"),
    (197, "Current pending sectors"),
    (198, "Offline uncorrectable sectors"),
    (199, "Interface CRC errors"),
    (200, "Write error rate"),
    (231, "SSD life left"),
    (232, "Endurance remaining"),
    (233, "Media wearout indicator"),
    (241, "Total LBAs written"),
    (242, "Total LBAs read"),
];

/// ATA SMART pages end in a checksum byte: all 512 bytes add up to 0 mod 256.
fn intact(page: &[u8; 512]) -> bool {
    page.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)) == 0
}

/// An attribute whose normalised value is the SSD's remaining life on one vendor's drives only, and
/// its name there. Other vendors use 177 and 202 for unrelated counters.
/// Sources: Samsung's SSD SMART application note and smartmontools drivedb.h name 177 the wear
/// (lifetime) counter; drivedb.h documents Crucial/Micron 202 as "norm = max(100-raw,0)".
fn vendor_wear(model: &str) -> Option<(u8, &'static str)> {
    let model = model.to_ascii_uppercase();
    // Crucial part numbers start "CT" and a capacity, Micron ones "MTFD".
    let crucial = model
        .strip_prefix("CT")
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    if model.contains("SAMSUNG") {
        Some((177, "Wear leveling count"))
    } else if crucial
        || ["CRUCIAL", "MICRON", "MTFD"]
            .iter()
            .any(|v| model.contains(v))
    {
        Some((202, "Percent lifetime remaining"))
    } else {
        None
    }
}

/// SMART READ DATA page, with the READ THRESHOLDS page if the drive gave one.
pub fn ata(data: &[u8; 512], thresholds: Option<&[u8; 512]>, model: &str) -> Health {
    if !intact(data) {
        return Health {
            reason: "SMART data failed its checksum".into(),
            ..Default::default()
        };
    }
    let corrupt = thresholds.is_some_and(|t| !intact(t));
    let entries = |page: &[u8; 512]| -> Vec<[u8; 12]> {
        page[2..362]
            .as_chunks::<12>()
            .0
            .iter()
            .copied()
            .filter(|e| e[0] != 0)
            .collect()
    };
    let limits = thresholds
        .filter(|_| !corrupt)
        .map(entries)
        .unwrap_or_default();
    let wear = vendor_wear(model);
    let mut h = Health::default();
    let mut failing = None;
    for e in entries(data) {
        let (id, prefail) = (e[0], e[1] & 1 != 0);
        let raw = u64::from_le_bytes([e[5], e[6], e[7], e[8], e[9], e[10], 0, 0]);
        let name = wear
            .iter()
            .chain(NAMES)
            .find(|(i, _)| *i == id)
            .map_or("Vendor specific", |(_, n)| *n);
        let threshold = limits.iter().find(|t| t[0] == id).map(|t| t[1]);
        if prefail && threshold.is_some_and(|t| t > 0 && e[3] <= t) {
            failing = failing.or(Some(format!("{name} ({id}) at or below threshold")));
        }
        h.attributes.push(Attribute {
            id,
            name,
            value: Some(e[3]),
            worst: Some(e[4]),
            threshold,
            raw,
        });
    }
    let attr = |id: u8| h.attributes.iter().find(|a| a.id == id);
    h.temperature = attr(194)
        .or(attr(190))
        .map(|a| i32::from(a.raw as u8))
        .filter(|t| *t > 0);
    // Some vendors pack extra counters into the high bytes.
    h.power_on_hours = attr(9).map(|a| a.raw & 0xFFFF_FFFF);
    h.power_cycles = attr(12).map(|a| a.raw & 0xFFFF_FFFF);
    h.life_left = wear
        .and_then(|(id, _)| attr(id))
        .or(attr(231))
        .or(attr(233))
        .and_then(|a| a.value)
        .filter(|v| *v <= 100);
    // ponytail: Data written stays empty for ATA, attribute 241 units differ per vendor. Add a vendor table if needed.
    let worn = [5, 197, 198]
        .iter()
        .filter_map(|&i| attr(i))
        .find(|a| a.raw > 0)
        .map(|a| format!("{}: {}", a.name, a.raw));
    (h.verdict, h.reason) = match (failing, worn) {
        _ if h.attributes.is_empty() => ("", "Drive returned no SMART attributes".into()),
        (Some(r), _) => ("Bad", r),
        (None, Some(r)) => ("Caution", r),
        (None, None) => match h.life_left {
            Some(left) if left <= LOW_LIFE => ("Caution", low_life(left)),
            // Without the thresholds a failing attribute cannot be seen.
            _ if corrupt => ("", "SMART thresholds failed their checksum".into()),
            _ if limits.is_empty() => ("Good", "Thresholds not available".into()),
            _ => ("Good", String::new()),
        },
    };
    h
}

/// Sector count from the ATA registers in SCSI sense data: the answer to CHECK POWER MODE, 0 = standby.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub fn power_count(sense: &[u8]) -> Option<u8> {
    match sense.first()? & 0x7F {
        // Descriptor format with an "ATA Status Return" descriptor.
        0x72 | 0x73 if sense.get(8) == Some(&0x09) => sense.get(13).copied(),
        // Fixed format: the information field holds error, status, device, count.
        0x70 | 0x71 if sense.get(12) == Some(&0) && sense.get(13) == Some(&0x1D) => {
            sense.get(6).copied()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nvme_log() -> [u8; 512] {
        let mut l = [0u8; 512];
        l[1..3].copy_from_slice(&315u16.to_le_bytes());
        (l[3], l[4], l[5]) = (100, 10, 3);
        for (at, v) in [(48, 1000u128), (112, 42), (128, 1234), (32, u128::MAX)] {
            l[at..at + 16].copy_from_slice(&v.to_le_bytes());
        }
        l
    }

    #[test]
    fn worn_drive_is_not_good() {
        let mut l = nvme_log();
        l[5] = 89;
        assert_eq!(nvme(&l).verdict, "Good");
        l[5] = 95;
        let h = nvme(&l);
        assert_eq!(
            (h.verdict, h.reason.as_str()),
            ("Caution", "Only 5% of rated write life left")
        );
        let (d, t) = pages(231, 0, 8, 0, 0);
        assert_eq!(ata(&d, Some(&t), "").verdict, "Caution");
    }

    #[test]
    fn nvme_values_and_verdicts() {
        let h = nvme(&nvme_log());
        assert_eq!(
            (h.verdict, h.temperature, h.life_left),
            ("Good", Some(42), Some(97))
        );
        assert_eq!(
            (h.power_cycles, h.power_on_hours, h.data_written),
            (Some(42), Some(1234), Some(512_000_000))
        );
        assert_eq!(h.attributes[5].raw, u64::MAX);

        let mut l = nvme_log();
        l[0] = 4;
        assert_eq!(nvme(&l).verdict, "Bad");
        let mut l = nvme_log();
        l[3] = 5;
        assert_eq!(nvme(&l).verdict, "Bad");
        let mut l = nvme_log();
        l[5] = 120;
        assert_eq!((nvme(&l).verdict, nvme(&l).life_left), ("Caution", Some(0)));
    }

    /// One attribute `id` in the first slot, matching threshold page.
    fn pages(id: u8, flags: u8, value: u8, raw: u8, threshold: u8) -> ([u8; 512], [u8; 512]) {
        let (mut d, mut t) = ([0u8; 512], [0u8; 512]);
        d[2..10].copy_from_slice(&[id, flags, 0, value, value, raw, 0, 0]);
        (t[2], t[3]) = (id, threshold);
        seal(&mut d);
        seal(&mut t);
        (d, t)
    }

    /// Sets the checksum byte at the end of a SMART page.
    fn seal(page: &mut [u8; 512]) {
        page[511] = 0;
        page[511] = page.iter().fold(0u8, |sum, b| sum.wrapping_sub(*b));
    }

    #[test]
    fn ata_verdicts() {
        let (d, t) = pages(5, 1, 10, 0, 36);
        assert_eq!(ata(&d, Some(&t), "").verdict, "Bad");
        let (d, t) = pages(197, 0, 100, 8, 0);
        assert_eq!(ata(&d, Some(&t), "").verdict, "Caution");
        let (d, t) = pages(194, 0, 100, 38, 0);
        let h = ata(&d, Some(&t), "");
        assert_eq!(
            (h.verdict, h.reason.as_str(), h.temperature),
            ("Good", "", Some(38))
        );
        assert_eq!(ata(&d, None, "").attributes[0].threshold, None);
    }

    #[test]
    fn ata_without_thresholds_is_not_plainly_good() {
        let (d, _) = pages(194, 0, 100, 38, 0);
        let mut empty = [0u8; 512];
        seal(&mut empty);
        for thresholds in [None, Some(&empty)] {
            let h = ata(&d, thresholds, "");
            assert_eq!(
                (h.verdict, h.reason.as_str()),
                ("Good", "Thresholds not available")
            );
        }
    }

    #[test]
    fn ata_bad_checksum_is_unknown() {
        let (mut d, mut t) = pages(194, 0, 100, 38, 0);
        t[500] ^= 1;
        let h = ata(&d, Some(&t), "");
        assert_eq!(
            (h.verdict, h.reason.as_str()),
            ("", "SMART thresholds failed their checksum")
        );
        d[500] ^= 1;
        let h = ata(&d, None, "");
        assert_eq!(
            (h.verdict, h.reason.as_str(), h.temperature),
            ("", "SMART data failed its checksum", None)
        );
        // A warning read from the intact data page is not hidden by bad thresholds.
        let (d, mut t) = pages(197, 0, 100, 8, 0);
        t[500] ^= 1;
        assert_eq!(ata(&d, Some(&t), "").verdict, "Caution");
    }

    #[test]
    fn vendor_wear_attributes_count_only_for_their_vendor() {
        for (id, model) in [
            (177, "Samsung SSD 870 EVO 1TB"),
            (177, "SAMSUNG MZ7LH960"),
            (202, "CT500MX500SSD1"),
            (202, "Crucial_CT256MX100SSD1"),
            (202, "Micron 1100 SATA 256GB"),
            (202, "MTFDDAK256TBN"),
        ] {
            let (d, t) = pages(id, 0, 5, 0, 0);
            let h = ata(&d, Some(&t), model);
            assert_eq!((h.verdict, h.life_left), ("Caution", Some(5)), "{model}");
            let h = ata(&d, Some(&t), "WDC WDS500G2B0A");
            assert_eq!((h.verdict, h.life_left), ("Good", None), "{id}");
        }
        for (id, model) in [(202, "Samsung SSD 883 DCT"), (177, "CT500MX500SSD1")] {
            let (d, t) = pages(id, 0, 5, 0, 0);
            assert_eq!(ata(&d, Some(&t), model).life_left, None, "{model}");
        }
    }

    #[test]
    fn power_mode_from_sense() {
        let mut sense = [0u8; 32];
        assert_eq!(power_count(&sense), None);
        (sense[0], sense[8], sense[13]) = (0x72, 0x09, 0xFF);
        assert_eq!(power_count(&sense), Some(0xFF));
        sense[13] = 0;
        assert_eq!(power_count(&sense), Some(0));
        assert_eq!(power_count(&[]), None);
    }

    #[test]
    fn garbage_does_not_panic() {
        for fill in [0u8, 0xFF] {
            let page = [fill; 512];
            nvme(&page);
            ata(&page, Some(&page), "");
        }
        assert_eq!(ata(&[0; 512], None, "").verdict, "");
    }
}
