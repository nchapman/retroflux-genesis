//! Mode 4 scanline pipeline. See the Genesis Plus GX notices in mode4.rs.

use super::Vdp;
use std::ops::Range;

pub(super) const BACKDROP: u8 = 0x40;
const PRIORITY: u8 = 0x20;
const SPRITE: u8 = 0x80;

impl Vdp {
    pub(super) fn render(&mut self, y: u16) {
        // Most of these chips look for sprites even with the display off.
        let enabled = self.reg[1] & 0x40 != 0;
        let looks = enabled || !self.converter();
        if looks && self.overflow {
            self.status |= 0x40;
            self.overflow = false;
        }
        self.compose(y, self.vscroll);
        if looks && (!enabled || y + 1 < self.height) {
            self.parse_sprites(y as i16);
        }
        self.remap(y);
    }

    pub(super) fn compose(&mut self, y: u16, vscroll: u8) {
        if self.reg[1] & 0x40 != 0 {
            if self.tms() {
                self.draw_tms(usize::from(y));
                return;
            }
            if self.model.first_video() {
                self.background::<true>(usize::from(y), vscroll);
                self.objects::<true>(y);
            } else {
                self.background::<false>(usize::from(y), vscroll);
                self.objects::<false>(y);
            }
            count!(active);
            if self.reg[0] & 0x20 != 0 {
                self.row[..8].fill(BACKDROP);
            }
        } else {
            self.row.fill(BACKDROP);
            count!(blank);
        }
    }

    /// The lines that reach the screen.
    fn shown(&self) -> Range<usize> {
        let height = usize::from(self.height);
        if self.model.is_gear() {
            let top = (height - 144) / 2;
            top..top + 144
        } else {
            0..height
        }
    }

    pub(super) fn remap(&mut self, y: u16) {
        let width = if self.model.is_gear() { 160 } else { 256 };
        let left = (256 - width) / 2;
        let y = usize::from(y);
        let shown = self.shown();
        if !shown.contains(&y) {
            return;
        }
        let start = (y - shown.start) * width;
        count!(mapped, width as u64);
        if self.tms() {
            self.map_tms(start, left, width);
            return;
        }
        let dst = &mut self.screen[start..start + width];
        // By the low seven bits of a pixel, one of which is its priority.
        let mut colors = [0; 128];
        colors[..32].copy_from_slice(&self.palette);
        colors[32..64].copy_from_slice(&self.palette);
        colors[usize::from(BACKDROP)] = self.palette[16 + usize::from(self.reg[7] & 15)];
        // The converter's chip has nothing to show in the modes before Mode 4.
        if self.reg[0] & 4 == 0 {
            colors.fill(0);
        }
        for (pixel, &index) in dst.iter_mut().zip(&self.row[left..]) {
            *pixel = colors[usize::from(index & 127)];
        }
    }

    /// `FIRST` is the first model, which uses spare base address bits as masks.
    fn background<const FIRST: bool>(&mut self, y: usize, vscroll: u8) {
        // A Game Gear shows only the middle. Sprites still collide outside it.
        let columns = if !self.model.is_gear() {
            0..32
        } else if self.shown().contains(&y) {
            5..26
        } else {
            0..0
        };
        if columns.len() < 32 {
            self.row.fill(0);
        }
        let scroll = if y < 16 && self.reg[0] & 0x40 != 0 {
            0
        } else {
            usize::from(self.hscroll)
        };
        let shift = scroll & 7;
        self.row[..shift].fill(0);
        let (base, period) = if self.height == 192 {
            (usize::from(self.reg[2] & 14) << 10, 224)
        } else {
            ((usize::from(self.reg[2] & 12) << 10) | 0x700, 256)
        };
        let name_mask = if FIRST && self.reg[2] & 1 == 0 {
            !0x400
        } else {
            !0
        };
        let mut sy = (y + usize::from(vscroll)) % period;
        let mut last = (usize::MAX, 0, [0; 8]);
        for column in columns {
            if column >= 24 && self.reg[0] & 0x80 != 0 {
                sy = y;
            }
            let tile_x = (column + 32 - (scroll >> 3)) & 31;
            let name = (base + (sy >> 3) * 64 + tile_x * 2) & name_mask;
            let attr = usize::from(u16::from_le_bytes([self.vram[name], self.vram[name + 1]]));
            let row = if attr & 0x400 != 0 {
                7 - (sy & 7)
            } else {
                sy & 7
            };
            // Neighbors are often the same.
            if last.0 != attr || last.1 != row {
                last = (attr, row, self.tile_row::<FIRST>(attr, row).to_le_bytes());
            }
            let pixels = last.2;
            let row = &mut self.row[shift + 8 * column..];
            match row.first_chunk_mut() {
                Some(tile) => *tile = pixels,
                None => row.copy_from_slice(&pixels[..row.len()]),
            }
        }
    }

    /// The pixels of a tile's row, for its name table entry.
    #[inline(always)]
    fn tile_row<const FIRST: bool>(&self, attr: usize, row: usize) -> u64 {
        let mut pixels = if FIRST {
            let low_mask = 1 | (usize::from(self.reg[3]) << 1);
            let high_mask = 0x3f | (usize::from(self.reg[4] & 7) << 6);
            let at = |mask| (attr & 511 & mask) * 32 + row * 4;
            let (low, high) = (at(low_mask), at(high_mask) + 2);
            decode(&[
                self.vram[low],
                self.vram[low + 1],
                self.vram[high],
                self.vram[high + 1],
            ])
        } else {
            let address = (attr & 511) * 32 + row * 4;
            decode(&self.vram[address..address + 4])
        };
        if attr & 0x200 != 0 {
            pixels = pixels.swap_bytes();
        }
        // Priority and palette, in every pixel.
        pixels | ((attr >> 7 & 0x30) as u64 * 0x0101_0101_0101_0101)
    }

    pub(super) fn parse_sprites(&mut self, y: i16) {
        if self.tms() {
            self.parse_tms_sprites(y);
            return;
        }
        let bank = ((y + 1) & 1) as usize;
        let table = usize::from(self.reg[5] & 0x7e) << 7;
        let mask = if self.model.first_video() && self.reg[5] & 1 == 0 {
            0x7f
        } else {
            0xff
        };
        let tall = self.reg[1] & 2 != 0;
        let height = if tall { 16 } else { 8 };
        let mut count = 0;
        for i in 0..64 {
            let mut top = i16::from(self.vram[table + i]);
            if top == 208 && self.height == 192 {
                break;
            }
            if top > self.height as i16 + 16 {
                top -= 256;
            }
            let row = (y - top) >> self.zoom();
            if !(0..height).contains(&row) {
                continue;
            }
            if count == 8 {
                if y >= 0 {
                    self.overflow = true;
                }
                break;
            }
            let address = table + ((128 + 2 * i) & mask);
            let tile = self.vram[address + 1] & if tall { 0xfe } else { 0xff };
            self.sprites[bank][count] = [self.vram[address], tile, row as u8];
            count += 1;
        }
        self.counts[bank] = count as u8;
    }

    fn zoom(&self) -> u8 {
        if self.converter() { 0 } else { self.reg[1] & 1 }
    }

    fn objects<const FIRST: bool>(&mut self, y: u16) {
        let bank = usize::from(y & 1);
        let zoom = self.zoom();
        let count = usize::from(self.counts[bank]);
        let mask = if FIRST {
            0x3f | (usize::from(self.reg[6] & 7) << 6)
        } else {
            0xff | (usize::from(self.reg[6] & 4) << 6)
        };
        for (i, &[x, tile, row]) in self.sprites[bank][..count].iter().enumerate() {
            // The first model cannot double the last four sprites on a line.
            let zoom = if FIRST && count - i <= 4 { 0 } else { zoom };
            let width = 8 << zoom;
            count!(sprites);
            let tile = (usize::from(tile) | 0x100) & mask;
            let pattern = tile * 8 + usize::from(row);
            let x = i16::from(x) - i16::from(self.reg[0] & 8);
            let skip = (-x).max(0) as usize;
            let left = x.max(0) as usize;
            // Doubled sprites read on into the next row once their left is cut.
            let rows = [pattern, pattern + 1].map(|row| {
                let address = (row * 4) & 0x3fff;
                decode(&self.vram[address..address + 4]).to_le_bytes()
            });
            for i in 0..(width - skip).min(256 - left) {
                // GX clips the source before doubling the remaining pixels.
                let src = skip + (i >> zoom);
                let color = rows[(src / 8) & 1][src & 7];
                if color == 0 {
                    continue;
                }
                let pixel = &mut self.row[left + i];
                if *pixel & SPRITE != 0 {
                    if self.status & 0x20 == 0 {
                        self.status |= 0x20;
                        self.collision = (y << 8) | ((left + i + 13) >> 1) as u16;
                    }
                } else {
                    if *pixel & PRIORITY == 0 || *pixel & 15 == 0 {
                        *pixel = 16 | color;
                    }
                    *pixel |= SPRITE;
                }
            }
        }
    }
}

/// Each bit of a byte in its own byte, starting from the leftmost pixel.
pub(super) const SPREAD: [u64; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut bit = 0;
        while bit < 8 {
            table[i] |= ((i >> (7 - bit)) as u64 & 1) << (8 * bit);
            bit += 1;
        }
        i += 1;
    }
    table
};

/// The eight pixels of a tile row, from its four bit planes.
fn decode(planes: &[u8]) -> u64 {
    let plane = |i: usize| SPREAD[usize::from(planes[i])] << i;
    plane(0) | plane(1) | plane(2) | plane(3)
}
