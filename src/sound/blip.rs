//! Stereo HQ resampler, ported from Genesis Plus GX 51348f6 core/sound/blip_buf.c.

/* blip_buf $vers. http://www.slack.net/~ant/                       */

/* Modified for Genesis Plus GX by EkeEke                           */
/*  - disabled assertions checks (define #BLIP_ASSERT to re-enable) */
/*  - fixed multiple time-frames support & removed m->avail         */
/*  - added blip_mix_samples function (see blip_buf.h)              */
/*  - added stereo buffer support (define #BLIP_MONO to disable)    */
/*  - added inverted stereo output (define #BLIP_INVERT to enable)*/

/* Library Copyright (C) 2003-2009 Shay Green. This library is free software;
you can redistribute it and/or modify it under the terms of the GNU Lesser
General Public License as published by the Free Software Foundation; either
version 2.1 of the License, or (at your option) any later version. This
library is distributed in the hope that it will be useful, but WITHOUT ANY
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR
A PARTICULAR PURPOSE.  See the GNU Lesser General Public License for more
details. You should have received a copy of the GNU Lesser General Public
License along with this module; if not, write to the Free Software Foundation,
Inc., 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA */

// Sinc_Generator(0.9, 0.55, 4.5): first half of each mirrored impulse.
const STEP: [[i32; 8]; 33] = [
    [43, -115, 350, -488, 1136, -914, 5861, 21022],
    [44, -118, 348, -473, 1076, -799, 5274, 21001],
    [45, -121, 344, -454, 1011, -677, 4706, 20936],
    [46, -122, 336, -431, 942, -549, 4156, 20829],
    [47, -123, 327, -404, 868, -418, 3629, 20679],
    [47, -122, 316, -375, 792, -285, 3124, 20488],
    [47, -120, 303, -344, 714, -151, 2644, 20256],
    [46, -117, 289, -310, 634, -17, 2188, 19985],
    [46, -114, 273, -275, 553, 117, 1758, 19675],
    [44, -108, 255, -237, 471, 247, 1356, 19327],
    [43, -103, 237, -199, 390, 373, 981, 18944],
    [42, -98, 218, -160, 310, 495, 633, 18527],
    [40, -91, 198, -121, 231, 611, 314, 18078],
    [38, -84, 178, -81, 153, 722, 22, 17599],
    [36, -76, 157, -43, 80, 824, -241, 17092],
    [34, -68, 135, -3, 8, 919, -476, 16558],
    [32, -61, 115, 34, -60, 1006, -683, 16001],
    [29, -52, 94, 70, -123, 1083, -862, 15422],
    [27, -44, 73, 106, -184, 1152, -1015, 14824],
    [25, -36, 53, 139, -239, 1211, -1142, 14210],
    [22, -27, 34, 170, -290, 1261, -1244, 13582],
    [20, -20, 16, 199, -335, 1301, -1322, 12942],
    [18, -12, -3, 226, -375, 1331, -1376, 12293],
    [15, -4, -19, 250, -410, 1351, -1408, 11638],
    [13, 3, -35, 272, -439, 1361, -1419, 10979],
    [11, 9, -49, 292, -464, 1362, -1410, 10319],
    [9, 16, -63, 309, -483, 1354, -1383, 9660],
    [7, 22, -75, 322, -496, 1337, -1339, 9005],
    [6, 26, -85, 333, -504, 1312, -1280, 8355],
    [4, 31, -94, 341, -507, 1278, -1205, 7713],
    [3, 35, -102, 347, -506, 1238, -1119, 7082],
    [1, 40, -110, 350, -499, 1190, -1021, 6464],
    [0, 43, -115, 350, -488, 1136, -914, 5861],
];

use super::stream::Stream;
use crate::{
    region::Region,
    timing::{LONGEST_FRAME, Timing},
};
use retroflux_dsp::floor_pcm;
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

pub(super) const UNIT: u64 = 1 << 52;
/// Output samples in a master clock.
const fn factor(clock: u64) -> u64 {
    (UNIT as u128 * 44_100).div_ceil(clock as u128) as u64
}
const NTSC: u64 = factor(Timing::new(Region::America, None).clock());
/// The slowest clock has the most samples in a frame.
const FASTEST: u64 = factor(Timing::new(Region::Europe, None).clock());
const TAIL: usize = 16 + 2;
const CAPACITY: usize = (LONGEST_FRAME * FASTEST).div_ceil(UNIT) as usize + TAIL;
/// Snapshots hold this many. Between frames, all but the tail are zero.
const SAVED: usize = (super::FRAME * NTSC).div_ceil(UNIT) as usize + TAIL;

pub(super) struct Blip {
    /// Follows the master clock, so not in snapshots.
    factor: u64,
    offset: u64,
    sum: [i32; 2],
    buffer: [[i32; 2]; CAPACITY],
}

impl Blip {
    pub(super) fn new(clock: u64) -> Self {
        let factor = factor(clock);
        Self {
            factor,
            offset: factor / 2,
            sum: [0; 2],
            buffer: [[0; 2]; CAPACITY],
        }
    }

    pub(super) fn set_clock(&mut self, clock: u64) {
        self.factor = factor(clock);
    }

    pub(super) fn add(&mut self, ticks: u64, delta: [i32; 2]) {
        if delta == [0, 0] {
            return;
        }
        // Split the top 32 bits into sample, phase, and Q15 interpolation.
        let fixed = (ticks * self.factor + self.offset) >> 32;
        let pos = (fixed >> 20) as usize;
        let phase = ((fixed >> 15) & 31) as usize;
        let fraction = (fixed & 0x7fff) as i32;
        let taps = &mut self.buffer[pos..pos + 16];
        for (side, amplitude) in delta.into_iter().enumerate() {
            // A swing between opposite six-channel FM peaks can overflow
            // GX's signed 32-bit interpolation and tap products.
            let b = amplitude.wrapping_mul(fraction) >> 15;
            let a = amplitude - b;
            for i in 0..8 {
                let tap = |p: usize, q: usize| {
                    STEP[p][i]
                        .wrapping_mul(a)
                        .wrapping_add(STEP[q][i].wrapping_mul(b))
                };
                let front = tap(phase, phase + 1);
                let back = tap(32 - phase, 31 - phase);
                taps[i][side] = taps[i][side].wrapping_add(front);
                taps[15 - i][side] = taps[15 - i][side].wrapping_add(back);
            }
        }
    }

    /// How many samples `finish` will produce.
    pub(super) fn samples(&self, ticks: u64) -> usize {
        ((self.offset + ticks * self.factor) / UNIT) as usize
    }

    /// Add another source's changes to the samples of this frame.
    pub(super) fn mix<const RATE: u64>(&mut self, samples: usize, stream: &mut Stream<RATE>) {
        stream.take(samples, &mut self.buffer);
    }

    pub(super) fn finish(&mut self, ticks: u64, out: &mut Vec<[i16; 2]>) {
        self.offset += ticks * self.factor;
        let count = (self.offset / UNIT) as usize;
        self.offset %= UNIT;
        out.clear();
        out.reserve(count);
        // Blip's high-pass is always active, independent of the optional
        // Model 1 low-pass applied to the final mix.
        for delta in &self.buffer[..count] {
            let sample = self.sum.map(floor_pcm::<15>);
            for side in 0..2 {
                self.sum[side] = self.sum[side]
                    .wrapping_add(delta[side])
                    .wrapping_sub(i32::from(sample[side]) << 6);
            }
            out.push(sample);
        }
        self.buffer.copy_within(count..count + TAIL, 0);
        self.buffer[TAIL..].fill([0; 2]);
    }
}

impl State for Blip {
    const SIZE: usize = u64::SIZE + (SAVED + 1) * <[i32; 2]>::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&self.offset)?;
        w.write(&self.sum)?;
        self.buffer[..SAVED]
            .iter()
            .try_for_each(|cell| w.write(cell))
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let offset = r.read()?;
        if offset >= UNIT {
            return Err(Error::new(
                r.position(),
                Kind::Invariant("invalid blip phase"),
            ));
        }
        let mut blip = Self {
            offset,
            sum: r.read()?,
            ..Self::new(Timing::default().clock())
        };
        for cell in &mut blip.buffer[..SAVED] {
            *cell = r.read()?;
        }
        Ok(blip)
    }
}

#[test]
fn output_precedes_impulses_and_clipped_pcm_drives_feedback() {
    let mut blip = Blip::new(Timing::default().clock());
    blip.sum = [-1, 1];
    blip.buffer[0] = [i32::MIN, i32::MAX - 1];
    let mut out = Vec::new();
    blip.finish((2 * UNIT).div_ceil(NTSC), &mut out);
    assert_eq!(out, [[-1, 0], [i16::MIN, i16::MAX]]);
    assert_eq!(
        blip.sum,
        [i32::MIN + 63 + (32768 << 6), i32::MAX - (32767 << 6)]
    );
}
