//! MC68000, ported from Genesis Plus GX core/m68k (Musashi 3.32,
//! Karl Stenerud, modified by Eke-Eke), 51348f65738b0c75f4b8b4488fbc67645e3769af.
//! Rust decoder and per-instance state; see m68k/NOTICE for license terms.
//! Like GX, timestamp data accesses at instruction dispatch (after refresh),
//! not at separate microcycles. The clock never resets at a frame boundary.

mod alu;
mod control;
mod decode;
mod ea;
mod spin;
#[cfg(test)]
mod tests;
mod timing;

use ea::{Ea, Size, Size::*};
use retroflux_state::{Reader, State, Writer};

#[used]
static MUSASHI_NOTICE: &[u8; include_bytes!("m68k/NOTICE").len()] = include_bytes!("m68k/NOTICE");

pub(crate) trait Bus {
    #[cfg(feature = "diagnostics")]
    fn trace_pc(&mut self, _pc: Option<u32>) {}
    #[cfg(feature = "diagnostics")]
    fn trace_refresh(&mut self, _at: u64, _wait: u64) {}
    fn instruction(&mut self, _at: u64, _duration: u64) {}
    /// Read a word of the program.
    fn fetch16(&mut self, at: u64, addr: u32, pc: u32) -> u16 {
        self.read16(at, addr, pc)
    }
    fn read8(&mut self, at: u64, addr: u32, pc: u32) -> u8;
    fn read16(&mut self, at: u64, addr: u32, pc: u32) -> u16;
    fn write8(&mut self, at: u64, addr: u32, value: u8);
    fn write16(&mut self, at: u64, addr: u32, value: u16);
    /// Clocks since the start of a frame, when GX restarts a CPU's count.
    fn phase(&self, ticks: u64) -> u64;
    fn irq(&self) -> u8;
    /// The level of a pending IRQ enabled by this instruction, or zero. It
    /// reaches `irq` only through `request`.
    fn unmasked_irq(&self) -> u8;
    fn request(&mut self, level: u8);
    fn slice_end(&self) -> u64;
    fn acknowledge(&mut self, level: u8);
    /// Begin to notice accesses with side effects or changing results.
    fn watch(&mut self, _at: u64) {}
    /// Until when doing the same again as since `watch` can change nothing.
    /// Zero for the rest of a pass that a new timeslice interrupts.
    fn steady_until(&self, _at: u64) -> u64 {
        0
    }
    /// Whether they give the same results until something disturbs the CPU,
    /// so that it needn't run at all.
    fn can_park(&self, _at: u64) -> bool {
        false
    }
    /// That much time has passed in doing the same again.
    fn skipped(&mut self, _time: u64) {}
    /// The CPU has counted in a data register, so that a loop it is in ends
    /// by itself. Skipping such a loop would lose time.
    fn counted(&mut self) {}
    /// Whether some memory won't answer the next instruction.
    fn withheld(&self) -> bool {
        false
    }
    /// Whether the instruction met memory that never answered. The CPU then
    /// starts it again later, as if it had not run.
    fn unanswered(&self) -> bool {
        false
    }
}

/// Main CPU cycle in master clocks.
const CLOCK: u64 = 7;
const ADDRESS: u32 = 0xff_ffff;
const SP: usize = 15;
const S: u16 = 0x2000;
const X: u16 = 16;
const N: u16 = 8;
const Z: u16 = 4;
const V: u16 = 2;
const C: u16 = 1;
const CCR: u16 = X | N | Z | V | C;

/// The main CPU, or with `SUB` the Mega CD's, which GX builds separately
/// (s68k.h, s68kconf.h): it has its own clock and static RAM, does not
/// prefetch or trap odd addresses, and completes TAS.
pub(crate) struct Cpu<const SUB: bool> {
    pub(crate) ticks: u64,
    refresh: u64,
    // D0..D7, A0..A7. A7 always holds the active stack pointer.
    r: [u32; 16],
    other_sp: u32,
    pc: u32,
    sr: u16,
    pref_addr: u32,
    pref_word: u16,
    stopped: bool,
    halted: bool,
    address_frame: bool,
    non_instruction: bool,
    delayed_irq: u8,
    spin: spin::Spin,
}

pub(crate) type M68k = Cpu<false>;
pub(crate) type SubM68k = Cpu<true>;

impl<const SUB: bool> Default for Cpu<SUB> {
    fn default() -> Self {
        Self {
            ticks: 0,
            refresh: if SUB { 0 } else { Self::REFRESH },
            r: [0; 16],
            other_sp: 0,
            pc: 0,
            // GX initializes its inverted zero flag to zero.
            sr: Z,
            pref_addr: u32::MAX,
            pref_word: 0,
            stopped: false,
            halted: false,
            address_frame: false,
            non_instruction: false,
            delayed_irq: 0,
            spin: spin::Spin::default(),
        }
    }
}

impl<const SUB: bool> State for Cpu<SUB> {
    const SIZE: usize = 2 * u64::SIZE + 19 * u32::SIZE + 2 * u16::SIZE + 4 * bool::SIZE + u8::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.ticks)?;
        w.write(&self.refresh)?;
        w.write(&self.r)?;
        w.write(&self.other_sp)?;
        w.write(&self.pc)?;
        w.write(&self.sr)?;
        w.write(&self.pref_addr)?;
        w.write(&self.pref_word)?;
        w.write(&self.stopped)?;
        w.write(&self.halted)?;
        w.write(&self.address_frame)?;
        w.write(&self.non_instruction)?;
        w.write(&self.delayed_irq)
    }

    fn decode(r: &mut Reader<'_>) -> retroflux_state::Result<Self> {
        let cpu = Self {
            ticks: r.read()?,
            refresh: r.read()?,
            r: r.read()?,
            other_sp: r.read()?,
            pc: r.read()?,
            sr: r.read()?,
            pref_addr: r.read()?,
            pref_word: r.read()?,
            stopped: r.read()?,
            halted: r.read()?,
            address_frame: r.read()?,
            non_instruction: r.read()?,
            delayed_irq: r.read()?,
            spin: spin::Spin::default(),
        };
        if cpu.sr & !0xa71f != 0
            || cpu.delayed_irq > if SUB { 0 } else { 7 }
            || cpu.refresh > cpu.ticks.saturating_add(Self::REFRESH)
        {
            return Err(retroflux_state::Error::new(
                r.position(),
                retroflux_state::Kind::Invariant("invalid MC68000 state"),
            ));
        }
        Ok(cpu)
    }
}

#[derive(Debug)]
enum Fault {
    Address(u32, bool), // address, read rather than write
    Illegal,
    DivideByZero,
    Check,
    TrapV,
    Privilege,
    LineA,
    LineF,
    Trap(u8),
}
type Exec<T = ()> = Result<T, Fault>;

impl<const SUB: bool> Cpu<SUB> {
    const CLOCK: u64 = if SUB { 4 } else { CLOCK };
    const REFRESH: u64 = 128 * Self::CLOCK;

    pub(crate) fn pc(&self) -> u32 {
        self.pc
    }

    pub(crate) fn reset(&mut self, bus: &mut impl Bus) {
        self.stopped = false;
        self.delayed_irq = 0;
        self.halted = false;
        self.address_frame = false;
        self.non_instruction = false;
        self.set_sr((self.sr & CCR) | 0x2700);
        self.pref_addr = u32::MAX;
        self.pc = 0;
        self.r[SP] = self.immediate(bus, Long);
        self.pc = self.immediate(bus, Long);
        self.ticks += 40 * Self::CLOCK;
        if !SUB {
            self.refresh = self.ticks + Self::REFRESH - bus.phase(self.ticks) % Self::REFRESH;
        }
    }

    #[cfg(test)]
    pub(crate) fn start_at(&mut self, pc: u32) {
        self.pc = pc;
        self.set_sr(0x2000);
    }

    /// Leave STOP without taking an interrupt.
    pub(crate) fn wake(&mut self) {
        self.stopped = false;
    }

    /// Whether the CPU has executed STOP and no interrupt has arrived.
    pub(crate) fn in_stop(&self) -> bool {
        self.stopped
    }

    /// GX charges a stopped or halted CPU up to the end of its timeslice.
    pub(crate) fn idle(&self) -> bool {
        self.stopped || self.halted
    }

    /// Earliest data access of the next instruction, including DRAM refresh.
    pub(crate) fn dispatch_time(&self) -> u64 {
        // GX executes the interrupt latency slot outside normal dispatch.
        if !SUB
            && self.ticks >= self.refresh
            && !self.stopped
            && !self.halted
            && self.delayed_irq == 0
        {
            self.ticks + 2 * Self::CLOCK
        } else {
            self.ticks
        }
    }

    /// Whether the next step is the instruction after one that enabled an IRQ.
    pub(crate) fn in_latency_slot(&self) -> bool {
        self.delayed_irq != 0
    }

    /// GX samples its interrupt level at the start of each timeslice; within
    /// one, only SR writes and newly enabled interrupts check it again.
    pub(crate) fn poll(&mut self, bus: &mut impl Bus) {
        let level = bus.irq() & 7;
        if !self.halted && !self.in_latency_slot() && self.accepts(level) {
            self.service_irq(bus, level);
        }
    }

    fn request_irq(&mut self, bus: &mut impl Bus, level: u8) {
        bus.request(level);
        if !self.halted && self.accepts(level) {
            self.service_irq(bus, level);
        }
    }

    pub(crate) fn step(&mut self, bus: &mut impl Bus) {
        let dispatch = self.dispatch_time();
        // The sub CPU's bus can't enable a pending IRQ.
        let delayed = if SUB {
            0
        } else {
            std::mem::take(&mut self.delayed_irq)
        };
        if self.stopped || self.halted {
            count!(stopped);
            #[cfg(feature = "diagnostics")]
            bus.trace_pc(None);
            self.ticks += 4 * Self::CLOCK;
            return;
        }
        #[cfg(feature = "diagnostics")]
        bus.trace_pc(Some(self.pc & ADDRESS));
        let before = (SUB && bus.withheld()).then_some((self.r, self.other_sp, self.pc, self.sr));
        let op = self.fetch(bus);
        count!(main);
        if !SUB && dispatch != self.ticks {
            #[cfg(feature = "diagnostics")]
            bus.trace_refresh(self.ticks, dispatch - self.ticks);
            self.refresh = self.ticks + Self::REFRESH;
            self.ticks = dispatch;
        }
        let Some(base) = timing::cycles(op) else {
            self.handle_fault(bus, op, Fault::Illegal, 0);
            if delayed != 0 {
                self.request_irq(bus, delayed);
            }
            return;
        };
        let duration = u64::from(base) * Self::CLOCK;
        bus.instruction(self.ticks, duration);
        if let Err(fault) = self.execute(bus, op) {
            self.handle_fault(bus, op, fault, base);
            if delayed != 0 {
                self.request_irq(bus, delayed);
            }
            return;
        }

        if let Some(before) = before
            && bus.unanswered()
        {
            (self.r, self.other_sp, self.pc, self.sr) = before;
        }

        // GX checks the delayed IRQ inside m68k_set_irq_delay, before
        // the outer dispatcher charges the latency slot's base cycles. It
        // drops a request made by the slot itself.
        let unmasked = if SUB { 0 } else { bus.unmasked_irq() };
        if delayed != 0 {
            if self.stopped {
                // STOP sleeps to the end of the timeslice, less its base cost.
                self.ticks = bus.slice_end() - duration;
            }
            self.request_irq(bus, delayed);
        } else if unmasked != 0 {
            // GX delays a newly enabled IRQ by one instruction, except
            // after MOVE.L, which could still have a write to make.
            if op >> 12 == 2 {
                self.request_irq(bus, unmasked);
            } else {
                self.delayed_irq = unmasked;
            }
        }
        // Branch handlers can subtract two cycles before charging the base.
        self.ticks = self.ticks.wrapping_add(duration);
        self.watch(bus, dispatch);
    }

    // Long-running instructions can span a bus refresh without stalling.
    fn variable_cycles(&mut self, cycles: u32) {
        self.unwatch();
        self.ticks += u64::from(cycles) * Self::CLOCK;
        if !SUB && self.ticks >= self.refresh {
            self.refresh += Self::REFRESH;
        }
    }

    fn set_sr(&mut self, value: u16) {
        if (self.sr ^ value) & S != 0 {
            std::mem::swap(&mut self.r[SP], &mut self.other_sp);
        }
        self.sr = value & 0xa71f;
    }

    pub(crate) fn accepts(&self, level: u8) -> bool {
        u16::from(level) > ((self.sr >> 8) & 7)
    }

    // SR writes (including STOP and RTE) check pending interrupts before
    // the dispatcher adds the instruction's base cost.
    fn load_sr(&mut self, bus: &mut impl Bus, sr: u16) -> Exec {
        self.set_sr(sr);
        let level = bus.irq() & 7;
        if self.accepts(level) {
            self.interrupt(bus, level)?;
        }
        Ok(())
    }

    fn supervisor(&self) -> Exec {
        if self.sr & S != 0 {
            Ok(())
        } else {
            Err(Fault::Privilege)
        }
    }

    fn flag(&mut self, mask: u16, on: bool) {
        if on {
            self.sr |= mask;
        } else {
            self.sr &= !mask;
        }
    }

    fn condition(&self, cc: u8) -> bool {
        let negative = self.sr & N != 0;
        let overflow = self.sr & V != 0;
        let yes = match (cc >> 1) & 7 {
            0 => true,
            1 => self.sr & (C | Z) == 0,
            2 => self.sr & C == 0,
            3 => self.sr & Z == 0,
            4 => !overflow,
            5 => !negative,
            6 => negative == overflow,
            _ => negative == overflow && self.sr & Z == 0,
        };
        yes ^ (cc & 1 != 0)
    }

    fn service_irq(&mut self, bus: &mut impl Bus, level: u8) {
        count!(irq);
        if self.interrupt(bus, level).is_err() {
            self.halted = true;
            self.ticks += 4 * Self::CLOCK;
        }
    }

    // Save the pre-exception SR, disable tracing and select the supervisor
    // stack. Unlike an explicit SR write, entry must not poll for an IRQ.
    fn enter_exception(&mut self) -> u16 {
        // Its time isn't part of any instruction's.
        self.unwatch();
        let sr = self.sr;
        self.set_sr((sr & !0x8000) | S);
        sr
    }

    fn interrupt(&mut self, bus: &mut impl Bus, level: u8) -> Exec {
        self.stopped = false;
        self.non_instruction = true;
        let sr = self.enter_exception();
        self.sr = (self.sr & !0x0700) | (u16::from(level) << 8);
        #[cfg(feature = "diagnostics")]
        bus.trace_pc(None);
        bus.acknowledge(level);
        let mut target = self.read(bus, (24 + u32::from(level)) * 4, Long)?;
        if target == 0 {
            target = self.read(bus, 15 * 4, Long)?;
        }
        // IRQs read the vector before stacking; synchronous faults do the reverse.
        self.frame(bus, self.pc, sr)?;
        self.pc = target;
        // Autovector acknowledge waits for the next E-clock edge.
        // GX indexes the wait table after subtracting each completed raster.
        let phase = bus.phase(self.ticks) / Self::CLOCK % 10;
        self.ticks += (50 + (10 - phase) % 10) * Self::CLOCK;
        Ok(())
    }

    fn handle_fault(&mut self, bus: &mut impl Bus, op: u16, fault: Fault, base: u8) {
        // Restart faults replace the instruction cost; traps resume at the
        // current PC and retain the base cost, including any EA cycles.
        let restart = self.pc.wrapping_sub(2);
        let (vector, pc, cycles) = match fault {
            Fault::Illegal => {
                self.non_instruction = true;
                (4, restart, 34)
            }
            Fault::Privilege => {
                self.non_instruction = true;
                (8, restart, 34)
            }
            Fault::LineA => (10, restart, 34),
            Fault::LineF => (11, restart, 34),
            Fault::DivideByZero => (5, self.pc, 38 + base),
            Fault::Check => (6, self.pc, 38 + base),
            Fault::TrapV => (7, self.pc, 34 + base),
            Fault::Trap(n) => (32 + n, self.pc, 34 + base),
            Fault::Address(address, read) => {
                return self.handle_address_error(bus, op, base, address, read);
            }
        };
        let sr = self.enter_exception();
        match self
            .frame(bus, pc, sr)
            .and_then(|()| self.vector(bus, vector))
        {
            Ok(()) => self.ticks += u64::from(cycles) * Self::CLOCK,
            Err(Fault::Address(address, read)) => {
                self.handle_address_error(bus, op, base, address, read)
            }
            Err(_) => unreachable!("exception entry only accesses memory"),
        }
    }

    fn handle_address_error(
        &mut self,
        bus: &mut impl Bus,
        op: u16,
        base: u8,
        address: u32,
        read: bool,
    ) {
        if self.address_frame || self.address_error(bus, op, address, read).is_err() {
            self.halted = true;
        }
        // GX's address trap aborts dispatch before the base charge.
        self.ticks += u64::from(50 - base) * Self::CLOCK;
    }

    fn frame(&mut self, bus: &mut impl Bus, pc: u32, sr: u16) -> Exec {
        self.push(bus, Long, pc)?;
        self.push(bus, Word, sr.into())
    }

    fn vector(&mut self, bus: &mut impl Bus, vector: u8) -> Exec {
        self.pc = self.read(bus, 4 * u32::from(vector), Long)?;
        Ok(())
    }

    fn address_error(&mut self, bus: &mut impl Bus, op: u16, address: u32, read: bool) -> Exec {
        self.address_frame = true;
        let status = (u32::from(read) << 4)
            | (u32::from(self.non_instruction) << 3)
            | if self.sr & S != 0 { 5 } else { 1 };
        let sr = self.enter_exception();
        self.frame(bus, self.pc, sr)?;
        self.push(bus, Word, op.into())?;
        self.push(bus, Long, address)?;
        self.push(bus, Word, status)?;
        self.vector(bus, 3)
    }
}
