//! SMS Graphics II compatibility mode. See the GX VDP notices in mode4.rs.

use super::{Vdp, rgb565};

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
    pub(super) fn graphics_two(&self) -> bool {
        !self.gg && self.reg[0] & 6 == 2 && self.reg[1] & 0x18 == 0
    }

    pub(super) fn map_graphics_two(&mut self, start: usize) {
        let backdrop = self.reg[7] & 15;
        for (dst, &pixel) in self.screen[start..start + 256].iter_mut().zip(&self.row) {
            let color = pixel & 15;
            *dst = fixed_color(if color == 0 { backdrop } else { color });
        }
    }

    pub(super) fn draw_graphics_two(&mut self, y: usize) {
        let names = (usize::from(self.reg[2] & 15) << 10) + (y / 8) * 32;
        let patterns = usize::from(self.reg[4] & 4) << 11;
        let colors = usize::from(self.reg[3] & 0x80) << 6;
        // Each third of the display has its own 256 eight-row glyphs.
        let page = (y / 64) * 2048 + y % 8;
        for (column, pixels) in self.row.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let offset = page + usize::from(self.vram[names + column]) * 8;
            let bits = self.vram[patterns + offset];
            let pair = self.vram[colors + offset];
            for (i, pixel) in pixels.iter_mut().enumerate() {
                *pixel = if bits & (0x80 >> i) == 0 {
                    pair & 15
                } else {
                    pair >> 4
                };
            }
        }
        self.draw_tms_sprites(y & 1);
    }

    pub(super) fn parse_tms_sprites(&mut self, y: i16) {
        let bank = ((y + 1) & 1) as usize;
        let table = usize::from(self.reg[5] & 127) << 7;
        let height = if self.reg[1] & 2 == 0 { 8 } else { 16 };
        let mut count = 0;
        self.status &= 0xe0;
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
                self.overflow = y >= 0;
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
                let bits = self.vram[addr + (src / 8) * 16];
                if bits & (0x80 >> (src % 8)) == 0 || attr & 15 == 0 {
                    continue;
                }
                let pixel = &mut self.row[pos as usize];
                if *pixel & 0x80 != 0 {
                    self.status |= 0x20;
                } else {
                    *pixel = 0x80 | (attr & 15);
                }
            }
        }
    }
}
