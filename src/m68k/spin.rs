//! Skips the repeats of a loop that waits for memory to change.
//!
//! The CPUs take turns, so memory that one of them polls can only change
//! between its timeslices. Once a pass of a short loop has changed no register
//! and done nothing but read memory, every later pass in the timeslice is
//! the same, and only its time has to be accounted for.
//!
//! The sub CPU's bus also knows when its memory can change between
//! timeslices, and undoes nothing by allowing writes that a pass takes back,
//! such as return addresses. That CPU can park at the start of a pass until
//! something disturbs it.
use super::{Bus, Cpu};

/// Longest loop worth watching, in instructions.
const LONGEST: usize = 16;
/// The furthest that a watched loop jumps back, in bytes.
pub(super) const REACH: u32 = 1024;
/// The most loops to let by, as a power of two, before trying again.
const PATIENCE: u32 = 5;
/// The length of a pass that has yet to start.
const UNSTARTED: usize = LONGEST + 1;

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
    /// How many passes in a row were not worth it, and how many more to let
    /// by. Most loops do work, and watching those is a waste.
    failures: u32,
    ignored: u32,
    /// When the pass began, and how long it took if the CPU is parked.
    start: u64,
    parked: Option<u64>,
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
            len: UNSTARTED,
            failures: 0,
            ignored: 0,
            start: 0,
            parked: None,
        }
    }
}

impl Spin {
    /// The last pass was not a wait, so expect the same of the next few. The
    /// first failure is forgiven: a wait can take a pass to settle.
    fn fail(&mut self) {
        self.failures = (self.failures + 1).min(PATIENCE);
        self.ignored = (1 << self.failures) - 2;
        self.len = UNSTARTED;
        self.watching = false;
    }
}

impl<const SUB: bool> Cpu<SUB> {
    /// Note a jump back that could close a loop.
    #[inline]
    pub(super) fn loop_back(&mut self) {
        if self.spin.ignored > 0 {
            self.spin.ignored -= 1;
            return;
        }
        self.spin.looped = true;
        self.spin.watching = !cfg!(feature = "diagnostics");
    }

    /// Give up on a loop whose instructions vary in time.
    pub(super) fn unwatch(&mut self) {
        // Without refreshes, the same instruction always takes the same time.
        if !SUB && self.spin.watching {
            self.spin.len = LONGEST;
        }
    }

    /// Follow an instruction that began at `start`.
    #[inline]
    pub(super) fn watch(&mut self, bus: &mut impl Bus, start: u64) {
        if SUB {
            if self.spin.looped {
                self.end_pass(bus);
            }
        } else if self.spin.watching {
            self.time_pass(bus, start);
        }
    }

    /// Compare the CPU with how it was when the pass began. Passes have no
    /// limit on their length here, as only the whole has to be timed.
    #[inline(never)]
    fn end_pass(&mut self, bus: &mut impl Bus) {
        self.spin.looped = false;
        if self.spin.len == 0 {
            if self.unchanged() {
                self.spin.failures = 0;
                let time = self.ticks - self.spin.start;
                if bus.can_park(self.ticks) {
                    self.spin.parked = Some(time);
                    return;
                }
                let end = bus.steady_until(self.ticks);
                if self.ticks < end {
                    let skipped = (end - 1 - self.ticks) / time * time;
                    self.ticks += skipped;
                    bus.skipped(skipped);
                }
            } else {
                self.spin.fail();
            }
        }
        if self.spin.ignored == 0 {
            self.start_pass(bus);
        }
    }

    fn unchanged(&self) -> bool {
        let spin = &self.spin;
        spin.pc == self.pc
            && spin.sr == self.sr
            && spin.r == self.r
            && spin.other_sp == self.other_sp
    }

    /// Whether every pass is the same until something disturbs the CPU.
    pub(crate) fn parked(&self) -> bool {
        self.spin.parked.is_some()
    }

    /// Stop being parked. Account for every pass that ends before `end`, and
    /// leave the last one to run.
    pub(crate) fn unpark(&mut self, bus: &mut impl Bus, end: u64) {
        if let Some(time) = self.spin.parked.take() {
            let skipped = end.saturating_sub(self.ticks + 1) / time * time;
            self.ticks += skipped;
            bus.skipped(skipped);
            self.spin.len = UNSTARTED;
            self.spin.watching = false;
        }
    }

    #[inline(never)]
    fn time_pass(&mut self, bus: &mut impl Bus, start: u64) {
        let spin = &mut self.spin;
        let looped = std::mem::take(&mut spin.looped);
        let Some(cost) = spin.costs.get_mut(spin.len) else {
            if spin.len != UNSTARTED {
                spin.fail();
            }
            if looped && spin.ignored == 0 {
                self.start_pass(bus);
            }
            return;
        };
        *cost = self.ticks.wrapping_sub(start) as u32;
        spin.len += 1;
        if looped {
            if self.unchanged() {
                self.spin.failures = 0;
                let end = bus.steady_until(self.ticks);
                if self.ticks < end {
                    let before = self.ticks;
                    self.skip_passes(end);
                    bus.skipped(self.ticks - before);
                }
            } else {
                self.spin.fail();
            }
            if self.spin.ignored == 0 {
                self.start_pass(bus);
            }
        }
    }

    fn start_pass(&mut self, bus: &mut impl Bus) {
        self.spin.pc = self.pc;
        self.spin.sr = self.sr;
        self.spin.r = self.r;
        self.spin.other_sp = self.other_sp;
        self.spin.start = self.ticks;
        self.spin.len = 0;
        self.spin.watching = true;
        bus.watch(self.ticks);
    }

    /// Account for every pass that ends before `end`.
    fn skip_passes(&mut self, end: u64) {
        let costs = &self.spin.costs[..self.spin.len];
        loop {
            let (mut ticks, mut refresh) = (self.ticks, self.refresh);
            for &cost in costs {
                if ticks >= refresh {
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
        // tst.b $400.w; beq.w
        check(&[0x4a38, 0x0400, 0x6700, 0xfffa, COUNT[0], COUNT[1]], true);
        // moveq #0,d0; move.b $400.w,d0; btst #0,d0; beq
        let code = [0x7000, 0x1038, 0x0400, 0x0800, 0, 0x67f4];
        check(&[&code[..], &COUNT].concat(), true);
    }

    #[test]
    fn a_wait_after_a_long_working_loop_is_still_skipped() {
        // moveq #0,d1; addq.w #1,d1; cmpi.w #80,d1; bne, then tst.b $400.w; beq
        let code = [0x7200, 0x5241, 0x0c41, 80, 0x66f8, 0x4a38, 0x0400, 0x67fa];
        check(&[&code[..], &COUNT].concat(), true);
    }

    #[test]
    fn a_long_wait_that_jumps_far_back_is_skipped() {
        // tst.b $400.w; bne to the end; ten NOPs; bra.w over 200 more words,
        // which jumps back to the start
        let mut code = vec![0x4a38, 0x0400, 0x6600, 2 * 215];
        code.extend([0x4e71; 10]);
        code.extend([0x6000, 2 * 201]);
        code.resize(216, 0x4e71);
        code.extend([0x6000, 0u16.wrapping_sub(2 * 217)]);
        code.extend(COUNT);
        check(&code, true);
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
