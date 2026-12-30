//! Mode 5 rasterizer, ported from GX vdp_render.c (notice in mode5.rs).
use super::{LINE, Vdp, line::Margins};

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;

/// The most sprites on a screen, and how many of them to test at a time.
const SPRITES: usize = 80;
const GROUP: usize = 16;

/// The sprite table in the order of its links, which only changes with the
/// table. Derived, so snapshots leave it out.
pub(super) struct SpriteList {
    pub valid: bool,
    /// The tile height and picture width that this is for.
    layout: (u16, u16),
    tops: [u16; SPRITES],
    /// Zero past the end of the list.
    heights: [u16; SPRITES],
    /// Where each sprite is in the table, in words.
    links: [u16; SPRITES],
}

impl Default for SpriteList {
    fn default() -> Self {
        Self {
            valid: false,
            layout: (0, 0),
            tops: [0; SPRITES],
            heights: [0; SPRITES],
            links: [0; SPRITES],
        }
    }
}

impl SpriteList {
    fn update(&mut self, sat: &[u16; 512], height: u16, cols: u16) {
        if self.valid && self.layout == (height, cols) {
            return;
        }
        self.valid = true;
        self.layout = (height, cols);
        self.heights.fill(0);
        let mut link = 0;
        for i in 0..SPRITES {
            let size = sat[link + 1] >> 8;
            self.tops[i] = sat[link] & (height * 64 - 1);
            self.heights[i] = height * (1 + (size & 3));
            self.links[i] = link as u16;
            link = (sat[link + 1] as usize & 127) * 4;
            if link == 0 || link >= usize::from(cols) {
                break;
            }
        }
    }
}

impl Vdp {
    fn tile_height(&self) -> usize {
        if self.interlace == 6 { 16 } else { 8 }
    }
    fn field_y(&self, y: u16) -> usize {
        if self.interlace == 6 {
            2 * y as usize + usize::from(self.odd)
        } else {
            y as usize
        }
    }
    // Keep priority and palette bits even on transparent pixels until layer merge.
    fn tile(&self, attr: u16, row: usize) -> [u8; 8] {
        count!(tiles);
        let mask = self.tile_height() - 1;
        let y = (row & mask) ^ if attr & 0x1000 != 0 { mask } else { 0 };
        let offset = ((attr as usize & 2047) * (mask + 1) + y) & 16383;
        let colors = self.vram.pattern(offset);
        let pal = (attr >> 9) as u8 & 0x70;
        let pixels = colors | u64::from_ne_bytes([pal; 8]);
        if attr & 0x800 == 0 {
            pixels.to_be_bytes()
        } else {
            pixels.to_le_bytes()
        }
    }
    /// Plane A and the window share the width set in register 12, which can
    /// differ from the picture's until the next frame.
    fn window(&self, y: u16) -> (usize, usize) {
        let v = self.reg[18];
        if (y >= u16::from(v & 31) * 8) == (v & 128 != 0) {
            return (0, self.cols as usize);
        }
        let h = self.reg[17];
        let w = self.mode_width() as usize;
        let edge = (usize::from(h & 31) * 16).min(w);
        if h & 128 == 0 { (0, edge) } else { (edge, w) }
    }
    /// How far a line of each plane moves to the right.
    fn hscroll(&self, y: u16) -> [u16; 2] {
        let mask = [0, 7, 248, 255][usize::from(self.reg[11] & 3)];
        let at = (usize::from(self.reg[13] & 63) << 9) + 2 * (usize::from(y) & mask);
        [self.vram.words()[at], self.vram.words()[at + 1]]
    }

    /// Draw a plane on a cleared line.
    fn plane(&self, y: u16, plane: usize, pixels: &mut [u8; 320]) {
        let width = self.cols as usize;
        let mut start = 0;
        let mut end = width;
        let mut narrow = false;
        let tile_height = self.tile_height();
        let line = self.field_y(y);
        let base = if plane == 0 {
            let (left, right) = self.window(y);
            let (left, right) = (left.min(width), right.min(width));
            let stride = if self.wide() { 64 } else { 32 };
            let table = ((self.reg[3] as usize) << 9) & if self.wide() { 0x7800 } else { 0x7c00 };
            let names = table | ((line / tile_height) * stride);
            for x in (left..right).step_by(8) {
                let attr = self.vram.words()[(names + x / 8) & 32767];
                pixels[x..x + 8].copy_from_slice(&self.tile(attr, line));
            }
            let edge = self.mode_width() as usize;
            if left == 0 {
                start = right;
            } else {
                end = left;
                narrow = left == edge && edge < width;
            }
            if left == 0 && edge < end && start < end {
                end = start.max(edge);
                narrow = start < edge;
            }
            ((self.reg[2] as usize) << 9) & 0x7000
        } else {
            ((self.reg[4] as usize) << 12) & 0x7000
        };
        let scroll = usize::from(self.hscroll(y)[plane]);
        let size = self.reg[16] as usize;
        let shift = [6, 7, 0, 8][size & 3];
        let col_mask = [31, 63, 31, 127][size & 3];
        let row_mask = (((size >> 4) & 3) + 1) * 32 * tile_height - 1;
        let fine = scroll & 15;
        if narrow {
            // The last column is drawn whole past the narrower edge.
            end += fine;
        }
        // Mode 5 scrolls a pair of tiles per column. Share the vertical
        // lookup and use fixed-width copies except at the two clipped edges.
        let by_column = self.reg[11] & 4 != 0;
        let column = |x: usize, dy: u16| {
            let sy = (line + dy as usize) & row_mask;
            let names = base + (((sy / tile_height) << shift) & 0x1fc0) / 2;
            // A pair starts on an even column and never leaves its row.
            let index = (names + ((x.wrapping_sub(scroll) >> 3) & col_mask)) & 32766;
            let mut pair = [0; 16];
            pair[..8].copy_from_slice(&self.tile(self.vram.words()[index], sy));
            pair[8..].copy_from_slice(&self.tile(self.vram.words()[index + 1], sy));
            pair
        };
        if start == end {
            return;
        }
        if fine != 0 {
            let dy = if !by_column {
                self.vsram[plane]
            } else if self.wide() {
                self.vsram[38] & self.vsram[39]
            } else {
                0
            };
            // A left window repeats the next column instead of its predecessor.
            let x = if start == 0 {
                fine.wrapping_sub(16)
            } else {
                start + fine
            };
            pixels[start..start + fine].copy_from_slice(&column(x, dy)[16 - fine..]);
        }
        let (whole, tail) = pixels[start + fine..end].as_chunks_mut::<16>();
        let draw = |i: usize| {
            let x = start + i * 16;
            let dy = if by_column {
                self.vsram[x / 8 + plane]
            } else {
                self.vsram[plane]
            };
            column(x + fine, dy)
        };
        for (i, dst) in whole.iter_mut().enumerate() {
            *dst = draw(i);
        }
        if !tail.is_empty() {
            tail.copy_from_slice(&draw(whole.len())[..tail.len()]);
        }
    }
    /// `limit` is the sprite pixel budget: GX pre-processes a quarter as many
    /// table entries, so a late display enable also shortens the next line.
    pub(super) fn parse_sprites(&mut self, y: u16, limit: u16) {
        let line = self.field_y(y + 128) as u16;
        let (height, cols) = (self.tile_height() as u16, self.cols);
        self.sprite_list.update(&self.sat, height, cols);
        let list = &self.sprite_list;
        let base = self.sat_base();
        let most = usize::from(cols) / 16;
        let mut count = 0;
        let bank = y as usize & 1;
        let (tops, heights) = (
            list.tops.as_chunks::<GROUP>().0,
            list.heights.as_chunks::<GROUP>().0,
        );
        // Y, size and link are cached on SAT writes; the other two words
        // come from the live table one line before the sprite is painted.
        'table: for (group, (tops, heights)) in tops.iter().zip(heights).enumerate() {
            let rows: [u16; GROUP] = std::array::from_fn(|i| line.wrapping_sub(tops[i]));
            // Most lines miss most sprites, and this is quick to rule out.
            if !(0..GROUP).fold(false, |any, i| any | (rows[i] < heights[i])) {
                continue;
            }
            for i in 0..GROUP {
                let entry = group * GROUP + i;
                if rows[i] >= heights[i] || entry >= usize::from(limit / 4) {
                    continue;
                }
                if count == most {
                    self.flags |= 64;
                    break 'table;
                }
                let link = usize::from(list.links[entry]);
                let attr = self.vram.words()[(base + link + 2) & 32767];
                let x = self.vram.words()[(base + link + 3) & 32767] & 511;
                let size = self.sat[link + 1] >> 8 & 15;
                self.sprites[bank][count] = [attr, x, rows[i], size];
                count += 1;
            }
        }
        self.sprite_count[bank] = count as u8;
    }
    /// Draw a tile that isn't wholly on screen. As in GX, the pixels beyond
    /// the edges can collide too, even with those of an earlier line.
    fn plot_edge_tile(pixels: &mut [u8], margins: &mut Margins, x: usize, tile: [u8; 8]) -> bool {
        let mut collision = false;
        for (dx, p) in tile.into_iter().enumerate() {
            if p & 15 == 0 {
                continue;
            }
            let pos = x + dx;
            collision |= match pos.checked_sub(128).and_then(|pos| pixels.get_mut(pos)) {
                Some(pixel) if *pixel == 0 => {
                    *pixel = p;
                    false
                }
                Some(_) => true,
                None => margins.mark(pos, pixels.len()),
            };
        }
        collision
    }

    // Earlier sprites win opaque overlaps, but both trigger collision.
    fn plot_sprite_tile(pixels: &mut [u8], x: usize, tile: [u8; 8]) -> bool {
        if u64::from_ne_bytes(tile) & 0x0f0f_0f0f_0f0f_0f0f == 0 {
            return false;
        }
        let mut collision = false;
        for (dx, p) in tile.into_iter().enumerate() {
            if p & 15 == 0 {
                continue;
            }
            let pos = x + dx - 128;
            if pixels[pos] == 0 {
                pixels[pos] = p;
            } else {
                collision = true;
            }
        }
        collision
    }

    fn objects(&mut self, y: u16, limit: u16, pixels: &mut [u8; 320]) {
        let bank = y as usize & 1;
        let mut used = 0;
        let mut nonzero = self.pixel_limit;
        self.pixel_limit = false;
        let mut masked = false;
        // Sprites have a line buffer of their own in shadow mode.
        let shadow = self.reg[12] & 8 != 0;
        let mut margins = if shadow {
            Margins::default()
        } else {
            self.indices.margins
        };
        let screen = 128..128 + usize::from(self.cols);
        'sprites: for &[attr, x, row, size] in
            &self.sprites[bank][..self.sprite_count[bank] as usize]
        {
            count!(sprites);
            if x == 0 {
                masked |= nonzero;
            } else {
                nonzero = true;
            }
            let cols = ((size >> 2) & 3) + 1;
            let rows = (size & 3) + 1;
            let ty = row / self.tile_height() as u16;
            let ty = if attr & 0x1000 != 0 {
                rows.wrapping_sub(1 + ty)
            } else {
                ty
            };
            let start = usize::from(x);
            let shown =
                !masked && start < screen.end && start + 8 * usize::from(cols) > screen.start;
            for col in 0..cols {
                if shown {
                    let tx = if attr & 0x800 != 0 {
                        cols - 1 - col
                    } else {
                        col
                    };
                    let name = attr.wrapping_add(tx * rows).wrapping_add(ty) & 2047;
                    let tile = self.tile((attr & !2047) | name, row as usize);
                    let left = start + usize::from(col) * 8;
                    let pixels = &mut pixels[..usize::from(self.cols)];
                    let collision = if screen.contains(&left) && left + 8 <= screen.end {
                        Self::plot_sprite_tile(pixels, left, tile)
                    } else {
                        Self::plot_edge_tile(pixels, &mut margins, left, tile)
                    };
                    if collision {
                        self.flags |= 32;
                    }
                }
                used += 8;
                if used >= limit {
                    self.pixel_limit = used >= self.cols;
                    break 'sprites;
                }
            }
        }
        if !shadow {
            self.indices.margins = margins;
        }
    }
    pub(super) fn render(&mut self, y: u16, limit: u16) {
        if self.enabled() && self.mode5() {
            let [mut a, mut b, mut sprites] = [[0; 320]; 3];
            self.plane(y, 0, &mut a);
            count!(active);
            self.plane(y, 1, &mut b);
            let scroll = self.hscroll(y)[1];
            self.indices.margins.draw_plane(scroll, self.cols);
            self.objects(y, limit, &mut sprites);
            let shadow = self.reg[12] & 8 != 0;
            let layers = a.iter().zip(&b).zip(&sprites);
            let out = self.indices.pixels[..self.cols as usize]
                .iter_mut()
                .zip(layers);
            // Keep the mode test out of the loops so each can be vectorized.
            if shadow {
                out.for_each(|(out, ((&a, &b), &s))| *out = merge_shadow(a, b, s));
            } else {
                out.for_each(|(out, ((&a, &b), &s))| *out = merge(a, b, s));
            }
            if self.wide() {
                let line = &mut self.indices;
                if shadow {
                    line.margins.widen(|x| line.pixels[x] & 128 != 0);
                } else {
                    line.margins.widen(|x| sprites[x] != 0);
                }
            }
            if self.reg[0] & 32 != 0 {
                self.indices.pixels[..8].fill(64);
            }
            if y + 1 < self.rows {
                self.parse_sprites(y + 1, limit);
            }
        } else {
            self.indices.pixels.fill(64);
            if self.wide() {
                self.indices.margins.widen(|_| false);
            }
            count!(blank);
        }
        self.remap(y);
    }
    pub(super) fn display_change(&mut self, y: u16) {
        let phase = self.now % LINE;
        if phase <= 860 {
            self.render(y, if phase > 360 { 128 } else { self.mode_width() });
        } else {
            let x = 16 + ((phase - 860) / if self.wide() { 8 } else { 10 }) as usize;
            if x < self.cols as usize {
                if self.enabled() {
                    self.render(y, self.mode_width());
                    self.indices.pixels[..x].fill(64);
                } else {
                    self.indices.pixels[x..].fill(64);
                    if self.wide() && x <= 256 {
                        self.indices.margins.widen(|_| false);
                    }
                }
                self.remap(y);
            }
        }
    }
    pub(super) fn remap(&mut self, y: u16) {
        count!(mapped, u64::from(self.cols));
        let width = self.cols as usize;
        let start = y as usize * width;
        self.palette.update(
            &self.cram,
            [self.reg[0] & 4, self.reg[7] & 63, self.reg[12] & 8],
        );
        let palette = &self.palette.colors;
        for (out, &p) in self.image.0[start..start + width]
            .iter_mut()
            .zip(&self.indices.pixels)
        {
            *out = palette[p as usize];
        }
    }
}

/// The output color of every pixel index, with its brightness on top. Derived
/// from color RAM and three registers, so snapshots leave it out.
pub(super) struct Palette {
    cram: [u16; 64],
    /// Full color depth, the backdrop and shadow mode, as in the registers.
    mode: [u8; 3],
    colors: [u16; 256],
}

impl Default for Palette {
    fn default() -> Self {
        // No register reads like this, so the first line converts the colors.
        Self {
            cram: [0; 64],
            mode: [0xff; 3],
            colors: [0; 256],
        }
    }
}

impl Palette {
    /// Convert the colors again if anything they depend on has changed.
    fn update(&mut self, cram: &[u16; 64], mode: [u8; 3]) {
        if self.mode == mode && self.cram == *cram {
            return;
        }
        self.mode = mode;
        self.cram = *cram;
        let [full, backdrop, shadow] = mode;
        let mask = if full == 0 { 0x222 } else { 0xeee };
        let mut colors = cram.map(|color| color & mask);
        colors[0] = colors[usize::from(backdrop)];
        let banks = self.colors.as_chunks_mut::<64>().0;
        if shadow == 0 {
            banks.fill(colors.map(|color| rgb565(color, 1)));
        } else {
            banks[0] = colors.map(|color| rgb565(color, 0));
            banks[1] = colors.map(|color| rgb565(color, 1));
            banks[2..].fill(colors.map(|color| rgb565(color, 2)));
        }
    }
}

/// The plane pixel in front, or zero, and whether the sprite covers it.
#[inline]
fn front(a: u8, b: u8, s: u8) -> (u8, bool) {
    let over = (a & 15 != 0) & ((a & 64 >= b & 64) | (b & 15 == 0));
    let bg = if over { a } else { b };
    let bg = if bg & 15 == 0 { 0 } else { bg };
    (bg, (s != 0) & (s & 64 >= bg & 64))
}

#[inline]
fn merge(a: u8, b: u8, s: u8) -> u8 {
    let (bg, show) = front(a, b, s);
    (if show { s } else { bg }) & 63
}

#[inline]
fn merge_shadow(a: u8, b: u8, s: u8) -> u8 {
    let (bg, show) = front(a, b, s);
    let light = (a | b) & 64;
    if !show {
        return (bg & 63) | light;
    }
    match s & 63 {
        62 => (bg & 63) | (light + 64),
        63 => bg & 63,
        14 | 30 | 46 => s | 64,
        _ => s | light,
    }
}

#[inline(always)]
fn rgb565(color: u16, level: u8) -> u16 {
    let component = |shift: u8| {
        let v = (color >> shift) & 7;
        match level {
            0 => v,
            1 => v * 2,
            _ => v + 7,
        }
    };
    let (r, g, b) = (component(1), component(5), component(9));
    (r << 12) | ((r >> 3) << 11) | (g << 7) | ((g >> 2) << 5) | (b << 1) | (b >> 3)
}
