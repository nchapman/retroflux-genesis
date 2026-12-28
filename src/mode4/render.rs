//! Mode 4 scanline pipeline. See the Genesis Plus GX notices in mode4.rs.

use super::Vdp;
use crate::model::Model;

pub(super) const BACKDROP: u8 = 0x40;
const PRIORITY: u8 = 0x20;
const SPRITE: u8 = 0x80;

impl Vdp {
    pub(super) fn render(&mut self, y: u16) {
        if self.overflow {
            self.status |= 0x40;
            self.overflow = false;
        }
        self.compose(y, self.vscroll);
        if self.reg[1] & 0x40 == 0 || y + 1 < self.height {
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
            if self.model == Model::Sms {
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

    pub(super) fn remap(&mut self, y: u16) {
        let (width, height) = if self.model.is_gear() {
            (160, 144)
        } else {
            (256, usize::from(self.height))
        };
        let top = (usize::from(self.height) - height) / 2;
        let left = (256 - width) / 2;
        let y = usize::from(y);
        if !(top..top + height).contains(&y) {
            return;
        }
        let start = (y - top) * width;
        count!(mapped, width as u64);
        if self.tms() {
            self.map_tms(start, left, width);
            return;
        }
        let dst = &mut self.screen[start..start + width];
        let border = 16 + usize::from(self.reg[7] & 15);
        for (pixel, &index) in dst.iter_mut().zip(&self.row[left..]) {
            let color = if index == BACKDROP {
                border
            } else {
                usize::from(index & 31)
            };
            *pixel = self.palette[color];
        }
    }

    /// `FIRST` is the first model, which uses spare base address bits as masks.
    fn background<const FIRST: bool>(&mut self, y: usize, vscroll: u8) {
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
        let low_mask = 1 | (usize::from(self.reg[3]) << 1);
        let high_mask = 0x3f | (usize::from(self.reg[4] & 7) << 6);
        let mut sy = (y + usize::from(vscroll)) % period;
        for column in 0..32 {
            if column == 24 && self.reg[0] & 0x80 != 0 {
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
            let address = (attr & 511) * 32 + row * 4;
            let mut masked = [0; 4];
            let planes = if FIRST {
                let at = |mask| (attr & 511 & mask) * 32 + row * 4;
                let (low, high) = (at(low_mask), at(high_mask) + 2);
                masked[..2].copy_from_slice(&self.vram[low..low + 2]);
                masked[2..].copy_from_slice(&self.vram[high..high + 2]);
                &masked[..]
            } else {
                &self.vram[address..address + 4]
            };
            let flags = ((attr >> 7) & 0x30) as u8;
            let start = shift + 8 * column;
            for (i, pixel) in self.row[start..].iter_mut().take(8).enumerate() {
                let bit = if attr & 0x200 != 0 { i } else { 7 - i };
                *pixel = flags | planar(planes, bit);
            }
        }
    }

    pub(super) fn parse_sprites(&mut self, y: i16) {
        if self.tms() {
            self.parse_tms_sprites(y);
            return;
        }
        let bank = ((y + 1) & 1) as usize;
        let table = usize::from(self.reg[5] & 0x7e) << 7;
        let mask = if self.model == Model::Sms && self.reg[5] & 1 == 0 {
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
            let row = (y - top) >> (self.reg[1] & 1);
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

    fn objects<const FIRST: bool>(&mut self, y: u16) {
        let bank = usize::from(y & 1);
        let zoom = self.reg[1] & 1;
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
            for i in 0..(width - skip).min(256 - left) {
                // GX clips the source before doubling the remaining pixels.
                let src = skip + (i >> zoom);
                let address = ((pattern + src / 8) * 4) & 0x3fff;
                let color = planar(&self.vram[address..address + 4], 7 - (src & 7));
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

fn planar(planes: &[u8], bit: usize) -> u8 {
    ((planes[0] >> bit) & 1)
        | (((planes[1] >> bit) & 1) << 1)
        | (((planes[2] >> bit) & 1) << 2)
        | (((planes[3] >> bit) & 1) << 3)
}
