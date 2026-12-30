//! The unit as the main CPU sees it, from the $A12000 registers in GX
//! mem68k.c. See the parent module for its license.
use super::{HINT, Mcd, gate};

/// Longest gap between reads in a polling loop, in main ticks.
const POLL: u64 = 840;
/// The transfer destination that lets this CPU read data from the disc.
const HOST: u8 = 2;

/// When an access happens and how long its instruction takes.
#[derive(Clone, Copy)]
pub(crate) struct Access {
    pub at: u64,
    pub pc: u32,
    pub duration: u64,
}

impl Mcd {
    /// Whether the main CPU sleeps until the sub CPU changes a register.
    pub fn main_sleeps(&self) -> bool {
        self.io.gate.main_idle != 0
    }

    pub fn wake_main(&mut self) {
        self.io.gate.main_idle = 0;
    }

    pub fn main_counted(&mut self) {
        self.io.gate.main_poll.forget(!0);
    }

    fn poll(&mut self, registers: u32, access: Access) {
        let gate = &mut self.io.gate;
        if gate.main_poll.detect(registers, access.at, access.pc, POLL) {
            gate.main_idle = registers;
        }
    }

    /// Before changing `registers`, let the sub CPU see their old values,
    /// then release it if it was polling them.
    fn publish(&mut self, registers: u32, access: Access) {
        self.sync(access.at);
        self.disturb();
        let gate = &mut self.io.gate;
        if gate.idle & registers & !(gate::HALT | gate::WAIT) != 0 {
            gate.idle &= gate::HALT | gate::WAIT;
            self.cpu.ticks =
                self.io.timing.to_cd(access.at) + self.io.timing.to_cd(access.duration);
        }
        gate.forget(registers);
    }

    /// Read a register as a byte. `None` leaves the bus undriven.
    pub fn read_register8(&mut self, a: u32, access: Access) -> Option<u8> {
        let a = a & 0x3f;
        match a {
            0x00 | 0x04 => self.sync(access.at),
            0x03 => self.poll(1 << 3, access),
            0x0f => {
                self.sync(access.at);
                self.poll(1 << 15, access);
            }
            0x20..0x30 => self.poll(1 << (a - 0x10), access),
            _ => (),
        }
        let value = self.io.gate.get8(a);
        match a {
            // The sub CPU's priority mode isn't visible here.
            0x03 | 0x04 => Some(value & 0xc7),
            0x05 => Some(0),
            0x0c | 0x0d => {
                let now = self.io.timing.to_cd(access.at);
                Some(self.io.gate.stopwatch(now).to_be_bytes()[a as usize & 1])
            }
            0..0x30 => Some(value),
            _ => None,
        }
    }

    pub fn read_register(&mut self, a: u32, access: Access) -> Option<u16> {
        let a = a & 0x3e;
        match a {
            0x02 => self.poll(1 << 3, access),
            0x06 => {
                let vector = &self.io.bios[HINT..HINT + 2];
                return Some(u16::from_be_bytes([vector[0], vector[1]]));
            }
            0x08 => {
                if self.io.gate.get8(4) & 0x40 == 0 {
                    self.sync(access.at);
                }
                if self.io.cdc.ending() {
                    self.disturb();
                }
                return Some(self.io.host_read(HOST));
            }
            0x0c => return Some(self.io.gate.stopwatch(self.io.timing.to_cd(access.at))),
            0x20..0x30 => {
                self.sync(access.at);
                self.poll(3 << (a - 0x10), access);
            }
            _ => (),
        }
        let value = self.io.gate.get(a);
        match a {
            0x02 => Some(value & 0xffc7),
            0x04 => Some(value & 0xff00),
            0..0x30 => Some(value),
            _ => None,
        }
    }

    pub fn write_register8(&mut self, a: u32, value: u8, access: Access) {
        self.disturb();
        let a = a & 0x3f;
        match a {
            0x00 if value & 1 != 0 && self.io.gate.enabled(2) => {
                self.publish(!7, access);
                self.interrupt();
            }
            0x01 => self.control(value, access),
            0x02 => self.io.gate.set8(2, value),
            0x03 => self.memory_mode(value, access),
            0x0e | 0x0f => {
                self.publish(1 << 14, access);
                self.io.gate.set8(0x0e, value);
            }
            0x10..0x20 => {
                self.publish(1 << a, access);
                self.io.gate.set8(a, value);
            }
            _ => (),
        }
    }

    pub fn write_register(&mut self, a: u32, value: u16, access: Access) {
        self.disturb();
        let a = a & 0x3e;
        let [high, low] = value.to_be_bytes();
        match a {
            0x00 => {
                self.control(low, access);
                if high & 1 != 0 && self.io.gate.enabled(2) {
                    self.interrupt();
                }
            }
            0x02 => {
                self.memory_mode(low, access);
                self.io.gate.set8(2, high);
            }
            0x06 => self.io.bios[HINT..HINT + 2].copy_from_slice(&[high, low]),
            // Writing moves a transfer on, as reading does.
            0x08 => {
                self.io.host_read(HOST);
            }
            0x0e => self.write_register8(a, low, access),
            0x10..0x20 => {
                self.publish(3 << a, access);
                self.io.gate.set(a, value);
            }
            _ => (),
        }
    }

    fn interrupt(&mut self) {
        self.io.gate.merge8(0, 1, 1);
        self.io.gate.pending |= 1 << 2;
    }

    /// Reset the sub CPU, or take and release its bus.
    fn control(&mut self, value: u8, access: Access) {
        const RUN: u8 = 1;
        const HOLD: u8 = 2;
        let held = self.io.gate.get8(1) & HOLD != 0;
        let mut state = HOLD;
        if value & RUN != 0 {
            if self.io.gate.get8(1) & RUN == 0 {
                self.io.gate.idle = 0;
                self.cpu.reset(&mut self.io);
                self.was_reset = true;
            }
            state = value & (RUN | HOLD);
        }
        if state & HOLD != 0 {
            self.io.gate.idle |= gate::HALT;
        } else {
            self.io.gate.idle &= !gate::HALT;
        }
        // A CPU that has executed STOP never releases its bus.
        if self.cpu.in_stop() {
            state &= !HOLD;
        }
        self.io.gate.set8(1, state);
        let now = self.io.timing.to_cd(access.at);
        if state & HOLD == 0 {
            self.io.cdc.resume_prg(now);
        } else if !held {
            self.io.halt_prg_dma(now);
            self.resume();
        }
    }

    /// Select a program RAM bank, and offer word RAM to the sub CPU.
    fn memory_mode(&mut self, value: u8, access: Access) {
        const BANK: u8 = 0xc0;
        const GIVE: u8 = 2;
        const RETURNED: u8 = 1;
        self.publish(1 << 3, access);
        let gate = &mut self.io.gate;
        if gate.split() {
            if value & GIVE != 0 {
                gate.given = true;
                gate.merge8(3, BANK, value);
            } else {
                gate.merge8(3, BANK | GIVE, value | GIVE);
            }
            return;
        }
        if value & GIVE == 0 {
            gate.merge8(3, BANK, value);
            return;
        }
        gate.given = true;
        gate.merge8(3, BANK | GIVE | RETURNED, value & !RETURNED);
        let now = self.io.timing.to_cd(access.at);
        if gate.idle & gate::WAIT != 0 {
            gate.idle &= !gate::WAIT;
            self.cpu.ticks = now;
        }
        self.io.gfx.at = self.io.gfx.at.max(now);
        self.io.cdc.resume_word(now);
    }
}
