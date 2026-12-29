//! LC8951 CD-ROM decoder and its data transfers, from GX cdc.c. See the
//! parent module for its license.
use super::Io;
use retroflux_state::{Error, Kind, Reader, State, Writer};

// Flags are active low in IFSTAT.
const TRANSFER_END: u8 = 0x40;
const DECODED: u8 = 0x20;
const TRANSFER_BUSY: u8 = 0x08;
const TRANSFER_ON: u8 = 0x02;
// IFCTRL also enables the two interrupts above.
const OUTPUT: u8 = 0x02;
// CTRL0
const DECODE: u8 = 0x80;
const AUTO_FORM: u8 = 0x10;
const WRITE: u8 = 0x04;
// CTRL1
const MODE2: u8 = 0x08;
const FORM2: u8 = 0x04;
const SUBHEADER: u8 = 0x01;
/// Gate array register 4: a transfer has a word ready, or has ended.
const READY: u8 = 0x40;
const ENDED: u8 = 0x80;

const RAM_BYTES: usize = 0x4000;
/// A block can be written past the end before its tail wraps to the start.
const BLOCK: usize = 2352;
const CYCLES_PER_BYTE: i64 = 16;
/// How long the decoder interrupt stays asserted.
const DECODER_CYCLES: u64 = 267_000;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Target {
    None,
    Pcm,
    Prg,
    /// The first bank of a divided word RAM.
    Half0,
    /// All of word RAM.
    Word,
    /// The second bank.
    Half1,
}

pub(super) struct Cdc {
    status: u8,
    control: u8,
    /// Interrupt sources asserting the shared line.
    irq: u8,
    count: u16,
    source: u16,
    block: u16,
    write: u16,
    ctrl: [u8; 2],
    stat: [u8; 4],
    header: [[u8; 4]; 2],
    /// When the transfer has got to and when the decoder interrupt ends.
    pub moved: u64,
    pub decoded: u64,
    target: Target,
    /// The main CPU has the memory that the transfer writes to.
    halted: bool,
    ram: Box<[u8; RAM_BYTES + BLOCK]>,
}

impl Default for Cdc {
    fn default() -> Self {
        Self {
            status: 0xff,
            control: 0,
            irq: 0,
            count: 0,
            source: 0,
            block: 0,
            write: 0,
            ctrl: [0; 2],
            stat: [0, 0, 0, 0x80],
            header: [[0, 0, 0, 1], [0; 4]],
            moved: 0,
            decoded: 0,
            target: Target::None,
            halted: false,
            ram: crate::boxed(),
        }
    }
}

impl Cdc {
    fn next_word(&mut self) -> [u8; 2] {
        let i = usize::from(self.source & 0x3ffe);
        self.source = self.source.wrapping_add(2);
        [self.ram[i], self.ram[i + 1]]
    }

    pub fn delay(&mut self, cycles: u64) {
        self.moved += cycles;
        self.decoded += cycles;
    }

    fn end_decoder_irq(&mut self) {
        self.status |= DECODED;
        self.irq &= !DECODED;
    }

    fn stop(&mut self) {
        self.target = Target::None;
        self.halted = false;
    }

    fn mode_bits(&self) -> u8 {
        if self.ctrl[0] & AUTO_FORM != 0 {
            (self.ctrl[1] & MODE2) | ((self.header[1][2] & 0x20) >> 3)
        } else {
            self.ctrl[1] & (MODE2 | FORM2)
        }
    }

    /// Continue a transfer that `halt` stopped.
    fn resume(&mut self, target: Target, at: u64) {
        if self.halted && self.target == target {
            self.halted = false;
            self.moved = self.moved.max(at);
        }
    }

    /// Whether a CPU's next read ends its transfer, which can interrupt.
    pub fn ending(&self) -> bool {
        self.count.wrapping_sub(2) >= 0x8000
    }

    /// Whether a transfer to memory is under way.
    pub fn transferring(&self) -> bool {
        self.target != Target::None && !self.halted
    }

    pub fn resume_prg(&mut self, at: u64) {
        self.resume(Target::Prg, at);
    }

    pub fn resume_word(&mut self, at: u64) {
        self.resume(Target::Word, at);
    }
}

impl Io {
    pub(super) fn cdc_reset(&mut self) {
        self.gate.set8(5, 0);
        self.gate.pending &= !(1 << 5);
        let old = std::mem::take(&mut self.cdc);
        self.cdc = Cdc {
            count: old.count,
            source: old.source,
            block: old.block,
            write: old.write,
            ram: old.ram,
            ..Cdc::default()
        };
    }

    /// The line to the gate array is edge triggered.
    fn cdc_irq(&mut self, source: u8, busy: bool) {
        if !busy && self.gate.enabled(5) {
            self.gate.pending |= 1 << 5;
        }
        self.cdc.irq |= source;
    }

    fn transfer_end(&mut self) {
        let cdc = &mut self.cdc;
        cdc.count = 0xffff;
        cdc.status |= TRANSFER_BUSY | TRANSFER_ON;
        cdc.status &= !TRANSFER_END;
        if cdc.control & TRANSFER_END != 0 {
            if cdc.irq & DECODED != 0 && cdc.moved > cdc.decoded {
                cdc.end_decoder_irq();
            }
            let busy = cdc.irq != 0;
            self.cdc_irq(TRANSFER_END, busy);
        }
    }

    /// Start a transfer to the main CPU that ends with an interrupt.
    #[cfg(test)]
    pub fn send_to_main(&mut self, count: u16) {
        self.cdc.count = count;
        self.cdc.control |= TRANSFER_END;
        self.cdc.irq = 0;
        self.gate.set8(4, READY | 2);
    }

    /// Put the next word in the gate array for a CPU to read.
    fn host_fetch(&mut self) {
        let ending = self.cdc.ending();
        let word = self.cdc.next_word();
        self.gate.set(8, u16::from_be_bytes(word));
        self.cdc.count = self.cdc.count.wrapping_sub(2);
        if ending {
            self.transfer_end();
            self.gate.merge8(4, ENDED, ENDED);
        }
    }

    /// Point a started transfer at the destination in gate array register 4.
    fn dma_start(&mut self) {
        if self.cdc.status & TRANSFER_ON != 0 {
            return;
        }
        self.cdc.stop();
        let (target, halted) = match self.gate.get8(4) & 7 {
            2 | 3 => {
                self.gate.merge8(4, READY, READY);
                self.host_fetch();
                return;
            }
            4 => (Target::Pcm, false),
            5 => (Target::Prg, self.gate.get8(1) & 2 != 0),
            // The sub CPU's bank, even if the banks swap during the transfer.
            7 if self.gate.split() && self.gate.returned() => (Target::Half0, false),
            7 if self.gate.split() => (Target::Half1, false),
            7 => (Target::Word, self.gate.returned()),
            _ => return,
        };
        self.cdc.target = target;
        self.cdc.halted = halted;
    }

    fn dma_copy(&mut self, bytes: usize) {
        let address = usize::from(self.gate.get(10));
        if self.cdc.target == Target::Pcm {
            for i in 0..bytes {
                let value = self.cdc.ram[usize::from(self.cdc.source) % RAM_BYTES];
                self.cdc.source = self.cdc.source.wrapping_add(1);
                self.pcm.store((address << 2) + i, value);
            }
            self.gate.set(10, (address + (bytes >> 2)) as u16);
            return;
        }
        let words = bytes >> 1;
        for i in 0..words {
            let word = self.cdc.next_word();
            let to = (address << 3) + 2 * i;
            match self.cdc.target {
                Target::Prg => {
                    let to = to & (super::PRG_BYTES - 2);
                    self.prg[to..to + 2].copy_from_slice(&word);
                }
                Target::Half0 => self.transfer_word(Some(0), to, word),
                Target::Half1 => self.transfer_word(Some(1), to, word),
                _ => self.transfer_word(None, to, word),
            }
        }
        self.gate.set(10, (address + (words >> 2)) as u16);
    }

    /// Bring a transfer to memory up to date, in blocks of eight bytes.
    pub(super) fn dma_update(&mut self, now: u64) {
        if self.cdc.target == Target::None || self.cdc.halted {
            return;
        }
        let elapsed = now as i64 - self.cdc.moved as i64;
        let bytes = (elapsed + CYCLES_PER_BYTE - 1) / CYCLES_PER_BYTE / 8 * 8;
        let left = i64::from(self.cdc.count);
        if left < bytes {
            self.dma_copy(left as usize + 1);
            self.cdc.moved += ((left + 1) * CYCLES_PER_BYTE) as u64;
            self.transfer_end();
            self.gate.set8(4, (self.gate.get8(4) & 7) | ENDED);
            self.release(1 << 4, self.cdc.moved);
            self.cdc.stop();
        } else if bytes > 0 {
            self.dma_copy(bytes as usize);
            self.cdc.count -= bytes as u16;
            self.cdc.moved += (bytes * CYCLES_PER_BYTE) as u64;
        }
    }

    /// The main CPU has taken program RAM.
    pub(super) fn halt_prg_dma(&mut self, now: u64) {
        self.halt_dma(Target::Prg, now);
    }

    /// The main CPU has been given word RAM.
    pub(super) fn halt_word_dma(&mut self, now: u64) {
        self.halt_dma(Target::Word, now);
    }

    fn halt_dma(&mut self, target: Target, now: u64) {
        if self.cdc.target == target {
            self.dma_update(now);
            self.cdc.halted = self.cdc.target == target;
        }
    }

    /// A new destination restarts the transfer's addressing.
    pub(super) fn dma_redirect(&mut self, now: u64) {
        self.dma_update(now);
        self.dma_start();
        self.gate.set(10, 0);
    }

    /// Decode the block under the drive's head.
    pub(super) fn cdc_decode(&mut self, header: [u8; 4], now: u64) {
        let cdc = &mut self.cdc;
        if cdc.ctrl[0] & DECODE == 0 {
            return;
        }
        cdc.header[0] = header;
        cdc.stat[3] = 0;
        cdc.status &= !DECODED;
        cdc.decoded = now + DECODER_CYCLES;
        if cdc.control & DECODED != 0 {
            // Its own previous interrupt always ends before this one.
            let busy = cdc.irq & TRANSFER_END != 0;
            self.cdc_irq(DECODED, busy);
        }
        if self.cdc.ctrl[0] & WRITE != 0 {
            self.cdc_store(header);
        }
    }

    fn cdc_store(&mut self, header: [u8; 4]) {
        let cdc = &mut self.cdc;
        cdc.block = cdc.block.wrapping_add(BLOCK as u16);
        cdc.write = cdc.write.wrapping_add(BLOCK as u16);
        let start = usize::from(cdc.block) % RAM_BYTES;
        cdc.ram[start..start + 4].copy_from_slice(&header);
        let data = start + 4;
        let end = if header[3] == 1 {
            let end = data + 2048;
            self.cdd
                .read_data(&mut self.disc, None, &mut cdc.ram[data..end]);
            end
        } else {
            let mut subheader = cdc.header[1];
            let at = if cdc.ctrl[1] & MODE2 != 0 {
                data + 8
            } else {
                data
            };
            let end = at + 2328;
            self.cdd
                .read_data(&mut self.disc, Some(&mut subheader), &mut cdc.ram[at..end]);
            cdc.header[1] = subheader;
            if at != data {
                cdc.ram[data..data + 4].copy_from_slice(&subheader);
                cdc.ram[data + 4..data + 8].copy_from_slice(&subheader);
            }
            if cdc.ctrl[0] & AUTO_FORM != 0 {
                cdc.stat[2] = cdc.mode_bits();
            }
            end
        };
        if end > RAM_BYTES {
            cdc.ram.copy_within(RAM_BYTES..end, 0);
        }
    }

    fn next_register(&mut self) {
        let register = self.gate.get8(5);
        if register != 0 {
            self.gate.set8(5, (register + 1) & self.model.registers());
        }
    }

    pub(super) fn cdc_write(&mut self, value: u8, now: u64) {
        let cdc = &mut self.cdc;
        let low = |word: u16| (word & 0xff00) | u16::from(value);
        let high = |word: u16| (word & 0xff) | (u16::from(value) << 8);
        match self.gate.get8(5) {
            1 => {
                let mut before = cdc.irq;
                if now > cdc.decoded {
                    cdc.status |= DECODED;
                    before &= !DECODED;
                }
                cdc.irq = !cdc.status & value & (TRANSFER_END | DECODED);
                cdc.control = value;
                if value & OUTPUT == 0 {
                    cdc.status |= TRANSFER_BUSY | TRANSFER_ON;
                    cdc.stop();
                }
                if cdc.irq != 0 {
                    self.cdc_irq(0, before != 0);
                }
            }
            2 => cdc.count = low(cdc.count),
            3 => cdc.count = high(cdc.count) & 0xfff,
            4 => cdc.source = low(cdc.source),
            5 => cdc.source = high(cdc.source),
            6 if cdc.control & OUTPUT != 0 => {
                cdc.status &= !(TRANSFER_BUSY | TRANSFER_ON);
                self.gate.merge8(4, !7, 0);
                self.dma_start();
                self.cdc.moved = now;
            }
            7 => {
                cdc.status |= TRANSFER_END;
                cdc.irq &= !TRANSFER_END;
            }
            8 => cdc.write = low(cdc.write),
            9 => cdc.write = high(cdc.write),
            10 => {
                cdc.stat[0] = value & DECODE;
                if value & DECODE == 0 {
                    cdc.end_decoder_irq();
                }
                cdc.ctrl[0] = value;
                cdc.stat[2] = cdc.mode_bits();
            }
            11 => {
                cdc.ctrl[1] = value;
                cdc.stat[2] = cdc.mode_bits();
            }
            12 => cdc.block = low(cdc.block),
            13 => cdc.block = high(cdc.block),
            15 => self.cdc_reset(),
            _ => (),
        }
        self.next_register();
    }

    pub(super) fn cdc_read(&mut self, now: u64) -> u8 {
        let cdc = &mut self.cdc;
        let register = self.gate.get8(5);
        let value = match register {
            1 => {
                if now > cdc.decoded {
                    cdc.end_decoder_irq();
                }
                cdc.status
            }
            2 => cdc.count as u8,
            3 => (cdc.count >> 8) as u8,
            4..8 => cdc.header[usize::from(cdc.ctrl[1] & SUBHEADER)][usize::from(register & 3)],
            8 => cdc.block as u8,
            9 => (cdc.block >> 8) as u8,
            10 => cdc.write as u8,
            11 => (cdc.write >> 8) as u8,
            12..15 => cdc.stat[usize::from(register & 3)],
            15 => {
                cdc.end_decoder_irq();
                std::mem::replace(&mut cdc.stat[3], 0x80)
            }
            _ => 0xff,
        };
        self.next_register();
        value
    }

    /// Read gate array register 8. `cpu` is the destination in register 4
    /// that lets this CPU move the transfer on.
    pub(super) fn host_read(&mut self, cpu: u8) -> u16 {
        let value = self.gate.get(8);
        let mode = self.gate.get8(4);
        if mode & (READY | 7) == READY | cpu {
            if mode & ENDED != 0 {
                self.gate.merge8(4, READY, 0);
            } else {
                self.host_fetch();
            }
        }
        value
    }
}

impl State for Cdc {
    const SIZE: usize = 3 * u8::SIZE
        + 4 * u16::SIZE
        + 2
        + 4
        + 8
        + 2 * u64::SIZE
        + u8::SIZE
        + bool::SIZE
        + RAM_BYTES
        + BLOCK;
    fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.status)?;
        w.write(&self.control)?;
        w.write(&self.irq)?;
        w.write(&self.count)?;
        w.write(&self.source)?;
        w.write(&self.block)?;
        w.write(&self.write)?;
        w.write(&self.ctrl)?;
        w.write(&self.stat)?;
        w.write(&self.header)?;
        w.write(&self.moved)?;
        w.write(&self.decoded)?;
        w.write(&(self.target as u8))?;
        w.write(&self.halted)?;
        w.bytes(&self.ram[..])
    }
    fn decode(r: &mut Reader<'_>) -> retroflux_state::Result<Self> {
        let mut cdc = Self {
            status: r.read()?,
            control: r.read()?,
            irq: r.read()?,
            count: r.read()?,
            source: r.read()?,
            block: r.read()?,
            write: r.read()?,
            ctrl: r.read()?,
            stat: r.read()?,
            header: r.read()?,
            moved: r.read()?,
            decoded: r.read()?,
            target: match r.read::<u8>()? {
                0 => Target::None,
                1 => Target::Pcm,
                2 => Target::Prg,
                3 => Target::Half0,
                4 => Target::Word,
                5 => Target::Half1,
                _ => {
                    return Err(Error::new(
                        r.position(),
                        Kind::Invariant("invalid CD transfer target"),
                    ));
                }
            },
            halted: r.read()?,
            ram: crate::boxed(),
        };
        cdc.ram.copy_from_slice(r.bytes(RAM_BYTES + BLOCK)?);
        Ok(cdc)
    }
}

#[cfg(test)]
mod tests {
    use super::{super::*, READY};
    use crate::m68k::Bus as _;

    #[test]
    fn a_write_by_either_cpu_moves_its_transfer_on() {
        let mut mcd = Mcd::new(&vec![0; BIOS_BYTES], Disc::blank(), Default::default());
        mcd.io.cdc.count = 100;
        mcd.io.gate.set8(4, READY | 2);
        let access = Access {
            at: 0,
            pc: 0,
            duration: 0,
        };
        mcd.write_register(8, 0, access);
        assert_eq!(mcd.io.cdc.count, 98);

        // It is the other CPU's turn.
        mcd.io.write16(0, 0xff8008, 0);
        assert_eq!(mcd.io.cdc.count, 98);
        mcd.io.gate.set8(4, READY | 3);
        mcd.io.write16(0, 0xff8008, 0);
        assert_eq!(mcd.io.cdc.count, 96);
    }

    #[test]
    fn later_units_have_more_registers() {
        for (name, registers) in [(b"MEGA-CD BOOT ROM", 16), (b"CDX BOOT ROM    ", 32)] {
            let mut bios = vec![0; BIOS_BYTES];
            bios[0x120..0x130].copy_from_slice(name);
            let mut mcd = Mcd::new(&bios, Disc::blank(), Default::default());
            mcd.io.write8(0, 0xff8005, 0xff);
            assert_eq!(mcd.io.gate.get8(5), registers - 1);
            mcd.io.write16(0, 0xff8004, 0xff);
            assert_eq!(mcd.io.gate.get8(5), registers - 1);
            mcd.io.cdc_write(0, 0);
            assert_eq!(mcd.io.gate.get8(5), 0, "it wraps");
        }
    }

    /// The bank is chosen as the transfer starts, whenever the swap comes.
    #[test]
    fn a_transfer_stays_in_the_bank_of_word_ram_that_it_began_with() {
        const SPLIT: u8 = 4;
        for swap in [16 * 32, 1 << 16] {
            let mut mcd = Mcd::new(&vec![0; BIOS_BYTES], Disc::blank(), Default::default());
            let io = &mut mcd.io;
            io.write8(0, 0xff8003, SPLIT);
            io.cdc.ram.fill(0x5a);
            io.cdc.count = 63;
            io.cdc.status &= !super::TRANSFER_ON;
            io.gate.set8(4, 7);
            io.gate.set(10, 0);
            io.dma_start();

            io.write8(swap, 0xff8003, SPLIT | 1);
            io.dma_update(1 << 16);
            let words = (0..64)
                .step_by(2)
                .map(|a| io.main_peek(0x200000 + a).unwrap());
            assert!(words.eq([0x5a5a; 32]), "swapped at {swap}");
        }
    }
}
