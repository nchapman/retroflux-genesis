/***************************************************************************************
 *  Genesis Plus
 *  VDP (vdp_ctrl.c, vdp_render.c, system.c, hvc.h)
 *  Copyright (C) 1998, 1999, 2000, 2001, 2002, 2003  Charles Mac Donald
 *  Copyright (C) 2007-2013  Eke-Eke (Genesis Plus GX)
 *  Copyright (C) 2007-2025  Eke-Eke (Genesis Plus GX)
 *  Copyright (C) 2022  AlexKiri (enhanced vscroll mode rendering function)
 *
 *  Copyright (C) 1998-2003  Charles Mac Donald (original code)
 *  Copyright (C) 2007-2026  Eke-Eke (Genesis Plus GX)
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

// Genesis, no BIOS. Port of Genesis Plus GX 51348f65738b0c75f4b8b4488fbc67645e3769af.
// The notice above also covers the submodules.
mod dma;
mod line;
mod render;
#[cfg(test)]
mod tests;
mod vram;

use crate::timing::{LONGEST_FRAME, Timing};
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

pub(crate) use crate::timing::LINE;

// Sprite collision and overflow, returned and cleared by a status read.
const STATUS: u16 = 0x60;
// How the level the 68000 sees differs from the live one (see `irq`).
const LAG: u16 = 0x600;
// A light gun froze the HV counter for this line without the latch enabled.
const SPOT: u16 = 0x80;
// The width changed on this line, after GX fixed the time of its VINT.
const RESIZED: u16 = 0x100;
// An instruction's own access passed the VINT time; `advance` delivers it.
// Always clear between timeslices, so never in a snapshot.
const DUE: u16 = 0x800;
const H32: &[u64] = &[
    230, 510, 810, 970, 1130, 1450, 1610, 1770, 2090, 2250, 2410, 2730, 2890, 3050, 3350, 3370,
];
const H40: &[u64] = &[
    352, 820, 948, 1076, 1332, 1460, 1588, 1844, 1972, 2100, 2356, 2484, 2612, 2868, 2996, 3124,
    3364, 3380,
];

// Heap allocation on both reset and restore: never materialize a frame on the stack.
struct Words<const N: usize>(Box<[u16; N]>);
impl<const N: usize> Default for Words<N> {
    fn default() -> Self {
        Self(crate::boxed())
    }
}
impl<const N: usize> State for Words<N> {
    const SIZE: usize = 2 * N;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        // A word at a time, these would take most of the time to save a state.
        for words in self.0.chunks(256) {
            let mut bytes = [0; 512];
            for (to, word) in bytes.as_chunks_mut().0.iter_mut().zip(words) {
                *to = word.to_le_bytes();
            }
            w.bytes(&bytes[..2 * words.len()])?;
        }
        Ok(())
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let mut words = Self::default();
        let bytes = r.bytes(2 * N)?.as_chunks().0;
        for (word, &from) in words.0.iter_mut().zip(bytes) {
            *word = u16::from_le_bytes(from);
        }
        Ok(words)
    }
}

// Keep reset values and the fixed snapshot layout together.
macro_rules! device {
    ($($field:ident: $ty:ty = $init:expr,)+) => {
        pub(crate) struct Vdp {
            /// Not in snapshots. See `Timing`.
            pub(crate) timing: Timing,
            palette: render::Palette,
            sprite_list: render::SpriteList,
            $($field: $ty,)+
        }
        impl Default for Vdp {
            fn default() -> Self { Self {
                timing: Timing::default(),
                palette: Default::default(),
 sprite_list: Default::default(),
                $($field: $init,)+
            } }
        }
        impl State for Vdp {
            const SIZE: usize = 0 $(+ <$ty>::SIZE)+;
            fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
                $(w.write(&self.$field)?;)+
                Ok(())
            }
            fn decode(r: &mut Reader<'_>) -> Result<Self> {
                let vdp = Self {
                    timing: Timing::default(),
                    palette: Default::default(),
 sprite_list: Default::default(),
                    $($field: r.read()?,)+
                };
                if !vdp.valid() {
                    return Err(Error::new(r.position(), Kind::Invariant("invalid Mode 5 state")));
                }
                Ok(vdp)
            }
        }
    };
}

device! {
    reg: [u8; 32] = { let mut reg = [0; 32]; reg[10] = 255; reg },
    vram: vram::Vram = vram::Vram::default(),
    sat: [u16; 512] = [0; 512],
    cram: [u16; 64] = [0; 64],
    vsram: [u16; 64] = [0; 64],
    addr: u16 = 0,
    latch: u16 = 0,
    code: u8 = 0,
    pending: bool = false,
    fifo: [u16; 4] = [0; 4],
    slot: u8 = 0,
    drained: [u64; 4] = [0; 4],
    stalls: u64 = 0,
    dma_bank: u8 = 0,
    dma_source: u16 = 0,
    held_control: u16 = 0,
    held: bool = false,
    dma_left: u32 = 0,
    dma_end: u64 = 0,
    fill_pending: bool = false,
    dma_input: Words<65536> = Words::default(),
    supplied: u32 = 0,
    consumed: u32 = 0,
    now: u64 = 0,
    rows: u16 = 192,
    cols: u16 = 256,
    output_rows: u16 = 192,
    output_cols: u16 = 256,
    interlace: u8 = 0,
    odd: bool = false,
    frozen: u16 = 0,
    h_counter: u8 = 255,
    hint: bool = false,
    vint: bool = false,
    flags: u16 = 0,
    sprites: [[[u16; 4]; 20]; 2] = [[[0; 4]; 20]; 2],
    sprite_count: [u8; 2] = [0; 2],
    pixel_limit: bool = false,
    indices: line::Line = line::Line::default(),
    image: Words<{ 320 * 240 }> = Words::default(),
}

impl Vdp {
    fn valid(&self) -> bool {
        matches!(self.rows, 192 | 224 | 240)
            && matches!(self.output_rows, 192 | 224 | 240)
            && matches!(self.cols, 256 | 320)
            && matches!(self.output_cols, 256 | 320)
            && self.slot < 4
            && self.code < 64
            && self.latch & 0x3fff == 0
            && matches!(self.interlace, 0 | 2 | 4 | 6)
            && self.flags & !(STATUS | LAG | SPOT | RESIZED) == 0
            && self.stalls <= LONGEST_FRAME * 32
            && self.dma_end <= self.now.saturating_add(LONGEST_FRAME * 32)
            && self.sprite_count.iter().all(|&n| n <= 20)
            && self.consumed <= self.supplied
            && self.dma_left <= 65536
            && self.consumed <= 65536 - self.dma_left
            && self.supplied <= self.dma_left + self.consumed
            && self.now <= u64::MAX - LONGEST_FRAME * 64
            && self.drained.iter().all(|&t| t <= self.now + LINE * 2)
    }
    /// Between machine frames, an unfinished bus DMA has all its words and
    /// holds the 68000 until a later time; anything else could never finish.
    pub(crate) fn dma_can_finish(&self) -> bool {
        self.dma_left == 0
            || self.dma_bank & 128 != 0
            || (self.supplied == self.dma_left + self.consumed && self.dma_end > self.now)
    }
    pub(crate) fn time(&self) -> u64 {
        self.now
    }
    pub(crate) fn width(&self) -> usize {
        self.output_cols.into()
    }
    pub(crate) fn height(&self) -> usize {
        self.output_rows.into()
    }
    pub(crate) fn pixels(&self) -> &[u16] {
        &self.image.0[..self.width() * self.height()]
    }
    #[cfg(test)]
    pub(crate) fn stall(&mut self) -> u64 {
        self.resume_after(self.now) - self.now
    }
    /// The 68000 clock once its instruction and any VDP waits are over. GX
    /// sets m68k.cycles again on each following DMA batch, so only a transfer
    /// that ends in its first batch adds the instruction's trailing cycles.
    /// The replacement can precede `instruction_end`.
    pub(crate) fn resume_after(&mut self, instruction_end: u64) -> u64 {
        let wait = std::mem::take(&mut self.stalls);
        if self.dma_left != 0 && self.dma_bank & 128 == 0 {
            self.dma_end
        } else {
            instruction_end + wait
        }
    }
    // Preserve the end of the actual bus transfer, not the 68000's next
    // dispatch (which can include the tail of the triggering instruction).
    #[inline]
    pub(crate) fn external_word(&mut self, at: u64, value: u16) {
        if self.queue_word(value) {
            self.end_supply(at);
        }
    }
    fn end_supply(&mut self, at: u64) {
        let before = self.stalls;
        self.supplied_all(at.saturating_sub(self.now));
        if self.stalls != before {
            self.dma_end = at.max(self.now) + (self.stalls - before);
        }
    }

    pub(crate) fn external_dma_until(&self, end: u64) -> bool {
        self.dma_bank & 128 == 0 && self.dma_left != 0 && self.dma_end == end
    }

    // GX memz80.c compares against the current DMA batch. If the transfer
    // continues, vdp_dma_update replaces the waiting CPU's clock on each
    // following batch, including the last, dropping trailing wait states.
    pub(crate) fn z80_dma_wait(&self, at: u64) -> (u64, bool) {
        if self.dma_bank & 128 != 0 || at >= self.dma_end {
            return (0, false);
        }
        if self.dma_left == 0 {
            return (self.dma_end - at, false);
        }
        let end = if self.blank() {
            self.frame_start() + u64::from(self.last_line() - self.rows) * LINE
        } else {
            self.now - self.now % LINE + LINE
        };
        (end.saturating_sub(at), at < end)
    }

    pub(crate) fn vint_delay(&self) -> u64 {
        if self.wide() != (self.flags & RESIZED != 0) {
            788
        } else {
            770
        }
    }
    fn wide(&self) -> bool {
        self.reg[12] & 1 != 0
    }
    /// The width register 12 asks for. `cols` only follows between frames.
    fn mode_width(&self) -> u16 {
        if self.wide() { 320 } else { 256 }
    }
    fn enabled(&self) -> bool {
        self.reg[1] & 0x40 != 0
    }
    fn mode5(&self) -> bool {
        self.reg[1] & 4 != 0
    }
    fn next_height(&self) -> u16 {
        match self.reg[1] & 12 {
            4 => 224,
            12 => 240,
            _ => 192,
        }
    }
    fn line(&self) -> u16 {
        self.timing.line(self.now / LINE + u64::from(self.rows))
    }
    /// The line before the picture, which GX runs apart from the blank ones.
    fn last_line(&self) -> u16 {
        self.timing.lines() - 1
    }
    fn blank(&self) -> bool {
        (self.rows..self.last_line()).contains(&self.line())
    }
    fn early(&self) -> bool {
        self.line() < self.rows && self.now % LINE <= 860
    }

    /// `advance` within a line that has no VINT ahead, which only has to
    /// move the clock.
    #[inline]
    pub(crate) fn advance_quietly(&mut self, at: u64) {
        count!(video_sync);
        debug_assert!(self.flags & DUE == 0 && at / LINE <= self.now / LINE);
        self.now = self.now.max(at);
    }

    pub(crate) fn advance(&mut self, at: u64) {
        count!(video_sync);
        if self.flags & DUE != 0 {
            self.flags &= !DUE;
            self.raise_vint();
        }
        while self.now < at {
            let phase = self.timing.phase(self.now);
            let vint = self.vint_delay();
            // On reset GX already has v_counter == viewport.h; no first VINT.
            if self.now >= self.timing.frame() && phase < vint && at - self.now >= vint - phase {
                self.raise_vint();
            }
            let left = LINE - self.now % LINE;
            if at - self.now < left {
                self.now = at;
                break;
            }
            self.now += left;
            self.flags &= !RESIZED;
            self.start_line();
        }
    }

    /// Go back within the scanline with a CPU that slept further than it
    /// should have, but not past an interrupt that was raised.
    pub(crate) fn rewind(&mut self, at: u64) {
        let line = self.now - self.now % LINE;
        let vint = self.frame_start() + self.vint_delay();
        let floor = if vint <= self.now {
            line.max(vint)
        } else {
            line
        };
        self.now = self.now.min(at.max(floor));
    }
    /// Move to a bus access later on this line. GX delivers a VINT only
    /// between instructions, so one crossed here waits for `advance`.
    pub(crate) fn advance_access(&mut self, at: u64) {
        if at <= self.now {
            return;
        }
        let vint = self.vint_delay();
        if self.now >= self.timing.frame()
            && self.timing.phase(self.now) < vint
            && self.timing.phase(at) >= vint
        {
            self.flags |= DUE;
        }
        self.now = at;
    }

    fn raise_vint(&mut self) {
        let level = self.irq();
        self.vint = true;
        self.request(if self.reg[1] & 32 != 0 { 6 } else { level });
    }

    fn start_line(&mut self) {
        if self.timing.phase(self.now) == 0 {
            // Expose the completed frame, not next frame's pending geometry.
            self.output_cols = self.cols;
            self.output_rows = self.rows;
            self.cols = self.mode_width();
            self.rows = self.next_height();
            let mode = self.reg[12] & 6;
            self.odd = mode & 2 != 0 && self.interlace & 2 != 0 && !self.odd;
            self.interlace = mode;
            self.drained = [0; 4];
            // GX clears dma_endCycles each frame but not m68k.cycles. A late
            // DMA that finished past its last line stops holding the Z80 here.
            if self.dma_bank & 128 != 0 || self.dma_left == 0 {
                self.dma_end = 0;
            }
            if self.h_counter == 0 {
                self.raise_hint();
            }
        }
        let y = self.line();
        if y > self.rows && y < self.last_line() {
            return;
        }
        self.dma_batch(0);
        if y == self.last_line() {
            self.h_counter = self.reg[10];
            if self.enabled() {
                self.parse_sprites(0, self.mode_width());
            }
        } else if y < self.rows {
            self.render(y, self.mode_width());
            if self.h_counter == 0 {
                self.h_counter = self.reg[10];
                self.raise_hint();
            } else {
                self.h_counter -= 1;
            }
        }
    }

    /// The frame being run. A bus cycle can land past its end.
    #[inline]
    pub(crate) fn frame_start(&self) -> u64 {
        self.now - self.timing.phase(self.now)
    }
    /// The level latched at the 68000. GX updates it at interrupt events,
    /// acknowledges and register writes, so it can lag the pending flags.
    /// Storing only the difference keeps older snapshots readable.
    pub(crate) fn irq(&self) -> u8 {
        self.live_irq() ^ ((self.flags & LAG) >> 8) as u8
    }
    pub(crate) fn request(&mut self, level: u8) {
        let lag = u16::from(self.live_irq() ^ level) << 8;
        self.flags = (self.flags & !LAG) | lag;
    }
    fn raise_hint(&mut self) {
        let level = self.irq();
        self.hint = true;
        self.request(level | ((self.reg[0] & 16) >> 2));
    }
    fn live_irq(&self) -> u8 {
        if self.vint && self.reg[1] & 32 != 0 {
            6
        } else if self.hint && self.reg[0] & 16 != 0 {
            4
        } else {
            0
        }
    }
    // GX 51348f6 vdp_68k_irq_ack: the CPU has already sampled its
    // vector, but a control write in the latency slot can enable VINT.
    // Enabled VINT wins IACK; otherwise clear HINT even if now masked.
    pub(crate) fn acknowledge(&mut self) {
        if self.live_irq() == 6 {
            self.vint = false;
            self.request(self.live_irq());
        } else {
            self.hint = false;
            self.request(0);
        }
    }
    pub(crate) fn read_status(&mut self) -> u16 {
        self.read_status_after(0)
    }
    // GX samples status at dispatch plus the opcode's base cost, without
    // advancing the scanline or actually delivering a pending interrupt.
    pub(crate) fn read_status_after(&mut self, cycles: u64) -> u16 {
        let sample = self.now + cycles;
        let phase = self.now % LINE + cycles;
        self.pending = false;
        let mut result = self.flags & STATUS | u16::from(self.timing.is_pal());
        self.flags &= !STATUS;
        if self.dma_bank & 128 != 0 && (self.dma_left != 0 || self.dma_end > sample) {
            result |= 2;
        }
        let hblank = if self.wide() { 228..872 } else { 280..860 };
        if hblank.contains(&phase) {
            result |= 4;
        }
        if self.blank() || !self.enabled() {
            result |= 8;
        }
        if self.odd {
            result |= 16;
        }
        let vint = self.vint_delay();
        let phase_in_frame = self.timing.phase(self.now);
        if self.vint
            || self.flags & DUE != 0
            || (phase_in_frame < vint && phase_in_frame + cycles >= vint)
        {
            result |= 128;
        }
        if self.drained[(self.slot as usize + 3) & 3] <= sample {
            result |= 512;
        } else if self.drained[self.slot as usize] > sample {
            result |= 256;
        }
        result
    }

    /// Until when `read_status_after` gives the same value again, in a line
    /// where no interrupt falls due. Zero if this read would change something.
    pub(crate) fn status_steady(&self, cycles: u64) -> u64 {
        if self.pending || self.flags & STATUS != 0 {
            return 0;
        }
        let sample = self.now + cycles;
        let line = self.now - self.now % LINE;
        let hblank = if self.wide() { [228, 872] } else { [280, 860] };
        let [slot, last] = [0, 3].map(|i| self.drained[(self.slot as usize + i) & 3]);
        [line + hblank[0], line + hblank[1], self.dma_end, slot, last]
            .into_iter()
            .filter(|&at| at > sample)
            .min()
            .unwrap_or(u64::MAX)
    }

    pub(crate) fn hv(&self, at: u64) -> u16 {
        if self.mode5() && (self.reg[0] & 2 != 0 || self.flags & SPOT != 0) {
            return self.frozen;
        }
        self.live_hv(at)
    }
    /// The picture a light gun aims at.
    pub(crate) fn picture(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// Start of a line with a light gun on the port: `target` is the line it
    /// points at and its horizontal index; `latch` is the port's TH enable.
    pub(crate) fn track_gun(&mut self, target: Option<(i32, u32)>, latch: bool) {
        // GX still counts the last visible line when vertical blank starts.
        let line = match self.line() {
            line if line == self.rows => line - 1,
            line => line,
        };
        let Some((_, x)) = target.filter(|t| t.0 == i32::from(line) && line < self.rows) else {
            // GX keeps the counter frozen for one line even with the latch
            // disabled: some games compensate with larger offsets instead.
            self.flags &= !SPOT;
            return;
        };
        if !latch {
            return;
        }
        if self.reg[11] & 8 != 0 {
            self.request(self.irq() | 2);
        }
        let h = if self.wide() {
            let x = x % 210;
            x + if x > 0xb6 { 0xe5 - 0xb7 } else { 0 }
        } else {
            let x = x % 171;
            x + if x > 0x93 { 0xe9 - 0x94 } else { 0 }
        };
        self.frozen = (line << 8) | h as u16;
        if self.reg[0] & 2 == 0 {
            self.flags |= SPOT;
        }
    }
    fn live_hv(&self, at: u64) -> u16 {
        // GX vdp_hvc_r samples the bus clock, which can cross a line during
        // refresh before the scheduler advances the raster.
        let mut v = self.line();
        if at / LINE > self.now / LINE {
            v = self.timing.line(u64::from(v) + 1);
        }
        v = self.timing.count(v, self.next_height());
        if self.interlace & 2 != 0 {
            v <<= u16::from(self.interlace == 6);
            v = (v & !1) | ((v >> 8) & 1);
        }
        let tick = (at % LINE) as u16;
        let h = if !self.mode5() {
            self.frozen & 255
        } else if self.wide() {
            // H40 switches dot clocks during sync; these are the edges in hvc.h.
            const SYNC: [u16; 20] = [
                288, 304, 321, 341, 361, 381, 399, 419, 439, 459, 478, 497, 517, 537, 557, 575,
                595, 615, 635, 652,
            ];
            match tick {
                0..280 => 0xa5 + tick / 16,
                280..652 => 0xe4 + SYNC.partition_point(|&t| t <= tick) as u16,
                _ => (0xf8 + (tick - 652) / 16) & 255,
            }
        } else if tick < 300 {
            0x85 + tick / 20
        } else {
            (0xe9 + (tick - 300) / 20) & 255
        };
        (v << 8) | h
    }

    /// Returns the level of a pending interrupt this write enables, which
    /// the 68000 should `request` after one more instruction; otherwise 0.
    pub(crate) fn write_control(&mut self, value: u16) -> u8 {
        count!(control);
        if !self.pending && self.dma_left != 0 && self.dma_bank & 128 == 0 {
            self.held_control = value;
            self.held = true;
            return 0;
        }
        if self.pending {
            self.pending = false;
            self.latch = value << 14;
            self.addr = self.latch | (self.addr & 0x3fff);
            self.code = (self.code & 3) | ((value >> 2) as u8 & 0x3c);
            if self.code & 32 != 0 && self.reg[1] & 16 != 0 {
                self.begin_dma();
            }
        } else {
            self.addr = self.latch | (value & 0x3fff);
            self.code = (self.code & 0x3c) | (value >> 14) as u8;
            if value >> 14 == 2 {
                return self.register((value >> 8) as usize & 31, value as u8);
            }
            self.pending = self.mode5();
        }
        0
    }

    fn register(&mut self, r: usize, value: u8) -> u8 {
        if r > 10 && !self.mode5() {
            return 0;
        }
        let changed = self.reg[r] ^ value;
        let level = self.irq();
        self.reg[r] = value;
        if r == 12 && changed & 1 != 0 {
            self.flags ^= RESIZED;
        }
        let enabled = if r < 2 {
            self.switch_irq(r, changed, level)
        } else {
            0
        };
        let y = self.line();
        match r {
            0 if changed & 2 != 0 && self.mode5() => {
                if self.flags & SPOT == 0 {
                    self.frozen = self.live_hv(self.now);
                }
                self.flags &= !SPOT;
            }
            1 => {
                if changed & 4 != 0 {
                    self.vram.remap(self.mode5());
                    self.flags &= !SPOT;
                    self.frozen = self.live_hv(self.now);
                }
                if changed & 64 != 0 && y < self.rows {
                    self.display_change(y);
                }
            }
            2..=4 if self.early() && self.enabled() => self.render(y, self.mode_width()),
            5 if self.early() && self.enabled() => self.parse_sprites(y + 1, self.mode_width()),
            7 if self.early() => self.remap(y),
            12 if changed & 1 != 0 && (y >= self.rows || y <= 2) => {
                self.cols = self.mode_width();
                if y <= 2 {
                    for row in 0..=y {
                        self.render(row, self.mode_width());
                    }
                }
            }
            _ => {}
        }
        enabled
    }

    // GX vdp_reg_w: only a write that changes the enable of a pending
    // interrupt updates the latch, and enabling the winner is delayed.
    fn switch_irq(&mut self, r: usize, changed: u8, level: u8) -> u8 {
        let live = self.live_irq();
        let (switched, own) = if r == 0 {
            (self.hint && changed & 16 != 0, 4)
        } else {
            (self.vint && changed & 32 != 0, 6)
        };
        let enabled = switched && live == own;
        self.request(if switched && !enabled { live } else { level });
        if enabled { own } else { 0 }
    }

    pub(crate) fn read_data(&mut self) -> u16 {
        self.pending = false;
        let address = self.addr as usize;
        if !self.mode5() {
            self.addr = self.addr.wrapping_add(self.reg[15] as u16 + 1);
            return self.vram.words()[(address >> 1) & 8191];
        }
        let open = self.fifo[self.slot as usize];
        let index = (address >> 1) & 63;
        self.increment();
        match self.code & 31 {
            0 => self.vram.words()[address >> 1],
            4 => (self.vsram[if index < 40 { index } else { 0 }] & 0x7ff) | (open & !0x7ff),
            8 => self.cram[index] | (open & !0xeee),
            12 => u16::from(self.byte(address ^ 1)) | (open & 0xff00),
            _ => 0,
        }
    }
    fn increment(&mut self) {
        self.addr = self.addr.wrapping_add(self.reg[15] as u16);
    }
    fn byte(&self, address: usize) -> u8 {
        self.vram.words()[(address & 65535) >> 1].to_be_bytes()[address & 1]
    }
    fn sat_base(&self) -> usize {
        ((self.reg[5] as usize) << 8) & if self.wide() { 0x7e00 } else { 0x7f00 }
    }
    fn sat_index(&self, index: usize) -> Option<usize> {
        let offset = index.wrapping_sub(self.sat_base());
        let size = if self.wide() { 512 } else { 256 };
        (offset < size).then_some(offset)
    }
    fn store_vram(&mut self, index: usize, value: u16) {
        self.vram.write(index, value);
        if let Some(offset) = self.sat_index(index) {
            self.sat[offset] = value;
            self.sprite_list.valid = false;
        }
    }
    fn queue(&mut self) {
        if self.blank() || !self.enabled() {
            return;
        }
        let i = self.slot as usize;
        let ready = self.drained[i];
        // A long write can stall on both halves. GX rounds the release
        // relative to the frame, and the second half sees the first wait.
        let at = self.now + self.stalls;
        if at < ready {
            let frame_start = self.frame_start();
            let release = (ready - frame_start).div_ceil(7) * 7;
            self.stalls = release - self.timing.phase(self.now);
        }
        let start = at.max(self.drained[(i + 3) & 3]);
        let slots = if self.wide() { H40 } else { H32 };
        let n = slots.partition_point(|&s| s <= start % LINE) + usize::from(self.code & 6 == 0);
        self.drained[i] = (start / LINE + (n / slots.len()) as u64) * LINE + slots[n % slots.len()];
    }
    pub(crate) fn write_data(&mut self, value: u16) {
        count!(data);
        self.pending = false;
        self.queue();
        if !self.mode5() {
            if self.code & 2 != 0 {
                self.cram[self.addr as usize & 31] =
                    ((value & 0xe00) | ((value & 0x38) << 2) | ((value & 7) << 1)) & 0xeee;
            } else {
                let word = if self.addr & 1 != 0 {
                    value.swap_bytes()
                } else {
                    value
                };
                self.vram.write((self.addr as usize >> 1) & 8191, word);
            }
            self.addr = self.addr.wrapping_add(self.reg[15] as u16 + 1);
            return;
        }
        self.bus_write(value, self.can_redraw(self.stalls));
        if self.fill_pending {
            self.start_fill();
        }
    }
    /// Whether a write still shows on this line. The 68K clock already includes
    /// FIFO waits or the full DMA batch when GX decides whether to redraw the
    /// line during HBlank.
    fn can_redraw(&self, delay: u64) -> bool {
        self.line() < self.rows && self.now % LINE + delay <= 860
    }
    #[inline]
    fn bus_write(&mut self, value: u16, redraw: bool) {
        self.fifo[self.slot as usize] = value;
        self.slot = (self.slot + 1) & 3;
        let i = self.addr as usize >> 1;
        match self.code & 15 {
            1 => self.store_vram(
                i,
                if self.addr & 1 != 0 {
                    value.swap_bytes()
                } else {
                    value
                },
            ),
            3 => {
                if self.cram[i & 63] != value & 0xeee {
                    self.cram[i & 63] = value & 0xeee;
                    if redraw && (self.enabled() || i & 63 == self.reg[7] as usize & 63) {
                        self.remap(self.line());
                    }
                }
            }
            5 => {
                self.vsram[i & 63] = value;
                if self.reg[11] & 4 != 0 && redraw && self.enabled() {
                    self.render(self.line(), self.mode_width());
                }
            }
            _ => {}
        }
        self.increment();
    }
}
