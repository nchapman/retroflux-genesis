//! Rotation and scaling, from GX gfx.c. See the parent module for its
//! license.
use super::{
    Io, WORD_BYTES,
    memory::{blend, word},
};
use retroflux_state::{Reader, State, Writer};

/// Fraction bits in a position on the stamp map.
const FRACTION: u32 = 11;
/// The register's busy flag, in its high byte.
const BUSY: u8 = 0x80;

pub(super) struct Gfx {
    /// How far drawing has got.
    pub at: u64,
    line_cycles: u32,
    /// Where the next line's start and step vectors are.
    trace: u32,
    map: u32,
    /// Pixel addresses.
    start: u32,
    column: u32,
}

/// Cycles for the vectors of a line with no pixels.
const LEAST: u32 = 48;

impl Default for Gfx {
    fn default() -> Self {
        Self {
            at: 0,
            line_cycles: LEAST,
            trace: 0,
            map: 0,
            start: 0,
            column: 0,
        }
    }
}

/// The size of the stamps and of the map that places them.
#[derive(Clone, Copy)]
struct Layout {
    /// Positions on the map.
    range: u32,
    stamp_shift: u32,
    map_shift: u32,
    /// Alignment of the map in memory.
    align: u32,
}

const LAYOUTS: [Layout; 4] = {
    const fn layout(range: u32, stamp_shift: u32, map_shift: u32, align: u32) -> Layout {
        Layout {
            range,
            stamp_shift: FRACTION + stamp_shift,
            map_shift,
            align,
        }
    }
    [
        layout(0x7ffff, 4, 4, 0x3fe00),
        layout(0x7ffff, 5, 3, 0x3ff80),
        layout(0x7fffff, 4, 8, 0x20000),
        layout(0x7fffff, 5, 7, 0x38000),
    ]
};

/// Undo a stamp's flip and rotation for coordinates from 0 to `mask`.
fn turn(flags: u32, mask: u32, x: u32, y: u32) -> (u32, u32) {
    let (mut x, mut y) = (x & mask, y & mask);
    if flags & 4 != 0 {
        x ^= mask;
    }
    if flags & 2 != 0 {
        x ^= mask;
        y ^= mask;
    }
    if flags & 1 != 0 {
        (x, y) = (y ^ mask, x);
    }
    (x, y)
}

impl Io {
    fn layout(&self) -> Layout {
        LAYOUTS[usize::from(self.gate.get8(0x59) >> 1) & 3]
    }

    fn width(&self) -> u32 {
        u32::from(self.gate.get(0x62)) & 0x1ff
    }

    pub(super) fn gfx_start(&mut self, trace: u16, now: u64) {
        let gate = &self.gate;
        let width = self.width();
        let offset = u32::from(gate.get8(0x61));
        // Four words of vectors, two reads a pixel and a write for each four
        // pixels touched, at three CPU cycles each.
        let accesses = 4 + 2 * width + (width + (offset & 3)).div_ceil(4);
        self.gfx = Gfx {
            at: now,
            line_cycles: 12 * accesses,
            trace: (u32::from(trace) << 2) & 0x3fff8,
            map: (u32::from(gate.get(0x5a)) << 2) & self.layout().align,
            start: ((u32::from(gate.get(0x5e)) << 3) & 0x7ffc0) + (offset & 0x3f),
            column: ((u32::from(gate.get8(0x5d) & 0x1f) + 1) << 6) - 7,
        };
        self.gate.set8(0x58, BUSY);
    }

    /// Draw the lines that would have started by now.
    pub(super) fn gfx_update(&mut self, now: u64) {
        if self.gate.get8(0x58) & BUSY == 0 {
            return;
        }
        if !self.gate.split() && self.gate.returned() {
            // The main CPU has word RAM.
            self.gfx.at = now;
            return;
        }
        if now <= self.gfx.at {
            return;
        }
        let left = self.gate.get8(0x65);
        let cycles = u64::from(self.gfx.line_cycles);
        let lines = (now - self.gfx.at).div_ceil(cycles).min(left.into());
        self.gate.set8(0x65, left - lines as u8);
        self.gfx.at += lines * cycles;
        for _ in 0..lines {
            self.gfx_line();
        }
        if lines == u64::from(left) {
            self.gate.set8(0x58, 0);
            self.release(1 << 8, self.gfx.at);
            if self.gate.enabled(1) {
                self.gate.pending |= 1 << 1;
            }
        }
    }

    fn gfx_line(&mut self) {
        let mut vector = [0; 4];
        for (i, v) in vector.iter_mut().enumerate() {
            *v = word(&self.word[..], self.gfx.trace as usize + 2 * i);
        }
        self.gfx.trace = (self.gfx.trace + 8) & (WORD_BYTES as u32 - 1);
        let [x, y, dx, dy] = vector;
        let [mut x, mut y] = [x, y].map(|v| u32::from(v) << 8);
        let [dx, dy] = [dx, dy].map(|v| i32::from(v as i16) as u32);

        let layout = self.layout();
        let control = self.gate.get8(0x59);
        let range = if control & 1 != 0 {
            layout.range
        } else {
            0xff_ffff
        };
        let priority = self.gate.get8(3);
        let mut to = self.gfx.start;
        for _ in 0..self.width() {
            x &= range;
            y &= range;
            let pixel = self.stamp_pixel(layout, control & 2 != 0, x, y);
            let cell = &mut self.word[(to >> 1) as usize & (WORD_BYTES - 1)];
            let new = if to & 1 != 0 {
                (*cell & 0xf0) | pixel
            } else {
                (pixel << 4) | (*cell & 15)
            };
            *cell = blend(priority, *cell, new);
            to += if to & 7 == 7 { self.gfx.column } else { 1 };
            x = x.wrapping_add(dx);
            y = y.wrapping_add(dy);
        }
        self.gfx.start += 8;
    }

    #[inline]
    fn stamp_pixel(&self, layout: Layout, large: bool, x: u32, y: u32) -> u8 {
        if (x | y) & !layout.range != 0 {
            return 0;
        }
        let entry = (x >> layout.stamp_shift) | ((y >> layout.stamp_shift) << layout.map_shift);
        let at = (self.gfx.map + 2 * entry) as usize & (WORD_BYTES - 1);
        let stamp = u32::from(word(&self.word[..], at));
        let number = stamp & if large { 0x7fc } else { 0x7ff };
        if number == 0 {
            return 0;
        }
        let flags = stamp >> 13;
        // Tiles go down each column of the stamp, and pixels along each row
        // of a tile.
        let tiles = if large { 3 } else { 1 };
        let (column, row) = turn(flags, tiles, x >> (FRACTION + 3), y >> (FRACTION + 3));
        let (px, py) = turn(flags, 7, x >> FRACTION, y >> FRACTION);
        let tile = row + column * (tiles + 1);
        let index = (number << 8) | (tile << 6) | (py << 3) | px;
        let pair = self.word[(index >> 1) as usize & (WORD_BYTES - 1)];
        if index & 1 != 0 { pair & 15 } else { pair >> 4 }
    }
}

impl State for Gfx {
    const SIZE: usize = u64::SIZE + 5 * u32::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.at)?;
        w.write(&self.line_cycles)?;
        w.write(&self.trace)?;
        w.write(&self.map)?;
        w.write(&self.start)?;
        w.write(&self.column)
    }
    fn decode(r: &mut Reader<'_>) -> retroflux_state::Result<Self> {
        // Any address is safe once masked, and a line always takes time.
        Ok(Self {
            at: r.read()?,
            line_cycles: r.read::<u32>()?.max(LEAST),
            trace: r.read::<u32>()? & 0x3fff8,
            map: r.read::<u32>()? & 0x3fffe,
            start: r.read::<u32>()? & 0xf_ffff,
            column: r.read::<u32>()? & 0x7ff,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::turn;

    #[test]
    fn stamps_turn_after_flipping() {
        assert_eq!(turn(0, 7, 1, 2), (1, 2));
        assert_eq!(turn(4, 7, 1, 2), (6, 2));
        assert_eq!(turn(2, 7, 1, 2), (6, 5));
        assert_eq!(turn(1, 7, 1, 2), (5, 1));
        assert_eq!(turn(7, 7, 1, 2), turn(3, 7, 6, 2));
    }
}
