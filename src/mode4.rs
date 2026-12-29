//! NTSC SG-1000, Master System and Game Gear video. Ported from Genesis Plus GX
//! 51348f65738b0c75f4b8b4488fbc67645e3769af, core/{vdp_ctrl.c,vdp_render.c,system.c,hvc.h}.

/***************************************************************************************
 *  Genesis Plus
 *  Video Display Processor (68k & Z80 CPU interface)
 *
 *  Support for SG-1000 (TMS99xx & 315-5066), Master System (315-5124 & 315-5246), Game Gear & Mega Drive VDP
 *
 *  Copyright (C) 1998-2003  Charles Mac Donald (original code)
 *  Copyright (C) 2007-2026  Eke-Eke (Genesis Plus GX)
 *  Copyright (C) 2007-2025  Eke-Eke (Genesis Plus GX)
 *  Copyright (C) 1998, 1999, 2000, 2001, 2002, 2003  Charles Mac Donald
 *  Copyright (C) 2007-2013  Eke-Eke (Genesis Plus GX)
 *  Copyright (C) 2022  AlexKiri (enhanced vscroll mode rendering function)
 *
 *  Redistribution and use of this code or any derivative works are permitted
 *  provided that the following conditions are met:
 *
 *   - Redistributions may not be sold, nor may they be used in a commercial
 *     product or activity.
 *
 *   - Redistributions that are modified from the original source must include the
 *     complete source code, including the source code for all components used by a
 *     binary built from the modified sources. However, as a special exception, the
 *     source code distributed need not include anything that is normally distributed
 *     (in either source or binary form) with the major components (compiler, kernel,
 *     and so on) of the operating system on which the executable runs, unless that
 *     component itself accompanies the executable.
 *
 *   - Redistributions must reproduce the above copyright notice, this list of
 *     conditions and the following disclaimer in the documentation and/or other
 *     materials provided with the distribution.
 *
 *  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
 *  AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
 *  IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
 *  ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR CONTRIBUTORS BE
 *  LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
 *  CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
 *  SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
 *  INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
 *  CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
 *  ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
 *  POSSIBILITY OF SUCH DAMAGE.
 *
 ****************************************************************************************/

mod converter;
mod render;
mod state;
#[cfg(test)]
mod tests;
mod tms;

use crate::model::Model;
use crate::timing::{LINE, Timing};

const VRAM: usize = 0x4000;
const SCREEN: usize = 256 * 192;
/// Pixels below the usual picture, which only some models show.
pub(crate) const TALL_ROWS: usize = 256 * 48;

/// Status bits that a read clears: the frame interrupt, too many sprites on
/// a line, and overlapping sprites.
const FLAGS: u8 = 0xe0;

pub(crate) struct Vdp {
    model: Model,
    /// Not in snapshots. See `Timing`.
    pub(crate) timing: Timing,
    /// The picture shows through closed shutter glasses, so keep the last one.
    pub(crate) hold: bool,
    now: u64,
    /// Where the scanline that `now` is on ends. Follows `now`.
    line_end: u64,
    height: u16,
    pub(crate) output_rows: u16,
    reg: [u8; 11],
    addr: u16,
    code: u8,
    pending: bool,
    buffer: u8,
    // The first byte of an SG-1000 command or a Game Gear color.
    low: u8,
    vram: Box<[u8; VRAM]>,
    palette: [u16; 32],
    status: u8,
    hint: bool,
    hint_at: u64,
    delayed_hint: bool,
    hint_irq: bool,
    remaining: u8,
    vscroll: u8,
    hscroll: u8,
    crossed_line: bool,
    crossed_hint: bool,
    previous_vscroll: u8,
    overflow: bool,
    collision: u16,
    // Two banks let a display change in HBlank redraw the current line
    // without losing the attributes fetched on the preceding line.
    sprites: [[[u8; 3]; 8]; 2],
    counts: [u8; 2],
    row: [u8; 256],
    screen: Box<[u16]>,
}

impl Vdp {
    pub(crate) fn new(model: Model) -> Self {
        let mut reg = [255; 11];
        reg[7..10].fill(0);
        match model {
            // The boot ROM's settings, since no boot ROM runs.
            Model::Sms | Model::SmsTwo => reg[..2].copy_from_slice(&[0x36, 0x80]),
            Model::Gear | Model::GearSms => reg[..2].fill(0),
            Model::Converter => reg[..10].fill(0),
            Model::MarkThree | Model::Sg | Model::SgTwo | Model::SgExpanded => reg[..10].fill(0),
        }
        Self {
            model,
            timing: Timing::default(),
            hold: false,
            now: 0,
            line_end: LINE,
            height: 192,
            output_rows: 192,
            reg,
            addr: 0,
            code: 0,
            pending: false,
            buffer: 0,
            low: 0,
            vram: Box::new([0; VRAM]),
            palette: [0; 32],
            status: 0,
            hint: false,
            hint_at: 0,
            delayed_hint: false,
            hint_irq: false,
            remaining: 255,
            vscroll: 0,
            hscroll: 0,
            crossed_line: false,
            crossed_hint: false,
            previous_vscroll: 0,
            overflow: false,
            collision: 0,
            sprites: [[[0; 3]; 8]; 2],
            counts: [0; 2],
            row: [0; 256],
            screen: vec![0; SCREEN + TALL_ROWS].into_boxed_slice(),
        }
    }

    pub(crate) fn time(&self) -> u64 {
        self.now
    }
    fn set_time(&mut self, now: u64) {
        self.now = now;
        self.line_end = now - now % LINE + LINE;
    }
    // A soft reset replaces the Z80 cycle carry from the last instruction.
    // Keep the line events already dispatched, but resume at the frame origin.
    pub(crate) fn discard_overshoot(&mut self, deadline: u64) {
        self.set_time(deadline);
        self.hint_at = self.hint_at.min(deadline);
    }

    pub(crate) fn pixels(&self) -> &[u16] {
        if self.model.is_gear() {
            &self.screen[..160 * 144]
        } else {
            &self.screen[..256 * self.output_height()]
        }
    }

    pub(crate) fn height(&self) -> usize {
        usize::from(self.height)
    }

    /// Height of the last picture. The next one's is settled before it is shown.
    pub(crate) fn output_height(&self) -> usize {
        usize::from(self.output_rows)
    }

    pub(crate) fn tall_rows(&self) -> &[u16] {
        &self.screen[SCREEN..]
    }

    pub(crate) fn tall_rows_mut(&mut self) -> &mut [u16] {
        &mut self.screen[SCREEN..]
    }

    pub(crate) fn model(&self) -> Model {
        self.model
    }

    fn mode_height(&self) -> u16 {
        // GX vdp_sms_ctrl_w gates extended modes on VDP revisions
        // newer than the original Master System.
        if !(self.model.handheld() || self.model.tall()) {
            return 192;
        }
        match (self.reg[0] & 6) | (self.reg[1] & 0x18) {
            0x0e => 240,
            0x16 => 224,
            _ => 192,
        }
    }

    fn line(&self) -> u16 {
        self.timing.line(self.now / LINE + u64::from(self.height))
    }

    /// Whether a scanline starts between the last access and this one.
    pub(crate) fn crosses(&self, at: u64) -> bool {
        at >= self.line_end
    }

    #[inline]
    pub(crate) fn advance(&mut self, at: u64) {
        count!(video_sync);
        debug_assert!(at >= self.now);
        // Almost every access begins and ends inside a line.
        if at < self.line_end && self.now + LINE != self.line_end {
            self.delayed_hint = false;
            self.crossed_line = false;
            self.crossed_hint = false;
            self.now = at;
        } else {
            self.advance_line(at);
        }
    }

    #[inline(never)]
    fn advance_line(&mut self, at: u64) {
        // The bus advances at instruction start and again at I/O completion.
        // Only a transfer spanning the boundary can precede GX's line loop.
        self.delayed_hint = (self.crossed_hint || self.hint && self.now == self.hint_at)
            && self.now + LINE == self.line_end
            && self.reg[0] & 0x10 != 0;
        self.crossed_line = self.crosses(at);
        self.crossed_hint = false;
        while self.crosses(at) {
            self.now = self.line_end;
            self.line_end += LINE;
            self.start_line();
        }
        self.now = at;
    }

    fn start_line(&mut self) {
        // system_frame_sms begins with the first line after active display.
        let phase = self.timing.line(self.now / LINE);
        if phase == 0 {
            self.height = self.mode_height();
        } else if phase == 1 {
            self.status |= 0x80;
        }
        let y = self.line();
        self.crossed_hint = y <= self.height && self.remaining == 0;
        if y == self.timing.lines() - 1 {
            self.remaining = self.reg[10];
            if self.reg[1] & 0x40 != 0 || !self.converter() {
                self.parse_sprites(-1);
            }
        } else if y <= self.height {
            if y < self.height {
                if y == 0 {
                    self.output_rows = self.height;
                    self.previous_vscroll = self.vscroll;
                    self.vscroll = self.reg[9];
                }
                if !self.hold {
                    self.render(y);
                }
            }
            if self.remaining == 0 {
                if !self.hint {
                    self.hint_at = self.now;
                    self.hint = true;
                    self.hint_irq |= self.reg[0] & 0x10 != 0;
                }
                self.remaining = self.reg[10];
            } else if y < self.height {
                self.remaining -= 1;
            }
        }
        self.hscroll = self.reg[8];
    }

    pub(crate) fn irq(&self) -> bool {
        // A Z80 instruction ending exactly at HINT has already sampled IRQ.
        (self.hint_irq && self.now > self.hint_at)
            || (self.status & 0x80 != 0 && self.reg[1] & 0x20 != 0)
    }

    /// Whether no interrupt can arrive in this line, unless a program touches
    /// the chip.
    pub(crate) fn quiet(&self) -> bool {
        !self.hint_irq && !self.irq()
    }

    /// When the next interrupt can arrive, if it is quiet now and no program
    /// touches the chip.
    pub(crate) fn quiet_until(&self) -> u64 {
        if self.reg[0] & 0x10 != 0 {
            return self.line_end;
        }
        // The picture's end is noticed at the start of the second line.
        let (line, lines) = (self.now / LINE, u64::from(self.timing.lines()));
        let ahead = lines - (u64::from(self.timing.line(line)) + lines - 1) % lines;
        (line + ahead) * LINE
    }

    /// Whether reading the status would change nothing, and give the same for
    /// the rest of the line. The converter's also shows where the beam is.
    pub(crate) fn idle(&self) -> bool {
        self.status & FLAGS == 0
            && !self.converter()
            && !(self.pending || self.hint || self.hint_irq)
            && !(self.crossed_line || self.crossed_hint || self.delayed_hint)
    }

    pub(crate) fn line_end(&self) -> u64 {
        self.line_end
    }

    /// Counter and line under the beam. An instruction that spans a line
    /// boundary still sees the line it started on.
    pub(crate) fn beam(&self) -> [i32; 2] {
        let line = i32::from(self.line()) - i32::from(self.crossed_line);
        // Only the latch for TH is late on the converter.
        [i32::from(self.h_count(0)), line]
    }

    pub(crate) fn v_counter(&self) -> u8 {
        let mut line = self.line();
        // The converter's reads sample a cycle before the end.
        if self.converter() && self.crossed_line && self.now % LINE < 15 {
            line = line.checked_sub(1).unwrap_or(self.timing.lines() - 1);
        }
        self.timing.count(line, self.mode_height()) as u8
    }

    // Live value for the I/O bus to latch on a rising TH edge. The SMS
    // scanline origin is 530 master clocks into GX's H32 counter table.
    pub(crate) fn h_counter(&self) -> u8 {
        self.h_count(if self.converter() { 30 } else { 0 })
    }

    fn h_count(&self, offset: u64) -> u8 {
        let half_dot = ((self.now % LINE + 530 + offset) % LINE / 20) as u8;
        if half_dot < 15 {
            0x85 + half_dot
        } else {
            half_dot.wrapping_sub(38)
        }
    }

    // GX renders early for status reads and VRAM writes, before system_frame_sms
    // latches vertical scroll. Recompose the pixels, not the sprite pipeline.
    fn early_render(&mut self) {
        if self.crossed_line
            && !self.hold
            && self.line() == 0
            && self.previous_vscroll != self.vscroll
        {
            self.compose(0, self.previous_vscroll);
            self.remap(0);
        }
    }

    pub(crate) fn read_status(&mut self) -> u8 {
        self.early_render();
        let mut value = self.status;
        self.pending = false;
        // An IN spanning the boundary acknowledges the old request before
        // the new line counter is clocked, even if both lines fire HINT.
        self.hint = self.crossed_hint;
        // One that begins on it runs before the request, so doesn't clear it.
        self.hint_irq = self.delayed_hint || self.hint && self.reg[0] & 0x10 != 0;
        if self.hint {
            self.hint_at = self.now - self.now % LINE;
        }
        self.crossed_hint = false;
        // The older modes keep a sprite's number below the flags.
        self.status &= !FLAGS;
        if self.converter() {
            value |= self.converter_status();
        } else if self.reg[0] & 4 != 0 {
            value |= 0x1f;
        }
        if value & 0x20 != 0 && self.line() == self.collision >> 8 {
            let hc = self.h_count(15);
            let ahead = if self.converter() {
                self.now % LINE < 105
            } else {
                hc < self.collision as u8 || hc > 0xf3
            };
            if ahead {
                self.status |= 0x20;
                value &= !0x20;
            }
        }
        value
    }

    pub(crate) fn read_data(&mut self) -> u8 {
        self.pending = false;
        let value = self.buffer;
        self.buffer = self.vram[usize::from(self.addr)];
        self.addr = (self.addr + 1) & 0x3fff;
        value
    }

    pub(crate) fn write_data(&mut self, value: u8) {
        count!(data);
        self.pending = false;
        if self.model.is_sg() {
            self.vram[usize::from(self.addr)] = value;
            self.addr = (self.addr + 1) & 0x3fff;
            return;
        }
        if !self.converter() {
            self.buffer = value;
        }
        let index = usize::from(self.addr);
        if self.code != 3 && !(self.converter() && self.code == 2) {
            self.early_render();
            self.vram[index] = value;
        } else if !self.model.is_gear() {
            self.palette[index & 31] = rgb565(
                u16::from(value & 3) * 5,
                u16::from((value >> 2) & 3) * 5,
                u16::from((value >> 4) & 3) * 5,
            );
        } else if index & 1 == 0 {
            self.low = value;
        } else {
            self.buffer = self.low;
            self.palette[(index >> 1) & 31] = rgb565(
                u16::from(self.low & 15),
                u16::from(self.low >> 4),
                u16::from(value & 15),
            );
        }
        // CRAM transfers, unlike VRAM writes, complete before the line renders.
        if self.code == 3 && self.crossed_line && !self.hold && self.line() < self.height {
            self.remap(self.line());
        }
        self.addr = (self.addr + 1) & 0x3fff;
    }

    pub(crate) fn write_control(&mut self, value: u8) {
        count!(control);
        self.pending = !self.pending;
        if self.model.is_sg() {
            self.write_tms_control(value);
            return;
        }
        let converter = self.converter();
        if self.pending {
            if converter {
                self.low = value;
            } else {
                self.addr = (self.addr & 0x3f00) | u16::from(value);
            }
            return;
        }
        let (low, registers) = if converter {
            (self.low, 31)
        } else {
            (self.addr as u8, 15)
        };
        self.addr = u16::from_le_bytes([low, value & 0x3f]);
        self.code = value >> 6;
        match self.code {
            0 => {
                self.read_data();
            }
            2 => self.write_register(usize::from(value & registers), low),
            _ => (),
        }
    }

    fn write_register(&mut self, index: usize, value: u8) {
        if index >= self.reg.len() {
            return;
        }
        let value = if index == 1 { value & !4 } else { value };
        let changed = self.reg[index] ^ value;
        self.reg[index] = value;
        if index == 1 && changed & 0x80 != 0 && self.model == Model::Sg {
            self.rewire_memory(value & 0x80 != 0);
        }
        // system_frame_sms runs the boundary instruction before asserting IRQ.
        if index == 0 && changed & 0x10 != 0 && self.hint {
            self.hint_irq = self.delayed_hint || value & 0x10 != 0;
        }
        let offset = self.now % LINE;
        if index == 10
            && (self.crossed_hint || (self.crossed_line && self.line() == self.timing.lines() - 1))
        {
            self.remaining = value;
        }
        if index == 8 && (offset + 15 < LINE || self.converter()) {
            self.hscroll = value;
        }
        let y = self.line();
        if y >= self.height {
            // The search for the first line's sprites has just begun.
            let searching = y == self.timing.lines() - 1 && self.crossed_line;
            if searching && matches!(index, 1 | 5) && !self.converter() {
                self.parse_sprites(-1);
            }
            return;
        }
        if offset > 860 {
            if index == 1 && changed & 0x40 != 0 && self.converter() {
                self.switch_display(y, offset);
            }
            return;
        }
        let enabled = self.reg[1] & 0x40 != 0;
        // An instruction that spans the line's start finishes before GX draws
        // it. Anything else that these change waits for the next line.
        let redraws = match index {
            0 => changed & 0xee != 0,
            1 => changed & 0x1b != 0,
            6 => changed != 0,
            7 => changed != 0 && self.tms(),
            9 => changed != 0 && y == 0,
            _ => false,
        } && self.crossed_line;
        if index == 9 && redraws {
            self.vscroll = value;
        }
        match index {
            1 if changed & 0x40 != 0 => self.render(y),
            0 | 1 | 6 | 7 | 9 if redraws && enabled && !self.hold => self.render(y),
            2..=4 if enabled => self.render(y),
            5 if enabled => self.parse_sprites(y as i16),
            7 if changed & 0x3f != 0 => self.remap(y),
            _ => (),
        }
    }
}

fn rgb565(r: u16, g: u16, b: u16) -> u16 {
    (r << 12) | ((r >> 3) << 11) | (g << 7) | ((g >> 2) << 5) | (b << 1) | (b >> 3)
}
