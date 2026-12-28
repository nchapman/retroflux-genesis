//! Soft reset timing from GX gen_reset(0). The pinned Darwin build samples
//! rand() once per reset. Keep its Park–Miller stream local to each machine
//! so that restoring a checkpoint or running a second core is deterministic.
use crate::timing::Timing;
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

pub(crate) struct ResetClock(u32);

impl ResetClock {
    pub const NEW: Self = Self(1);
    const MAX: u64 = i32::MAX as u64;

    pub fn next(&mut self, timing: Timing) -> u64 {
        self.0 = (u64::from(self.0) * 16807 % Self::MAX) as u32;
        self.phase(timing)
    }

    pub fn phase(&self, timing: Timing) -> u64 {
        // Align the main CPU first, even on boards with only a Z80.
        timing.frame() * u64::from(self.0) / Self::MAX / 7 * 7
    }
}

impl State for ResetClock {
    const SIZE: usize = u32::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&self.0)
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let seed: u32 = r.read()?;
        if !(1..Self::MAX).contains(&u64::from(seed)) {
            return Err(Error::new(r.position(), Kind::Invariant("reset clock")));
        }
        Ok(Self(seed))
    }
}
