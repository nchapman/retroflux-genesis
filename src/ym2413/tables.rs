//! The chip's fixed settings and envelope patterns.

/// Steps over 16 samples. A rate takes four more bits from `fine` steps, which
/// spread one, two or three quarters of extra steps evenly.
const fn extra(fine: usize, quarter: usize) -> u8 {
    [0, 0b0010, 0b1010, 0b1110][fine] >> quarter & 1
}

/// Attack rates from here on jump to full volume, or never reach it if set
/// too late.
pub(super) const NEVER: u8 = 76;
const RATES: usize = 96;

const fn patterns(attack: bool) -> [[u8; 16]; RATES] {
    let mut table = [[0; 16]; RATES];
    let mut rate = 20;
    while rate < RATES {
        let (coarse, fine) = ((rate - 16) / 4, rate & 3);
        let mut i = 0;
        while i < 16 {
            let odd = i & 1 != 0;
            table[rate][i] = match (attack, coarse) {
                (_, ..12) | (false, 12) => {
                    if odd {
                        1
                    } else {
                        extra(fine, i / 2 % 4)
                    }
                }
                (true, 12..15) => (1 + extra(fine, i / 4)) << (coarse - 12),
                (true, _) => 0,
                (false, 13) => {
                    if odd {
                        1
                    } else {
                        extra(fine, i / 4)
                    }
                }
                (false, 14) => 1 + extra(fine, i / 4),
                (false, _) => 2,
            };
            i += 1;
        }
        rate += 1;
    }
    table
}

/// Sixteenths of the way to full volume.
pub(super) static ATTACK: [[u8; 16]; RATES] = patterns(true);
pub(super) static DECAY: [[u8; 16]; RATES] = patterns(false);

/// Slower rates take a step every so many samples, as a power of two.
pub(super) fn rate_shift(rate: u8) -> u8 {
    13_u8.saturating_sub(rate.saturating_sub(16) / 4)
}

/// Twice the multiple of a note's frequency.
pub(super) const MULTIPLE: [u8; 16] = [1, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 20, 24, 24, 30, 30];

/// A triangle, in 210 steps.
pub(super) fn tremolo(step: u16) -> u8 {
    let level = match step {
        0..7 => 0,
        7..107 => 1 + (step - 7) / 4,
        107..110 => 26,
        _ => 25 - (step - 110) / 4,
    };
    level as u8 / 2
}

/// Change to a doubled pitch, larger for higher notes.
pub(super) fn vibrato(pitch: u16, step: usize) -> i16 {
    let [most, some] = [pitch as i16, pitch as i16 / 2];
    [most, some, 0, -some, -most, -some, 0, some][step]
}

/// Attenuation at the highest octave, with 16 less for each one below.
pub(super) fn key_scaling(pitch: u16) -> u8 {
    const TOP: [u8; 16] = [
        0, 48, 64, 74, 80, 86, 90, 94, 96, 100, 102, 104, 106, 108, 110, 112,
    ];
    let octave = (pitch >> 9) as u8;
    TOP[usize::from(pitch >> 5 & 15)].saturating_sub(16 * (7 - octave))
}

/// Settings for registers 0 to 7. Instrument 0 is the program's own.
pub(super) const INSTRUMENTS: [[u8; 8]; 15] = [
    [0x71, 0x61, 0x1e, 0x17, 0xd0, 0x78, 0x00, 0x17],
    [0x13, 0x41, 0x1a, 0x0d, 0xd8, 0xf7, 0x23, 0x13],
    [0x13, 0x01, 0x99, 0x00, 0xf2, 0xc4, 0x11, 0x23],
    [0x31, 0x61, 0x0e, 0x07, 0xa8, 0x64, 0x70, 0x27],
    [0x32, 0x21, 0x1e, 0x06, 0xe0, 0x76, 0x00, 0x28],
    [0x31, 0x22, 0x16, 0x05, 0xe0, 0x71, 0x00, 0x18],
    [0x21, 0x61, 0x1d, 0x07, 0x82, 0x81, 0x10, 0x07],
    [0x23, 0x21, 0x2d, 0x14, 0xa2, 0x72, 0x00, 0x07],
    [0x61, 0x61, 0x1b, 0x06, 0x64, 0x65, 0x10, 0x17],
    [0x41, 0x61, 0x0b, 0x18, 0x85, 0xf7, 0x71, 0x07],
    [0x13, 0x01, 0x83, 0x11, 0xfa, 0xe4, 0x10, 0x04],
    [0x17, 0xc1, 0x24, 0x07, 0xf8, 0xf8, 0x22, 0x12],
    [0x61, 0x50, 0x0c, 0x05, 0xc2, 0xf5, 0x20, 0x42],
    [0x01, 0x01, 0x55, 0x03, 0xc9, 0x95, 0x03, 0x02],
    [0x61, 0x41, 0x89, 0x03, 0xf1, 0xe4, 0x40, 0x13],
];

/// The bass drum, then the hi-hat and snare, then the tom and cymbal.
pub(super) const DRUMS: [[u8; 8]; 3] = [
    [0x01, 0x01, 0x18, 0x0f, 0xdf, 0xf8, 0x6a, 0x6d],
    [0x01, 0x01, 0x00, 0x00, 0xc8, 0xd8, 0xa7, 0x48],
    [0x05, 0x01, 0x00, 0x00, 0xf8, 0xaa, 0x59, 0x55],
];
