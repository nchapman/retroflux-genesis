use super::{Error, Kind, Reader, Result, State, Writer, tables};

const OFF: u8 = 0;
const RELEASE: u8 = 1;
const SUSTAIN: u8 = 2;
const DECAY: u8 = 3;
const ATTACK: u8 = 4;

record!(pub(super) Operator {
    tuning: u8,
    level: u8,
    attack: u8,
    decay: u8,
    sustain: u8,
    release: u8,
    shape: u8,
    phase: u32,
    key_scale: u8,
    keyed: bool,
    inverted: bool,
    stage: u8,
    volume: i32,
});

impl Default for Operator {
    fn default() -> Self {
        Self {
            tuning: 0,
            level: 0,
            attack: 0,
            decay: 0,
            sustain: 0,
            release: 0,
            shape: 0,
            phase: 0,
            key_scale: 0,
            keyed: false,
            inverted: false,
            stage: OFF,
            volume: 1023,
        }
    }
}

fn key_code(freq: u16) -> u8 {
    let note = match freq >> 7 & 15 {
        0..=6 => 0,
        7 => 1,
        8 => 2,
        _ => 3,
    };
    ((freq >> 11) as u8) * 4 + note
}

fn rate(reg: u8) -> u8 {
    match reg & 31 {
        0 => 0,
        v => 32 + 2 * v,
    }
}

// Low rates skip envelope clocks; high rates increase the size of each step.
fn increment(rate: u8, clock: u16) -> Option<i32> {
    const SLOW: [[i32; 8]; 4] = [
        [0, 1, 0, 1, 0, 1, 0, 1],
        [0, 1, 0, 1, 1, 1, 0, 1],
        [0, 1, 1, 1, 0, 1, 1, 1],
        [0, 1, 1, 1, 1, 1, 1, 1],
    ];
    const FAST: [[i32; 8]; 4] = [
        [1; 8],
        [1, 1, 1, 2, 1, 1, 1, 2],
        [1, 2, 1, 2, 1, 2, 1, 2],
        [1, 2, 2, 2, 1, 2, 2, 2],
    ];
    let shift = 11u8.saturating_sub(rate.saturating_sub(32) / 4);
    if clock & ((1 << shift) - 1) != 0 {
        return None;
    }
    let index = usize::from((clock >> shift) & 7);
    let row = usize::from(rate & 3);
    Some(match rate {
        0..=33 => 0,
        34..=79 => SLOW[row][index],
        80..=91 => FAST[row][index] << ((rate - 80) / 4),
        _ => 8,
    })
}

impl Operator {
    fn valid(&self) -> bool {
        self.stage <= ATTACK
            && (0..=1023).contains(&self.volume)
            && self.key_scale <= 31
            && self.level <= 127
    }

    pub(super) fn write(&mut self, address: u8, value: u8) {
        match address >> 4 {
            3 => self.tuning = value,
            4 => self.level = value & 127,
            5 => self.attack = value,
            6 => self.decay = value,
            7 => self.sustain = value,
            8 => {
                self.release = value;
                self.check_sustain();
            }
            9 => self.shape = value,
            _ => (),
        }
    }

    fn check_sustain(&mut self) {
        let target = match self.release >> 4 {
            15 => 992,
            v => i32::from(v) * 32,
        };
        if self.stage == DECAY && self.volume >= target {
            self.stage = SUSTAIN;
        }
    }

    fn ssg(&self) -> bool {
        self.shape & 8 != 0
    }

    fn negative(&self) -> bool {
        self.inverted ^ (self.shape & 4 != 0)
    }

    fn attenuation(&self) -> i32 {
        if self.ssg() && self.stage > RELEASE && self.negative() {
            (512 - self.volume) & 1023
        } else {
            self.volume
        }
    }

    fn start_attack(&mut self) {
        if rate(self.attack) + self.key_scale >= 94 {
            self.volume = 0;
        }
        self.stage = if self.volume == 0 { DECAY } else { ATTACK };
        self.check_sustain();
    }

    fn transition(&mut self, on: bool) {
        if on {
            self.phase = 0;
            self.inverted = false;
            self.start_attack();
        } else if self.stage > RELEASE {
            self.volume = self.attenuation();
            self.stage = RELEASE;
            if self.ssg() && self.volume >= 512 {
                self.silence();
            }
        }
    }

    pub(super) fn key(&mut self, on: bool, csm: bool) {
        if !csm && self.keyed != on {
            self.transition(on);
        }
        self.keyed = on;
    }

    pub(super) fn csm(&mut self, on: bool) {
        if !self.keyed {
            self.transition(on);
        }
    }

    #[cfg(test)]
    pub(super) fn position(&self) -> (u32, u8, i32) {
        (self.phase, self.key_scale, self.volume)
    }

    pub(super) fn off(&self) -> bool {
        self.stage == OFF && self.volume == 1023
    }

    fn silence(&mut self) {
        self.volume = 1023;
        self.stage = OFF;
    }

    pub(super) fn check_shape(&mut self) {
        if !self.ssg() || self.volume < 512 || self.stage <= RELEASE {
            return;
        }
        let alternate = self.shape & 2 != 0;
        if self.shape & 1 != 0 {
            self.inverted |= alternate;
            if self.stage != ATTACK && !self.negative() {
                self.volume = 1023;
            }
        } else {
            if alternate {
                self.inverted = !self.inverted;
            } else {
                self.phase = 0;
            }
            if self.stage != ATTACK {
                self.start_attack();
            }
        }
    }

    pub(super) fn envelope(&mut self, clock: u16) {
        let base = match self.stage {
            ATTACK => rate(self.attack),
            DECAY => rate(self.decay),
            SUSTAIN => rate(self.sustain),
            RELEASE => 34 + 4 * (self.release & 15),
            _ => return,
        };
        let speed = base + self.key_scale;
        let Some(step) = increment(speed, clock) else {
            return;
        };
        if self.stage == ATTACK {
            // Selecting an instant attack mid-attack stalls it until the next key-on.
            if speed < 94 {
                self.volume += (!self.volume * step) >> 4;
            }
            if self.volume <= 0 {
                self.volume = 0;
                self.stage = DECAY;
                self.check_sustain();
            }
            return;
        }
        if self.ssg() {
            if self.volume < 512 {
                self.volume += step * 4;
            }
        } else {
            self.volume = (self.volume + step).min(1023);
        }
        if self.stage == RELEASE && self.volume >= if self.ssg() { 512 } else { 1023 } {
            self.silence();
        }
        self.check_sustain();
    }

    pub(super) fn output(&self, pm: i32, am: i32) -> i32 {
        let env = self.attenuation()
            + i32::from(self.level) * 8
            + if self.decay & 128 != 0 { am } else { 0 };
        if env >= 832 {
            return 0;
        }
        tables::wave((self.phase >> 10) as i32 + pm, env)
    }

    pub(super) fn refresh(&mut self, freq: u16) -> u32 {
        self.key_scale = key_code(freq) >> (3 - (self.attack >> 6));
        self.step(freq, 0, freq)
    }

    pub(super) fn step(&self, freq: u16, offset: i32, detune_freq: u16) -> u32 {
        let code = usize::from(key_code(detune_freq));
        let dt = tables::DETUNE[usize::from(self.tuning >> 4 & 3)][code];
        let dt = if self.tuning & 64 != 0 { -dt } else { dt };
        let fnum = (i32::from(freq) * 2 + offset) & 4095;
        let tuned = (((fnum << (freq >> 11)) >> 2) + dt) & 0x1ffff;
        let mul = i32::from(self.tuning & 15) * 2;
        ((tuned * mul.max(1)) >> 1) as u32
    }

    pub(super) fn advance(&mut self, step: u32) {
        self.phase = self.phase.wrapping_add(step);
    }
}
