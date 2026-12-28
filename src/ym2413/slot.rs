//! One of a channel's two sine wave generators.
use super::*;
use tables::{ATTACK, DECAY, NEVER, rate_shift};

/// An envelope counts as silent from here. The chip ignores the low bits.
const QUIET: u8 = 0x7c;
/// Too quiet to hear, with every attenuation added.
const INAUDIBLE: u16 = 176;

const OFF: u8 = 0;
const RELEASE: u8 = 1;
const SUSTAIN: u8 = 2;
const FALL: u8 = 3;
const RISE: u8 = 4;
/// A new note first silences the last one.
const DAMP: u8 = 5;

record!(pub(super) Slot {
    pub phase: u32,
    pub step: u32,
    pub multiple: u8,
    vibrato: bool,
    tremolo: bool,
    /// Hold the sustain level until the note ends.
    holds: bool,
    /// Play only the positive half of the wave.
    pub half: bool,
    feedback: u8,
    history: [i32; 2],

    /// Which sources hold the note.
    keys: u8,
    pub stage: u8,
    volume: u8,
    sustain_level: u8,
    /// Rates, of which there are four for each value of a register.
    attack: u8,
    decay: u8,
    release: u8,
    damp: u8,
    end: u8,
    /// How much faster this note's envelope is for its pitch.
    haste: u8,
    haste_shift: u8,

    pub level: u8,
    scaling_shift: u8,
    /// `level`, with more for higher notes.
    attenuation: u8,
});

impl Default for Slot {
    /// Until an instrument is loaded, nothing happens.
    fn default() -> Self {
        Self {
            phase: 0,
            step: 0,
            multiple: 0,
            vibrato: false,
            tremolo: false,
            holds: false,
            half: false,
            feedback: 0,
            history: [0; 2],
            keys: 0,
            stage: OFF,
            volume: 127,
            sustain_level: 0,
            attack: 0,
            decay: 0,
            release: 0,
            damp: 0,
            end: 0,
            haste: 0,
            haste_shift: 0,
            level: 0,
            scaling_shift: 0,
            attenuation: 0,
        }
    }
}

impl Slot {
    pub fn valid(&self) -> bool {
        self.multiple <= 30
            && (self.feedback == 0 || (9..16).contains(&self.feedback))
            && self.history.iter().all(|v| v.unsigned_abs() <= 2048)
            && self.stage <= DAMP
            && self.volume <= 127
            && [self.attack, self.decay, self.release]
                .iter()
                .all(|&rate| rate == 0 || (20..=76).contains(&rate))
            && self.damp <= 79
            && self.end <= 59
            && self.haste <= 15
            && self.haste_shift <= 2
            && self.scaling_shift < 32
            && self.level <= 127
            && self.attenuation <= 127 + 112
    }

    /// Stop at once, and play whole waves again.
    pub fn silence(&mut self) {
        self.half = false;
        self.stage = OFF;
        self.volume = 127;
    }

    pub fn silent(&self) -> bool {
        self.stage == OFF && self.history == [0; 2]
    }

    /// Position in the wave, of 1024. Higher bits are harmless.
    pub fn angle(&self) -> i32 {
        (self.phase >> 16) as i32
    }

    pub fn output(&self, angle: i32, tremolo: u8) -> i32 {
        if self.stage == OFF || self.half && angle & 0x200 != 0 {
            return 0;
        }
        let tremolo = if self.tremolo { tremolo } else { 0 };
        let quiet = u16::from(self.attenuation) + u16::from(self.volume) + u16::from(tremolo);
        if quiet >= INAUDIBLE {
            return 0;
        }
        wave(angle, i32::from(quiet) * 4) / 4
    }

    /// Bend this slot's own wave. Returns its last output, not this one.
    pub fn feed_back(&mut self, tremolo: u8) -> i32 {
        let [before, last] = self.history;
        let bend = if self.feedback == 0 {
            0
        } else {
            (before + last) << self.feedback >> 16
        };
        self.history = [last, self.output(self.angle() + bend, tremolo)];
        last
    }

    pub fn press(&mut self, source: u8, down: bool) {
        if down {
            if self.keys == 0 {
                self.stage = DAMP;
            }
            self.keys |= source;
        } else if self.keys != 0 {
            self.keys &= !source;
            if self.keys == 0 {
                self.stage = if self.volume >= QUIET { OFF } else { RELEASE };
            }
        }
    }

    /// Returns whether the last note has died away, which restarts the wave.
    pub fn advance_envelope(&mut self, count: u32, releases: bool, slow: bool) -> bool {
        match self.stage {
            DAMP if self.volume >= QUIET => {
                self.stage = RISE;
                if self.attack + self.haste >= NEVER {
                    self.volume = 0;
                }
                return true;
            }
            DAMP => self.volume += fall(self.damp, count),
            RISE if self.volume == 0 => self.stage = FALL,
            RISE => self.rise(count),
            FALL if self.volume & !7 == self.sustain_level => self.stage = SUSTAIN,
            FALL => self.fade(self.decay + self.haste, count),
            SUSTAIN if !self.holds => self.fade(self.release + self.haste, count),
            RELEASE if releases => self.fade(self.release_rate(slow), count),
            OFF => self.volume = 127,
            _ => (),
        }
        false
    }

    fn fade(&mut self, rate: u8, count: u32) {
        self.volume += fall(rate, count);
        if self.volume >= QUIET {
            self.stage = OFF;
        }
    }

    fn rise(&mut self, count: u32) {
        let rate = self.attack + self.haste;
        if rate >= NEVER {
            return;
        }
        if self.rises(rate, count) {
            let shift = attack_shift(rate);
            let factor = ATTACK[usize::from(rate)][(count >> shift & 15) as usize];
            let volume = i32::from(self.volume);
            self.volume = (volume + ((!volume * i32::from(factor)) >> 4)) as u8;
        }
    }

    /// How many samples from this one `advance_envelope` would do nothing for.
    pub fn calm(&self, count: u32, releases: bool, slow: bool) -> u32 {
        const FOREVER: u32 = u32::MAX;
        let until = |rate| count.wrapping_neg() & ((1 << rate_shift(rate)) - 1);
        let rate = match self.stage {
            OFF if self.volume == 127 => return FOREVER,
            RISE if self.volume != 0 => {
                let rate = self.attack + self.haste;
                return match until(rate) {
                    _ if rate >= NEVER => FOREVER,
                    _ if self.rises(rate, count) => 0,
                    samples => samples,
                };
            }
            _ if self.volume >= QUIET => return 0,
            DAMP => self.damp,
            FALL if self.volume & !7 != self.sustain_level => self.decay + self.haste,
            SUSTAIN if self.holds => return FOREVER,
            SUSTAIN => self.release + self.haste,
            RELEASE if !releases => return FOREVER,
            RELEASE => self.release_rate(slow),
            _ => return 0,
        };
        until(rate)
    }

    fn release_rate(&self, slow: bool) -> u8 {
        if self.holds && !slow {
            self.release + self.haste
        } else {
            self.end
        }
    }

    /// Whether an attack moves on this sample. The slowest ones still do on
    /// four samples in a row.
    fn rises(&self, rate: u8, count: u32) -> bool {
        count & ((1 << attack_shift(rate)) - 1) & !3 == 0
    }

    /// Phase step of a pitch at one of the steps of vibrato.
    pub fn turn(&self, pitch: u16, vibrato: usize) -> u32 {
        if self.vibrato {
            let bend = tables::vibrato(pitch >> 6 & 7, vibrato);
            if bend != 0 {
                let pitch = (pitch * 2).wrapping_add_signed(bend);
                return frequency(pitch) * u32::from(self.multiple);
            }
        }
        self.step
    }

    pub fn set_oscillator(&mut self, value: u8) {
        self.multiple = tables::MULTIPLE[usize::from(value & 15)];
        self.haste_shift = if value & 0x10 != 0 { 0 } else { 2 };
        self.holds = value & 0x20 != 0;
        self.vibrato = value & 0x40 != 0;
        self.tremolo = value & 0x80 != 0;
    }

    pub fn retune(&mut self, pitch: u16, sustain: bool) {
        self.step = frequency(pitch * 2) * u32::from(self.multiple);
        self.haste = (pitch >> 8) as u8 >> self.haste_shift;
        self.damp = 64 + self.haste;
        self.end = if sustain { 36 } else { 44 } + self.haste;
    }

    pub fn set_feedback(&mut self, value: u8) {
        self.feedback = if value == 0 { 0 } else { value + 8 };
    }

    /// How fast higher notes get quieter.
    pub fn set_key_scaling(&mut self, value: u8) {
        self.scaling_shift = if value == 0 { 31 } else { 3 - value };
    }

    pub fn weigh(&mut self, pitch: u16) {
        let scaling = u32::from(tables::key_scaling(pitch)) >> self.scaling_shift;
        self.attenuation = self.level + scaling as u8;
    }

    pub fn set_attack_decay(&mut self, value: u8) {
        self.attack = rate(value >> 4);
        self.decay = rate(value & 15);
    }

    pub fn set_sustain_release(&mut self, value: u8) {
        self.sustain_level = value >> 4 << 3;
        self.release = rate(value & 15);
    }
}

fn rate(value: u8) -> u8 {
    if value == 0 { 0 } else { 16 + 4 * value }
}

fn attack_shift(rate: u8) -> u8 {
    if rate >= 64 { 0 } else { rate_shift(rate) }
}

fn fall(rate: u8, count: u32) -> u8 {
    let shift = rate_shift(rate);
    if count & ((1 << shift) - 1) == 0 {
        DECAY[usize::from(rate)][(count >> shift & 15) as usize]
    } else {
        0
    }
}

/// Phase step of a pitch that has one more bit of precision.
fn frequency(pitch: u16) -> u32 {
    let octave = pitch >> 10 & 7;
    u32::from(pitch & 0x3ff) << 12 >> (7 - octave)
}
