//! The line that the VDP draws, and what GX's line buffer keeps beside it (see
//! linebuf in vdp_render.c and the notice for this directory's parent module).
use retroflux_state::{Reader, Result, State, Writer};

/// How far a sprite reaches past either edge.
const REACH: usize = 32;
/// The first columns on screen and past its narrow and wide right edges, from
/// the left end of the buffer.
const EDGES: [usize; 3] = [0, REACH + 256, REACH + 320];

/// Which pixels past the edges hold part of a sprite. Only a background plane
/// that is scrolled over them clears them, so sprites collide with those that
/// were there on earlier lines. The last pixels of a wide line are past the
/// edge of a narrow one.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) struct Margins([u32; 3]);

impl Margins {
    /// Add a sprite's pixel, at its own coordinate. Returns whether another was
    /// there.
    pub(super) fn mark(&mut self, x: usize, width: usize) -> bool {
        let at = x - (128 - REACH);
        let side = if at < REACH {
            0
        } else if width == 256 {
            1
        } else {
            2
        };
        let bit = 1 << (at - EDGES[side]);
        let taken = self.0[side] & bit != 0;
        self.0[side] |= bit;
        taken
    }

    /// Draw plane B, which reaches past both edges when a pair of tiles is
    /// partly scrolled in.
    pub(super) fn draw_plane(&mut self, scroll: u16, width: u16) {
        let fine = u32::from(scroll & 15);
        if fine != 0 {
            self.0[0] &= u32::MAX >> (16 - fine);
            self.0[if width == 256 { 1 } else { 2 }] &= u32::MAX << fine;
        }
    }

    /// Keep the end of a wide line for narrow ones, given its sprite pixels.
    pub(super) fn widen(&mut self, sprite: impl Fn(usize) -> bool) {
        self.0[1] = (0..REACH).fold(0, |bits, i| bits | u32::from(sprite(256 + i)) << i);
    }
}

/// Pixels in GX's format: a color, and either a priority or a brightness.
pub(super) struct Line {
    pub(super) pixels: [u8; 320],
    pub(super) margins: Margins,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            pixels: [0; 320],
            margins: Margins::default(),
        }
    }
}

const MARGIN_BYTES: usize = <[u32; 3]>::SIZE;
/// Follows the margins in a snapshot. No line of pixels ends like this.
const FILLER: [u8; 320 - MARGIN_BYTES] = [0xff; 320 - MARGIN_BYTES];

/// Snapshots are made between frames, when nothing uses the pixels again. So
/// the margins take their place if they have anything in them, and the layout
/// is otherwise the same as in older versions.
impl State for Line {
    const SIZE: usize = 320;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        if self.margins == Margins::default() {
            return w.bytes(&self.pixels);
        }
        w.write(&self.margins.0)?;
        w.bytes(&FILLER)
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let bytes = r.bytes(Self::SIZE)?;
        let mut line = Self::default();
        if bytes[MARGIN_BYTES..] == FILLER {
            line.margins = Margins(Reader::new(&bytes[..MARGIN_BYTES]).read()?);
        } else {
            line.pixels.copy_from_slice(bytes);
        }
        Ok(line)
    }
}
