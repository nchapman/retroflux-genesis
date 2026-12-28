//! Master System and Game Gear wiring. See NOTICE-Genesis-Plus-GX.md.
#[cfg(feature = "diagnostics")]
use crate::diagnostics::{Action, Address, Owner, Probe, Value::Byte};
use crate::{
    FRAME, POWER_ON,
    cartridge::Sega8,
    mode4::Vdp,
    reset::ResetClock,
    sound::Sound,
    z80::{self, Z80},
};
use retroflux_state::{Reader, State, Writer};

pub(crate) struct Sms {
    cpu: Z80,
    pub bus: Bus,
    deadline: u64,
    pause: bool,
    reset_clock: ResetClock,
}

pub(crate) struct Bus {
    #[cfg(feature = "diagnostics")]
    pub probe: Probe,
    pub board: Sega8,
    pub video: Vdp,
    sound: Sound,
    gear: bool,
    pads: [u16; 2],
    serial: [u8; 6],
    memory: u8,
    control: u8,
    h_latch: u8,
    fetched: u8,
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
            reset_clock: ResetClock::NEW,
            bus: Bus {
                #[cfg(feature = "diagnostics")]
                probe: Probe::default(),
                board: Sega8::new(rom, gear),
                video: Vdp::new(gear),
                sound: Sound::new(gear),
                gear,
                pads: [0; 2],
                serial: [0xc0, 0, 0xff, 0, 0xff, 0],
                memory: if gear { 0 } else { 0xa8 },
                control: 0xff,
                h_latch: 0,
                fetched: 0,
            },
        }
    }

    fn run_until(&mut self, end: u64) {
        while self.cpu.ticks < end {
            self.bus.advance(self.cpu.ticks);
            self.cpu.step(&mut self.bus);
        }
    }

    pub fn frame(&mut self, pads: [u16; 2], audio: &mut Vec<[i16; 2]>) {
        #[cfg(feature = "profile")]
        crate::profile::select(crate::profile::Family::Eight);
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
        self.bus.advance(self.cpu.ticks);
        self.bus.sound.end_frame(self.deadline, audio);
    }

    pub fn reset(&mut self) {
        self.cpu.reset();
        self.cpu.ticks = self.deadline + self.reset_clock.next() / 15 * 15;
        self.bus.video.discard_overshoot(self.deadline);

        // sms_cart_reset restores paging and the BIOS-less SMS RAM marker,
        // not the I/O registers, pause edge detector or audiovisual devices.
        let board = &mut self.bus.board;
        board.reset_paging();
        if !self.bus.gear {
            board.ram[0] = 0xa8;
        }
    }

    pub const SIZE: usize =
        Z80::SIZE + Vdp::SIZE + Sound::SIZE + 8 + 1 + 7 + 8192 + 6 + 3 + ResetClock::SIZE;
    pub fn state_bytes(&self) -> usize {
        Self::SIZE
            + if self.bus.board.serial.is_some() {
                crate::microwire::Microwire::SIZE
            } else {
                0
            }
    }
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
        w.bytes(&[b.memory, b.control, b.h_latch])?;
        if let Some(chip) = &b.board.serial {
            w.write(chip)?;
        }
        w.write(&self.reset_clock)
    }
    pub fn restore(&mut self, mut r: Reader<'_>) -> Result<(), retroflux_sdk::CoreError> {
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
        let serial_chip = self.bus.board.serial.map(|_| r.read()).transpose()?;
        let reset_clock: ResetClock = r.read()?;
        let b = &mut self.bus;
        // Before the first instruction after reset, video has not yet
        // advanced from the frame boundary to the new CPU phase.
        let awaiting_reset = video.time() == deadline
            && cpu.ticks.checked_sub(deadline) == Some(reset_clock.phase() / 15 * 15);
        if !deadline.is_multiple_of(FRAME)
            || deadline > u64::MAX / 2
            || (!awaiting_reset && video.time() != if deadline == 0 { 0 } else { cpu.ticks })
            || !sound.at_boundary(deadline, b.gear)
            || !(deadline..=deadline + FRAME).contains(&cpu.ticks)
            || (b.board.save.is_empty() && registers != [0, 0, 1, 2])
            || video.is_gear() != b.gear
        {
            return Err("inconsistent Sega 8-bit state".into());
        }
        r.finish()?;
        self.cpu = cpu;
        self.deadline = deadline;
        self.pause = pause;
        self.reset_clock = reset_clock;
        b.board.serial = serial_chip;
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
    fn advance(&mut self, at: u64) {
        #[cfg(feature = "diagnostics")]
        let irq = self.video.irq();
        self.video.advance(at);
        #[cfg(feature = "diagnostics")]
        self.probe
            .irq(at, Owner::Z80, irq.into(), self.video.irq().into());
    }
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
    #[cfg(feature = "diagnostics")]
    fn trace_pc(&mut self, pc: Option<u16>) {
        self.probe.instruction(Owner::Z80, pc.map(u32::from));
    }
    fn irq(&self) -> bool {
        self.video.irq()
    }
    fn fetch(&mut self, at: u64, addr: u16) -> u8 {
        self.fetched = self.read(at, addr);
        self.fetched
    }
    fn read(&mut self, _at: u64, addr: u16) -> u8 {
        let value = self.board.read(addr);
        #[cfg(feature = "diagnostics")]
        self.probe.event(
            _at,
            Action::Read(Address::new(addr, self.board.location(addr)), Byte(value)),
        );
        value
    }
    fn write(&mut self, _at: u64, addr: u16, value: u8) {
        #[cfg(feature = "diagnostics")]
        self.probe.event(
            _at,
            Action::Write(Address::new(addr, self.board.location(addr)), Byte(value)),
        );
        if let Some(cell) = self.board.write_cell(addr, value) {
            #[cfg(feature = "diagnostics")]
            let before = *cell;
            *cell = value;
            #[cfg(feature = "diagnostics")]
            self.probe.store(
                _at,
                Address::new(addr, self.board.location(addr)),
                before,
                value,
            );
        }
    }
    fn input(&mut self, at: u64, port: u16) -> u8 {
        self.advance(at);
        #[cfg(feature = "diagnostics")]
        let irq = self.video.irq();
        let p = port as u8;
        let value = match p & 0xc1 {
            0 | 1 if self.gear && p < 6 => match p {
                0 => self.serial[0] & !(self.pads[0] as u8 & 128),
                1 => self.serial[1] | (self.serial[2] & 127),
                _ => self.serial[p as usize],
            },
            // GX z80_unused_port_r: the reference is pinned to SYSTEM_SMS, not
            // SYSTEM_SMS2 (which reads 0xff). Nothing drives its bus, so
            // the port operand (or the opcode's second byte) lingers.
            0 | 1 if !self.gear => self.fetched,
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
        };
        #[cfg(feature = "diagnostics")]
        {
            self.probe
                .event(at, Action::Read(Address::port(port), Byte(value)));
            self.probe
                .irq(at, Owner::Z80, irq.into(), self.video.irq().into());
        }
        value
    }
    fn output(&mut self, at: u64, port: u16, value: u8) {
        self.advance(at);
        #[cfg(feature = "diagnostics")]
        let irq = self.video.irq();
        #[cfg(feature = "diagnostics")]
        self.probe
            .event(at, Action::Write(Address::port(port), Byte(value)));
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
        #[cfg(feature = "diagnostics")]
        self.probe
            .irq(at, Owner::Z80, irq.into(), self.video.irq().into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::z80::Bus as _;
    fn snapshot(m: &Sms) -> Vec<u8> {
        let mut bytes = vec![0; m.state_bytes()];
        let mut w = Writer::new(&mut bytes);
        m.encode(&mut w).unwrap();
        w.finish().unwrap();
        bytes
    }

    #[test]
    fn unmapped_ports_return_the_last_fetched_byte_on_the_master_system_only() {
        for (gear, expected) in [(false, 0x01), (true, 0xff)] {
            let mut rom = vec![0; 32768];
            // IN A,($01); LD ($c000),A. The Game Gear maps $00-$06 only.
            let port = if gear { 0x07 } else { 0x01 };
            rom[..5].copy_from_slice(&[0xdb, port, 0x32, 0x00, 0xc0]);
            let mut m = Sms::new(&rom, gear);
            m.cpu.step(&mut m.bus);
            m.cpu.step(&mut m.bus);
            assert_eq!(m.bus.board.read(0xc000), expected);
        }
    }

    #[test]
    fn checkpoint_restores_serial_phase_without_rolling_back_the_save() {
        let mut m = Sms::new(&vec![0; 65536], true);
        m.bus.board.serial = Some(crate::microwire::Microwire::NEW);
        m.bus.board.reset_paging();
        m.bus.board.write(0xfffc, 8);
        // Start + READ word zero, then consume the first bit.
        for bit in [1, 1, 0, 0, 0, 0, 0, 0, 0, 0] {
            m.bus.board.write(0x8000, 4 | bit);
            m.bus.board.write(0x8000, 6 | bit);
        }
        assert_eq!(m.bus.board.read(0x8000), 7);
        let state = snapshot(&m);
        m.bus.board.write(0xfffc, 0x80);
        m.bus.board.save[0] = 0;
        m.restore(Reader::new(&state)).unwrap();
        assert_eq!(m.bus.board.read(0x8000), 7);
        assert_eq!(m.bus.board.save[0], 0);
        m.reset();
        assert_eq!(m.bus.board.pages, [0, 1, 0]);
    }

    #[test]
    fn instruction_stepping_matches_frame_batches_across_input_branches() {
        let mut rom = vec![0; 0x8000];
        // Sample the pad and raster, drive PSG attenuation and acknowledge VDP status.
        let program = [
            0xdb, 0xdc, 0xe6, 15, 0xf6, 0x90, 0xd3, 0x7f, 0xdb, 0x7e, 0x32, 0, 0xc0, 0xdb, 0xbf,
            0x18, 0xef,
        ];
        rom[..program.len()].copy_from_slice(&program);
        for gear in [false, true] {
            let mut batched = Sms::new(&rom, gear);
            batched.frame([0; 2], &mut Vec::new());
            let checkpoint = snapshot(&batched);
            let mut stepped = Sms::new(&rom, gear);
            let mut previous = None;
            for pad in [0, 1, 8] {
                for machine in [&mut batched, &mut stepped] {
                    machine.restore(Reader::new(&checkpoint)).unwrap();
                }
                let mut expected = Vec::new();
                batched.frame([pad, 0], &mut expected);
                stepped.bus.pads = [pad, 0];
                stepped.deadline += FRAME;
                while stepped.cpu.ticks < stepped.deadline {
                    stepped.run_until(stepped.cpu.ticks + 1);
                }
                stepped.bus.video.advance(stepped.cpu.ticks);
                let mut actual = Vec::new();
                stepped.bus.sound.end_frame(stepped.deadline, &mut actual);
                assert_eq!(expected, actual);
                assert_eq!(batched.bus.video.pixels(), stepped.bus.video.pixels());
                let state = snapshot(&batched);
                assert!(state == snapshot(&stepped));
                assert!(previous.as_ref() != Some(&state), "guest ignored pad input");
                previous = Some(state);
            }
        }
    }

    #[test]
    fn soft_reset_restarts_execution_without_power_cycling_devices() {
        for gear in [false, true] {
            let mut rom = vec![0; 65536];
            // Store the incoming SP and A before changing them and halting.
            rom[..13].copy_from_slice(&[
                0xed, 0x73, 1, 0xc0, 0x32, 3, 0xc0, 0x31, 0x23, 0xd1, 0x3e, 0x56, 0x76,
            ]);
            let mut m = Sms::new(&rom, gear);
            m.bus.output(0, 0x7f, 0x90);
            m.bus.output(0, 0xbf, 0x34);
            m.bus.output(0, 0xbf, 0x40);
            m.bus.output(0, 0xbe, 0xab);
            m.frame([0; 2], &mut Vec::new());
            m.bus.board.write(0xfffe, 3);
            m.bus.board.write(0xfffc, 8);
            m.bus.board.write(0x8000, 0x44);
            m.bus.board.ram[0] = 0x55;
            m.bus.serial[3] = 4;
            m.bus.memory = 1;
            m.bus.control = 2;
            m.bus.h_latch = 3;
            m.pause = true;
            let before = snapshot(&m);
            m.reset();
            assert_eq!(m.deadline, FRAME);
            assert_eq!(m.cpu.ticks, FRAME);
            assert!(m.pause);
            let b = &m.bus;
            assert_eq!(b.board.registers, [0, 0, 1, 2]);
            assert_eq!(b.board.pages, [0, 1, 2]);
            assert_eq!(b.board.save[0], 0x44);
            assert_eq!(b.board.ram[0], if gear { 0x55 } else { 0xa8 });
            assert_eq!([b.memory, b.control, b.h_latch, b.serial[3]], [1, 2, 3, 4]);
            let sound = Z80::SIZE + Vdp::SIZE;
            assert_eq!(
                snapshot(&m)[sound..sound + Sound::SIZE],
                before[sound..sound + Sound::SIZE]
            );
            m.frame([0; 2], &mut Vec::new());
            assert_eq!(m.bus.board.ram[1..4], [0x23, 0xd1, 0x56]);
            let at = m.cpu.ticks;
            m.bus.output(at, 0xbf, 0x34);
            m.bus.output(at, 0xbf, 0);
            assert_eq!(m.bus.input(at, 0xbe), 0xab);
        }
    }

    #[test]
    fn soft_reset_phase_is_local_and_survives_restore() {
        let mut a = Sms::new(&[0x76; 8192], true);
        let mut b = Sms::new(&[0x76; 8192], true);
        a.frame([0; 2], &mut Vec::new());
        // Z80 cycles read immediately after retro_reset in the pinned macOS GX.
        for phase in [0, 117855, 677040, 410955, 477375, 196185, 42135] {
            b.reset();
            b.restore(Reader::new(&snapshot(&a))).unwrap();
            a.reset();
            b.reset();
            assert_eq!(a.cpu.ticks, FRAME + phase);
            assert_eq!(b.cpu.ticks, a.cpu.ticks);
        }
        let mut invalid = snapshot(&a);
        for value in [0, i32::MAX as u32] {
            invalid[Sms::SIZE - u32::SIZE..].copy_from_slice(&value.to_le_bytes());
            assert!(b.restore(Reader::new(&invalid)).is_err());
        }
    }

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
