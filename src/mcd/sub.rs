//! The unit as its own CPU sees it, from GX scd.c. See the parent module for
//! its license.
use super::{
    Io, PRG_BYTES,
    gate::{self, TICK},
    memory::word,
};
use crate::m68k;

/// Longest gap between reads in a polling loop, in this CPU's clock.
const POLL: u64 = 392;
/// The transfer destination that lets this CPU read data from the disc.
const HOST: u8 = 3;

/// The words of program RAM that a loop has written, and what they held. Only
/// a few, as this is for return addresses and saved registers.
#[derive(Default)]
pub(super) struct Written {
    words: [(u32, u16); 16],
    len: usize,
}

impl Written {
    /// Note a write, unless there is no room to.
    fn note(&mut self, a: u32, old: u16) -> bool {
        if self.words[..self.len].iter().any(|word| word.0 == a) {
            return true;
        }
        let Some(word) = self.words.get_mut(self.len) else {
            return false;
        };
        *word = (a, old);
        self.len += 1;
        true
    }
}

impl Io {
    /// The highest pending interrupt that is enabled.
    fn level(&self) -> u8 {
        let enabled = self.gate.pending & self.gate.get8(0x33);
        enabled.checked_ilog2().unwrap_or(0) as u8
    }

    /// Release the CPU from polling a device that finished at `at`.
    pub(super) fn release(&mut self, registers: u32, at: u64) {
        if self.gate.idle & registers != 0 {
            self.gate.idle &= gate::HALT | gate::WAIT;
            self.resume = Some(at);
        }
    }

    /// Before a write, which disturbs the CPU unless it is taken back.
    fn note_write(&mut self, a: u32) {
        if self.steady != 0 {
            let a = a & !1;
            let noted =
                a < PRG_BYTES as u32 && self.written.note(a, word(&self.prg[..], a as usize));
            if !noted {
                self.steady = 0;
            }
        }
    }

    /// Whether everything since `watched` would happen again just the same.
    fn repeats(&self, at: u64) -> bool {
        // A repeat must not bring the CPU any closer to sleeping.
        let (start, poll) = self.watched;
        let poll = if self.polled {
            poll.later(at - start)
        } else {
            poll
        };
        self.gate.sub_poll == poll
            && self.written.words[..self.written.len]
                .iter()
                .all(|&(a, old)| word(&self.prg[..], a as usize) == old)
    }

    fn poll(&mut self, registers: u32, at: u64, pc: u32) {
        self.polled = true;
        if self.gate.sub_poll.detect(registers, at, pc, POLL) {
            self.gate.idle |= registers;
        }
    }

    /// Before changing `registers`, release the main CPU from polling them.
    fn publish(&mut self, registers: u32, at: u64) {
        if self.gate.main_idle & registers != 0 {
            self.gate.main_idle = 0;
            self.woken = Some(at);
        }
        self.gate.forget(registers);
    }

    /// What the CPU last fetched, left on the bus.
    fn undriven(&self, pc: u32) -> u16 {
        self.sub_peek(pc).unwrap_or(0xffff)
    }

    /// Four pixels in the font colours from four bits of a glyph.
    fn font(&self, a: u32) -> u16 {
        let shift = ((a & 6) ^ 6) << 1;
        let bits = self.gate.get(0x4e) >> shift;
        let colours = u16::from(self.gate.get8(0x4d));
        (0..4).fold(0, |pixels, i| {
            let colour = (colours >> (((bits >> i) & 1) * 4)) & 15;
            pixels | (colour << (4 * i))
        })
    }

    /// Note a read of a register that may not give the same result again.
    fn steady_read(&mut self, a: u32) {
        // Only the CPUs change the memory mode and what they tell each other.
        if a & 0x8000 != 0 && !matches!(a & 0x1ff, 0..4 | 0x0e..0x30) {
            self.steady = 0;
        }
    }

    fn pcm_read(&mut self, a: u32, at: u64) -> u8 {
        let value = self.pcm.read((a >> 1) & 0x1fff, at);
        self.steady = self.steady.min(self.pcm.steady_until());
        value
    }

    fn register8(&mut self, a: u32, at: u64, pc: u32) -> u8 {
        match a {
            0x00 => self.gate.get8(6),
            0x01 => 1,
            0x03 => {
                self.poll(1 << 3, at, pc);
                self.gate.get8(3) & 0x1f
            }
            0x04 => {
                self.poll(1 << 4, at, pc);
                self.gate.get8(4)
            }
            0x07 => self.cdc_read(at),
            0x0c | 0x0d => self.gate.stopwatch(at).to_be_bytes()[a as usize & 1],
            0x0e => {
                self.poll(1 << 14, at, pc);
                self.gate.get8(a)
            }
            0x10..0x20 => {
                self.poll(1 << a, at, pc);
                self.gate.get8(a)
            }
            0x50..0x58 => self.font(a).to_be_bytes()[a as usize & 1],
            0x58 => {
                self.poll(1 << 8, at, pc);
                self.gate.get8(a)
            }
            0x100.. => self.gate.get8(a & 0x17f),
            _ => self.gate.get8(a),
        }
    }

    fn register(&mut self, a: u32, at: u64, pc: u32) -> u16 {
        match a {
            0x00 => self.gate.get(6),
            0x02 => {
                self.poll(1 << 3, at, pc);
                self.gate.get(2) & 0xff1f
            }
            0x06 => self.cdc_read(at).into(),
            0x08 => self.host_read(HOST),
            0x0c => self.gate.stopwatch(at),
            0x10..0x20 => {
                self.poll(3 << a, at, pc);
                self.gate.get(a)
            }
            0x50..0x58 => self.font(a),
            0x100.. => self.gate.get(a & 0x17f),
            _ => self.gate.get(a),
        }
    }

    /// Whether this is a register that only the main CPU can write.
    fn read_only(a: u32) -> bool {
        (0x10..0x20).contains(&a)
    }

    fn set_register8(&mut self, a: u32, value: u8, at: u64) {
        match a {
            0x00 => self.gate.set8(6, value),
            0x01 if value & 1 == 0 => self.soft_reset(at),
            0x01 => (),
            0x02 | 0x03 => self.memory_mode(value, at),
            0x04 => {
                self.gate.set8(4, value & 7);
                self.dma_redirect(at);
            }
            0x05 => self.gate.set8(5, value & self.model.registers()),
            0x07 => self.cdc_write(value, at),
            0x0e | 0x0f => self.set_register(0x0e, value.into(), at),
            0x30 | 0x31 => self.set_register(0x30, value.into(), at),
            0x33 => self.set_register(0x32, value.into(), at),
            0x4c | 0x4d => self.gate.set8(0x4d, value),
            // These latch whole words, from either half of the bus.
            0x08..0x0e | 0x34 | 0x35 | 0x5a..0x68 => {
                self.set_register(a & !1, u16::from(value) * 0x101, at);
            }
            _ if Self::read_only(a) => (),
            _ => {
                if (0x20..0x30).contains(&a) {
                    self.publish(1 << (a - 0x10), at);
                }
                self.gate.set8(a, value);
            }
        }
    }

    fn set_register(&mut self, a: u32, value: u16, at: u64) {
        let [high, low] = value.to_be_bytes();
        match a {
            0x00 => {
                self.gate.set8(6, high);
                if low & 1 == 0 {
                    self.soft_reset(at);
                }
            }
            0x02 => self.memory_mode(low, at),
            0x04 => {
                let registers = 0x0700 | u16::from(self.model.registers());
                self.gate.set(4, value & registers);
                self.dma_redirect(at);
            }
            0x06 => self.cdc_write(low, at),
            // Writing still moves the transfer on.
            0x08 => {
                self.host_read(HOST);
            }
            0x0c => self.gate.clear_stopwatch(at),
            0x0e => {
                self.publish(1 << 15, at);
                self.gate.set8(0x0f, low);
            }
            0x30 => {
                self.gate.set8(0x31, low);
                self.gate.timer = if low == 0 {
                    0
                } else {
                    ((u64::from(low) + 1) * TICK + at).saturating_sub(self.gate.clock)
                };
            }
            0x32 => {
                self.gate.set8(0x33, low);
                // The main CPU can see whether it can interrupt this one.
                self.gate.merge8(0, 0x80, low << 5);
                self.gate.pending &= 0xfd | low;
            }
            0x34 => {
                if let Some(volume) = self.model.volume(value) {
                    self.cdd.fade_to(volume);
                }
            }
            0x36 => self.gate.set8(0x37, low & 4),
            0x4a => {
                self.gate.set(a, 0);
                self.cdd_command();
            }
            0x66 => {
                self.gate.set(a, value);
                self.gfx_start(value, at);
            }
            _ if Self::read_only(a) => (),
            _ => {
                if (0x20..0x30).contains(&a) {
                    self.publish(3 << (a - 0x10), at);
                }
                self.gate.set(a, value);
            }
        }
    }

    /// The CPU resets everything around it, but keeps running.
    fn soft_reset(&mut self, now: u64) {
        self.gate.clear_devices();
        self.reset_devices(now);
    }

    /// Return word RAM to the main CPU, swap its halves, or change how it is
    /// divided.
    fn memory_mode(&mut self, value: u8, at: u64) {
        const PRIORITY: u8 = 0x18;
        const SPLIT: u8 = 4;
        const GIVEN: u8 = 2;
        const RETURN: u8 = 1;
        self.publish(1 << 3, at);
        let before = self.gate.get8(3);
        let mut value = value & (PRIORITY | SPLIT | RETURN);
        if (value ^ before) & (SPLIT | RETURN) == 0 {
            self.gate.merge8(3, PRIORITY | SPLIT, value);
            return;
        }
        if value & SPLIT != 0 {
            if value & RETURN != 0 {
                self.gate.given = false;
            }
        } else {
            if before & SPLIT != 0 {
                if !self.gate.given {
                    value |= RETURN;
                }
                if value & RETURN == 0 {
                    value |= GIVEN;
                    self.gate.merge8(3, 0x1f, value);
                    return;
                }
            }
            if value & RETURN == 0 {
                // Only the main CPU can give it back.
                self.gate.merge8(3, PRIORITY | SPLIT, value);
                return;
            }
            self.gfx_update(at);
            self.halt_word_dma(at);
            self.gate.given = false;
        }
        self.gate.merge8(3, 0x1f, value);
    }
}

/// Whether this access waits for the main CPU to catch up, so that each CPU
/// sees what the other had written by then.
pub(crate) fn meets_main(a: u32, access: Shared) -> bool {
    (a >> 16) & 15 == 15
        && a & 0x8000 != 0
        && match access {
            Shared::ReadWord => (0x10..0x20).contains(&(a & 0x1ff)),
            Shared::Write => matches!(a & 0x1ff, 0x02 | 0x03 | 0x0e | 0x0f | 0x20..0x30),
        }
}

#[derive(Clone, Copy)]
pub(crate) enum Shared {
    ReadWord,
    Write,
}

impl m68k::Bus for Io {
    fn phase(&self, ticks: u64) -> u64 {
        ticks % self.timing.cd_frame()
    }
    fn instruction(&mut self, _at: u64, duration: u64) {
        self.duration = duration;
    }

    #[inline]
    fn fetch16(&mut self, at: u64, a: u32, pc: u32) -> u16 {
        // Nearly every program runs from its own RAM, and mostly uses that.
        if a < PRG_BYTES as u32 {
            word(&self.prg[..], a as usize)
        } else {
            self.read16(at, a, pc)
        }
    }

    fn read8(&mut self, at: u64, a: u32, pc: u32) -> u8 {
        if a < PRG_BYTES as u32 {
            return self.prg[a as usize];
        }
        if self.sub_waits(a) {
            self.gate.idle |= gate::WAIT;
            return 0xff;
        }
        let side = a as usize & 1;
        if (a >> 16) & 15 == 15 {
            self.steady_read(a);
            if a & 0x8000 != 0 {
                return self.register8(a & 0x1ff, at, pc);
            } else if a & 1 != 0 {
                return self.pcm_read(a, at);
            }
        }
        let word = self.sub_peek(a).unwrap_or_else(|| self.undriven(pc));
        word.to_be_bytes()[side]
    }

    fn read16(&mut self, at: u64, a: u32, pc: u32) -> u16 {
        if a < PRG_BYTES as u32 {
            return word(&self.prg[..], a as usize);
        }
        if self.sub_waits(a) {
            self.gate.idle |= gate::WAIT;
            return 0xffff;
        }
        if (a >> 16) & 15 == 15 {
            self.steady_read(a);
            return if a & 0x8000 != 0 {
                self.register(a & 0x1fe, at, pc)
            } else {
                self.pcm_read(a, at).into()
            };
        }
        self.sub_peek(a).unwrap_or_else(|| self.undriven(pc))
    }

    fn write8(&mut self, at: u64, a: u32, value: u8) {
        self.note_write(a);
        if self.sub_waits(a) {
            self.gate.idle |= gate::WAIT;
        } else if (a >> 16) & 15 != 15 {
            self.sub_poke8(a, value);
        } else if a & 0x8000 != 0 {
            self.set_register8(a & 0x1ff, value, at);
        } else if a & 1 != 0 {
            self.pcm.write((a >> 1) & 0x1fff, value, at);
        }
    }

    fn write16(&mut self, at: u64, a: u32, value: u16) {
        self.note_write(a);
        if a < PRG_BYTES as u32 {
            self.sub_poke(a, value);
        } else if self.sub_waits(a) {
            self.gate.idle |= gate::WAIT;
        } else if (a >> 16) & 15 != 15 {
            self.sub_poke(a, value);
        } else if a & 0x8000 != 0 {
            self.set_register(a & 0x1fe, value, at);
        } else {
            self.pcm.write((a >> 1) & 0x1fff, value as u8, at);
        }
    }

    fn irq(&self) -> u8 {
        self.level()
    }

    fn unmasked_irq(&self) -> u8 {
        0
    }

    fn request(&mut self, _level: u8) {}

    fn slice_end(&self) -> u64 {
        self.until
    }

    fn acknowledge(&mut self, level: u8) {
        self.steady = 0;
        self.gate.pending &= !(1 << level);
        if level == 2 {
            self.gate.merge8(0, 1, 0);
        }
    }

    fn watch(&mut self, at: u64) {
        self.steady = u64::MAX;
        self.watched = (at, self.gate.sub_poll);
        self.polled = false;
        self.written.len = 0;
    }

    fn steady_until(&self, at: u64) -> u64 {
        #[cfg(test)]
        if self.parking.forbidden {
            return 0;
        }
        if self.steady != 0 && self.repeats(at) {
            self.steady.min(self.horizon)
        } else {
            0
        }
    }

    fn can_park(&self, at: u64) -> bool {
        #[cfg(test)]
        if self.parking.forbidden {
            return false;
        }
        self.steady == u64::MAX && self.horizon != 0 && self.repeats(at)
    }

    fn skipped(&mut self, time: u64) {
        if self.polled {
            self.gate.sub_poll = self.gate.sub_poll.later(time);
        }
    }

    fn counted(&mut self) {
        self.gate.sub_poll.forget(!0);
    }

    fn withheld(&self) -> bool {
        self.locked()
    }

    fn unanswered(&self) -> bool {
        self.gate.idle & gate::WAIT != 0
    }
}
