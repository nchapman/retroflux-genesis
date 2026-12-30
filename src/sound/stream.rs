//! A second sound source with its own sample rate, from the same resampler as
//! `blip` (GX blip_add_delta_fast, blip_clocks_needed and blip_mix_samples).
//! See that module for its license.
use super::blip::UNIT;
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

/// A frame of output with room for a source that runs slightly ahead.
const CAPACITY: usize = 960;
/// Snapshots hold this many. Between frames, the rest are zero.
const SAVED: usize = 800;
/// Output samples in each of the Sega CD PCM chip's, whose 50 MHz clock it
/// divides by 1536. GX means to round this up, but its floating point rounds
/// it down first. That moves a few samples in each minute by one step.
pub(crate) const PCM_FACTOR: u64 = (UNIT as f64 * 44_100.0 / (50_000_000.0 / 1536.0)) as u64;
/// CD audio already has the output rate.
pub(crate) const CD_FACTOR: u64 = UNIT;

/// Level changes waiting to be mixed into the main resampler.
pub(crate) struct Stream<const FACTOR: u64> {
    offset: u64,
    buffer: Box<[[i32; 2]; CAPACITY]>,
}

impl<const FACTOR: u64> Default for Stream<FACTOR> {
    fn default() -> Self {
        Self {
            offset: FACTOR / 2,
            buffer: crate::boxed(),
        }
    }
}

impl<const FACTOR: u64> Stream<FACTOR> {
    pub(crate) fn add(&mut self, step: usize, delta: [i32; 2]) {
        if delta == [0, 0] {
            return;
        }
        let fixed = (step as u64 * FACTOR + self.offset) >> 32;
        let at = (fixed >> 20) as usize + 7;
        let fraction = ((fixed >> 5) & 0x7fff) as i32;
        let Some(cells) = self.buffer.get_mut(at..at + 2) else {
            return;
        };
        for side in 0..2 {
            let later = delta[side].wrapping_mul(fraction);
            cells[0][side] =
                cells[0][side].wrapping_add(delta[side].wrapping_mul(0x8000).wrapping_sub(later));
            cells[1][side] = cells[1][side].wrapping_add(later);
        }
    }

    /// Finish the steps added since the last call.
    pub(crate) fn end(&mut self, steps: usize) {
        self.offset += steps as u64 * FACTOR;
    }

    /// How many more steps it takes to have `samples` of output.
    pub(crate) fn steps_needed(&self, samples: usize) -> u64 {
        (samples as u64 * UNIT)
            .saturating_sub(self.offset)
            .div_ceil(FACTOR)
    }

    pub(super) fn take(&mut self, samples: usize, mix: &mut [[i32; 2]]) {
        for (total, delta) in mix[..samples].iter_mut().zip(&self.buffer[..samples]) {
            for side in 0..2 {
                total[side] = total[side].wrapping_add(delta[side]);
            }
        }
        self.offset -= samples as u64 * UNIT;
        self.buffer.copy_within(samples.., 0);
        self.buffer[CAPACITY - samples..].fill([0; 2]);
    }
}

impl<const FACTOR: u64> State for Stream<FACTOR> {
    const SIZE: usize = u64::SIZE + SAVED * <[i32; 2]>::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&self.offset)?;
        self.buffer[..SAVED]
            .iter()
            .try_for_each(|cell| w.write(cell))
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let offset = r.read()?;
        // A CPU that overran the frame takes its sound chip with it.
        if offset >= 32 * UNIT {
            return Err(Error::new(
                r.position(),
                Kind::Invariant("invalid stream phase"),
            ));
        }
        let mut stream = Self {
            offset,
            ..Self::default()
        };
        for cell in &mut stream.buffer[..SAVED] {
            *cell = r.read()?;
        }
        Ok(stream)
    }
}

#[test]
fn the_pcm_rate_rounds_as_in_gx() {
    // What GX's blip_set_rates calculates.
    assert_eq!(PCM_FACTOR, 6_101_260_602_379_434);
}

#[test]
fn a_step_is_split_between_the_samples_it_falls_between() {
    let mut stream = Stream::<CD_FACTOR>::default();
    assert_eq!(stream.steps_needed(2), 2);
    stream.add(1, [2, -2]);
    stream.end(2);
    assert_eq!(stream.steps_needed(2), 0);
    let mut mix = [[0; 2]; 12];
    stream.take(2, &mut mix);
    stream.take(0, &mut mix);
    assert_eq!(mix, [[0; 2]; 12]);
    let mut late = [[0; 2]; 12];
    stream.end(12);
    stream.take(12, &mut late);
    assert_eq!(late[6], [1 << 15, -(1 << 15)]);
    assert_eq!(late[7], [1 << 15, -(1 << 15)]);
}
