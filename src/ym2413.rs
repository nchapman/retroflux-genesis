//! YM2413 (OPLL) FM sound, sold for the Mark III and built into the Japanese
//! Master System. Rust port of Genesis Plus GX 51348f65738b0c75f4b8b4488fbc67645e3769af
//! core/sound/{ym2413,sound}.c. Notices cover this module and submodules.
/*
**
** File: ym2413.c - software implementation of YM2413
**                  FM sound generator type OPLL
**
** Copyright (C) 2002 Jarek Burczynski
**
** Version 1.0
**
** Modifications for Genesis Plus GX (EkeEke), 2011-2022
**
*/
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use crate::{sound::Sound, ym2612::wave};
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

mod slot;
mod tables;
use slot::Slot;

/// Master clocks in one sample.
const SAMPLE: u64 = 72 * 15;
const CHANNELS: usize = 9;
/// Samples in one cycle of tremolo and of vibrato.
const TREMOLO: u16 = 210 * 64;
const VIBRATO: u16 = 8 * 1024;
/// In the control register, takes the last three channels for drums.
const RHYTHM: u8 = 0x20;

/// The most samples to play at a time.
const BLOCK: usize = 64;

/// What the whole chip shares for a few samples.
#[derive(Clone, Copy)]
struct Clock {
    tremolo: u8,
    vibrato: usize,
    /// Of the first sample.
    count: u32,
}

record!(
    #[derive(Default)]
    Channel {
        slots: [Slot; 2],
        /// Three bits of octave and nine of frequency.
        pitch: u16,
        /// Release slowly.
        sustain: bool,
        /// Instrument in the high half. The volume is from the same write.
        instrument: u8,
    }
);

impl Channel {
    fn valid(&self) -> bool {
        self.pitch < 0x1000
    }

    fn silent(&self) -> bool {
        self.slots.iter().all(Slot::silent)
    }

    /// The modulator bends the carrier, one sample late.
    fn render(&mut self, tremolo: u8) -> i32 {
        let [modulator, carrier] = &mut self.slots;
        let bend = modulator.feed_back(tremolo);
        carrier.output(carrier.angle() + 2 * bend, tremolo)
    }

    /// Add this channel to some samples.
    fn play(&mut self, clock: Clock, levels: &mut [i32]) {
        let mut count = clock.count;
        let mut levels = levels.iter_mut();
        while levels.len() > 0 {
            let steps = self.steps(clock.vibrato);
            let calm = self.calm(count, false).min(levels.len());
            count = count.wrapping_add(calm as u32);
            let steady = levels.by_ref().take(calm);
            if self.silent() {
                steady.for_each(drop);
                self.turn(steps.map(|step| step.wrapping_mul(calm as u32)));
            } else {
                for level in steady {
                    *level += self.render(clock.tremolo);
                    self.turn(steps);
                }
            }
            if let Some(level) = levels.next() {
                *level += self.render(clock.tremolo);
                self.advance_envelopes(count, false);
                self.turn(steps);
                count = count.wrapping_add(1);
            }
        }
    }

    /// How many samples from this one leave both envelopes as they are.
    fn calm(&self, count: u32, drum: bool) -> usize {
        let [modulator, carrier] = &self.slots;
        let modulator = modulator.calm(count, drum, self.sustain);
        modulator.min(carrier.calm(count, true, self.sustain)) as usize
    }

    /// A modulator only releases its note when it is a drum. Otherwise it keeps
    /// its level.
    fn advance_envelopes(&mut self, count: u32, drum: bool) {
        let [modulator, carrier] = &mut self.slots;
        modulator.advance_envelope(count, drum, self.sustain);
        if carrier.advance_envelope(count, true, self.sustain) {
            modulator.phase = 0;
            carrier.phase = 0;
        }
    }

    /// How far each wave turns in a sample.
    fn steps(&self, vibrato: usize) -> [u32; 2] {
        self.slots
            .each_ref()
            .map(|slot| slot.turn(self.pitch, vibrato))
    }

    fn turn(&mut self, steps: [u32; 2]) {
        for (slot, step) in self.slots.iter_mut().zip(steps) {
            slot.phase = slot.phase.wrapping_add(step);
        }
    }

    fn retune(&mut self, slot: usize) {
        self.slots[slot].retune(self.pitch, self.sustain);
    }
}

record!(pub(crate) Ym2413 {
    channels: [Channel; CHANNELS],
    /// Registers 0 to 7, an instrument that programs can define.
    custom: [u8; 8],
    rhythm: u8,
    address: u8,
    /// The add-on's own switch between this chip and the console's.
    enabled: bool,
    count: u32,
    tremolo: u16,
    vibrato: u16,
    noise: u32,
    /// When the next sample is due.
    next: u64,
});

impl Ym2413 {
    pub fn new() -> Self {
        let mut chip = Self {
            channels: Default::default(),
            custom: [0; 8],
            rhythm: 0,
            address: 0,
            enabled: false,
            count: 0,
            tremolo: 0,
            vibrato: 0,
            noise: 1,
            next: 0,
        };
        for register in (0x10..0x40).rev() {
            chip.write_register(register, 0);
        }
        chip
    }

    /// As the console's reset line does. The low-frequency oscillators, the
    /// drum register and the add-on's switch carry on.
    pub fn reset(&mut self) {
        self.count = 0;
        self.noise = 1;
        self.custom = [0; 8];
        for register in (0x10..0x40).rev() {
            self.write_register(register, 0);
        }
        for channel in &mut self.channels {
            channel.slots.iter_mut().for_each(Slot::silence);
        }
    }

    fn valid(&self) -> bool {
        self.rhythm < 0x40 && self.tremolo < TREMOLO && self.vibrato < VIBRATO
    }

    pub fn at_boundary(&self, deadline: u64) -> bool {
        (deadline..deadline + 2 * SAMPLE).contains(&self.next)
    }

    pub fn status(&self) -> u8 {
        0xf8 | u8::from(self.enabled)
    }

    pub fn enable(&mut self, value: u8) {
        self.enabled = value & 1 != 0;
    }

    pub fn write_address(&mut self, value: u8) {
        self.address = value;
    }

    pub fn write_data(&mut self, at: u64, value: u8, sound: &mut Sound) {
        let end = sound.frame_end();
        self.run(at.min(end), sound);
        if at > end {
            // GX sound_update drops what a write that straddles the end of
            // the frame has clocked, and plays the next sample in its place.
            for _ in 0..self.due(at) {
                self.play(&mut [0]);
            }
        }
        self.write_register(self.address, value);
    }

    /// Play every sample due before a time.
    pub fn run(&mut self, at: u64, sound: &mut Sound) {
        while self.next < at {
            let mut levels = [0; BLOCK];
            let levels = &mut levels[..self.due(at).min(BLOCK)];
            self.play(levels);
            for level in levels {
                sound.fm(self.next, [*level; 2]);
                self.next += SAMPLE;
            }
        }
    }

    /// How many samples start before a time.
    fn due(&self, at: u64) -> usize {
        at.saturating_sub(self.next).div_ceil(SAMPLE) as usize
    }

    /// Add the next few samples to `levels`.
    fn play(&mut self, mut levels: &mut [i32]) {
        while !levels.is_empty() {
            let tremolo = (self.tremolo + 1) % TREMOLO;
            let vibrato = (self.vibrato + 1) % VIBRATO;
            let count = self.count.wrapping_add(1);
            // Neither changes its level for this long.
            let length = (64 - tremolo % 64).min(1024 - vibrato % 1024);
            let length = levels.len().min(length.into());
            let (steady, rest) = levels.split_at_mut(length);
            let clock = Clock {
                tremolo: tables::tremolo(tremolo / 64),
                vibrato: usize::from(vibrato / 1024),
                count,
            };
            self.play_steady(clock, steady);
            self.tremolo = tremolo + length as u16 - 1;
            self.vibrato = vibrato + length as u16 - 1;
            self.count = count.wrapping_add(length as u32 - 1);
            levels = rest;
        }
    }

    fn play_steady(&mut self, clock: Clock, levels: &mut [i32]) {
        let drums = self.rhythm & RHYTHM != 0;
        // No register changes during these samples, so each channel can take
        // its turn at all of them.
        let melodic = if drums { 6 } else { CHANNELS };
        for channel in &mut self.channels[..melodic] {
            channel.play(clock, levels);
        }
        if drums {
            self.play_drums(clock, levels);
        } else {
            for _ in 0..levels.len() {
                self.shift_noise();
            }
        }
        for level in levels {
            *level *= if self.enabled { 2 } else { 0 };
        }
    }

    fn play_drums(&mut self, clock: Clock, levels: &mut [i32]) {
        let steps: [_; 3] = std::array::from_fn(|i| self.channels[6 + i].steps(clock.vibrato));
        let mut calm = 0;
        let mut next = clock.count;
        for level in levels {
            let count = next;
            next = next.wrapping_add(1);
            *level += 2 * self.drums(clock.tremolo);
            let drums = &mut self.channels[6..];
            if calm == 0 {
                for channel in &mut *drums {
                    channel.advance_envelopes(count, true);
                }
                let each = drums.iter().map(|channel| channel.calm(next, true));
                calm = each.min().unwrap_or(0);
            } else {
                calm -= 1;
            }
            for (channel, steps) in drums.iter_mut().zip(steps) {
                channel.turn(steps);
            }
            self.shift_noise();
        }
    }

    fn shift_noise(&mut self) {
        if self.noise & 1 != 0 {
            self.noise ^= 0x80_0302;
        }
        self.noise >>= 1;
    }

    /// Four of the drums share the oscillators of two channels and noise.
    fn drums(&mut self, tremolo: u8) -> i32 {
        let [.., bass, seventh, eighth] = &mut self.channels;
        let noise = self.noise & 1 != 0;
        let [hat, snare] = &seventh.slots;
        let [tom, cymbal] = &eighth.slots;
        let bit = |slot: &Slot, bit: u32| slot.angle() >> bit & 1 != 0;
        let metal = bit(hat, 2) != bit(hat, 7) || bit(hat, 3) || bit(cymbal, 3) || bit(cymbal, 5);
        let hat_angle = match (metal, noise) {
            (true, true) => 0x2d0,
            (true, false) => 0x234,
            (false, true) => 0x34,
            (false, false) => 0xd0,
        };
        let snare_angle = if bit(hat, 8) { 0x200 } else { 0x100 } ^ (i32::from(noise) << 8);
        let cymbal_angle = if metal { 0x300 } else { 0x100 };
        bass.render(tremolo)
            + hat.output(hat_angle, tremolo)
            + snare.output(snare_angle, tremolo)
            + tom.output(tom.angle(), tremolo)
            + cymbal.output(cymbal_angle, tremolo)
    }

    fn write_register(&mut self, register: u8, value: u8) {
        // Channel registers repeat after the ninth.
        let channel = usize::from(register & 15) % CHANNELS;
        match register {
            0..=7 => {
                self.custom[usize::from(register)] = value;
                let melodic = if self.rhythm & RHYTHM != 0 {
                    6
                } else {
                    CHANNELS
                };
                for channel in &mut self.channels[..melodic] {
                    if channel.instrument < 0x10 {
                        channel.define(register, value);
                    }
                }
            }
            0x0e => self.write_rhythm(value),
            0x10..=0x1f => {
                let pitch = self.channels[channel].pitch & 0xf00 | u16::from(value);
                self.channels[channel].set_pitch(pitch);
            }
            0x20..=0x2f => {
                let c = &mut self.channels[channel];
                for slot in &mut c.slots {
                    slot.press(1, value & 0x10 != 0);
                }
                c.sustain = value & 0x20 != 0;
                c.set_pitch(u16::from(value & 15) << 8 | c.pitch & 0xff);
            }
            0x30..=0x3f => self.write_instrument(channel, value),
            _ => (),
        }
    }

    fn write_instrument(&mut self, index: usize, value: u8) {
        let settings = self.instrument(value >> 4);
        let channel = &mut self.channels[index];
        channel.set_level(1, (value & 15) << 3);
        if index >= 6 && self.rhythm & RHYTHM != 0 {
            if index > 6 {
                channel.set_level(0, (value >> 4) << 3);
            }
        } else if (channel.instrument ^ value) & 0xf0 != 0 {
            channel.instrument = value;
            channel.load(settings);
        }
    }

    fn instrument(&self, number: u8) -> [u8; 8] {
        match number {
            0 => self.custom,
            n => tables::INSTRUMENTS[usize::from(n) - 1],
        }
    }

    fn write_rhythm(&mut self, value: u8) {
        let drums = value & RHYTHM != 0;
        if (self.rhythm ^ value) & RHYTHM != 0 {
            for i in 6..CHANNELS {
                let instrument = self.channels[i].instrument;
                if drums {
                    self.channels[i].load(tables::DRUMS[i - 6]);
                    if i > 6 {
                        // The hi-hat and tom take their volume from here.
                        self.channels[i].set_level(0, (instrument >> 4) << 3);
                    }
                } else {
                    let settings = self.instrument(instrument >> 4);
                    self.channels[i].load(settings);
                }
            }
        }
        for (channel, slot, bit) in [
            (6, 0, 4),
            (6, 1, 4),
            (7, 0, 0),
            (7, 1, 3),
            (8, 0, 2),
            (8, 1, 1),
        ] {
            let down = drums && value >> bit & 1 != 0;
            self.channels[channel].slots[slot].press(2, down);
        }
        self.rhythm = value & 0x3f;
    }
}

impl Channel {
    fn load(&mut self, settings: [u8; 8]) {
        for (register, value) in settings.into_iter().enumerate() {
            self.define(register as u8, value);
        }
    }

    /// Set one register of an instrument.
    fn define(&mut self, register: u8, value: u8) {
        let slot = usize::from(register & 1);
        match register {
            0 | 1 => {
                self.slots[slot].set_oscillator(value);
                self.retune(slot);
            }
            2 => {
                self.slots[0].set_key_scaling(value >> 6);
                self.set_level(0, (value & 0x3f) << 1);
            }
            3 => {
                self.slots[0].half = value & 8 != 0;
                self.slots[0].set_feedback(value & 7);
                self.slots[1].half = value & 16 != 0;
                self.slots[1].set_key_scaling(value >> 6);
                self.slots[1].weigh(self.pitch);
            }
            4 | 5 => self.slots[slot].set_attack_decay(value),
            _ => self.slots[slot].set_sustain_release(value),
        }
    }

    fn set_level(&mut self, slot: usize, level: u8) {
        self.slots[slot].level = level;
        self.slots[slot].weigh(self.pitch);
    }

    fn set_pitch(&mut self, pitch: u16) {
        if self.pitch != pitch {
            self.pitch = pitch;
            for slot in 0..2 {
                self.slots[slot].weigh(pitch);
                self.retune(slot);
            }
        }
    }
}

#[cfg(test)]
mod tests;
