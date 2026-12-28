//! Rotation and scaling, from GX gfx.c. See the parent module for its
//! license.
use super::{Io, WORD_BYTES, memory::word};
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
const fn turn(flags: u32, mask: u32, x: u32, y: u32) -> (u32, u32) {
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

/// Where a pixel of a turned stamp is in its data, by the stamp's flags, row
/// and column. Tiles go down each column of the stamp, and pixels along each
/// row of a tile.
const fn places<const N: usize>(side: u32) -> [[u16; N]; 8] {
    let mut table = [[0; N]; 8];
    let mut i = 0;
    while i < 8 * N as u32 {
        let (flags, x, y) = (i / N as u32, i % side, i % N as u32 / side);
        let (px, py) = turn(flags, 7, x, y);
        let (column, row) = turn(flags, side / 8 - 1, x / 8, y / 8);
        let tile = row + column * (side / 8);
        table[flags as usize][(y * side + x) as usize] = ((tile << 6) | (py << 3) | px) as u16;
        i += 1;
    }
    table
}
static SMALL_PLACES: [[u16; 256]; 8] = places(16);
static LARGE_PLACES: [[u16; 1024]; 8] = places(32);

/// The stamps, as one line of the picture sees them.
#[derive(Clone, Copy)]
struct Stamps {
    layout: Layout,
    map: u32,
}

/// What stays the same along a line.
struct Line {
    stamps: Stamps,
    range: u32,
    width: u32,
    to: u32,
    column: u32,
}

impl Line {
    /// `MODE` is the gate array's priority mode.
    fn draw<const LARGE: bool, const MODE: u8>(
        self,
        memory: &mut [u8; WORD_BYTES],
        [mut x, mut y]: [u32; 2],
        [dx, dy]: [u32; 2],
    ) {
        let mut to = self.to;
        for _ in 0..self.width {
            x &= self.range;
            y &= self.range;
            let pixel = self.stamps.pixel::<LARGE>(memory, x, y);
            let cell = &mut memory[(to >> 1) as usize & (WORD_BYTES - 1)];
            let shift = if to & 1 != 0 { 0 } else { 4 };
            let keep = match MODE {
                0 => false,
                1 => (*cell >> shift) & 15 != 0,
                2 => pixel == 0,
                _ => true,
            };
            if !keep {
                *cell = (*cell & (0xf0 >> shift)) | (pixel << shift);
            }
            to += if to & 7 == 7 { self.column } else { 1 };
            x = x.wrapping_add(dx);
            y = y.wrapping_add(dy);
        }
    }
}

impl Stamps {
    #[inline(always)]
    fn pixel<const LARGE: bool>(self, memory: &[u8; WORD_BYTES], x: u32, y: u32) -> u8 {
        let layout = self.layout;
        if (x | y) & !layout.range != 0 {
            return 0;
        }
        let entry = (x >> layout.stamp_shift) | ((y >> layout.stamp_shift) << layout.map_shift);
        let at = (self.map + 2 * entry) as usize & (WORD_BYTES - 1);
        let stamp = usize::from(word(memory, at));
        let number = stamp & if LARGE { 0x7fc } else { 0x7ff };
        if number == 0 {
            return 0;
        }
        let (x, y) = ((x >> FRACTION) as usize, (y >> FRACTION) as usize);
        let place = if LARGE {
            LARGE_PLACES[stamp >> 13][(y & 31) << 5 | (x & 31)]
        } else {
            SMALL_PLACES[stamp >> 13][(y & 15) << 4 | (x & 15)]
        };
        let index = (number << 8) | usize::from(place);
        let pair = memory[(index >> 1) & (WORD_BYTES - 1)];
        if index & 1 != 0 { pair & 15 } else { pair >> 4 }
    }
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

    pub(super) fn drawing(&self) -> bool {
        self.gate.get8(0x58) & BUSY != 0
    }

    /// Draw the lines that would have started by now.
    pub(super) fn gfx_update(&mut self, now: u64) {
        if !self.drawing() {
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
        let [x, y] = [x, y].map(|v| u32::from(v) << 8);
        let [dx, dy] = [dx, dy].map(|v| i32::from(v as i16) as u32);

        let layout = self.layout();
        let control = self.gate.get8(0x59);
        let range = if control & 1 != 0 {
            layout.range
        } else {
            0xff_ffff
        };
        let line = Line {
            stamps: Stamps {
                layout,
                map: self.gfx.map,
            },
            range,
            width: self.width(),
            to: self.gfx.start,
            column: self.gfx.column,
        };
        // Choosing here rather than for each pixel is faster.
        let large = control & 2 != 0;
        let mode = (self.gate.get8(3) >> 3) & 3;
        let draw = match (large, mode) {
            (false, 0) => Line::draw::<false, 0>,
            (false, 1) => Line::draw::<false, 1>,
            (false, 2) => Line::draw::<false, 2>,
            (true, 0) => Line::draw::<true, 0>,
            (true, 1) => Line::draw::<true, 1>,
            (true, 2) => Line::draw::<true, 2>,
            // Mode 3 stores nothing.
            _ => |_: Line, _: &mut _, _, _| (),
        };
        draw(line, &mut self.word, [x, y], [dx, dy]);
        self.gfx.start += 8;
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
    use super::{
        super::memory::blend, FRACTION, LARGE_PLACES, LAYOUTS, Line, SMALL_PLACES, Stamps,
        WORD_BYTES, turn,
    };

    #[test]
    fn tables_place_every_pixel_of_a_turned_stamp() {
        // Unturned, the second tile is below the first.
        assert_eq!(
            (
                SMALL_PLACES[0][1],
                SMALL_PLACES[0][16],
                SMALL_PLACES[0][8 * 16]
            ),
            (1, 8, 64)
        );
        assert_eq!(
            (LARGE_PLACES[0][8], LARGE_PLACES[0][31 * 32 + 31]),
            (4 * 64, 1023)
        );
        // Flipped both ways, the last pixel comes first.
        assert_eq!((SMALL_PLACES[2][0], LARGE_PLACES[2][0]), (255, 1023));
        for places in &LARGE_PLACES {
            let mut seen = [false; 1024];
            places.iter().for_each(|&at| seen[usize::from(at)] = true);
            assert!(seen.iter().all(|&s| s));
        }
    }

    #[test]
    fn a_line_stores_pixels_under_the_priority_mode() {
        let mut before = [0; WORD_BYTES];
        // Stamp 1 has a solid pixel next to a clear one.
        before[1] = 1;
        before[128..256].fill(0x50);
        // Both land on solid and clear pixels.
        let picture = 0x100..0x104;
        before[picture.clone()].copy_from_slice(&[0x00, 0x33, 0x30, 0x03]);
        for mode in 0..4 {
            let line = Line {
                stamps: Stamps {
                    layout: LAYOUTS[0],
                    map: 0,
                },
                range: LAYOUTS[0].range,
                width: 8,
                to: 2 * picture.start as u32,
                column: 1,
            };
            let draw = [
                Line::draw::<false, 0>,
                Line::draw::<false, 1>,
                Line::draw::<false, 2>,
                Line::draw::<false, 3>,
            ][usize::from(mode)];
            let mut memory = before;
            draw(line, &mut memory, [0, 0], [1 << FRACTION, 0]);
            for at in picture.clone() {
                assert_eq!(memory[at], blend(mode << 3, before[at], 0x50), "{mode}");
            }
        }
    }

    #[test]
    fn stamps_turn_after_flipping() {
        assert_eq!(turn(0, 7, 1, 2), (1, 2));
        assert_eq!(turn(4, 7, 1, 2), (6, 2));
        assert_eq!(turn(2, 7, 1, 2), (6, 5));
        assert_eq!(turn(1, 7, 1, 2), (5, 1));
        assert_eq!(turn(7, 7, 1, 2), turn(3, 7, 6, 2));
    }
}
