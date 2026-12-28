//! Mode 5 pattern rows (GX vdp_render.c, update_bg_pattern_cache_m5).
//! Unlike GX's dirty list, expand changed rows immediately. One orientation
//! suffices: Y flip selects a row and X flip reverses its eight byte lanes.
use super::{Reader, Result, State, Words, Writer};

pub(super) struct Vram {
    words: Words<32768>,
    patterns: Box<[u64; 16384]>,
}

impl Default for Vram {
    fn default() -> Self {
        Self {
            words: Words::default(),
            patterns: crate::boxed(),
        }
    }
}

impl Vram {
    pub(super) fn words(&self) -> &[u16; 32768] {
        &self.words.0
    }

    pub(super) fn pattern(&self, row: usize) -> u64 {
        #[cfg(feature = "profile")]
        crate::profile::pattern_read(row);
        self.patterns[row]
    }

    pub(super) fn write(&mut self, index: usize, value: u16) {
        if self.words.0[index] != value {
            #[cfg(feature = "profile")]
            crate::profile::pattern_changed(index);
            self.words.0[index] = value;
            let row = index / 2;
            self.patterns[row] = expand(self.words.0[2 * row], self.words.0[2 * row + 1]);
        }
    }

    // Switching modes permutes the address lines in each 1 KiB block of
    // the first 16 KiB. Read from a snapshot while updating both views.
    pub(super) fn remap(&mut self, mode5: bool) {
        for base in (0..8192).step_by(512) {
            let mut old = [0; 512];
            old.copy_from_slice(&self.words.0[base..base + 512]);
            for (i, &word) in old.iter().enumerate() {
                let index = if mode5 {
                    ((i << 1) & 511) | (i >> 8)
                } else {
                    (i >> 1) | ((i & 1) << 8)
                };
                self.write(base + index, word);
            }
        }
    }
}

// Spread the eight color nibbles into byte lanes, without palette or priority.
fn expand(hi: u16, lo: u16) -> u64 {
    let halves = u64::from(hi) << 32 | u64::from(lo);
    let bytes = (halves | halves << 8) & 0x00ff_00ff_00ff_00ff;
    (bytes | bytes << 4) & 0x0f0f_0f0f_0f0f_0f0f
}

impl State for Vram {
    const SIZE: usize = Words::<32768>::SIZE;

    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        self.words.encode(w)
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let words = Words::<32768>::decode(r)?;
        let mut patterns: Box<[u64; 16384]> = crate::boxed();
        for (row, &[hi, lo]) in patterns.iter_mut().zip(words.0.as_chunks().0) {
            *row = expand(hi, lo);
        }
        Ok(Self { words, patterns })
    }
}
