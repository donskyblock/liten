//! Reads what a display says about itself (EDID): its name, and whether it understands HDR.

/// The three letters makers use, where the full name is something else.
const MAKERS: &[(&str, &str)] = &[
    ("ACI", "Asus"), ("ACR", "Acer"), ("AOC", "AOC"), ("APP", "Apple"), ("AUS", "Asus"), ("BNQ", "BenQ"), ("DEL", "Dell"),
    ("EIZ", "Eizo"), ("ENC", "Eizo"), ("GBT", "Gigabyte"), ("GSM", "LG"), ("HPN", "HP"), ("HWP", "HP"), ("IVM", "iiyama"),
    ("LEN", "Lenovo"), ("LGD", "LG"), ("MEI", "Panasonic"), ("MSI", "MSI"), ("NEC", "NEC"), ("PHL", "Philips"),
    ("SAM", "Samsung"), ("SDC", "Samsung"), ("SHP", "Sharp"), ("SNY", "Sony"), ("TCL", "TCL"), ("TSB", "Toshiba"),
    ("VIZ", "Vizio"), ("VSC", "ViewSonic"), ("XMI", "Xiaomi"),
];

#[derive(Debug, Default, PartialEq)]
pub struct Edid {
    /// Make and model.
    pub name: String,
    /// Understands PQ, which is what HDR is sent as.
    pub hdr: bool,
    /// In candela per square metre; zero if it does not say. The lowest is in ten thousandths.
    pub brightest: u32,
    pub average: u32,
    pub darkest: u32,
}

impl Edid {
    pub fn parse(data: &[u8]) -> Option<Self> {
        let base = data.get(..128).filter(|b| b[..8] == [0, 255, 255, 255, 255, 255, 255, 0])?;
        // Five bits for each letter, counted from A = 1.
        let id = u16::from_be_bytes([base[8], base[9]]);
        let code: String = [10, 5, 0].iter().map(|shift| (b'@' + (id >> shift & 31) as u8) as char).collect();
        let maker = MAKERS.iter().find(|(c, _)| *c == code).map_or(code.as_str(), |(_, name)| name);
        let model = [54, 72, 90, 108].iter().map(|at| &base[*at..*at + 18]).find(|d| d[..4] == [0, 0, 0, 0xfc]).map(|d| {
            d[5..].iter().take_while(|b| **b != b'\n').filter(|b| (b' '..=b'~').contains(*b)).map(|b| *b as char).collect::<String>()
        });
        let model = model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty());
        let model = model.unwrap_or_else(|| format!("{:04X}", u16::from_le_bytes([base[10], base[11]])));
        // Brackets mark sections in our settings file.
        let name = if model.to_lowercase().starts_with(&maker.to_lowercase()) { model } else { format!("{maker} {model}") };
        let mut out = Self { name: name.replace(['[', ']'], ""), ..Self::default() };

        for block in data[128..].chunks_exact(128) {
            match block[0] {
                2 => out.read_cta(block.get(4..block[2] as usize).unwrap_or_default()),
                // DisplayID, which can have the same kind of blocks inside its own.
                0x70 => {
                    let mut rest = &block[5..(5 + block[2] as usize).min(127)];
                    while let [tag, _, length, after @ ..] = rest {
                        let Some((inside, next)) = after.split_at_checked(*length as usize) else { break };
                        if *tag == 0x81 {
                            out.read_cta(inside);
                        }
                        rest = next;
                    }
                }
                _ => {}
            }
        }
        Some(out)
    }

    /// The data blocks of CTA-861.
    fn read_cta(&mut self, mut rest: &[u8]) {
        while let [header, after @ ..] = rest {
            let Some((block, next)) = after.split_at_checked((header & 31) as usize) else { return };
            // Kind 7 has more kinds in its first byte; 6 there is HDR.
            if let (7, [6, curves, _, light @ ..]) = (header >> 5, block) {
                self.hdr |= curves & 4 != 0;
                let amount = |i: usize| light.get(i).copied().filter(|v| *v > 0);
                let real = |v: u8| 50.0 * 2f64.powf(v as f64 / 32.0);
                self.brightest = amount(0).map_or(0, |v| real(v).round() as u32);
                self.average = amount(1).map_or(0, |v| real(v).round() as u32);
                let lowest = |v: u8| amount(0).map_or(0.0, real) * (v as f64 / 255.0).powi(2) / 100.0;
                self.darkest = amount(2).map_or(0, |v| (lowest(v) * 10_000.0).round() as u32);
            }
            rest = next;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up one, with the parts we read.
    fn sample(maker: [u8; 2], name: &[u8], cta: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; 256];
        out[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        out[8..10].copy_from_slice(&maker);
        out[10..12].copy_from_slice(&[0x34, 0x12]);
        if !name.is_empty() {
            out[72..77].copy_from_slice(&[0, 0, 0, 0xfc, 0]);
            out[77..77 + name.len()].copy_from_slice(name);
        }
        out[126] = 1;
        out[128..132].copy_from_slice(&[2, 3, 4 + cta.len() as u8, 0]);
        out[132..132 + cta.len()].copy_from_slice(cta);
        out
    }

    #[test]
    fn names() {
        // D, E and L are 4, 5 and 12.
        let dell = (4u16 << 10 | 5 << 5 | 12).to_be_bytes();
        assert_eq!(Edid::parse(&sample(dell, b"U2720Q\n   ", &[])).unwrap().name, "Dell U2720Q");
        assert_eq!(Edid::parse(&sample(dell, b"DELL P2419\n", &[])).unwrap().name, "DELL P2419");
        assert_eq!(Edid::parse(&sample(dell, b"", &[])).unwrap().name, "Dell 1234");
        assert_eq!(Edid::parse(&sample([4, 0x21], b"x [1]\n", &[])).unwrap().name, "AAA x 1");
    }

    #[test]
    fn brightness() {
        // Some other block first, then HDR with PQ.
        let hdr = Edid::parse(&sample([4, 0x21], b"x\n", &[0x41, 0x10, 0xe6, 6, 0b101, 1, 96, 64, 10])).unwrap();
        assert_eq!((hdr.hdr, hdr.brightest, hdr.average), (true, 400, 200));
        assert_eq!(hdr.darkest, 62);
        // Only knows ordinary light.
        assert!(!Edid::parse(&sample([4, 0x21], b"x\n", &[0xe3, 6, 1, 1])).unwrap().hdr);
    }

    #[test]
    fn broken_ones_do_no_harm() {
        assert_eq!(Edid::parse(&[]), None);
        assert_eq!(Edid::parse(&[0; 128]), None);
        let good = sample([4, 0x21], b"x\n", &[0xe6, 6, 0b101, 1, 96, 64, 10]);
        for length in 128..256 {
            assert!(Edid::parse(&good[..length]).is_some());
        }
        for i in 128..256 {
            for value in [0, 31, 0x70, 0xff] {
                let mut bad = good.clone();
                bad[i] = value;
                let _ = Edid::parse(&bad);
            }
        }
    }
}
