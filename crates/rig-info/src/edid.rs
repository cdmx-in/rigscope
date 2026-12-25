//! 128-byte EDID base block. The input comes from whatever is on the cable: never index past it.

#[derive(Debug, Default, PartialEq)]
pub struct Edid {
    pub vendor: String,
    pub product: u16,
    pub week: u8,
    pub year: u16,
    pub width_cm: u8,
    pub height_cm: u8,
    /// Preferred mode, "1920x1080 @ 60 Hz".
    pub mode: String,
    pub name: String,
    pub serial: String,
}

pub const COLUMNS: &[&str] = &[
    "Display",
    "Connector",
    "Manufacturer",
    "Product",
    "Serial",
    "Size (cm)",
    "Native mode",
    "Manufactured",
];

impl Edid {
    /// One `hardware/displays` row.
    pub fn row(&self, connector: &str) -> Vec<String> {
        let name = if self.name.is_empty() {
            format!("{} {:04X}", self.vendor, self.product)
        } else {
            self.name.clone()
        };
        let size = if self.width_cm > 0 && self.height_cm > 0 {
            format!("{} x {}", self.width_cm, self.height_cm)
        } else {
            String::new()
        };
        let made = if self.week > 0 {
            format!("{} week {}", self.year, self.week)
        } else {
            self.year.to_string()
        };
        vec![
            name,
            connector.into(),
            self.vendor.clone(),
            format!("{:04X}", self.product),
            self.serial.clone(),
            size,
            self.mode.clone(),
            made,
        ]
    }
}

pub fn parse(data: &[u8]) -> Option<Edid> {
    let d: &[u8; 128] = data.get(..128)?.try_into().ok()?;
    if d[..8] != [0, 255, 255, 255, 255, 255, 255, 0]
        || d.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0
    {
        return None;
    }
    let id = u16::from_be_bytes([d[8], d[9]]);
    let mut e = Edid {
        vendor: [10, 5, 0]
            .map(|s| (b'A' - 1 + ((id >> s) & 31) as u8) as char)
            .iter()
            .filter(|c| c.is_ascii_uppercase())
            .collect(),
        product: u16::from_le_bytes([d[10], d[11]]),
        week: if d[16] <= 54 { d[16] } else { 0 },
        year: 1990 + u16::from(d[17]),
        width_cm: d[21],
        height_cm: d[22],
        ..Default::default()
    };
    // Detailed timing descriptor 1: pixel clock in 10 kHz, then 12-bit active/blanking pairs.
    let t = &d[54..72];
    let clock = u64::from(u16::from_le_bytes([t[0], t[1]])) * 10_000;
    if clock != 0 {
        let pair = |low: u8, high: u8| u64::from(low) | (u64::from(high) << 8);
        let (w, wb) = (pair(t[2], t[4] >> 4), pair(t[3], t[4] & 15));
        let (h, hb) = (pair(t[5], t[7] >> 4), pair(t[6], t[7] & 15));
        let total = (w + wb) * (h + hb);
        if w > 0 && h > 0 {
            e.mode = format!("{w}x{h} @ {:.0} Hz", clock as f64 / total as f64);
        }
    }
    for block in d[54..126].as_chunks::<18>().0 {
        if block[..3] != [0, 0, 0] {
            continue;
        }
        let text = || {
            let end = block[5..].iter().position(|&c| c == b'\n').unwrap_or(13);
            String::from_utf8_lossy(&block[5..5 + end])
                .trim()
                .to_string()
        };
        match block[3] {
            0xFC => e.name = text(),
            0xFF => e.serial = text(),
            _ => {}
        }
    }
    Some(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block() -> [u8; 128] {
        let mut d = [0u8; 128];
        d[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        d[8..10].copy_from_slice(&0x10ACu16.to_be_bytes()); // DEL
        d[10..12].copy_from_slice(&0xA0C4u16.to_le_bytes());
        (d[16], d[17], d[21], d[22]) = (12, 33, 60, 34);
        // 148.50 MHz, 1920+280 x 1080+45
        d[54..62].copy_from_slice(&[0x02, 0x3A, 0x80, 0x18, 0x71, 0x38, 0x2D, 0x40]);
        d[72..77].copy_from_slice(&[0, 0, 0, 0xFC, 0]);
        d[77..90].copy_from_slice(b"DELL U2723\n  ");
        d[90..95].copy_from_slice(&[0, 0, 0, 0xFF, 0]);
        d[95..108].copy_from_slice(b"ABC123\n      ");
        d[127] = 0u8.wrapping_sub(d.iter().fold(0u8, |a, b| a.wrapping_add(*b)));
        d
    }

    #[test]
    fn valid_block() {
        let e = parse(&block()).unwrap();
        assert_eq!(
            e,
            Edid {
                vendor: "DEL".into(),
                product: 0xA0C4,
                week: 12,
                year: 2023,
                width_cm: 60,
                height_cm: 34,
                mode: "1920x1080 @ 60 Hz".into(),
                name: "DELL U2723".into(),
                serial: "ABC123".into(),
            }
        );
    }

    #[test]
    fn bad_input() {
        let mut bad = block();
        bad[127] ^= 1;
        assert_eq!(parse(&bad), None);
        assert_eq!(parse(&block()[..127]), None);
        assert_eq!(parse(&[]), None);
        let mut x = 1u32;
        let random: Vec<u8> = (0..4096)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (x >> 16) as u8
            })
            .collect();
        for chunk in random.chunks(128) {
            assert_eq!(parse(chunk), None);
        }
    }
}
