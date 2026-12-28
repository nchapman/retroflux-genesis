//! What sets a Genesis apart when the Power Base Converter runs a Master System
//! cartridge on it. Its video chip still draws Mode 4, but none of the modes
//! before it. Mode 5 isn't supported here. See the GX notices in mode4.rs.
use super::*;

/// The status bits that only this chip has.
const BLANK: u8 = 0x08;
const HBLANK: u8 = 0x04;

impl Vdp {
    pub(super) fn converter(&self) -> bool {
        self.model == Model::Converter
    }

    /// Write to a port. A line that starts during the instruction starts after
    /// the write, except that it still has the old horizontal scroll.
    pub(crate) fn write_converter(&mut self, at: u64, control: bool, value: u8) {
        let scroll = control && self.pending && value & 0xdf == 0x88;
        if !self.crosses(at) || scroll {
            self.advance(at);
        } else {
            self.advance(self.line_end - 1);
        }
        if control {
            self.write_control(value);
        } else {
            self.write_data(value);
        }
        if self.now < at {
            self.advance(at);
        }
    }

    pub(super) fn converter_status(&self) -> u8 {
        // The flag follows lines, not the interrupt. An instruction that spans
        // a boundary still sees the line it started on.
        let line = i32::from(self.line()) - i32::from(self.crossed_line);
        let blank = i32::from(self.height)..i32::from(self.timing.lines()) - 1;
        let mut value = u8::from(self.timing.is_pal());
        if self.reg[1] & 0x40 == 0 || blank.contains(&line) {
            value |= BLANK;
        }
        if self.now % LINE < 588 {
            value |= HBLANK;
        }
        value
    }

    /// Switch the display during a line, which changes only the rest of it.
    pub(super) fn switch_display(&mut self, y: u16, offset: u64) {
        let pixel = (offset as usize - 860) / 10 + 16;
        if pixel >= self.row.len() {
            return;
        }
        if self.reg[1] & 0x40 != 0 {
            self.render(y);
            self.row[..pixel].fill(render::BACKDROP);
        } else {
            self.row[pixel..].fill(render::BACKDROP);
        }
        self.remap(y);
    }
}
