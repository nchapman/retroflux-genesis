//! Discrete YM2612, ported from Genesis Plus GX 51348f65738b0c75f4b8b4488fbc67645e3769af
//! (core/sound/ym2612.c and sound.c). Notices cover this module and submodules.
/*
**
** software implementation of Yamaha FM sound generator (YM2612/YM3438)
**
** Original code (MAME fm.c)
**
** Copyright (C) 2001, 2002, 2003 Jarek Burczynski (bujar at mame dot net)
** Copyright (C) 1998 Tatsuyuki Satoh , MultiArcadeMachineEmulator development
**
** Version 1.4 (final beta)
**
** Additional code & fixes by Eke-Eke for Genesis Plus GX
**
** Huge thanks to Nemesis, most of those fixes came from his tests on Sega Genesis hardware
** Additional info from YM2612 die shot analysis by Sauraen
** See http://gendev.spritesmind.net/forum/viewtopic.php?t=386
**
*/
/***************************************************************************************
 *  Genesis Plus
 *  Sound Hardware
 *
 *  Copyright (C) 1998-2003  Charles Mac Donald (original code)
 *  Copyright (C) 2007-2020  Eke-Eke (Genesis Plus GX)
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

use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

// Keep the device records and their fixed-width wire order together.
macro_rules! record {
    ($vis:vis $name:ident { $($field:ident: $ty:ty),+ $(,)? }) => {
        $vis struct $name { $( $field: $ty, )+ }

        impl State for $name {
            const SIZE: usize = 0 $(+ <$ty>::SIZE)+;

            fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
                $(w.write(&self.$field)?;)+
                Ok(())
            }

            fn decode(r: &mut Reader<'_>) -> Result<Self> {
                let value = Self { $($field: r.read()?,)+ };
                if !value.valid() {
                    return Err(Error::new(r.position(), Kind::Invariant(stringify!($name))));
                }
                Ok(value)
            }
        }
    };
}

mod operator;
mod tables;
use operator::Operator;

const CLOCK: u64 = 42;
const SAMPLE: u64 = CLOCK * 24;
const FRAME: u64 = 3420 * 262;

record!(Channel {
    ops: [Operator; 4],
    frequency: u16,
    algorithm: u8,
    pan_mod: u8,
    feedback: [i32; 2],
    memory: i32,
});

impl Default for Channel {
    fn default() -> Self {
        Self {
            ops: Default::default(),
            frequency: 0,
            algorithm: 0,
            pan_mod: 0xc0,
            feedback: [0; 2],
            memory: 0,
        }
    }
}

impl Channel {
    fn valid(&self) -> bool {
        self.frequency < 0x4000
            && self.memory.unsigned_abs() <= 16384
            && self.feedback.iter().all(|v| v.unsigned_abs() <= 8192)
    }

    /// Every operator is off and no earlier sample is still passing through,
    /// so `render` would return zero and change nothing.
    fn silent(&self) -> bool {
        self.feedback == [0; 2] && self.memory == 0 && self.ops.iter().all(Operator::off)
    }

    fn render(&mut self, lfo: u8) -> i32 {
        let alg = self.algorithm & 7;
        let shift = 10 - ((self.algorithm >> 3) & 7);
        let feedback = if shift == 10 {
            0
        } else {
            (self.feedback[0] + self.feedback[1]) >> shift
        };
        let triangle = if lfo < 64 { 63 - lfo } else { lfo - 64 };
        let am = (i32::from(triangle) * 2) >> [8, 3, 1, 0][usize::from(self.pan_mod >> 4 & 3)];
        let [one, two, three, four] = &self.ops;
        let mut a = one.output(feedback, am);
        if alg == 7 {
            a &= !31;
        }
        self.feedback = [self.feedback[1], a];
        // The 2->3 path (or 1->3 in algorithm 5) passes through a sample delay.
        // Only carriers are quantized to the nine-bit DAC, before accumulation.
        let b = two.output(if matches!(alg, 0 | 3..=6) { a >> 1 } else { 0 }, am);
        let c = three.output(
            if matches!(alg, 0..=2 | 5) {
                self.memory >> 1
            } else {
                0
            },
            am,
        );
        let (input, carriers) = match alg {
            0 | 1 => (c, 0),
            2 => (a + c, 0),
            3 => (self.memory + c, 0),
            4 => (c, b & !31),
            5 => (a, (b & !31) + (c & !31)),
            6 => (0, (b & !31) + (c & !31)),
            _ => (0, a + (b & !31) + (c & !31)),
        };
        self.memory = match alg {
            0 | 2 | 3 => b,
            1 => a + b,
            5 => a,
            _ => self.memory,
        };
        carriers + (four.output(input >> 1, am) & !31)
    }

    fn mix(&self, value: i32, out: &mut [i32; 2]) {
        let value = value.clamp(-8192, 8191);
        for (side, mask) in out.iter_mut().zip([0x80, 0x40]) {
            let enabled = self.pan_mod & mask != 0;
            if enabled {
                *side += value;
            }
            // A disconnected side still sees the discrete DAC's sign-dependent bias.
            *side += match (value < 0, enabled) {
                (false, _) => 128,
                (true, true) => -96,
                (true, false) => -128,
            };
        }
    }
}

record!(Chip {
    next: u64,
    busy_until: u64,
    address: u16,
    channels: [Channel; 6],
    high: u8,
    split_high: u8,
    split: [u16; 3],
    mode: u8,
    status: u8,
    timer_a: u16,
    timer_b: u8,
    remaining: [u16; 2],
    csm: bool,
    lfo_period: u8,
    lfo_clock: u8,
    lfo: u8,
    eg_clock: u8,
    eg_count: u16,
    dac: u8,
    dac_enabled: bool,
});

impl Default for Chip {
    fn default() -> Self {
        Self {
            next: 0,
            busy_until: 0,
            address: 0,
            channels: Default::default(),
            high: 0,
            split_high: 0,
            split: [0; 3],
            mode: 0x30,
            status: 0,
            timer_a: 0,
            timer_b: 0,
            remaining: [0; 2],
            csm: false,
            lfo_period: 0,
            lfo_clock: 0,
            lfo: 0,
            eg_clock: 0,
            eg_count: 0,
            dac: 128,
            dac_enabled: false,
        }
    }
}

const LFO_PERIODS: [u8; 8] = [108, 77, 71, 67, 62, 44, 8, 5];

impl Chip {
    fn valid(&self) -> bool {
        self.next.is_multiple_of(SAMPLE)
            && self.address < 512
            && self.high < 64
            && self.split_high < 64
            && self.split.iter().all(|&v| v < 0x4000)
            && self.timer_a < 1024
            && self.status < 4
            && self.remaining[0] <= 1024
            && self.remaining[1] <= 4096
            && (self.mode & 1 == 0 || self.remaining[0] > 0)
            && (self.mode & 2 == 0 || self.remaining[1] > 0)
            && (!self.csm || self.mode & 0xc0 == 0x80)
            && self.lfo < 128
            && self.lfo_clock < 108
            && (LFO_PERIODS.contains(&self.lfo_period)
                || (self.lfo_period == 0 && self.lfo == 0 && self.lfo_clock == 0))
            && self.eg_clock < 3
            && self.eg_count < 4096
    }

    fn data(&mut self, value: u8) {
        let reg = self.address as u8;
        if (0x20..0x30).contains(&self.address) {
            self.control(reg, value);
            return;
        }
        let index = usize::from(reg & 3);
        if index == 3 {
            return;
        }
        let bank = self.address >= 256;
        let channel = &mut self.channels[index + if bank { 3 } else { 0 }];
        match reg {
            0x30..=0x9f => {
                // Register order differs from key-on bit and algorithm order.
                let slot = [0, 2, 1, 3][usize::from(reg >> 2 & 3)];
                channel.ops[slot].write(reg, value);
            }
            0xa0..=0xa2 => channel.frequency = u16::from_be_bytes([self.high, value]),
            0xa4..=0xa6 => self.high = value & 63,
            0xa8..=0xaa if !bank => {
                self.split[index] = u16::from_be_bytes([self.split_high, value])
            }
            0xac..=0xae if !bank => self.split_high = value & 63,
            0xb0..=0xb2 => channel.algorithm = value,
            0xb4..=0xb6 => channel.pan_mod = value,
            _ => (),
        }
    }

    fn control(&mut self, reg: u8, value: u8) {
        match reg {
            0x22 if value & 8 != 0 => self.lfo_period = LFO_PERIODS[usize::from(value & 7)],
            0x22 => {
                self.lfo_period = 0;
                self.lfo = 0;
                self.lfo_clock = 0;
            }
            0x24 => self.timer_a = (u16::from(value) << 2) | (self.timer_a & 3),
            0x25 => self.timer_a = (self.timer_a & !3) | u16::from(value & 3),
            0x26 => self.timer_b = value,
            0x27 => {
                if value & 0xc0 != 0x80 {
                    self.set_csm(false);
                }
                let start = value & !self.mode;
                if start & 1 != 0 {
                    self.remaining[0] = 1024 - self.timer_a;
                }
                if start & 2 != 0 {
                    self.remaining[1] = 16 * (256 - u16::from(self.timer_b));
                }
                self.status &= !(value >> 4);
                self.mode = value;
            }
            0x28 if value & 3 != 3 => {
                let index = usize::from(value & 3) + if value & 4 != 0 { 3 } else { 0 };
                for (i, op) in self.channels[index].ops.iter_mut().enumerate() {
                    op.key(value & (16 << i) != 0, self.csm);
                }
            }
            0x2a => self.dac = value,
            0x2b => self.dac_enabled = value & 128 != 0,
            _ => (),
        }
    }

    fn set_csm(&mut self, on: bool) {
        if self.csm != on {
            for op in &mut self.channels[2].ops {
                op.csm(on);
            }
            self.csm = on;
        }
    }

    fn clock_timers(&mut self) {
        let mut trigger = false;
        if self.mode & 1 != 0 {
            self.remaining[0] -= 1;
            if self.remaining[0] == 0 {
                self.remaining[0] = 1024 - self.timer_a;
                self.status |= (self.mode >> 2) & 1;
                trigger = self.mode & 0xc0 == 0x80;
            }
        }
        self.set_csm(trigger);
        if self.mode & 2 != 0 {
            self.remaining[1] -= 1;
            if self.remaining[1] == 0 {
                self.remaining[1] = 16 * (256 - u16::from(self.timer_b));
                self.status |= (self.mode >> 2) & 2;
            }
        }
    }

    fn clock_generators(&mut self) {
        if self.lfo_period != 0 {
            self.lfo_clock += 1;
            if self.lfo_clock >= self.lfo_period {
                self.lfo_clock = 0;
                self.lfo = (self.lfo + 1) & 127;
            }
        }
        self.eg_clock += 1;
        if self.eg_clock == 3 {
            self.eg_clock = 0;
            self.eg_count = ((self.eg_count + 1) & 4095).max(1);
            for channel in &mut self.channels {
                for op in &mut channel.ops {
                    op.envelope(self.eg_count);
                }
            }
        }
    }

    fn frequencies(&self) -> [[u16; 4]; 6] {
        let mut freqs = self.channels.each_ref().map(|ch| [ch.frequency; 4]);
        if self.mode & 0xc0 != 0 {
            let [c, a, b] = self.split;
            freqs[2] = [a, b, c, self.channels[2].frequency];
        }
        freqs
    }

    /// Latch key scaling and work out every operator's phase step.
    fn tune(&mut self) -> Tuning {
        let freqs = self.frequencies();
        let mut tuning = Tuning {
            steps: std::array::from_fn(|i| {
                std::array::from_fn(|j| self.channels[i].ops[j].refresh(freqs[i][j]))
            }),
            freqs,
            vibrato: 0,
        };
        self.modulate(&mut tuning);
        tuning
    }

    /// Bend the channels that follow the LFO to its current position.
    fn modulate(&self, tuning: &mut Tuning) {
        tuning.vibrato = self.lfo >> 2;
        for (i, ch) in self.channels.iter().enumerate() {
            let depth = ch.pan_mod & 7;
            if depth == 0 {
                continue;
            }
            for (j, op) in ch.ops.iter().enumerate() {
                let freq = tuning.freqs[i][j];
                let offset = tables::modulation(freq, depth, tuning.vibrato);
                // With nonzero PM even split slots use channel 3's key code for detune.
                let detune = if offset == 0 { freq } else { ch.frequency };
                tuning.steps[i][j] = op.step(freq, offset, detune);
            }
        }
    }

    fn sample(&mut self, steps: &[[u32; 4]; 6]) -> [i32; 2] {
        let mut out = [0; 2];
        for (i, ch) in self.channels.iter_mut().enumerate() {
            for op in &mut ch.ops {
                op.check_shape();
            }
            if i == 5 && self.dac_enabled {
                ch.mix((i32::from(self.dac) - 128) * 64, &mut out);
                continue;
            }
            let value = if ch.silent() { 0 } else { ch.render(self.lfo) };
            ch.mix(value, &mut out);
            for (op, &step) in ch.ops.iter_mut().zip(&steps[i]) {
                op.advance(step);
            }
        }
        self.clock_generators();
        self.clock_timers();
        out
    }
}

/// Phase steps derived from the registers and the LFO.
struct Tuning {
    freqs: [[u16; 4]; 6],
    steps: [[u32; 4]; 6],
    vibrato: u8,
}

#[derive(Default)]
pub(crate) struct Ym2612 {
    chip: Chip,
    // Cleared by any register write that could change it.
    tuning: Option<Tuning>,
    pending: Vec<[i32; 2]>,
}

impl Ym2612 {
    /// The reset line clears synthesis and BUSY, not the sample clock or
    /// the audio that has already been delivered to the output buffer.
    pub(crate) fn reset(&mut self, at: u64) {
        self.advance(at);
        self.tuning = None;
        self.chip = Chip {
            next: self.chip.next,
            address: self.chip.address,
            ..Chip::default()
        };
    }
    pub(crate) fn write(&mut self, at: u64, frame: u64, port: u8, value: u8) {
        count!(fm);
        if port & 1 == 0 {
            self.chip.address = u16::from(value) | (u16::from(port & 2) << 7);
        } else {
            self.advance(at);
            // GX rounds BUSY on the frame-local internal clock, not the sample
            // grid. An instruction overrunning the frame stays on its clock.
            self.chip.busy_until = frame + ((at - frame).div_ceil(CLOCK) + 32) * CLOCK;
            // Drums arrive as thousands of DAC writes a second.
            if self.chip.address != 0x2a {
                self.tuning = None;
            }
            self.chip.data(value);
        }
    }

    pub(crate) fn read(&mut self, at: u64, port: u8) -> u8 {
        if port != 0 {
            return 0;
        }
        self.advance(at);
        self.chip.status | if at < self.chip.busy_until { 128 } else { 0 }
    }

    /// Emit samples strictly before `at`; a write on an edge affects that edge.
    pub(crate) fn advance(&mut self, at: u64) {
        if at <= self.chip.next {
            return;
        }
        // Key scaling latches at the next synthesis update, not on register write.
        count!(batches);
        let tuning = self.tuning.get_or_insert_with(|| self.chip.tune());
        while self.chip.next < at {
            count!(samples);
            if tuning.vibrato != self.chip.lfo >> 2 {
                self.chip.modulate(tuning);
            }
            self.pending.push(self.chip.sample(&tuning.steps));
            self.chip.next += SAMPLE;
        }
    }

    pub(crate) fn at_boundary(&self, deadline: u64) -> bool {
        self.pending.is_empty() && self.chip.next == deadline.next_multiple_of(SAMPLE)
    }
    pub(crate) fn finish_frame(&mut self, end: u64) -> impl Iterator<Item = (u64, [i32; 2])> {
        self.advance(end);
        // GX sound_update consumes the frame's sample grid even when a
        // straddling bus access ran the chip one sample further. Preserve
        // oscillator/envelope state, but reset the write cursor to that grid.
        let next = end.next_multiple_of(SAMPLE);
        let excess = (self.chip.next - next) / SAMPLE;
        self.pending.truncate(self.pending.len() - excess as usize);
        self.chip.next = next;
        self.drain()
    }
    pub(crate) fn drain(&mut self) -> impl Iterator<Item = (u64, [i32; 2])> {
        let start = self.chip.next - self.pending.len() as u64 * SAMPLE;
        self.pending
            .drain(..)
            .enumerate()
            .map(move |(i, value)| (start + i as u64 * SAMPLE, value))
    }
}

// Keep a frame of not-yet-mixed audio in the fixed-size checkpoint. Normal
// frame-boundary saves have already drained it, but mid-frame saves may not.
const CAPACITY: usize = FRAME.div_ceil(SAMPLE) as usize;
impl State for Ym2612 {
    const SIZE: usize = Chip::SIZE + u16::SIZE + CAPACITY * <[i32; 2]>::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        if self.pending.len() > CAPACITY {
            return Err(Error::new(
                w.position(),
                Kind::Invariant("drain YM2612 output every frame"),
            ));
        }
        w.write(&self.chip)?;
        w.write(&(self.pending.len() as u16))?;
        for sample in &self.pending {
            w.write(sample)?;
        }
        let padding = (CAPACITY - self.pending.len()) * <[i32; 2]>::SIZE;
        w.bytes(&[0; CAPACITY * 8][..padding])
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let chip: Chip = r.read()?;
        let count = usize::from(r.read::<u16>()?);
        if count > CAPACITY || count as u64 * SAMPLE > chip.next {
            return Err(Error::new(
                r.position(),
                Kind::Invariant("invalid YM2612 queue length"),
            ));
        }
        let mut pending = Vec::with_capacity(CAPACITY);
        for _ in 0..count {
            let sample: [i32; 2] = r.read()?;
            if sample
                .iter()
                .any(|side| side.unsigned_abs() > 6 * (8192 + 128))
            {
                return Err(Error::new(
                    r.position(),
                    Kind::Invariant("invalid YM2612 sample"),
                ));
            }
            pending.push(sample);
        }
        r.bytes((CAPACITY - count) * <[i32; 2]>::SIZE)?;
        Ok(Self {
            chip,
            tuning: None,
            pending,
        })
    }
}

#[cfg(test)]
mod tests;
