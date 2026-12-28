//! Gate array state shared by both CPUs, from GX scd.c. See the parent module
//! for its license.
use retroflux_state::{Reader, State, Writer};

/// The sub CPU's bus is held by the main CPU.
pub(super) const HALT: u32 = 2;
/// The sub CPU is waiting for word RAM. The bits above are the registers
/// it may be polling.
pub(super) const WAIT: u32 = 4;
/// 50 MHz cycles in a step of the timers and of the PCM chip.
pub(super) const TICK: u64 = 1536;

/// Watches for a loop that reads the same register at the same address, so
/// that a CPU can sleep until the other one changes the register.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Poll {
    registers: u32,
    pub until: u64,
    pc: u32,
}

impl Poll {
    /// Whether the CPU can sleep.
    pub fn detect(&mut self, registers: u32, at: u64, pc: u32, window: u64) -> bool {
        const CONFIRMED: u32 = 1;
        if self.registers & registers == 0 {
            self.registers = registers;
        } else if at <= self.until {
            if pc != self.pc {
                return false;
            }
            if self.registers & CONFIRMED != 0 {
                return true;
            }
            self.registers |= CONFIRMED;
            self.until = at + window;
            return false;
        }
        self.until = at + window;
        self.pc = pc;
        false
    }

    /// The same state after everything has happened again `time` later.
    pub fn later(self, time: u64) -> Self {
        Self {
            until: self.until + time,
            ..self
        }
    }

    pub fn forget(&mut self, registers: u32) {
        self.registers &= !registers;
    }
}

impl State for Poll {
    const SIZE: usize = 2 * u32::SIZE + u64::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.registers)?;
        w.write(&self.until)?;
        w.write(&self.pc)
    }
    fn decode(r: &mut Reader<'_>) -> retroflux_state::Result<Self> {
        Ok(Self {
            registers: r.read()?,
            until: r.read()?,
            pc: r.read()?,
        })
    }
}

pub(super) struct Gate {
    regs: [u8; 512],
    /// How far the drive and timer have run.
    pub clock: u64,
    /// Cycles until the timer interrupt, or zero when stopped.
    pub timer: u64,
    pub stopwatch: u64,
    pub pending: u8,
    /// The main CPU has given word RAM away and not had it back.
    pub given: bool,
    /// The backup cartridge accepts writes.
    pub unprotected: bool,
    /// What the sub CPU is held by or waiting for.
    pub idle: u32,
    /// The registers that the main CPU is polling.
    pub main_idle: u32,
    pub main_poll: Poll,
    pub sub_poll: Poll,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            regs: [0; 512],
            clock: 0,
            timer: 0,
            stopwatch: 0,
            pending: 0,
            given: false,
            unprotected: true,
            idle: 0,
            main_idle: 0,
            main_poll: Poll::default(),
            sub_poll: Poll::default(),
        }
    }
}

impl Gate {
    pub fn get8(&self, a: u32) -> u8 {
        self.regs[a as usize & 511]
    }

    pub fn set8(&mut self, a: u32, value: u8) {
        self.regs[a as usize & 511] = value;
    }

    pub fn get(&self, a: u32) -> u16 {
        u16::from_be_bytes([self.get8(a & !1), self.get8(a | 1)])
    }

    pub fn set(&mut self, a: u32, value: u16) {
        let [high, low] = value.to_be_bytes();
        self.set8(a & !1, high);
        self.set8(a | 1, low);
    }

    /// Replace the bits of a register that `mask` selects.
    pub fn merge8(&mut self, a: u32, mask: u8, value: u8) {
        self.set8(a, (self.get8(a) & !mask) | (value & mask));
    }

    /// Clear the registers that the sub CPU's own reset does.
    pub fn clear_devices(&mut self) {
        self.set(0x04, 0);
        self.set(0x0c, 0);
        self.regs[0x30..].fill(0);
    }

    /// Word RAM is split in two, one half for each CPU.
    pub fn split(&self) -> bool {
        self.regs[3] & 4 != 0
    }

    /// The main CPU has all of word RAM, or its second half when split.
    pub fn returned(&self) -> bool {
        self.regs[3] & 1 != 0
    }

    /// Whether interrupt `level` is enabled.
    pub fn enabled(&self, level: u8) -> bool {
        self.regs[0x33] & (1 << level) != 0
    }

    pub fn stopwatch(&self, now: u64) -> u16 {
        let ticks = now.saturating_sub(self.stopwatch) / TICK;
        self.get(0x0c).wrapping_add(ticks as u16) & 0xfff
    }

    /// Keep the fraction of a step that has already passed.
    pub fn clear_stopwatch(&mut self, now: u64) {
        self.stopwatch += now.saturating_sub(self.stopwatch) / TICK * TICK;
        self.set(0x0c, 0);
    }

    pub fn forget(&mut self, registers: u32) {
        self.main_poll.forget(registers);
        self.sub_poll.forget(registers);
    }
}

impl State for Gate {
    const SIZE: usize =
        512 + 3 * u64::SIZE + u8::SIZE + 2 * bool::SIZE + 2 * u32::SIZE + 2 * Poll::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.regs)?;
        w.write(&self.clock)?;
        w.write(&self.timer)?;
        w.write(&self.stopwatch)?;
        w.write(&self.pending)?;
        w.write(&self.given)?;
        w.write(&self.unprotected)?;
        w.write(&self.idle)?;
        w.write(&self.main_idle)?;
        w.write(&self.main_poll)?;
        w.write(&self.sub_poll)
    }
    fn decode(r: &mut Reader<'_>) -> retroflux_state::Result<Self> {
        Ok(Self {
            regs: r.read()?,
            clock: r.read()?,
            timer: r.read()?,
            stopwatch: r.read()?,
            pending: r.read()?,
            given: r.read()?,
            unprotected: r.read()?,
            idle: r.read()?,
            main_idle: r.read()?,
            main_poll: r.read()?,
            sub_poll: r.read()?,
        })
    }
}
