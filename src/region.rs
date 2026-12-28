//! Where a console was sold, from Genesis Plus GX 51348f6 core/loadrom.c and
//! core/cart_hw/sms_cart.c. Copyright (C) 1998-2003 Charles Mac Donald,
//! 2007-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Region {
    Japan,
    America,
    Europe,
    /// A Japanese console with European video, as in some of Asia.
    JapanPal,
}

impl Region {
    /// Tell by the security code that begins every disc.
    pub fn of_disc(header: &[u8]) -> Self {
        match header.get(0x20b) {
            Some(0xa1) => Self::Japan,
            Some(0x64) => Self::Europe,
            _ => Self::America,
        }
    }

    /// Follow a 16-bit cartridge's header.
    pub fn of_cartridge(rom: &[u8]) -> Self {
        let Some(header) = rom.get(0x100..0x200) else {
            return Self::America;
        };
        // These need European timing, but say something else.
        let product = |id: &[u8]| header[0x82..0x8e].windows(id.len()).any(|part| part == id);
        let checksum = u16::from_be_bytes([header[0x8e], header[0x8f]]);
        if [
            &b"T-69046-50"[..],
            b"T-120106-00",
            b"T-97126 -50",
            b"T-113026-50",
            b"T-70096 -00",
        ]
        .into_iter()
        .any(product)
            || (checksum == 0x0f81 && product(b"T-45033"))
            || (checksum == 0 && sum(rom) == 0x1f7f)
        {
            return Self::Europe;
        }
        if product(b"1011-00") && sum(rom) == 0x532e {
            return Self::Japan;
        }
        Self::sold_in(rom).unwrap_or(Self::America)
    }

    /// The first region a header lists, in the order America, Japan, Europe.
    pub fn sold_in(rom: &[u8]) -> Option<Self> {
        let field: [u8; 4] = rom.get(0x1f0..0x1f4)?.try_into().ok()?;
        let regions = match field.map(|c| c.to_ascii_uppercase()) {
            [b'E', b'U', b'R', _] => 8,
            [b'J', b'A', b'P', _] => 1,
            [b'U', b'S', b'A', _] => 4,
            letters => letters.into_iter().fold(0, |regions, c| {
                regions
                    | match c {
                        b'U' => 4,
                        b'J' | b'K' => 1,
                        b'E' => 8,
                        0..16 => c,
                        b'0'..=b'9' => c - b'0',
                        b'A'..=b'F' => c - b'A' + 10,
                        _ => 0,
                    }
            }),
        };
        [
            (4, Self::America),
            (1, Self::Japan),
            (8, Self::Europe),
            (2, Self::JapanPal),
        ]
        .into_iter()
        .find_map(|(bit, region)| (regions & bit != 0).then_some(region))
    }

    /// Follow a Master System or Game Gear header. Only games for export
    /// needed one.
    pub fn of_eight_bit(rom: &[u8]) -> Self {
        let header = [0x2000, 0x4000, 0x8000]
            .into_iter()
            .filter_map(|end| rom.get(end - 16..end))
            .find(|header| header.starts_with(b"TMR SEGA"));
        match header.map(|header| header[15] >> 4) {
            None | Some(3 | 5) => Self::Japan,
            _ => Self::America,
        }
    }

    /// The region and video lines in the 16-bit console's version register.
    pub const fn version(self) -> u8 {
        match self {
            Self::Japan => 0,
            Self::JapanPal => 0x40,
            Self::America => 0x80,
            Self::Europe => 0xc0,
        }
    }
}

fn sum(rom: &[u8]) -> u16 {
    let (words, odd) = rom.get(0x200..).unwrap_or_default().as_chunks::<2>();
    let last = odd.first().map_or(0, |&byte| u16::from(byte) << 8);
    words.iter().fold(last, |sum, &word| {
        sum.wrapping_add(u16::from_be_bytes(word))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cartridge(field: &[u8], product: &[u8]) -> Region {
        let mut rom = vec![b' '; 0x400];
        rom[0x18e..0x190].fill(1);
        rom[0x1f0..0x1f0 + field.len()].copy_from_slice(field);
        rom[0x180..0x180 + product.len()].copy_from_slice(product);
        Region::of_cartridge(&rom)
    }

    #[test]
    fn cartridges_prefer_america_then_japan_then_europe() {
        for (field, region) in [
            (&b"JUE "[..], Region::America),
            (b"JE  ", Region::Japan),
            (b"E   ", Region::Europe),
            (b"Europe", Region::Europe),
            (b"K   ", Region::Japan),
            (b"8   ", Region::Europe),
            (b"F   ", Region::America),
            (b"2   ", Region::JapanPal),
            (b"    ", Region::America),
        ] {
            assert_eq!(cartridge(field, b""), region, "{field:?}");
        }
        assert_eq!(cartridge(b"JUE ", b"GM T-120106-00"), Region::Europe);
    }

    #[test]
    fn eight_bit_games_without_an_export_header_are_japanese() {
        let mut rom = vec![0; 0x8000];
        assert_eq!(Region::of_eight_bit(&rom), Region::Japan);
        rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
        for (code, region) in [(3, Region::Japan), (4, Region::America), (5, Region::Japan)] {
            rom[0x7fff] = code << 4;
            assert_eq!(Region::of_eight_bit(&rom), region);
        }
    }
}
