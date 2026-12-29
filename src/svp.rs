/*
 Sega Virtua Processor: an SSP160x DSP and its memory controller. Port of
 core/cart_hw/svp/{ssp16,svp}.c from Genesis Plus GX
 51348f65738b0c75f4b8b4488fbc67645e3769af, modified to idiomatic Rust.

 basic, incomplete SSP160x (SSP1601?) interpreter
 with SVP memory controller emu

 (c) Copyright 2008, Grazvydas "notaz" Ignotas
 Free for non-commercial use.

 For commercial use, separate licencing terms must be obtained.

 Modified for Genesis Plus GX (Eke-Eke): added BIG ENDIAN support, fixed addr/code inversion
*/
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

/// GX runs this many DSP cycles after both CPUs finish each scanline.
const LINE_CYCLES: i32 = 800;
const IRAM: usize = 0x400;
const DRAM: usize = 0x10000;

// Status register flags.
const L: u16 = 1 << 12;
const Z: u16 = 1 << 13;
const V: u16 = 1 << 14;
const N: u16 = 1 << 15;

// Register numbers that instructions treat specially.
const A: u16 = 3;
const P: u16 = 7;
const PM0: usize = 0;
const XST: usize = 3;
const PM4: usize = 4;

// Progress through programming a PM register: address, then mode.
const HAVE_ADDRESS: u16 = 1;
const PROGRAMMED: u16 = 2;
// Virtua Racing's polling loops. GX gives up the rest of the line in one, and
// runs a single instruction per line until the 68000 writes the value.
const WAIT_PM0: u16 = 0x2000;
const WAIT_FE06: u16 = 0x4000;
const WAIT_FE08: u16 = 0x8000;
const WAITING: u16 = WAIT_PM0 | WAIT_FE06 | WAIT_FE08;

pub(crate) struct Svp {
    /// Instruction RAM, then the cartridge ROM from byte $800 to $1ffff.
    program: Box<[u16]>,
    dram: Box<[u16]>,
    ram: [u16; 512],
    x: u16,
    y: u16,
    a: u32,
    st: u16,
    pc: u16,
    stack: [u16; 6],
    depth: u8,
    /// PM0, PM1, PM2, XST and PM4 when not used as memory ports.
    ports: [u16; 5],
    /// Mode in the high half, word address in the low half.
    pmc: u32,
    /// Programmed accesses for each port: reads, then writes.
    access: [[u32; 5]; 2],
    pointers: [u8; 8],
    status: u16,
    cycles: i32,
}

/// GX svp_init looks only for this header mark.
pub(crate) fn installed(rom: &[u8]) -> bool {
    &rom[0x1c8..0x1ca] == b"SV"
}

fn rom_word(rom: &[u8], index: usize) -> u16 {
    rom.get(2 * index..2 * index + 2)
        .map_or(0xffff, |w| u16::from_be_bytes([w[0], w[1]]))
}

impl Svp {
    pub fn new(rom: &[u8]) -> Self {
        let program = (0..0x10000)
            .map(|i| if i < IRAM { 0 } else { rom_word(rom, i) })
            .collect();
        Self::with_program(program)
    }

    fn with_program(program: Box<[u16]>) -> Self {
        Self {
            program,
            dram: vec![0; DRAM].into_boxed_slice(),
            ram: [0; 512],
            x: 0,
            y: 0,
            a: 0,
            st: 0,
            pc: IRAM as u16,
            stack: [0; 6],
            depth: 0,
            ports: [0; 5],
            pmc: 0,
            access: [[0; 5]; 2],
            pointers: [0; 8],
            status: 0,
            cycles: 0,
        }
    }

    #[cfg(test)]
    pub fn program_word(&self, address: usize) -> u16 {
        self.program[address]
    }

    /// Restart the program. Memory and the other registers survive.
    pub fn reset(&mut self) {
        self.status = 0;
        self.pc = IRAM as u16;
        self.depth = 0;
        self.st = 0;
    }

    // --- 68000 side ---

    /// Word index of a DRAM access, or of its two "cell arrange" views that
    /// present a linear bitmap in the order of the VDP's tiles.
    fn dram_index(addr: u32) -> Option<usize> {
        let a = addr as usize;
        let byte = match addr >> 16 {
            0x30 | 0x31 => a & 0x1fffe,
            0x39 => (a & 0xe002) | ((a & 0x7c) << 6) | ((a & 0x1f80) >> 5),
            0x3a => (a & 0xf002) | ((a & 0x3c) << 6) | ((a & 0xfc0) >> 4),
            _ => return None,
        };
        Some(byte >> 1)
    }

    pub fn read_word(&self, addr: u32) -> Option<u16> {
        Self::dram_index(addr).map(|i| self.dram[i])
    }

    pub fn read(&self, addr: u32) -> Option<u8> {
        self.read_word(addr)
            .map(|word| word.to_be_bytes()[addr as usize & 1])
    }

    /// Store a byte if DRAM decodes the address. The cell views are read-only.
    pub fn write(&mut self, addr: u32, value: u8) -> bool {
        if !matches!(addr >> 16, 0x30 | 0x31) {
            return false;
        }
        let word = &mut self.dram[(addr as usize & 0x1ffff) >> 1];
        let mut bytes = word.to_be_bytes();
        bytes[addr as usize & 1] = value;
        *word = u16::from_be_bytes(bytes);
        true
    }

    /// Only a whole nonzero word releases a polling loop.
    pub fn write_word(&mut self, addr: u32, value: u16) {
        self.dram[(addr as usize & 0x1ffff) >> 1] = value;
        if value != 0 {
            match addr & !1 {
                0x30fe06 => self.status &= !WAIT_FE06,
                0x30fe08 => self.status &= !WAIT_FE08,
                _ => {}
            }
        }
    }

    /// Registers at $a15000. Reading the status acknowledges the DSP's write.
    pub fn read_register(&mut self, addr: u32) -> Option<u16> {
        match addr & 0xfe {
            0 | 2 => Some(self.ports[XST]),
            4 => {
                let value = self.ports[PM0];
                self.ports[PM0] &= !1;
                Some(value)
            }
            _ => None,
        }
    }

    pub fn write_register(&mut self, addr: u32, value: u16) {
        if matches!(addr & 0xfe, 0 | 2) {
            self.ports[XST] = value;
            self.ports[PM0] |= 2;
            self.status &= !WAIT_PM0;
        }
    }

    #[cfg(feature = "diagnostics")]
    pub fn location(addr: u32) -> Option<retroflux_sdk::Location> {
        Self::dram_index(addr)
            .map(|i| crate::diagnostics::location("svp", 2 * i + (addr as usize & 1)))
    }

    // --- DSP side ---

    pub fn run_line(&mut self, rom: &[u8]) {
        self.cycles = LINE_CYCLES;
        // Even a waiting DSP executes one instruction.
        loop {
            self.step(rom);
            self.cycles -= 1;
            if self.cycles <= 0 || self.status & WAITING != 0 {
                break;
            }
        }
    }

    fn fetch(&mut self) -> u16 {
        let word = self.program[usize::from(self.pc)];
        self.pc = self.pc.wrapping_add(1);
        word
    }

    /// The last word fetched, which GX inspects to recognize dummy accesses.
    fn fetched(&self) -> u16 {
        self.program[usize::from(self.pc.wrapping_sub(1))]
    }

    /// Byte offset of the running single-word instruction.
    fn offset(&self) -> u32 {
        u32::from(self.pc.wrapping_sub(1)) * 2
    }

    fn high(&self) -> u16 {
        (self.a >> 16) as u16
    }

    fn set_high(&mut self, value: u16) {
        self.a = (self.a & 0xffff) | (u32::from(value) << 16);
    }

    fn product(&self) -> u32 {
        (i32::from(self.x as i16) * i32::from(self.y as i16)).wrapping_mul(2) as u32
    }

    fn read_register_file(&mut self, rom: &[u8], r: u16) -> u16 {
        match r {
            0 => 0xffff,
            1 => self.x,
            2 => self.y,
            3 => self.high(),
            4 => self.st,
            5 => {
                self.depth = self.depth.checked_sub(1).unwrap_or(5);
                self.stack[usize::from(self.depth)]
            }
            6 => self.pc,
            7 => (self.product() >> 16) as u16,
            8..=12 => self.read_port(rom, usize::from(r - 8)),
            14 => self.read_pmc(),
            15 => {
                if self.fetched() == 0x000f {
                    self.status &= !(PROGRAMMED | HAVE_ADDRESS);
                }
                self.a as u16
            }
            _ => 0,
        }
    }

    fn write_register_file(&mut self, r: u16, value: u16) {
        match r {
            1 => self.x = value,
            2 => self.y = value,
            3 => self.set_high(value),
            4 => self.st = value,
            5 => self.push(value),
            6 => self.jump(value),
            8..=12 => self.write_port(usize::from(r - 8), value),
            14 => self.write_pmc(value),
            15 => self.a = (self.a & 0xffff_0000) | u32::from(value),
            _ => {}
        }
    }

    fn push(&mut self, value: u16) {
        if self.depth >= 6 {
            self.depth = 0;
        }
        self.stack[usize::from(self.depth)] = value;
        self.depth += 1;
    }

    fn jump(&mut self, target: u16) {
        self.pc = target;
        self.cycles -= 1;
    }

    // --- External memory ports ---

    /// Step PMC from address to mode and back.
    fn advance_pmc(&mut self) -> bool {
        let mode = self.status & HAVE_ADDRESS != 0;
        if mode {
            self.status |= PROGRAMMED;
        }
        self.status ^= HAVE_ADDRESS;
        mode
    }

    fn read_pmc(&mut self) -> u16 {
        let address = self.pmc as u16;
        if self.advance_pmc() {
            // Not a rotation: bits 4-7 appear twice and the top four are lost.
            (address << 4) | ((address >> 4) & 15)
        } else {
            address
        }
    }

    fn write_pmc(&mut self, value: u16) {
        if self.advance_pmc() {
            self.pmc = (self.pmc & 0xffff) | (u32::from(value) << 16);
        } else {
            self.pmc = (self.pmc & 0xffff_0000) | u32::from(value);
        }
    }

    /// Whether this access goes to external memory. The first one after PMC
    /// is complete only latches it, and moves nothing.
    fn external(&mut self, port: usize, write: bool) -> External {
        if self.status & PROGRAMMED != 0 {
            self.status &= !PROGRAMMED;
            // It has to be a dummy: `ld -, PMx` or `ld PMx, -`.
            let op = self.fetched();
            if op & 0xff0f == 0 || op & 0xfff0 == 0 {
                self.access[usize::from(write)][port] = self.pmc;
            }
            return External::Latched;
        }
        self.status &= !HAVE_ADDRESS;
        if port == PM4 || self.st & 0x60 != 0 {
            External::Memory
        } else {
            External::Raw
        }
    }

    fn read_port(&mut self, rom: &[u8], port: usize) -> u16 {
        let value = match self.external(port, false) {
            External::Latched => 0,
            External::Memory => self.read_memory(rom, port),
            External::Raw => {
                let value = self.ports[port];
                if port == PM0 {
                    if value & 2 == 0 && matches!(self.offset(), 0x800 | 0x1851e) {
                        self.status |= WAIT_PM0;
                    }
                    self.ports[PM0] &= !2;
                }
                return value;
            }
        };
        if port == PM4 && value == 0 {
            match self.offset() {
                0x0854 => self.status |= WAIT_FE08,
                0x4f12 => self.status |= WAIT_FE06,
                _ => {}
            }
        }
        value
    }

    fn read_memory(&mut self, rom: &[u8], port: usize) -> u16 {
        let access = self.access[0][port];
        let (mode, addr) = ((access >> 16) as u16, access as usize & 0xffff);
        let (value, step) = if mode & 0xfff0 == 0x0800 {
            (rom_word(rom, addr | (usize::from(mode & 15) << 16)), 1)
        } else if mode & 0x47ff == 0x0018 {
            (self.dram[addr], increment(mode))
        } else {
            (0, 0)
        };
        // The step carries into the mode's bank bits.
        self.pmc = access.wrapping_add_signed(step);
        self.access[0][port] = self.pmc;
        value
    }

    fn write_port(&mut self, port: usize, value: u16) {
        match self.external(port, true) {
            External::Latched => {}
            External::Memory => self.write_memory(port, value),
            External::Raw => {
                self.ports[port] = value;
                if port == XST {
                    self.ports[PM0] |= 1;
                }
            }
        }
    }

    fn write_memory(&mut self, port: usize, value: u16) {
        let access = self.access[1][port];
        let (mode, addr) = ((access >> 16) as u16, access as usize & 0xffff);
        let cells = mode & 0xfbff == 0x4018;
        let step = if cells || mode & 0x43ff == 0x0018 {
            let word = &mut self.dram[addr];
            *word = if mode & 0x0400 != 0 {
                overwrite(*word, value)
            } else {
                value
            };
            match (cells, addr & 1) {
                (false, _) => increment(mode),
                (true, 0) => 1,
                (true, _) => 31,
            }
        } else if mode & 0x47ff == 0x001c {
            self.program[addr & (IRAM - 1)] = value;
            increment(mode)
        } else {
            0
        };
        self.pmc = access.wrapping_add_signed(step);
        self.access[1][port] = self.pmc;
    }

    // --- Internal RAM operands ---

    /// `(rN)` with its modifier. The fourth pointer of each bank instead
    /// names one of the bank's first four words.
    fn read_indirect(&mut self, bank: u16, r: u16, modifier: u16) -> u16 {
        if r == 3 {
            return self.ram[usize::from(bank << 8 | modifier)];
        }
        let pointer = &mut self.pointers[usize::from(bank << 2 | r)];
        let old = *pointer;
        // `+` and `-` wrap within a power of two that the status selects.
        let mask = match self.st & 7 {
            size if size != 0 && modifier >= 2 => (1 << size) - 1,
            _ => 0xff,
        };
        let next = match modifier {
            0 => old,
            2 => old.wrapping_sub(1),
            _ => old.wrapping_add(1),
        };
        *pointer = (old & !mask) | (next & mask);
        self.ram[usize::from(bank << 8) | usize::from(old)]
    }

    fn write_indirect(&mut self, op: u16, value: u16) {
        let (bank, r, modifier) = operand(op);
        if r == 3 {
            self.ram[usize::from(bank << 8 | modifier)] = value;
            return;
        }
        let pointer = &mut self.pointers[usize::from(bank << 2 | r)];
        self.ram[usize::from(bank << 8) | usize::from(*pointer)] = value;
        // GX ignores the wrap size for writes.
        *pointer = match modifier {
            0 => *pointer,
            2 => pointer.wrapping_sub(1),
            _ => pointer.wrapping_add(1),
        };
    }

    /// `((rN))`: program memory through a RAM word, which then advances.
    fn read_program(&mut self, op: u16) -> u16 {
        let (bank, r, modifier) = operand(op);
        let low = match (r, modifier) {
            (3, _) => modifier,
            (_, 0) => self.pointers[usize::from(bank << 2 | r)].into(),
            _ => return 0,
        };
        let cell = &mut self.ram[usize::from(bank << 8 | low)];
        let address = *cell;
        *cell = cell.wrapping_add(1);
        self.program[usize::from(address)]
    }

    // --- Instructions ---

    fn condition(&self, op: u16) -> bool {
        let expected = op & 0x100 != 0;
        match op & 0xf0 {
            0x00 => true,
            0x50 => (self.st & Z != 0) == expected,
            0x70 => (self.st & N != 0) == expected,
            _ => false,
        }
    }

    fn set_flags(&mut self, value: u32, cleared: u16) {
        self.st &= !cleared;
        if value == 0 {
            self.st |= Z;
        } else {
            self.st |= (value >> 16) as u16 & N;
        }
    }

    fn alu(&mut self, operation: u16, value: u32) {
        let result = match operation {
            1 | 3 => self.a.wrapping_sub(value),
            4 => self.a.wrapping_add(value),
            5 => self.a & value,
            6 => self.a | value,
            _ => self.a ^ value,
        };
        let arithmetic = operation <= 4;
        self.set_flags(result, if arithmetic { L | Z | V | N } else { Z | N });
        if operation != 3 {
            self.a = result;
        }
    }

    /// The ALU's second operand, or nothing if the form is not decoded.
    fn alu_operand(&mut self, rom: &[u8], op: u16) -> Option<u32> {
        let word = match (op >> 9) & 15 {
            0 => match op & 15 {
                P => return Some(self.product()),
                A => return Some(self.a),
                r => self.read_register_file(rom, r),
            },
            1 => self.read_operand(op),
            3 => self.ram[usize::from(op & 0x1ff)],
            4 => self.fetch(),
            5 => self.read_program(op),
            9 => self.pointers[pointer(op)].into(),
            12 => op & 0xff,
            _ => return None,
        };
        Some(u32::from(word) << 16)
    }

    fn read_operand(&mut self, op: u16) -> u16 {
        let (bank, r, modifier) = operand(op);
        self.read_indirect(bank, r, modifier)
    }

    fn load_factors(&mut self, op: u16) {
        self.x = self.read_indirect(0, op & 3, (op >> 2) & 3);
        self.y = self.read_indirect(1, (op >> 4) & 3, (op >> 6) & 3);
    }

    fn modify(&mut self, op: u16) {
        self.a = match op & 7 {
            2 => (self.a.cast_signed() >> 1).cast_unsigned(),
            3 => self.a << 1,
            6 => self.a.wrapping_neg(),
            7 => self.a.cast_signed().unsigned_abs(),
            _ => self.a,
        };
        self.set_flags(self.a, Z | N);
    }

    fn step(&mut self, rom: &[u8]) {
        let op = self.fetch();
        let field = (op >> 4) & 15;
        match op >> 9 {
            0x00 if op == 0 => {}
            0x00 if op == A << 4 | P => self.a = self.product(),
            0x00 => {
                let value = self.read_register_file(rom, op & 15);
                self.write_register_file(field, value);
            }
            0x01 => {
                let value = self.read_operand(op);
                self.write_register_file(field, value);
            }
            0x02 => {
                let value = self.read_register_file(rom, field);
                self.write_indirect(op, value);
            }
            0x03 => self.set_high(self.ram[usize::from(op & 0x1ff)]),
            0x04 => {
                let value = self.fetch();
                self.write_register_file(field, value);
            }
            0x05 => {
                let value = self.read_program(op);
                self.write_register_file(field, value);
            }
            0x06 => {
                let value = self.fetch();
                self.write_indirect(op, value);
            }
            0x07 => self.ram[usize::from(op & 0x1ff)] = self.high(),
            0x09 => self.write_register_file(field, self.pointers[pointer(op)].into()),
            0x0a => self.pointers[pointer(op)] = self.read_register_file(rom, field) as u8,
            0x0c..=0x0f => self.pointers[usize::from(op >> 8) & 7] = op as u8,
            0x1b => {
                self.a = self.a.wrapping_sub(self.product());
                self.set_flags(self.a, Z | N);
                self.load_factors(op);
            }
            0x4b => {
                self.a = self.a.wrapping_add(self.product());
                self.set_flags(self.a, Z | N);
                self.load_factors(op);
            }
            0x5b => {
                self.a = 0;
                self.st &= !(L | Z | V | N);
                self.load_factors(op);
            }
            0x24 | 0x26 => {
                let target = self.fetch();
                if self.condition(op) {
                    if op >> 9 == 0x24 {
                        self.push(self.pc);
                    }
                    self.jump(target);
                }
            }
            0x25 => self.write_register_file(field, self.program[usize::from(self.high())]),
            0x48 if self.condition(op) => self.modify(op),
            form if matches!(form >> 4, 1 | 3..=7) => {
                if let Some(value) = self.alu_operand(rom, op) {
                    self.alu(form >> 4, value);
                }
            }
            _ => {}
        }
    }
}

enum External {
    Latched,
    Memory,
    Raw,
}

/// Bank, pointer and modifier of an indirect operand.
fn operand(op: u16) -> (u16, u16, u16) {
    ((op >> 8) & 1, op & 3, (op >> 2) & 3)
}

fn pointer(op: u16) -> usize {
    usize::from((op >> 6) & 4 | op & 3)
}

/// Address step after an access: 0, 1, 2, 4, 8, 16, 32 or 128 words.
fn increment(mode: u16) -> i32 {
    let step = match (mode >> 11) & 7 {
        0 => 0,
        7 => 128,
        n => 1 << (n - 1),
    };
    if mode & 0x8000 != 0 { -step } else { step }
}

/// Write only the nonzero pixels of four.
fn overwrite(old: u16, new: u16) -> u16 {
    [0xf000, 0x0f00, 0x00f0, 0x000f]
        .into_iter()
        .filter(|mask| new & mask != 0)
        .fold(old, |word, mask| (word & !mask) | (new & mask))
}

macro_rules! registers {
    ($($field:ident: $ty:ty,)+) => {
        impl Svp {
            pub const SIZE: usize = 2 * (IRAM + DRAM) $(+ <$ty>::SIZE)+;

            pub fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
                for word in self.program[..IRAM].iter().chain(&self.dram) {
                    w.write(word)?;
                }
                $(w.write(&self.$field)?;)+
                Ok(())
            }

            /// The program ROM is not in the state. It is this one's, since
            /// the cartridge's can have a Game Genie's codes in it.
            pub fn decode(&self, r: &mut Reader<'_>) -> Result<Self> {
                let mut svp = Self::with_program(self.program.clone());
                for word in svp.program[..IRAM].iter_mut().chain(&mut svp.dram) {
                    *word = r.read()?;
                }
                $(svp.$field = r.read()?;)+
                if svp.depth > 6 || svp.status & !(WAITING | PROGRAMMED | HAVE_ADDRESS) != 0 {
                    return Err(Error::new(r.position(), Kind::Invariant("invalid SVP state")));
                }
                Ok(svp)
            }
        }
    };
}

registers! {
    ram: [u16; 512],
    x: u16,
    y: u16,
    a: u32,
    st: u16,
    pc: u16,
    stack: [u16; 6],
    depth: u8,
    ports: [u16; 5],
    pmc: u32,
    access: [[u32; 5]; 2],
    pointers: [u8; 8],
    status: u16,
}

#[cfg(test)]
#[path = "svp/tests.rs"]
mod tests;
