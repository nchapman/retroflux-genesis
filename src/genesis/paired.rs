//! The sub CPU's bus while the main CPU is also due to run, from the CPUs'
//! synchronization in GX scd.c. See the `mcd` module for its license.
use super::Genesis;
use crate::{
    m68k,
    mcd::{Io, Shared, meets_main},
};

/// Everything on both CPUs' buses, for one instruction of the sub CPU.
pub(super) struct Paired<'a> {
    console: &'a mut Genesis,
}

impl<'a> Paired<'a> {
    /// `None` without a CD unit.
    pub fn new(console: &'a mut Genesis) -> Option<Self> {
        console.bus.mcd.is_some().then_some(Self { console })
    }

    fn io(&self) -> &Io {
        &self.console.bus.mcd.as_ref().expect("checked in new").io
    }

    fn io_mut(&mut self) -> &mut Io {
        &mut self.console.bus.mcd.as_mut().expect("checked in new").io
    }

    /// Let the main CPU catch up with an access to a register that it shares.
    fn meet(&mut self, at: u64, a: u32, access: Shared) {
        if meets_main(a, access)
            && let Some(mcd) = &self.console.bus.mcd
            && !mcd.main_sleeps()
        {
            let now = mcd.main_time(at);
            self.console.run_main::<true>(now);
        }
    }

    /// Start the main CPU if a write has just released it.
    fn wake_main(&mut self) {
        if let Some(mcd) = &mut self.console.bus.mcd
            && let Some(at) = mcd.released()
        {
            self.console.wake_main(at);
        }
    }
}

impl m68k::Bus for Paired<'_> {
    fn instruction(&mut self, at: u64, duration: u64) {
        self.io_mut().instruction(at, duration);
    }

    fn fetch16(&mut self, at: u64, a: u32, pc: u32) -> u16 {
        self.io_mut().fetch16(at, a, pc)
    }

    fn read8(&mut self, at: u64, a: u32, pc: u32) -> u8 {
        self.io_mut().read8(at, a, pc)
    }

    fn read16(&mut self, at: u64, a: u32, pc: u32) -> u16 {
        self.meet(at, a, Shared::ReadWord);
        self.io_mut().read16(at, a, pc)
    }

    fn write8(&mut self, at: u64, a: u32, value: u8) {
        self.meet(at, a, Shared::Write);
        self.io_mut().write8(at, a, value);
        self.wake_main();
    }

    fn write16(&mut self, at: u64, a: u32, value: u16) {
        self.meet(at, a, Shared::Write);
        self.io_mut().write16(at, a, value);
        self.wake_main();
    }

    fn phase(&self, ticks: u64) -> u64 {
        self.io().phase(ticks)
    }

    fn irq(&self) -> u8 {
        self.io().irq()
    }

    fn unmasked_irq(&self) -> u8 {
        self.io().unmasked_irq()
    }

    fn request(&mut self, level: u8) {
        self.io_mut().request(level);
    }

    fn slice_end(&self) -> u64 {
        self.io().slice_end()
    }

    fn acknowledge(&mut self, level: u8) {
        self.io_mut().acknowledge(level);
    }

    // Waiting loops aren't skipped here: the main CPU can change what they
    // read at any time.

    fn counted(&mut self) {
        self.io_mut().counted();
    }

    fn withheld(&self) -> bool {
        self.io().withheld()
    }

    fn unanswered(&self) -> bool {
        self.io().unanswered()
    }
}
