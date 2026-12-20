//! Master System and Game Gear wiring. See NOTICE-Genesis-Plus-GX.md.
use crate::{
    FRAME, POWER_ON,
    cartridge::Sega8,
    mode4::Vdp,
    sound::Sound,
    z80::{self, Z80},
};
use retroflux_state::{Reader, State, Writer};

pub(crate) struct Sms {
    cpu: Z80,
    pub bus: Bus,
    deadline: u64,
    pause: bool,
}

pub(crate) struct Bus {
    pub board: Sega8,
    pub video: Vdp,
    sound: Sound,
    gear: bool,
    pads: [u16; 2],
    serial: [u8; 6],
    memory: u8,
    control: u8,
    h_latch: u8,
}

impl Sms {
    pub fn new(rom: &[u8], gear: bool) -> Self {
        let mut cpu = Z80::default();
        cpu.ticks = POWER_ON / 15 * 15;
        cpu.set_stack(0xdff0);
        Self {
            cpu,
            deadline: 0,
            pause: false,
            bus: Bus {
                board: Sega8::new(rom, gear),
                video: Vdp::new(gear),
                sound: Sound::new(gear),
                gear,
                pads: [0; 2],
                serial: [0xc0, 0, 0xff, 0, 0xff, 0],
                memory: if gear { 0 } else { 0xa8 },
                control: 0xff,
                h_latch: 0,
            },
        }
    }

    fn run_until(&mut self, end: u64) {
        while self.cpu.ticks < end {
            self.bus.video.advance(self.cpu.ticks);
            self.cpu.step(&mut self.bus);
        }
    }

    pub fn frame(&mut self, pads: [u16; 2], audio: &mut Vec<[i16; 2]>) {
        self.bus.pads = pads;
        // Pause is sampled at the beginning of the last line before active display.
        if !self.bus.gear {
            self.run_until(self.deadline + 69 * 3420);
            let down = pads[0] & 128 != 0;
            if down && !self.pause {
                self.cpu.nmi();
            }
            self.pause = down;
        }
        self.deadline += FRAME;
        self.run_until(self.deadline);
        self.bus.video.advance(self.cpu.ticks);
        self.bus.sound.end_frame(self.deadline, audio);
    }

    pub fn reset(&mut self) {
        self.cpu = Z80::default();
        self.cpu.set_stack(0xdff0);
        self.bus.board.registers = [0, 0, 1, 2];
        self.bus.board.pages = [0, 1, 2];
        self.bus.video = Vdp::new(self.bus.gear);
        self.bus.sound = Sound::new(self.bus.gear);
        self.deadline = 0;
        self.cpu.ticks = POWER_ON / 15 * 15;
        self.pause = false;
        self.bus.serial = [0xc0, 0, 0xff, 0, 0xff, 0];
        self.bus.memory = if self.bus.gear { 0 } else { 0xa8 };
        self.bus.control = 0xff;
        self.bus.h_latch = 0;
    }

    pub const SIZE: usize = Z80::SIZE + Vdp::SIZE + Sound::SIZE + 8 + 1 + 7 + 8192 + 6 + 3;
    pub fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        let b = &self.bus;
        w.write(&self.cpu)?;
        w.write(&b.video)?;
        w.write(&b.sound)?;
        w.write(&self.deadline)?;
        w.write(&self.pause)?;
        w.bytes(&b.board.registers)?;
        w.bytes(&b.board.pages)?;
        w.bytes(&b.board.ram)?;
        w.bytes(&b.serial)?;
        w.bytes(&[b.memory, b.control, b.h_latch])
    }
    pub fn restore(&mut self, r: &mut Reader<'_>) -> Result<(), retroflux_sdk::CoreError> {
        let cpu: Z80 = r.read()?;
        let video: Vdp = r.read()?;
        let sound: Sound = r.read()?;
        let deadline: u64 = r.read()?;
        let pause = r.read()?;
        let registers: [u8; 4] = r.read()?;
        let pages = r.read()?;
        let ram = r.bytes(8192)?;
        let serial = r.read()?;
        let [memory, control, h_latch]: [u8; 3] = r.read()?;
        let b = &mut self.bus;
        if !deadline.is_multiple_of(FRAME)
            || deadline > u64::MAX / 2
            || video.time() != if deadline == 0 { 0 } else { cpu.ticks }
            || !sound.at_boundary(deadline, b.gear)
            || !(deadline..=deadline + FRAME).contains(&cpu.ticks)
            || (b.board.save.is_empty() && registers != [0, 0, 1, 2])
            || video.pixels().len() != b.video.pixels().len()
        {
            return Err("inconsistent Sega 8-bit state".into());
        }
        self.cpu = cpu;
        self.deadline = deadline;
        self.pause = pause;
        b.board.registers = registers;
        b.board.pages = pages;
        b.board.ram.copy_from_slice(ram);
        b.video = video;
        b.sound = sound;
        b.serial = serial;
        b.memory = memory;
        b.control = control;
        b.h_latch = h_latch;
        Ok(())
    }
}

impl Bus {
    fn pad(&self, second: bool) -> u8 {
        let [a, b] = self.pads.map(|p| !(p as u8) & 63);
        let mut data = if second { 0xf0 | b >> 2 } else { a | (b << 6) };
        for (pin, bit) in [(0, 5), (1, 6), (2, 3), (3, 7)] {
            if (pin != 0) == second && self.control & (1 << pin) == 0 {
                data = (data & !(1 << bit)) | (((self.control >> (pin + 4)) & 1) << bit);
            }
        }
        data
    }
}

impl z80::Bus for Bus {
    fn irq(&self) -> bool {
        self.video.irq()
    }
    fn read(&mut self, _at: u64, addr: u16) -> u8 {
        self.board.read(addr)
    }
    fn write(&mut self, _at: u64, addr: u16, value: u8) {
        self.board.write(addr, value);
    }
    fn input(&mut self, at: u64, port: u16) -> u8 {
        self.video.advance(at);
        let p = port as u8;
        match p & 0xc1 {
            0 | 1 if self.gear && p < 6 => match p {
                0 => self.serial[0] & !(self.pads[0] as u8 & 128),
                1 => self.serial[1] | (self.serial[2] & 127),
                _ => self.serial[p as usize],
            },
            0x40 => self.video.v_counter(),
            0x41 => self.h_latch,
            0x80 => self.video.read_data(),
            0x81 => self.video.read_status(),
            0xc0 | 0xc1
                if if self.gear {
                    matches!(p, 0xc0 | 0xc1 | 0xdc | 0xdd)
                } else {
                    self.memory & 4 == 0
                } =>
            {
                self.pad(p & 1 != 0)
            }
            _ => 0xff,
        }
    }
    fn output(&mut self, at: u64, port: u16, value: u8) {
        self.video.advance(at);
        let p = port as u8;
        match p & 0xc1 {
            0 | 1 if self.gear && p < 7 => match p {
                1..=3 => self.serial[p as usize] = value,
                5 => self.serial[5] = value & 0xf8,
                6 => self.sound.stereo(at, value),
                _ => (),
            },
            0 if !self.gear || p == 0x3e => self.memory = value,
            1 if !self.gear || p == 0x3f => {
                if !self.control & value & 0xa0 != 0 {
                    self.h_latch = self.video.h_counter();
                }
                self.control = value;
            }
            0x40 | 0x41 => self.sound.write(at, value),
            0x80 => self.video.write_data(value),
            0x81 => self.video.write_control(value),
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::z80::Bus as _;

    #[test]
    fn status_read_crossing_a_scanline_acknowledges_only_the_old_line_interrupt() {
        const LINE: u64 = 3420;
        let mut bus = Sms::new(&[], false).bus;
        // Request HINT on every active line. Line zero's request is still
        // pending when IN A,($BF) begins just before the line-one boundary.
        bus.output(0, 0xbf, 0);
        bus.output(0, 0xbf, 0x8a);
        bus.video.advance(71 * LINE - 60);
        assert!(bus.irq());
        let end = 71 * LINE + 105;
        assert_eq!(bus.input(end, 0xbf) & 0x80, 0x80);
        assert!(bus.irq());
        bus.video.advance(end);
        assert_eq!(bus.input(end + 165, 0xbf) & 0x80, 0);
        assert!(!bus.irq());
    }

    #[test]
    fn counter_reload_uses_control_write_finishing_on_the_line_boundary() {
        const LINE: u64 = 3420;
        let mut bus = Sms::new(&[], true).bus;
        for byte in [0x14, 0x80, 0, 0x8a] {
            bus.output(0, 0xbf, byte);
        }
        // The final OUT completes exactly as the line counter reloads.
        bus.output(70 * LINE - 270, 0xbf, 0xff);
        bus.video.advance(70 * LINE - 165);
        bus.output(70 * LINE, 0xbf, 0x8a);
        assert!(!bus.irq());
        bus.video.advance(70 * LINE + 60);
        assert!(bus.irq());
        bus.input(70 * LINE + 225, 0xbf);
        bus.video.advance(71 * LINE + 60);
        assert!(!bus.irq());
    }
}
