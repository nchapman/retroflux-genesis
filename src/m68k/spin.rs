//! Skips the repeats of a loop that waits for memory to change.
//!
//! The CPUs take turns, so memory that one of them polls can only change
//! between its timeslices. Once a pass of a short loop has changed no register
//! and done nothing but read memory, every later pass in the timeslice is
//! the same, and only its time has to be accounted for.
use super::{Bus, Cpu};

/// Longest loop worth watching, in instructions.
const LONGEST: usize = 6;
/// The furthest that a watched loop jumps back, in bytes.
pub(super) const REACH: u32 = 128;

/// Derived from execution alone, so snapshots leave it out.
pub(super) struct Spin {
    /// A pass is being timed.
    watching: bool,
    /// The last instruction jumped back.
    looped: bool,
    pc: u32,
    sr: u16,
    r: [u32; 16],
    other_sp: u32,
    costs: [u32; LONGEST],
    /// How much of the pass is timed. A pass that can't be is always full.
    len: usize,
}

impl Default for Spin {
    fn default() -> Self {
        Self {
            watching: false,
            looped: false,
            pc: 0,
            sr: 0,
            r: [0; 16],
            other_sp: 0,
            costs: [0; LONGEST],
            len: LONGEST,
        }
    }
}

impl<const SUB: bool> Cpu<SUB> {
    /// Note a jump back that could close a loop.
    pub(super) fn loop_back(&mut self) {
        self.spin.looped = true;
        self.spin.watching = !cfg!(feature = "diagnostics");
    }

    /// Give up on a loop whose instructions vary in time.
    pub(super) fn unwatch(&mut self) {
        self.spin.len = LONGEST;
    }

    /// Follow an instruction that began at `start`.
    #[inline]
    pub(super) fn watch(&mut self, bus: &mut impl Bus, start: u64) {
        if self.spin.watching {
            self.time_pass(bus, start);
        }
    }

    #[inline(never)]
    fn time_pass(&mut self, bus: &mut impl Bus, start: u64) {
        let spin = &mut self.spin;
        let looped = std::mem::take(&mut spin.looped);
        let Some(cost) = spin.costs.get_mut(spin.len) else {
            spin.watching = looped;
            if looped {
                self.start_pass(bus);
            }
            return;
        };
        *cost = self.ticks.wrapping_sub(start) as u32;
        spin.len += 1;
        if looped {
            let end = bus.steady_until(self.ticks);
            if self.ticks < end
                && spin.pc == self.pc
                && spin.sr == self.sr
                && spin.r == self.r
                && spin.other_sp == self.other_sp
            {
                let before = self.ticks;
                self.skip_passes(end);
                bus.skipped(self.ticks - before);
            }
            self.start_pass(bus);
        }
    }

    fn start_pass(&mut self, bus: &mut impl Bus) {
        self.spin.pc = self.pc;
        self.spin.sr = self.sr;
        self.spin.r = self.r;
        self.spin.other_sp = self.other_sp;
        self.spin.len = 0;
        bus.watch(self.ticks);
    }

    /// Account for every pass that ends before `end`.
    fn skip_passes(&mut self, end: u64) {
        let costs = &self.spin.costs[..self.spin.len];
        loop {
            let (mut ticks, mut refresh) = (self.ticks, self.refresh);
            for &cost in costs {
                if !SUB && ticks >= refresh {
                    refresh = ticks + Self::REFRESH;
                    ticks += 2 * Self::CLOCK;
                }
                ticks += u64::from(cost);
            }
            if ticks >= end || costs.is_empty() {
                return;
            }
            (self.ticks, self.refresh) = (ticks, refresh);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Bus, Cpu};

    /// Plain memory below 0x800 and a device above it.
    #[derive(Default)]
    struct Memory {
        words: Vec<u16>,
        skips: bool,
        end: u64,
        disturbed: bool,
        reads: u64,
    }

    impl Bus for Memory {
        fn phase(&self, ticks: u64) -> u64 {
            crate::timing::Timing::default().phase(ticks)
        }
        fn read8(&mut self, at: u64, a: u32, pc: u32) -> u8 {
            self.read16(at, a & !1, pc).to_be_bytes()[a as usize & 1]
        }
        fn read16(&mut self, _at: u64, a: u32, _pc: u32) -> u16 {
            self.reads += 1;
            if a >= 0x800 {
                self.disturbed = true;
                return 0;
            }
            self.words.get(a as usize / 2).copied().unwrap_or(0)
        }
        fn write8(&mut self, _at: u64, _a: u32, _v: u8) {
            self.disturbed = true;
        }
        fn write16(&mut self, _at: u64, a: u32, v: u16) {
            self.disturbed = true;
            self.words[a as usize / 2] = v;
        }
        fn irq(&self) -> u8 {
            0
        }
        fn unmasked_irq(&self) -> u8 {
            0
        }
        fn request(&mut self, _level: u8) {}
        fn acknowledge(&mut self, _level: u8) {}
        fn slice_end(&self) -> u64 {
            self.end
        }
        fn watch(&mut self, _at: u64) {
            self.disturbed = false;
        }
        fn steady_until(&self, _at: u64) -> u64 {
            if self.skips && !self.disturbed {
                self.end
            } else {
                0
            }
        }
    }

    const FLAG: usize = 0x400;

    /// Run `code` in short timeslices, changing the flag it polls near the
    /// end. Returns how it ended and how much it read.
    fn run<const SUB: bool>(code: &[u16], skips: bool) -> ([u32; 16], u32, u64, u64) {
        let mut bus = Memory {
            words: vec![0; 0x400],
            skips,
            ..Memory::default()
        };
        bus.words[0x100..0x100 + code.len()].copy_from_slice(code);
        let mut cpu = Cpu::<SUB> {
            pc: 0x200,
            ..Cpu::default()
        };
        for slice in 1..40 {
            if slice == 30 {
                bus.words[FLAG / 2] = 0x0101;
            }
            bus.end = slice * 3420;
            bus.disturbed = true;
            while cpu.ticks < bus.end {
                cpu.step(&mut bus);
            }
        }
        (cpu.r, cpu.pc, cpu.ticks, bus.reads)
    }

    fn agree<const SUB: bool>(code: &[u16], shortens: bool) {
        let (slow, fast) = (run::<SUB>(code, false), run::<SUB>(code, true));
        assert_eq!((slow.0, slow.1, slow.2), (fast.0, fast.1, fast.2));
        if cfg!(not(feature = "diagnostics")) {
            assert_eq!(fast.3 * 2 < slow.3, shortens, "{} of {}", fast.3, slow.3);
        }
    }

    fn check(code: &[u16], shortens: bool) {
        agree::<false>(code, shortens);
        agree::<true>(code, shortens);
    }

    // Each program ends by counting in D7 forever.
    const COUNT: [u16; 2] = [0x5287, 0x60fc]; // addq.l #1,d7; bra

    #[test]
    fn a_polled_flag_is_noticed_at_the_same_time() {
        // tst.b $400.w; beq
        check(&[0x4a38, 0x0400, 0x67fa, COUNT[0], COUNT[1]], true);
        // moveq #0,d0; move.b $400.w,d0; btst #0,d0; beq
        let code = [0x7000, 0x1038, 0x0400, 0x0800, 0, 0x67f4];
        check(&[&code[..], &COUNT].concat(), true);
    }

    #[test]
    fn loops_with_effects_run_in_full() {
        // The counter changes a register.
        check(&COUNT, false);
        // tst.w $900.w reads a device.
        check(&[0x4a78, 0x0900, 0x67fa], false);
        // move.w d0,$500.w; bra
        check(&[0x31c0, 0x0500, 0x60fa], false);
    }
}
