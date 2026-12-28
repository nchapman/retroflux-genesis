//! The SG-1000's modes, which later chips keep. See the GX VDP notices in mode4.rs.

use super::{
    Vdp,
    render::{BACKDROP, SPREAD},
    rgb565,
};
use crate::model::Model;

const SPRITE: u8 = 0x80;

// The SG-1000's own colors, in RGB565.
const SG_COLORS: [u16; 16] = [
    0x0000, 0x0000, 0x2648, 0x5ecf, 0x52bd, 0x7bbe, 0xd289, 0x475e, 0xf2aa, 0xfbcf, 0xd60a, 0xe670,
    0x2567, 0xc2f7, 0xce59, 0xffff,
];

// The SMS substitutes fixed two-bit RGB levels for the TMS color indices.
fn fixed_color(index: u8) -> u16 {
    let (red, green, blue) = match index {
        2 => (0, 2, 0), // greens
        3 => (0, 3, 0),
        4 => (0, 0, 1), // blues
        5 => (0, 0, 3),
        6 => (1, 0, 0),
        7 => (0, 3, 3),
        8 => (2, 0, 0), // reds
        9 => (3, 0, 0),
        10 => (1, 1, 0), // yellows
        11 => (3, 3, 0),
        12 => (0, 1, 0),
        13 => (3, 0, 3),
        14 => (1, 1, 1),
        15 => (3, 3, 3),
        _ => (0, 0, 0),
    };
    rgb565(red * 5, green * 5, blue * 5)
}

impl Vdp {
    /// SG-1000 command port. Unlike later chips, the first byte waits in its own latch.
    pub(super) fn write_tms_control(&mut self, value: u8) {
        if self.pending {
            self.low = value;
            return;
        }
        self.code = value >> 6;
        self.addr = u16::from_le_bytes([self.low, value & 0x3f]);
        if self.code == 0 {
            self.read_data();
        } else if self.code & 2 != 0 {
            self.write_register(usize::from(value & 7), self.low);
        }
    }

    /// Selecting 4 KiB or 16 KiB memory chips multiplexes the address pins
    /// differently, so every byte appears to move.
    pub(super) fn rewire_memory(&mut self, large: bool) {
        let old = self.vram.clone();
        for (i, &byte) in old.iter().enumerate() {
            let to = if large {
                (i & 0x203f) | ((i << 6) & 0x1000) | ((i >> 1) & 0xfc0)
            } else {
                (i & 0x203f) | ((i >> 6) & 0x40) | ((i << 1) & 0x1f80)
            };
            self.vram[to] = byte;
        }
    }

    /// Whether the chip is in one of the SG-1000's modes.
    pub(super) fn tms(&self) -> bool {
        self.reg[0] & 4 == 0 && !self.converter() || self.model.is_sg()
    }

    pub(super) fn map_tms(&mut self, start: usize, left: usize, width: usize) {
        let backdrop = self.reg[7] & 15;
        let colors: [u16; 16] = std::array::from_fn(|i| {
            let color = if i == 0 { backdrop } else { i as u8 };
            match self.model {
                // The handheld looks these up in its second palette.
                Model::Gear | Model::GearSms => self.palette[16 + usize::from(color)],
                Model::Sg | Model::SgTwo | Model::SgExpanded => SG_COLORS[usize::from(color)],
                _ => fixed_color(color),
            }
        });
        let dst = &mut self.screen[start..start + width];
        for (dst, &pixel) in dst.iter_mut().zip(&self.row[left..]) {
            *dst = colors[usize::from(pixel & 15)];
        }
    }

    pub(super) fn draw_tms(&mut self, y: usize) {
        let mode = (self.reg[0] & 2) | (self.reg[1] & 0x18);
        match mode {
            0x00 | 0x02 => self.draw_graphics(y, mode == 2),
            0x08 | 0x0a => self.draw_multicolor(y),
            _ => self.draw_text(y, mode),
        }
        self.draw_tms_sprites(y & 1);
        if self.reg[0] & 0x20 != 0 && !self.model.is_sg() {
            self.row[..8].fill(BACKDROP);
        }
    }

    /// First pattern byte for this line. The extended modes give each third of
    /// the picture its own patterns, unless the table address masks that off.
    fn pattern_page(&self, y: usize) -> usize {
        let base = usize::from(self.reg[4] & 7) << 11;
        if self.reg[0] & 2 == 0 {
            return base;
        }
        let mask = 0x7ff | (base & 0x2000) | if self.masked() { base & 0x1800 } else { 0x1800 };
        (0x2000 | ((y & 0xc0) << 5)) & mask
    }

    /// Whether low table address bits mask the extended modes, as they do
    /// on every chip before the second Master System's.
    fn masked(&self) -> bool {
        !self.model.handheld() && self.model != Model::SmsTwo
    }

    fn draw_graphics(&mut self, y: usize, extended: bool) {
        let names = (usize::from(self.reg[2] & 15) << 10) + (y / 8) * 32;
        let patterns = self.pattern_page(y) + y % 8;
        let table = usize::from(self.reg[3]) << 6;
        let mask = 0x3f | table | if self.masked() { 0 } else { 0x1fc0 };
        let colors = ((0x2000 | ((y & 0xc0) << 5)) & mask) + y % 8;
        for (column, pixels) in self.row.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let name = usize::from(self.vram[(names + column) & 0x3fff]);
            let bits = self.vram[patterns + name * 8];
            let pair = if extended {
                self.vram[colors + ((name * 8) & mask)]
            } else {
                self.vram[table + name / 8]
            };
            // Eight pixels of the background color, changed where a bit is set.
            let (ground, change) = (pair & 15, (pair >> 4) ^ (pair & 15));
            let ground = u64::from(ground) * 0x0101_0101_0101_0101;
            let marks = SPREAD[usize::from(bits)] * u64::from(change);
            *pixels = (ground ^ marks).to_le_bytes();
        }
    }

    fn draw_multicolor(&mut self, y: usize) {
        let names = (usize::from(self.reg[2] & 15) << 10) + (y / 8) * 32;
        let patterns = self.pattern_page(y) + (y / 4) % 8;
        for (column, pixels) in self.row.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let name = usize::from(self.vram[(names + column) & 0x3fff]);
            let pair = self.vram[patterns + name * 8];
            pixels[..4].fill(pair >> 4);
            pixels[4..].fill(pair & 15);
        }
    }

    /// Text, or the bars the chip draws for a combination with no mode.
    fn draw_text(&mut self, y: usize, mode: u8) {
        let names = (usize::from(self.reg[2] & 15) << 10) + (y / 8) * 40;
        let patterns = self.pattern_page(y) + y % 8;
        let pair = self.reg[7];
        self.row.fill(BACKDROP);
        for (column, pixels) in self.row[8..248]
            .as_chunks_mut::<6>()
            .0
            .iter_mut()
            .enumerate()
        {
            let bits = if mode & 8 != 0 {
                0xf0
            } else {
                let name = usize::from(self.vram[(names + column) & 0x3fff]);
                self.vram[patterns + name * 8]
            };
            for (i, pixel) in pixels.iter_mut().enumerate() {
                *pixel = if bits & (0x80 >> i) == 0 {
                    pair & 15
                } else {
                    pair >> 4
                };
            }
        }
    }

    pub(super) fn parse_tms_sprites(&mut self, y: i16) {
        let bank = ((y + 1) & 1) as usize;
        self.status &= 0xe0;
        self.counts[bank] = 0;
        if self.reg[1] & 0x10 != 0 {
            return; // text has no sprites
        }
        let table = usize::from(self.reg[5] & 127) << 7;
        let height = if self.reg[1] & 2 == 0 { 8 } else { 16 };
        let mut count = 0;
        for i in 0..32 {
            let addr = table + 4 * i;
            let top = self.vram[addr];
            if top == 208 {
                self.status |= i as u8;
                break;
            }
            let top = if top >= 224 {
                i16::from(top) - 256
            } else {
                i16::from(top)
            };
            let line = (y - top) >> (self.reg[1] & 1);
            if !(0..height).contains(&line) {
                continue;
            }
            if count == 4 {
                self.status |= i as u8;
                self.overflow = true;
                break;
            }
            // Four objects instead of eight: the unused half of the existing
            // scanline latch holds their attributes, including early clock.
            self.sprites[bank][count] = [self.vram[addr + 1], self.vram[addr + 2], line as u8];
            self.sprites[bank][count + 4][0] = self.vram[addr + 3];
            count += 1;
        }
        self.counts[bank] = count as u8;
    }

    fn draw_tms_sprites(&mut self, bank: usize) {
        let large = self.reg[1] & 2 != 0;
        let scale = self.reg[1] & 1;
        let width = if large { 16 } else { 8 };
        let base = usize::from(self.reg[6] & 7) << 11;
        let sprites = &self.sprites[bank];
        for i in 0..usize::from(self.counts[bank].min(4)) {
            let [x, name, line] = sprites[i];
            let attr = sprites[i + 4][0];
            let left = i16::from(x) - i16::from((attr & 0x80) >> 2);
            let tile = if large { name & !3 } else { name };
            let addr = base | (usize::from(tile) << 3) | usize::from(line & 15);
            for dx in 0..width << scale {
                let pos = left + dx;
                if !(0..256).contains(&pos) {
                    continue;
                }
                let src = (dx >> scale) as usize;
                let bits = self.vram[(addr + (src / 8) * 16) & 0x3fff];
                if bits & (0x80 >> (src % 8)) == 0 || attr & 15 == 0 {
                    continue;
                }
                let pixel = &mut self.row[pos as usize];
                if *pixel & SPRITE != 0 {
                    self.status |= 0x20;
                } else {
                    *pixel = SPRITE | (attr & 15);
                }
            }
        }
    }
}
