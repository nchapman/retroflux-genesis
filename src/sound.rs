//! Integrated SMS/Game Gear/Genesis PSG and Genesis FM mixer, Genesis Plus GX 51348f65738b0c75f4b8b4488fbc67645e3769af.
//! Rust port of core/sound/{psg,sound}.c and core/system.c with libretro defaults.

/***************************************************************************************
 *  Genesis Plus
 *  PSG sound chip (SN76489A compatible)
 *
 *  Support for discrete chip & integrated (ASIC) clones
 *
 *  Noise implementation based on http://www.smspower.org/Development/SN76489#NoiseChannel
 *
 *  Copyright (C) 2016-2017 Eke-Eke (Genesis Plus GX)
 *
 *  Sound Hardware (sound.c) & Virtual System emulation (system.c):
 *  Copyright (C) 1998-2003  Charles Mac Donald (original code)
 *  Copyright (C) 2007-2020  Eke-Eke (Genesis Plus GX, sound.c)
 *  Copyright (C) 2007-2025  Eke-Eke (Genesis Plus GX, system.c)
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

mod blip;
mod stream;

use crate::model::Model;
use crate::timing::{LINE, Timing};
use blip::Blip;
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};
pub(crate) use stream::{CD_FACTOR, PCM_FACTOR, Stream};

const DIVIDER: u64 = 15 * 16;
/// A snapshot has room for this much of an unfinished frame.
const FRAME: u64 = 262 * LINE;
// GX truncates the -2 dB attenuation steps before applying the 150% preamp.
const VOLUME: [i32; 16] = [
    4200, 3336, 2649, 2104, 1671, 1327, 1054, 837, 664, 528, 420, 333, 264, 210, 166, 0,
];

// GX system.c applies this pole after resampling. libretro.c truncates the
// default 60% history weight to Q16 before filtering.
pub(crate) fn model_one_low_pass(history: &mut [i16; 2], audio: &mut [[i16; 2]]) {
    const KEEP: u16 = ((1_u32 << 16) * 60 / 100) as u16;
    for pair in audio {
        for (sample, previous) in pair.iter_mut().zip(history.iter_mut()) {
            *sample = retroflux_dsp::low_pass_q16(*previous, *sample, KEEP);
            *previous = *sample;
        }
    }
}

/// The first SG-1000 has a separate TI chip. Later consoles integrate a clone
/// whose noise register is a bit longer and whose zero period means one.
fn discrete(model: Model) -> bool {
    model == Model::Sg
}

fn noise_width(model: Model) -> u32 {
    if discrete(model) { 14 } else { 15 }
}

pub(crate) struct Sound {
    /// Not in snapshots. See `Timing`.
    timing: Timing,
    model: Model,
    pan: u8,
    latch: u8,
    tone: [u16; 3],
    noise: u8,
    shift: u16,
    volume: [i32; 4],
    pending: [[i32; 2]; 4],
    positive: [bool; 4],
    edge: [u64; 4],
    clock: u64,
    start: u64,
    fm_last: [i32; 2],
    blip: Blip,
}

impl Sound {
    pub(crate) fn at_boundary(&self, deadline: u64, model: Model) -> bool {
        self.model == model && self.start == deadline && self.clock <= deadline + 1024
    }
    /// Set how long a frame is and how many samples it has.
    pub(crate) fn with_timing(mut self, timing: Timing) -> Self {
        self.timing = timing;
        self.blip = Blip::new(timing.clock());
        self
    }
    /// The same for a snapshot, which has its place between samples.
    pub(crate) fn resume(mut self, timing: Timing) -> Self {
        self.timing = timing;
        self.blip.set_clock(timing.clock());
        self
    }
    pub(crate) fn new(model: Model) -> Self {
        Self {
            timing: Timing::default(),
            model,
            pan: 0xff,
            latch: 3,
            tone: [0; 3],
            noise: 0,
            shift: 1 << noise_width(model),
            volume: [0; 4],
            pending: [[0; 2]; 4],
            positive: [false; 4],
            edge: [0; 4],
            clock: 0,
            start: 0,
            fm_last: [0; 2],
            blip: Blip::new(Timing::default().clock()),
        }
    }

    pub(crate) fn genesis() -> Self {
        // GX uses the integrated PSG (zero period = 1, 16-bit noise with
        // taps 0 and 3) on Genesis too. Only the Game Gear has stereo writes.
        Self::new(Model::Sms)
    }

    /// Submit a raw YM2612 stereo level at an absolute master tick in this frame.
    pub(crate) fn fm(&mut self, at: u64, raw: [i32; 2]) {
        // Libretro's 100% FM preamp leaves both levels unchanged. GX feeds
        // their differences to the same HQ blip as the 150% PSG.
        let prev = std::mem::replace(&mut self.fm_last, raw);
        self.blip
            .add(at - self.start, [raw[0] - prev[0], raw[1] - prev[1]]);
    }

    fn output(&self, ch: usize) -> [i32; 2] {
        [0x10, 1].map(|bit| {
            if self.pan & (bit << ch) != 0 {
                self.volume[ch]
            } else {
                0
            }
        })
    }

    fn high(&self, ch: usize) -> bool {
        if ch == 3 {
            self.shift & 1 != 0
        } else {
            self.positive[ch]
        }
    }

    // Changes while high are audible at the next chip clock, not the CPU write.
    fn queue_change(&mut self, ch: usize, before: [i32; 2]) {
        let after = self.output(ch);
        for side in 0..2 {
            self.pending[ch][side] += after[side] - before[side];
        }
    }

    pub(crate) fn frame_end(&self) -> u64 {
        self.start + self.timing.frame()
    }

    /// The Game Gear's stereo register.
    pub(crate) fn stereo(&mut self, at: u64, value: u8) {
        if self.model.is_gear() {
            self.set_pan(at, value);
        }
    }

    /// Choose which channels reach which side, as one bit each.
    pub(crate) fn set_pan(&mut self, at: u64, value: u8) {
        self.advance(at);
        let old = std::array::from_fn::<_, 4, _>(|ch| self.output(ch));
        self.pan = value;
        for (ch, before) in old.into_iter().enumerate() {
            if self.high(ch) {
                self.queue_change(ch, before);
            }
        }
    }

    pub(crate) fn write(&mut self, at: u64, value: u8) {
        count!(psg);
        self.advance(at);
        let latch = value & 0x80 != 0;
        if latch {
            self.latch = (value >> 4) & 7;
        }
        let ch = usize::from(self.latch >> 1);
        let low = value & 15;
        if self.latch & 1 != 0 {
            let before = self.output(ch);
            self.volume[ch] = VOLUME[usize::from(low)];
            if self.high(ch) {
                self.queue_change(ch, before);
            }
        } else if ch == 3 {
            self.noise = value & 7;
            if self.noise & 3 == 3 {
                self.edge[3] = self.edge[2];
            }
            if self.high(3) {
                let out = self.output(3);
                for (delta, level) in self.pending[3].iter_mut().zip(out) {
                    *delta -= level;
                }
            }
            self.shift = 1 << noise_width(self.model);
        } else {
            self.tone[ch] = if latch {
                (self.tone[ch] & 0x3f0) | u16::from(low)
            } else {
                (self.tone[ch] & 15) | (u16::from(value & 63) << 4)
            };
        }
    }

    fn period(&self, ch: usize) -> u64 {
        let rate = self.noise & 3;
        if ch == 3 && rate != 3 {
            (16 << rate) * DIVIDER
        } else {
            let period = match self.tone[ch.min(2)] {
                0 if discrete(self.model) => 0x400,
                0 => 1,
                period => period,
            };
            u64::from(period) * DIVIDER
        }
    }

    fn transition(&mut self, ch: usize) -> i32 {
        count!(edges);
        self.positive[ch] = !self.positive[ch];
        if ch != 3 {
            return if self.positive[ch] { 1 } else { -1 };
        }
        if !self.positive[ch] {
            return 0;
        }
        let old = self.shift & 1;
        let feedback = if self.noise & 4 == 0 {
            old
        } else if discrete(self.model) {
            ((self.shift >> 1) ^ (self.shift >> 2)) & 1
        } else {
            (self.shift ^ (self.shift >> 3)) & 1
        };
        self.shift = (self.shift >> 1) | (feedback << noise_width(self.model));
        i32::from(self.shift & 1) - i32::from(old)
    }

    fn advance(&mut self, at: u64) {
        if at <= self.clock {
            return;
        }
        for ch in 0..4 {
            self.blip.add(
                self.clock - self.start,
                std::mem::take(&mut self.pending[ch]),
            );
            let period = self.period(ch);
            let out = self.output(ch);
            // Silent tones still clock (and tone 3 can control noise). Skip
            // whole half-periods without emitting zero-amplitude impulses.
            if ch < 3 && out == [0; 2] {
                let edges = at.saturating_sub(self.edge[ch]).div_ceil(period);
                self.positive[ch] ^= edges & 1 != 0;
                self.edge[ch] += edges * period;
                continue;
            }
            while self.edge[ch] < at {
                let sign = self.transition(ch);
                self.blip
                    .add(self.edge[ch] - self.start, out.map(|v| v * sign));
                self.edge[ch] += period;
            }
        }
        self.clock = at.next_multiple_of(DIVIDER);
    }

    /// How many samples a frame that ends at `at` will have.
    pub(crate) fn samples(&self, at: u64) -> usize {
        self.blip.samples(at - self.start)
    }

    /// Mix another source into a frame of that many samples.
    pub(crate) fn mix<const RATE: u64>(&mut self, samples: usize, stream: &mut Stream<RATE>) {
        self.blip.mix(samples, stream);
    }

    pub(crate) fn end_frame(&mut self, at: u64, out: &mut Vec<[i16; 2]>) {
        self.advance(at);
        self.blip.finish(at - self.start, out);
        self.start = at;
    }
}

impl State for Sound {
    const SIZE: usize =
        3 * u8::SIZE + 4 * u16::SIZE + 14 * i32::SIZE + 5 * bool::SIZE + 6 * u64::SIZE + Blip::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&self.model)?;
        w.write(&self.pan)?;
        w.write(&self.latch)?;
        w.write(&self.tone)?;
        w.write(&self.noise)?;
        w.write(&self.shift)?;
        w.write(&self.volume)?;
        w.write(&self.pending)?;
        w.write(&self.positive)?;
        w.write(&self.edge)?;
        w.write(&self.clock)?;
        w.write(&self.start)?;
        w.write(&self.fm_last)?;
        w.write(&self.blip)
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let s = Self {
            timing: Timing::default(),
            model: r.read()?,
            pan: r.read()?,
            latch: r.read()?,
            tone: r.read()?,
            noise: r.read()?,
            shift: r.read()?,
            volume: r.read()?,
            pending: r.read()?,
            positive: r.read()?,
            edge: r.read()?,
            clock: r.read()?,
            start: r.read()?,
            fm_last: r.read()?,
            blip: r.read()?,
        };
        // At most this from a YM2413 with every drum playing. A YM2612 has
        // six signed 14-bit channels plus at most 128 DAC bias each.
        if s.fm_last.iter().any(|v| v.unsigned_abs() > 32 * 2042) {
            return Err(Error::new(
                r.position(),
                Kind::Invariant("invalid FM level"),
            ));
        }
        if s.latch > 7
            || s.noise > 7
            || s.tone.iter().any(|&v| v > 1023)
            || s.volume.iter().any(|v| !VOLUME.contains(v))
            || s.pending.iter().flatten().any(|v| v.unsigned_abs() > 4200)
            || s.clock < s.start
            || s.clock - s.start > FRAME + 1024
            || s.edge
                .iter()
                .any(|&e| e < s.clock || e - s.clock > 1024 * DIVIDER)
        {
            return Err(Error::new(
                r.position(),
                Kind::Invariant("invalid PSG state"),
            ));
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_one_rounds_down_and_keeps_the_channels_independent() {
        let mut history = [i16::MIN, i16::MAX];
        let mut samples = [history, [i16::MAX, i16::MIN]];
        model_one_low_pass(&mut history, &mut samples);
        assert_eq!(samples, [[i16::MIN, i16::MAX], [-6554, 6552]]);
        assert_eq!(history, samples[1]);

        let mut impulse = [[-1, 0], [0, 0], [0, 5]];
        model_one_low_pass(&mut [0; 2], &mut impulse);
        assert_eq!(impulse, [[-1, 0], [-1, 0], [-1, 2]]);
    }

    #[test]
    fn tone_matches_gx_stereo_impulse_and_sample_cadence() {
        // First samples from pinned psg.c + blip_buf.c with these writes.
        let expected = [
            0, 5, -10, 35, -27, 118, 1, 751, 3444, 4190, 4064, 4202, 4131, 4168, 4145, 4142,
        ];
        for model in [Model::Sms, Model::Gear] {
            let gg = model.is_gear();
            let mut s = Sound::new(model);
            for v in [0x85, 0x08, 0x90] {
                s.write(0, v);
            }
            s.stereo(0, 0x10);
            let mut out = vec![[9; 2]];
            s.end_frame(FRAME, &mut out);
            assert_eq!(out.len(), 735);
            assert_eq!(
                out[..expected.len()],
                expected.map(|v| [v, if gg { 0 } else { v }])
            );
            s.end_frame(2 * FRAME, &mut out);
            assert_eq!(out.len(), 736);
        }
    }

    #[test]
    fn genesis_mixes_stereo_fm_and_integrated_psg_before_clipping() {
        let mut s = Sound::genesis();
        for v in [0x85, 0x08, 0x90] {
            s.write(0, v);
        }
        s.stereo(0, 0x10);
        for (i, left) in [
            768, 48000, -48000, 48000, -48000, 48000, -48000, 48000, -48000,
        ]
        .into_iter()
        .enumerate()
        {
            s.fm(i as u64 * 1008, [left, if i < 3 { -640 } else { 384 }]);
        }
        let mut out = Vec::new();
        s.end_frame(FRAME, &mut out);
        // Pinned blip_buf.c with a 4200 PSG step and the above FM deltas.
        assert_eq!(
            out[..16],
            [
                [0, 0],
                [18, 4],
                [-39, -8],
                [98, 31],
                [40, -24],
                [-145, 103],
                [1309, 4],
                [-1566, 639],
                [17777, 2952],
                [9872, 3566],
                [-1766, 3968],
                [4419, 4575],
                [-854, 4489],
                [1999, 4550],
                [-1941, 4526],
                [-32768, 4524]
            ]
        );
    }

    #[test]
    fn snapshot_preserves_fm_level_across_frame_boundary() {
        let mut s = Sound::genesis();
        let next = FRAME.next_multiple_of(1008);
        s.fm(next - 1008, [4096, -2048]);
        let mut out = Vec::new();
        s.end_frame(FRAME, &mut out);
        let mut bytes = vec![0; Sound::SIZE];
        retroflux_state::encode(&s, &mut bytes).unwrap();
        let mut restored: Sound = retroflux_state::decode(&bytes).unwrap();
        restored.fm(next, [4096, -2048]);
        restored.fm(next + 1008, [0; 2]);
        s.fm(next + 1008, [0; 2]);
        let mut replay = Vec::new();
        s.end_frame(2 * FRAME, &mut out);
        restored.end_frame(2 * FRAME, &mut replay);
        assert!(out.iter().any(|v| v[0] > 0 && v[1] < 0));
        assert_eq!(out, replay);
    }

    #[test]
    fn snapshot_preserves_noise_pending_pan_and_filter_tail() {
        let mut s = Sound::new(Model::Gear);
        for v in [0xc5, 0xe7, 0xf0, 0x82, 0x90] {
            s.write(0, v);
        }
        s.stereo(FRAME - 1, 0x81);
        let mut out = Vec::new();
        s.end_frame(FRAME, &mut out);
        let mut bytes = vec![0; Sound::SIZE];
        retroflux_state::encode(&s, &mut bytes).unwrap();
        let mut restored: Sound = retroflux_state::decode(&bytes).unwrap();
        let mut replay = Vec::new();
        s.end_frame(2 * FRAME, &mut out);
        restored.end_frame(2 * FRAME, &mut replay);
        assert!(out.iter().any(|v| v[0] != v[1]));
        assert_eq!(out, replay);
    }
}
