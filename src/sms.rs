//! SG-1000, Master System and Game Gear wiring. See NOTICE-Genesis-Plus-GX.md.
#[cfg(feature = "diagnostics")]
use crate::diagnostics::{Action, Address, Owner, Probe, Value::Byte};
use crate::{
    accessory::Accessory,
    catalog::{Controller, Kit},
    controller::{Device, Plugs},
    host::Host,
    mode4::{TALL_ROWS, Vdp},
    model::Model,
    region::Region,
    reset::ResetClock,
    sega8::{Sega8, Tablet},
    sound::Sound,
    timing::LINE,
    ym2413::Ym2413,
    z80::{self, Z80},
};
use retroflux_state::{Reader, State, Writer};

/// The most instructions in a loop that waits for something.
const WAIT: usize = 64;
/// How many times something in the loop may change before giving up on it.
const RESTARTS: u8 = 2;
/// The most lines to let by after failing to find a wait, as a power of two.
const PATIENCE: u32 = 3;
/// The Game Gear's register 0 says that it wasn't sold in Japan.
const OVERSEAS: u8 = 0x40;

pub(crate) struct Sms {
    cpu: Z80,
    pub bus: Bus,
    deadline: u64,
    pause: bool,
    reset_clock: ResetClock,
    /// How many looks for a wait in a row found none, and how many lines to
    /// let by before the next. Only the speed depends on them.
    failures: u32,
    ignored: u32,
    /// How often it passed the time of a wait.
    #[cfg(test)]
    passed: u32,
}

pub(crate) struct Bus {
    #[cfg(feature = "diagnostics")]
    pub probe: Probe,
    pub board: Sega8,
    pub video: Vdp,
    sound: Sound,
    fm: Option<Box<Ym2413>>,
    /// Which sound chips the Japanese Master System lets through.
    mixer: u8,
    model: Model,
    /// Whether this is that Master System.
    japanese: bool,
    /// Whether controller lines set as outputs read low, as on Japanese consoles.
    outputs_low: bool,
    glasses: bool,
    pub accessory: Option<Accessory>,
    /// Controllers that a player chose instead.
    pub plugs: Plugs,
    /// Cycles the sound chip holds the CPU at the end of this instruction.
    stall: u64,
    /// Set by an access that changes anything, or may.
    touched: bool,
    /// Set by a read that can differ in the next line.
    looked: bool,
    pads: [u16; 2],
    serial: [u8; 6],
    memory: u8,
    control: u8,
    h_latch: u8,
    fetched: u8,
}

impl Sms {
    pub fn new(rom: &[u8], kit: impl Into<Kit>) -> Self {
        let kit = kit.into();
        let Kit {
            model,
            controller,
            glasses,
            region,
            fm,
            timing,
            ..
        } = kit;
        let japanese = model.is_master() && region == Region::Japan;
        // Neither console has an I/O chip to turn the controller lines around.
        let fixed = model.is_sg() || model == Model::MarkThree;
        let mut cpu = Z80::default();
        cpu.ticks = timing.power_on() / 15 * 15;
        if model == Model::Converter {
            cpu.hand_over();
        } else if !fixed {
            cpu.set_stack(0xdff0);
        }
        let mut video = Vdp::new(model);
        video.timing = timing;
        let mut console = Self {
            cpu,
            deadline: 0,
            pause: false,
            reset_clock: ResetClock::NEW,
            failures: 0,
            ignored: 0,
            #[cfg(test)]
            passed: 0,
            bus: Bus {
                #[cfg(feature = "diagnostics")]
                probe: Probe::default(),
                board: Sega8::new(rom, kit),
                video,
                sound: Sound::new(model).with_timing(timing),
                fm: fm.then(|| Box::new(Ym2413::new())),
                mixer: 0xff,
                model,
                japanese,
                outputs_low: region == Region::Japan,
                glasses,
                accessory: controller.map(|kind| Accessory::new(kind, region)),
                plugs: Plugs::new(region, true),
                stall: 0,
                touched: false,
                looked: false,
                pads: [0; 2],
                serial: [0x80 | region.version() >> 1, 0, 0xff, 0, 0xff, 0],
                memory: if model.is_master() { 0xa8 } else { 0 },
                control: if fixed { 0xf5 } else { 0xff },
                h_latch: 0,
                fetched: 0,
            },
        };
        if let Some(Controller::Phaser(offset)) = controller {
            console.bus.plugs.phaser = offset;
        }
        console.fill_ram();
        console
    }

    /// Set RAM as the boot ROM leaves it, or as it usually powers on.
    fn fill_ram(&mut self) {
        let bus = &mut self.bus;
        if bus.japanese || bus.model == Model::MarkThree {
            bus.board.ram.fill(0xf0);
        }
        if bus.model.is_master() {
            bus.board.ram[0] = 0xa8;
        }
    }

    /// The one busy loop, kept out of line so that the CPU can be inlined in it.
    #[inline(never)]
    fn run_until(&mut self, end: u64) {
        // Traces list every fetch, and looking at the tablet changes it.
        let skips = !cfg!(feature = "diagnostics") && self.bus.board.tablet.is_none();
        if self.cpu.ticks < end {
            self.bus.advance(self.cpu.ticks);
        }
        while self.cpu.ticks < end {
            if self.ignored > 0 {
                self.ignored -= 1;
            } else if skips {
                self.failures = if self.skip_wait(end) {
                    0
                } else {
                    PATIENCE.min(self.failures + 1)
                };
                self.ignored = (1 << self.failures) - 1;
            }
            let line = self.bus.video.line_end().min(end);
            while self.cpu.ticks < line {
                self.step(end);
            }
        }
    }

    /// Run an instruction. The next one before `end` starts with the devices
    /// up to date. They must not advance to the same time twice, which would
    /// hide a line that started during the instruction.
    fn step(&mut self, end: u64) {
        self.cpu.step(&mut self.bus);
        self.cpu.ticks += std::mem::take(&mut self.bus.stall);
        if self.cpu.ticks < end {
            self.bus.advance(self.cpu.ticks);
        }
    }

    /// Run a few instructions. If they are a loop that waits for something,
    /// pass the time in which it can't come. Returns whether they are.
    fn skip_wait(&mut self, end: u64) -> bool {
        let mut before = self.cpu.clone();
        let mut line = self.bus.video.line_end();
        self.bus.touched = false;
        self.bus.looked = false;
        let mut longest = 0;
        let mut restarts = 0;
        for _ in 0..WAIT {
            let start = self.cpu.ticks;
            self.step(end);
            if self.cpu.ticks >= end {
                return false;
            }
            if self.bus.touched {
                // The first poll in a line can clear what the line set.
                if restarts == RESTARTS {
                    return false;
                }
                restarts += 1;
                before = self.cpu.clone();
                line = self.bus.video.line_end();
                self.bus.touched = false;
                self.bus.looked = false;
                longest = 0;
                continue;
            }
            longest = longest.max(self.cpu.ticks - start);
            if self.cpu.waits_since(&before) {
                break;
            }
        }
        let video = &self.bus.video;
        if !self.cpu.waits_since(&before) || !video.quiet() {
            return false;
        }
        let until = if !self.bus.looked {
            video.quiet_until().min(end)
        } else if video.line_end() == line {
            line.min(end)
        } else {
            return false;
        };
        let pass = self.cpu.ticks - before.ticks;
        let mut passes = until.saturating_sub(self.cpu.ticks) / pass;
        // The video chip remembers a line that starts during an instruction.
        // Stop where the last one can't have.
        let now = self.cpu.ticks;
        while passes > 0
            && now + passes * pass >= video.line_end()
            && (now + passes * pass) % LINE < longest
        {
            passes -= 1;
        }
        if passes == 0 {
            return false;
        }
        self.cpu.repeat(&before, passes);
        #[cfg(test)]
        {
            self.passed += 1;
        }
        let ticks = self.cpu.ticks;
        let start = ticks - ticks % LINE;
        if start >= self.bus.video.line_end() {
            self.bus.advance(start + 1);
        }
        if ticks < end {
            self.bus.advance(ticks);
        }
        true
    }

    pub fn frame(&mut self, mut pads: [u16; 2], host: Host, audio: &mut Vec<[i16; 2]>) {
        #[cfg(feature = "profile")]
        crate::profile::select(crate::profile::Family::Eight);
        let timing = self.bus.video.timing;
        if let Some(accessory) = self.bus.plugged() {
            let pad = pads[0];
            pads[0] = accessory.update(&Host { pad, ..host });
        }
        if self.bus.plugs.has(0) {
            pads[0] = if self.bus.plugs.pause() { 0x80 } else { 0 };
        }
        if let Some(tablet) = &mut self.bus.board.tablet {
            // It takes the place of the first pad, except for Pause.
            tablet.draw(host.pointer, host.pen);
            pads[0] &= 0x80;
        }
        self.bus.pads = pads;
        // Pause is sampled at the beginning of the last line before active display.
        if !self.bus.model.is_gear() {
            // The first line boundary settles this picture's height.
            self.run_until(self.deadline + 3420);
            let blank = u64::from(timing.lines()) - 1 - self.bus.video.height() as u64;
            self.run_until(self.deadline + blank * 3420);
            let down = pads[0] & 128 != 0;
            if down && !self.pause {
                self.cpu.nmi();
            }
            self.pause = down;
        }
        // The game says here which lens is open. Show only the left picture.
        self.bus.video.hold = self.bus.glasses && self.bus.board.ram[0x1ffb] & 1 != 0;
        self.deadline += timing.frame();
        self.run_until(self.deadline);
        self.bus.advance(self.cpu.ticks);
        if let Some(fm) = &mut self.bus.fm {
            fm.run(self.deadline, &mut self.bus.sound);
        }
        self.bus.sound.end_frame(self.deadline, audio);
    }

    /// Whether anything but the built-in or usual controller can be used.
    pub fn has_ports(&self) -> bool {
        !self.bus.model.handheld() && self.bus.board.tablet.is_none()
    }

    /// Plug something into a port, or put back what was there at first.
    pub fn connect(&mut self, port: usize, device: Option<Device>) {
        if port > 1 || !self.has_ports() {
            return;
        }
        let b = &mut self.bus;
        b.plugs.choose(port, device, |_| None);
        if let Some(accessory) = &mut b.accessory {
            accessory.attached = b.plugs.keeps_default(0);
        }
    }

    pub fn reset(&mut self) {
        self.cpu.reset();
        let phase = self.reset_clock.next(self.bus.video.timing);
        self.cpu.ticks = self.deadline + phase / 15 * 15;
        self.bus.video.discard_overshoot(self.deadline);

        // sms_cart_reset restores paging and the BIOS-less SMS RAM marker,
        // not the I/O registers, pause edge detector, video or PSG.
        if let Some(fm) = &mut self.bus.fm {
            fm.reset();
        }
        let board = &mut self.bus.board;
        board.reset_paging();
        if let Some(tablet) = &mut board.tablet {
            tablet.reset();
        }
        self.fill_ram();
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
            + self.bus.board.extra.len()
            + self.bus.board.tablet.as_ref().map_or(0, |_| Tablet::SIZE)
            + self.bus.fm.as_ref().map_or(0, |_| Ym2413::SIZE)
            + usize::from(self.bus.japanese)
            + if self.bus.accessory.is_some() { 2 } else { 0 }
            + if self.bus.plugs.any() {
                2 * Plugs::SMALL
            } else {
                0
            }
            + if self.bus.model.tall() {
                2 * TALL_ROWS + 2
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
        w.bytes(&b.board.extra)?;
        if let Some(tablet) = &b.board.tablet {
            w.bytes(&tablet.state())?;
        }
        if let Some(fm) = &b.fm {
            w.write(&**fm)?;
        }
        if b.japanese {
            w.write(&b.mixer)?;
        }
        if let Some(accessory) = &b.accessory {
            w.bytes(&accessory.phase)?;
        }
        if b.model.tall() {
            w.write(&b.video.output_rows)?;
            for pixel in b.video.tall_rows() {
                w.write(pixel)?;
            }
        }
        w.write(&self.reset_clock)?;
        if b.plugs.any() {
            for port in 0..2 {
                let mut bytes = [0; Plugs::SMALL];
                b.plugs.encode(port, self.deadline, &mut bytes);
                w.bytes(&bytes)?;
            }
        }
        Ok(())
    }
    pub fn restore(&mut self, mut r: Reader<'_>) -> Result<(), retroflux_sdk::CoreError> {
        let cpu: Z80 = r.read()?;
        let mut video: Vdp = r.read()?;
        let timing = self.bus.video.timing;
        video.timing = timing;
        let sound = r.read::<Sound>()?.resume(timing);
        let deadline: u64 = r.read()?;
        let pause = r.read()?;
        let registers: [u8; 4] = r.read()?;
        let pages = r.read()?;
        let ram = r.bytes(8192)?;
        let serial: [u8; 6] = r.read()?;
        if (serial[0] ^ self.bus.serial[0]) & OVERSEAS != 0 {
            return Err("state from a console of another region".into());
        }
        let [memory, control, h_latch]: [u8; 3] = r.read()?;
        let serial_chip = self.bus.board.serial.map(|_| r.read()).transpose()?;
        let extra = r.bytes(self.bus.board.extra.len())?;
        let measuring: Option<[u8; 2]> = self
            .bus
            .board
            .tablet
            .as_ref()
            .map(|_| r.read())
            .transpose()?;
        let fm: Option<Ym2413> = self.bus.fm.as_ref().map(|_| r.read()).transpose()?;
        let mixer = if self.bus.japanese { r.read()? } else { 0xff };
        let phase: Option<[u8; 2]> = self.bus.accessory.as_ref().map(|_| r.read()).transpose()?;
        if video.model().tall() {
            video.output_rows = r.read()?;
            for pixel in video.tall_rows_mut() {
                *pixel = r.read()?;
            }
        }
        let reset_clock: ResetClock = r.read()?;
        let mut plugs = self.bus.plugs.clone();
        if plugs.any() {
            for port in 0..2 {
                let bytes = r.bytes(Plugs::SMALL)?;
                let known = if plugs.has(port) {
                    plugs.decode(port, deadline, bytes)
                } else {
                    bytes == [0; Plugs::SMALL]
                };
                if !known {
                    return Err("different device on a controller port".into());
                }
            }
        }
        let b = &mut self.bus;
        // Before the first instruction after reset, video has not yet
        // advanced from the frame boundary to the new CPU phase.
        let awaiting_reset = video.time() == deadline
            && cpu.ticks.checked_sub(deadline) == Some(reset_clock.phase(timing) / 15 * 15);
        if timing.phase(deadline) != 0
            || deadline > u64::MAX / 2
            || (!awaiting_reset && video.time() != if deadline == 0 { 0 } else { cpu.ticks })
            || !sound.at_boundary(deadline, b.model)
            || fm.as_ref().is_some_and(|fm| !fm.at_boundary(deadline))
            || !(deadline..=deadline + timing.frame()).contains(&cpu.ticks)
            || (b.board.unpaged() && registers != [0, 0, 1, 2])
            || video.model() != b.model
            || (b.accessory.as_ref().zip(phase)).is_some_and(|(a, phase)| !a.accepts(phase))
            || !matches!(video.output_rows, 192 | 224 | 240)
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
        b.board.map_all();
        b.board.ram.copy_from_slice(ram);
        b.board.extra.copy_from_slice(extra);
        if let (Some(tablet), Some(state)) = (&mut b.board.tablet, measuring) {
            tablet.restore(state);
        }
        if let (Some(accessory), Some(phase)) = (&mut b.accessory, phase) {
            accessory.phase = phase;
        }
        b.video = video;
        b.sound = sound;
        b.fm = fm.map(Box::new);
        b.mixer = mixer;
        b.serial = serial;
        b.memory = memory;
        b.control = control;
        b.h_latch = h_latch;
        b.plugs = plugs;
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
    /// Reads of the sound and control ports from $C0 up.
    fn high_port(&mut self, at: u64, p: u8) -> u8 {
        let fm = self
            .fm
            .as_ref()
            .filter(|_| match self.model {
                Model::Converter => p >= 0xf0,
                _ => p & 4 == 0,
            })
            .map(|fm| fm.status());
        let pads = match self.model {
            Model::Gear | Model::GearSms | Model::Converter => {
                matches!(p, 0xc0 | 0xc1 | 0xdc | 0xdd)
            }
            Model::Sms | Model::SmsTwo if self.japanese => {
                if p == 0xf2 {
                    return self.mixer & 3;
                }
                if !matches!(p, 0xc0 | 0xc1 | 0xdc | 0xdd) || self.memory & 4 != 0 {
                    return self.undriven();
                }
                return self.pad(at, p & 1 != 0);
            }
            Model::Sms | Model::SmsTwo => self.memory & 4 == 0,
            // The add-on takes the controllers off the bus.
            Model::MarkThree => fm.is_none(),
            _ => true,
        };
        fm.unwrap_or(0xff) & if pads { self.pad(at, p & 1 != 0) } else { 0xff }
    }

    /// Nothing drives the first model's bus, so the port operand (or the
    /// opcode's second byte) lingers there.
    fn undriven(&self) -> u8 {
        if self.model == Model::Sms {
            self.fetched
        } else {
            0xff
        }
    }

    /// Writes from $C0 up, where only the FM chip and what comes with it are.
    #[cold]
    fn write_fm(&mut self, at: u64, p: u8, value: u8) {
        let Some(fm) = &mut self.fm else {
            return;
        };
        let register = match p {
            0xf0..=0xf2 if self.japanese => p & 3,
            0xf0.. if self.model == Model::Converter => p & 3,
            _ if self.japanese || p & 4 != 0 || self.model == Model::Converter => return,
            _ => p & 3,
        };
        match register {
            0 => return fm.write_address(value),
            1 => return fm.write_data(at, value, &mut self.sound),
            register => {
                // GX YM2413_Write catches up only for odd addresses.
                if register == 3 {
                    fm.run(at.min(self.sound.frame_end()), &mut self.sound);
                }
                fm.enable(value);
            }
        }
        let own_sound = if self.japanese {
            self.mixer = value;
            matches!(value & 3, 0 | 3)
        } else if self.model == Model::MarkThree {
            value & 1 == 0
        } else {
            return;
        };
        self.sound.set_pan(at, if own_sound { 0xff } else { 0 });
    }

    fn plugged(&mut self) -> Option<&mut Accessory> {
        self.accessory.as_mut().filter(|a| a.attached)
    }
    fn pad(&mut self, at: u64, second: bool) -> u8 {
        let mut levels = self.pads.map(|p| !(p as u8) & 63 | 64);
        // Both registers sample both ports, so even port 2 clocks these.
        for (port, level) in levels.iter_mut().enumerate() {
            let beam = (self.control & 2 << (2 * port) != 0).then(|| self.video.beam());
            let lines = match self.plugged().filter(|_| port == 0) {
                Some(accessory) => Some(accessory.read(beam)),
                None => self.plugs.read(port, at, beam),
            };
            if let Some(lines) = lines {
                *level = lines.level;
                self.h_latch = lines.latch.unwrap_or(self.h_latch);
            }
        }
        let [a, b] = levels;
        let mut data = if second {
            // Pin 5 is how a program tells a Genesis from a Master System.
            let console = if self.model == Model::Converter {
                0x10
            } else {
                0x30
            };
            console | (b << 1 & 0x80) | (a & 0x40) | (b >> 2 & 15)
        } else {
            (a & 63) | (b << 6)
        };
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
    fn refresh_used(&mut self) {
        self.touched = true;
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
    fn write(&mut self, _at: u64, addr: u16, mut value: u8) {
        #[cfg(feature = "diagnostics")]
        self.probe.event(
            _at,
            Action::Write(Address::new(addr, self.board.location(addr)), Byte(value)),
        );
        // The rest can reach a mapper.
        let plain = (0xc000..0xfffc).contains(&addr) && !self.board.rare();
        self.touched |= !plain;
        if let Some(cell) = self.board.write_cell(addr, &mut value) {
            self.touched |= *cell != value;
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
        match p & 0xc1 {
            0x40 => self.looked = true,
            0x80 => self.touched = true,
            0x81 => {
                self.looked = true;
                self.touched |= !self.video.idle();
            }
            // Some controllers count reads.
            _ => self.touched |= self.accessory.is_some() || self.plugs.any(),
        }
        let value = match p & 0xc1 {
            0 | 1 if self.model.is_gear() && p < 6 => match p {
                0 => self.serial[0] & !(self.pads[0] as u8 & 128),
                1 => self.serial[1] | (self.serial[2] & 127),
                _ => self.serial[p as usize],
            },
            0 | 1 => self.undriven(),
            0x40 | 0x41 if self.model.is_sg() => 0xff,
            0x40 => self.video.v_counter(),
            0x41 => self.h_latch,
            0x80 => self.video.read_data(),
            0x81 => self.video.read_status(),
            _ => self.high_port(at, p),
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
        self.touched = true;
        let p = port as u8;
        // The SG-1000's writes beat the line that starts during them, where
        // later chips draw that line first.
        let video = p & 0xc0 == 0x80;
        let early = self.model.is_sg() && video && self.video.crosses(at);
        let converter = self.model == Model::Converter;
        if !early && !(converter && video) {
            self.advance(at);
        }
        #[cfg(feature = "diagnostics")]
        let irq = self.video.irq();
        #[cfg(feature = "diagnostics")]
        self.probe
            .event(at, Action::Write(Address::port(port), Byte(value)));
        match p & 0xc1 {
            // Only the export console's I/O chip ignores the address lines between.
            0 | 1
                if self.model.is_sg()
                    || self.model == Model::MarkThree
                    || (self.japanese && p & 0xfe != 0x3e) => {}
            0 | 1 if self.model.is_gear() && p < 7 => match p {
                1..=3 => self.serial[p as usize] = value,
                5 => self.serial[5] = value & 0xf8,
                6 => self.sound.stereo(at, value),
                _ => (),
            },
            0 if self.model.is_master() || p == 0x3e => self.memory = value,
            1 if self.model.is_master() || converter || p == 0x3f => {
                if !self.control & value & 0xa0 != 0 {
                    self.h_latch = self.video.h_counter();
                }
                self.control = if self.outputs_low { value & 15 } else { value };
                let ports = [
                    (value << 1 & 0x60, !value << 5 & 0x60),
                    (value >> 1 & 0x60, !value << 3 & 0x60),
                ];
                if let Some(accessory) = self.plugged() {
                    accessory.drive(ports[0].0, ports[0].1);
                }
                for (port, (lines, mask)) in ports.into_iter().enumerate() {
                    self.plugs.drive(port, at, lines, mask);
                }
            }
            0x40 | 0x41 => {
                self.sound.write(at, value);
                // The separate sound chip's READY line holds the CPU.
                if self.model.is_sg() {
                    self.stall += 32 * 15;
                }
            }
            0x80 | 0x81 if converter => self.video.write_converter(at, p & 1 != 0, value),
            0x80 => self.video.write_data(value),
            0x81 => self.video.write_control(value),
            _ => self.write_fm(at, p, value),
        }
        if early {
            self.advance(at);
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
    use crate::{region::Region, timing::FRAME};
    fn snapshot(m: &Sms) -> Vec<u8> {
        let mut bytes = vec![0; m.state_bytes()];
        let mut w = Writer::new(&mut bytes);
        m.encode(&mut w).unwrap();
        w.finish().unwrap();
        bytes
    }

    #[test]
    fn unmapped_ports_return_the_last_fetched_byte_on_the_master_system_only() {
        for (model, expected) in [(Model::Sms, 0x01), (Model::Gear, 0xff)] {
            let mut rom = vec![0; 32768];
            // IN A,($01); LD ($c000),A. The Game Gear maps $00-$06 only.
            let port = if model.is_gear() { 0x07 } else { 0x01 };
            rom[..5].copy_from_slice(&[0xdb, port, 0x32, 0x00, 0xc0]);
            let mut m = Sms::new(&rom, model);
            m.cpu.step(&mut m.bus);
            m.cpu.step(&mut m.bus);
            assert_eq!(m.bus.board.read(0xc000), expected);
        }
    }

    #[test]
    fn sg_1000_sound_writes_hold_the_cpu() {
        let mut rom = vec![0; 8192];
        rom[..2].copy_from_slice(&[0xd3, 0x7f]); // OUT ($7F),A
        let elapsed = |model| {
            let mut m = Sms::new(&rom, model);
            let start = m.cpu.ticks;
            m.run_until(start + 1);
            m.cpu.ticks - start
        };
        assert_eq!(elapsed(Model::Sg), elapsed(Model::Sms) + 32 * 15);
    }

    #[test]
    fn a_wait_keeps_the_time_of_its_instructions() {
        let halt: &[u8] = &[0xfb, 0x76, 0x18, 0xfc]; // EI; HALT; JR
        // EI, then LD A,($C000); CP B; JR Z; LD B,A; JR for ever.
        let poll: &[u8] = &[0xfb, 0x3a, 0, 0xc0, 0xb8, 0x28, 0xfa, 0x47, 0x18, 0xf7];
        for wait in [halt, poll] {
            let mut rom = vec![0; 32768];
            rom[..5].copy_from_slice(&[0x31, 0xf0, 0xdf, 0xed, 0x56]); // LD SP,$DFF0; IM 1
            let mut at = 5;
            // Interrupt after every sixth line, and after the picture.
            for (register, value) in [(0x80, 0x36), (0x81, 0xe0), (0x8a, 5)] {
                let write = [0x3e, value, 0xd3, 0xbf, 0x3e, register, 0xd3, 0xbf];
                rom[at..at + 8].copy_from_slice(&write);
                at += 8;
            }
            rom[at..at + wait.len()].copy_from_slice(wait);
            // PUSH AF; LD A,($C000); INC A; LD ($C000),A; RRCA; JR C past the
            // acknowledgement IN A,($BF), so half the interrupts come twice.
            let handler = [
                0xf5, 0x3a, 0, 0xc0, 0x3c, 0x32, 0, 0xc0, 0x0f, 0x38, 2, 0xdb, 0xbf, 0xf1, 0xfb,
                0xc9,
            ];
            rom[0x38..0x38 + handler.len()].copy_from_slice(&handler);

            let [mut fast, mut slow] = [(); 2].map(|()| Sms::new(&rom, Model::Sms));
            for part in 1..400 {
                // End at many places in a line.
                let end = part * 7777;
                fast.run_until(end);
                while slow.cpu.ticks < end {
                    slow.bus.advance(slow.cpu.ticks);
                    slow.cpu.step(&mut slow.bus);
                }
                assert!(fast.cpu == slow.cpu, "at {end}");
                for m in [&mut fast, &mut slow] {
                    m.bus.advance(m.cpu.ticks);
                }
                assert_eq!(snapshot(&fast), snapshot(&slow), "at {end}");
            }
            assert_ne!(fast.bus.board.ram[0], 0);
        }
    }

    fn run_slowly(m: &mut Sms, end: u64) {
        while m.cpu.ticks < end {
            m.bus.advance(m.cpu.ticks);
            m.cpu.step(&mut m.bus);
            m.cpu.ticks += std::mem::take(&mut m.bus.stall);
        }
    }

    /// Games roll dice with the refresh counter, which changes in every pass.
    #[test]
    fn a_loop_that_reads_the_refresh_counter_is_not_a_wait() {
        let mut rom = vec![0; 32768];
        // DI; then LD A,R; AND $40; JR Z back to it; LD ($C000),A; HALT
        rom[..11].copy_from_slice(&[
            0xf3, 0xed, 0x5f, 0xe6, 0x40, 0x28, 0xfa, 0x32, 0, 0xc0, 0x76,
        ]);
        let [mut fast, mut slow] = [(); 2].map(|()| Sms::new(&rom, Model::Sg));
        for lines in 1..5 {
            let end = slow.cpu.ticks + lines * LINE;
            fast.run_until(end);
            run_slowly(&mut slow, end);
            assert_eq!(fast.cpu, slow.cpu);
        }
        assert_eq!(fast.bus.board.ram[0], 0x40);
    }

    /// Looking for a wait must not hide a line that starts just as it gives up.
    #[test]
    fn long_work_keeps_every_line_interrupt() {
        for case in 0..600u16 {
            // DI; LD SP,$DFF0; IM 1; line interrupts on, every one to three lines
            let mut code = vec![0xf3, 0x31, 0xf0, 0xdf, 0xed, 0x56];
            for (register, value) in [(0x80, 0x36), (0x81, 0xc0), (0x8a, case as u8 % 3)] {
                code.extend([0x3e, value, 0xd3, 0xbf, 0x3e, register, 0xd3, 0xbf]);
            }
            let top = 0x100 + code.len() as u16;
            code.extend(vec![0x00; usize::from(case % 40)]); // NOP
            code.extend(vec![0x23; 90 + usize::from(case / 40)]); // INC HL
            // IN A,($BF); EI; NOP; DI; JP back
            code.extend([0xdb, 0xbf, 0xfb, 0x00, 0xf3, 0xc3, top as u8, 1]);
            let mut rom = vec![0; 32768];
            rom[..3].copy_from_slice(&[0xc3, 0, 1]);
            // PUSH AF; LD A,($C000); INC A; LD ($C000),A; POP AF; RET
            rom[0x38..0x42]
                .copy_from_slice(&[0xf5, 0x3a, 0, 0xc0, 0x3c, 0x32, 0, 0xc0, 0xf1, 0xc9]);
            rom[0x100..0x100 + code.len()].copy_from_slice(&code);

            let [mut fast, mut slow] = [(); 2].map(|()| Sms::new(&rom, Model::Sms));
            for _ in 0..7 {
                let end = slow.cpu.ticks + 262 * LINE;
                fast.run_until(end);
                run_slowly(&mut slow, end);
                assert!(fast.cpu == slow.cpu, "case {case}");
            }
        }
    }

    /// The first look at the tablet after choosing an axis says it is busy.
    #[test]
    fn a_look_at_the_tablet_is_not_a_wait() {
        // DI; LD HL,$8000; LD B,$80; LD A,1; BIT 7,B; NOP; LD ($6000),A; then
        // BIT 7,(HL); JR NZ back to it; HALT
        let code = [
            0xf3, 0x21, 0, 0x80, 0x06, 0x80, 0x3e, 1, 0xcb, 0x78, 0, 0x32, 0, 0x60, 0xcb, 0x7e,
            0x20, 0xfc, 0x76,
        ];
        let mut rom = vec![0; 32768];
        rom[..3].copy_from_slice(&[0xc3, 0xf3, 0]);
        rom[0xf3..0xf3 + code.len()].copy_from_slice(&code);
        let kit = || Kit {
            board: Some(crate::sega8::Board::Terebi),
            ..Model::Sg.into()
        };
        let [mut fast, mut slow] = [(); 2].map(|()| Sms::new(&rom, kit()));
        let end = slow.cpu.ticks + LINE;
        fast.run_until(end);
        run_slowly(&mut slow, end);
        assert_eq!(fast.cpu, slow.cpu);
    }

    /// Loops of random instructions, with interrupts whose handlers may forget
    /// to acknowledge them, against a machine that never skips.
    #[test]
    fn random_waits_end_at_the_same_time() {
        const BODY: [&[u8]; 16] = [
            &[0x3a, 0x00, 0xc0], // LD A,($C000), which the handler counts up
            &[0x3a, 0x01, 0xc0], // LD A,($C001)
            &[0x32, 0x01, 0xc0], // LD ($C001),A
            &[0xdb, 0xbf],       // IN A,($BF)
            &[0xdb, 0x7e],       // IN A,($7E)
            &[0xdb, 0xdc],       // IN A,($DC)
            &[0xdb, 0x00],       // IN A,($00)
            &[0xcd, 0x80, 0x00], // CALL $80
            &[0xe6, 0x3f],       // AND $3F
            &[0xb7],             // OR A
            &[0x28, 0x01],       // JR Z over the next byte
            &[0x00],             // NOP
            &[0xe3, 0xe3],       // EX (SP),HL twice
            &[0xed, 0x5f],       // LD A,R
            &[0xed, 0x4f],       // LD R,A
            &[0x76],             // HALT
        ];
        let mut random = 1u32;
        let mut next = move |n: u32| {
            random = random.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
            (random >> 8) % n
        };
        let mut skipped = 0;
        for case in 0..120 {
            let model = [
                Model::Sms,
                Model::Gear,
                Model::SmsTwo,
                Model::Sg,
                Model::Converter,
            ][case % 5];
            let mut rom = vec![0; 32768];
            rom[..5].copy_from_slice(&[0x31, 0xf0, 0xdf, 0xed, 0x56]); // LD SP,$DFF0; IM 1
            let mut at = 5;
            let (hint, picture) = (next(2) as u8 * 0x10, next(4).min(1) as u8 * 0x20);
            for (register, value) in [
                (0x80, 0x26 | hint),
                (0x81, 0xc0 | picture),
                (0x8a, next(40) as u8),
            ] {
                let write = [0x3e, value, 0xd3, 0xbf, 0x3e, register, 0xd3, 0xbf];
                rom[at..at + 8].copy_from_slice(&write);
                at += 8;
            }
            rom[at] = if next(8) == 0 { 0xf3 } else { 0xfb };
            let top = at + 1;
            at = top;
            for _ in 0..1 + next(12) {
                let kinds = if next(4) == 0 { 16 } else { 15 };
                let part = BODY[next(kinds) as usize];
                rom[at..at + part.len()].copy_from_slice(part);
                at += part.len();
            }
            rom[at..at + 3].copy_from_slice(&[0xc3, top as u8, 0]); // JP
            rom[0x80..0x84].copy_from_slice(&[0xc5, 0xc1, 0xb7, 0xc9]); // PUSH BC; POP BC; OR A
            // PUSH AF; LD A,($C000); INC A; LD ($C000),A; maybe IN A,($BF)
            let read: &[u8] = if next(4) == 0 { &[0, 0] } else { &[0xdb, 0xbf] };
            rom[0x38..0x40].copy_from_slice(&[0xf5, 0x3a, 0, 0xc0, 0x3c, 0x32, 0, 0xc0]);
            rom[0x40..0x42].copy_from_slice(read);
            rom[0x42..0x45].copy_from_slice(&[0xf1, 0xfb, 0xc9]);

            let [mut fast, mut slow] = [(); 2].map(|()| Sms::new(&rom, model));
            for m in [&mut fast, &mut slow] {
                // Something to draw, and to collide.
                m.bus.video.write_control(0);
                m.bus.video.write_control(0x40);
                (0..0x4000).for_each(|i| m.bus.video.write_data((i * 7 / 8) as u8));
            }
            let start = fast.cpu.ticks;
            for part in 1..30 {
                let end = start + part * (7777 + 1000 * (case as u64 % 90));
                fast.run_until(end);
                run_slowly(&mut slow, end);
                assert!(fast.cpu == slow.cpu, "case {case} at {end}");
                for m in [&mut fast, &mut slow] {
                    m.bus.advance(m.cpu.ticks);
                }
                assert!(snapshot(&fast) == snapshot(&slow), "case {case} at {end}");
                assert!(fast.bus.video.pixels() == slow.bus.video.pixels());
            }
            skipped += u32::from(fast.passed > 0);
        }
        assert!(
            cfg!(feature = "diagnostics") || skipped > 25,
            "{skipped} skipped"
        );
    }

    #[test]
    fn snapshots_carry_model_specific_memory() {
        for model in [
            Model::SgTwo,
            Model::SmsTwo,
            Model::GearSms,
            Model::MarkThree,
        ] {
            let kit = || Kit {
                fm: model.takes_fm(),
                region: Region::Japan,
                expansion: model.is_sg().then_some(crate::catalog::Expansion::Low),
                controller: Some(crate::catalog::Controller::Paddle),
                ..Kit::from(model)
            };
            let mut m = Sms::new(&[0; 8192], kit());
            if let Some(last) = m.bus.board.extra.last_mut() {
                *last = 0x5a;
            }
            m.bus.video.tall_rows_mut()[7] = if model.tall() { 0x1234 } else { 0 };
            m.bus.accessory.as_mut().unwrap().phase = [1, 0];
            let state = snapshot(&m);
            let mut restored = Sms::new(&[0; 8192], kit());
            restored.restore(Reader::new(&state)).unwrap();
            assert_eq!(snapshot(&restored), state);
            assert_eq!(
                restored.bus.video.tall_rows()[7],
                m.bus.video.tall_rows()[7]
            );
        }
    }

    fn with_fm(model: Model, region: Region) -> Bus {
        let kit = Kit {
            fm: true,
            region,
            ..Kit::from(model)
        };
        Sms::new(&[0; 8192], kit).bus
    }

    #[test]
    fn games_find_the_fm_chip_by_writing_its_switch() {
        for (model, region, found) in [
            (Model::SmsTwo, Region::Japan, [0, 1, 2]),
            (Model::SmsTwo, Region::America, [0xf8, 0xf9, 0xf8]),
            (Model::MarkThree, Region::Japan, [0xf8, 0xf9, 0xf8]),
        ] {
            let mut bus = with_fm(model, region);
            // An export console leaves the controllers on the bus.
            bus.memory |= 4;
            let read = [0, 1, 2].map(|value| {
                bus.output(0, 0xf2, value);
                bus.input(0, 0xf2)
            });
            assert_eq!(read, found, "{model:?}");
        }
        let mut bus = Sms::new(&[0; 8192], Model::SmsTwo).bus;
        bus.memory |= 4;
        bus.output(0, 0xf2, 1);
        assert_eq!(bus.input(0, 0xf2), 0xff);
    }

    #[test]
    fn odd_ports_play_what_is_due_before_they_switch_the_fm_chip() {
        for (model, port) in [(Model::SmsTwo, 0xf3), (Model::Converter, 0xff)] {
            let mut bus = with_fm(model, Region::America);
            bus.output(60_000, port, 2);
            let fm = bus.fm.as_ref().unwrap();
            assert!(fm.at_boundary(60_000), "{model:?}");
            bus.output(90_000, port - 1, 1);
            let fm = bus.fm.as_ref().unwrap();
            assert!(!fm.at_boundary(90_000), "{model:?}");
        }
    }

    #[test]
    fn the_fm_adapter_takes_the_controllers_off_the_first_ports() {
        let mut bus = with_fm(Model::MarkThree, Region::Japan);
        bus.pads[0] = 0x10;
        assert_eq!(bus.input(0, 0xc0), 0xf8);
        assert_eq!(bus.input(0, 0xdc), 0xef);
    }

    #[test]
    fn a_genesis_with_the_converter_shows_what_it_is() {
        let mut m = Sms::new(&[0; 8192], Model::Converter);
        assert_eq!(m.bus.input(0, 0xdd), 0xdf);
        assert_eq!(Sms::new(&[0; 8192], Model::SmsTwo).bus.input(0, 0xdd), 0xff);
        // Neither the display nor the beam is on, and the bus floats high.
        assert_eq!(m.bus.input(600, 0xbf), 0x08);
        assert_eq!(m.bus.input(600, 0x00), 0xff);
        // Nothing switches the controllers off.
        m.bus.output(600, 0x3e, 4);
        assert_eq!(m.bus.input(600, 0xdc), 0xff);
        m.bus.pads[0] = 1;
        assert_ne!(m.bus.input(600, 0xdc), 0xff);
    }

    #[test]
    fn japanese_consoles_have_no_lines_to_drive_high() {
        let mut bus = with_fm(Model::SmsTwo, Region::Japan);
        // All outputs high, which an export console reads back.
        bus.output(0, 0x3f, 0xf0);
        assert_eq!(bus.input(0, 0xdd) & 0xc0, 0);
        // It decodes the whole address.
        bus.output(0, 0x01, 0xff);
        assert_eq!(bus.input(0, 0xdd) & 0xc0, 0);
        for (model, region, high) in [
            (Model::SmsTwo, Region::America, 0xc0),
            (Model::Gear, Region::America, 0xc0),
            (Model::Gear, Region::Japan, 0),
            (Model::GearSms, Region::Japan, 0),
        ] {
            let mut bus = with_fm(model, region);
            bus.output(0, 0x3f, 0xf0);
            assert_eq!(bus.input(0, 0xdd) & 0xc0, high, "{model:?} {region:?}");
        }
    }

    #[test]
    fn a_refused_snapshot_leaves_the_model_alone() {
        let mut m = Sms::new(&[0; 8192], Model::SmsTwo);
        let before = snapshot(&m);
        for other in [Model::Sms, Model::Gear] {
            let mut foreign = snapshot(&Sms::new(&[0; 8192], other));
            assert!(m.restore(Reader::new(&foreign)).is_err());
            foreign.resize(before.len(), 0);
            assert!(m.restore(Reader::new(&foreign)).is_err());
        }
        assert_eq!(snapshot(&m), before);
        m.restore(Reader::new(&before)).unwrap();
    }

    #[test]
    fn a_plug_adds_its_place_to_a_state() {
        let console = || Sms::new(&[0; 8192], Model::Sms);
        let mut m = console();
        let plain = snapshot(&m);
        m.connect(1, Some(Device::TwoButton)); // the usual pad
        assert_eq!(snapshot(&m).len(), plain.len());
        m.connect(1, Some(Device::MasterTap));
        m.bus.output(0, 0x3f, 0xff);
        m.bus.output(0, 0x3f, 0x77); // port 2's TH falls
        let state = snapshot(&m);
        assert_eq!(state.len(), plain.len() + 2 * Plugs::SMALL);

        for wrong in [None, Some(Device::Mouse)] {
            let mut other = console();
            other.connect(1, wrong);
            let before = snapshot(&other);
            assert!(other.restore(Reader::new(&state)).is_err(), "{wrong:?}");
            assert_eq!(snapshot(&other), before, "{wrong:?}");
        }
        let mut other = console();
        other.connect(1, Some(Device::MasterTap));
        other.restore(Reader::new(&state)).unwrap();
        assert_eq!(snapshot(&other), state);
    }

    #[test]
    fn a_light_phaser_on_port_two_latches_the_counter() {
        let centre = Host {
            aim: crate::gun::Aim {
                at: Some([0, 0]),
                ..Default::default()
            },
            ..Host::default()
        };
        let lit = |control| {
            let mut m = Sms::new(&[0; 8192], Model::Sms);
            m.connect(1, Some(Device::Phaser));
            m.bus.plugs.update(|_| centre);
            m.bus.output(0, 0x3f, control);
            let mut frame = (0..262 * LINE).step_by(12);
            frame.any(|at| m.bus.input(at, 0xdd) & 0x80 == 0)
        };
        assert!(!lit(0xf7), "the console drives TH");
        assert!(lit(0xff));
    }

    #[test]
    fn a_light_phaser_sees_the_same_beam_on_every_console() {
        let lit = |model| {
            let mut m = Sms::new(&[0; 8192], model);
            m.connect(1, Some(Device::Phaser));
            let centre = Host {
                aim: crate::gun::Aim {
                    at: Some([0, 0]),
                    ..Default::default()
                },
                ..Host::default()
            };
            m.bus.plugs.update(|_| centre);
            m.bus.output(0, 0x3f, 0xff);
            let mut reads = (0..262 * LINE).step_by(15);
            reads.find(|&at| m.bus.input(at, 0xdd) & 0x80 == 0)
        };
        assert!(lit(Model::Sms).is_some());
        assert_eq!(lit(Model::Converter), lit(Model::Sms));
    }

    #[test]
    fn only_the_master_system_has_ports() {
        for (model, ports) in [(Model::Sms, true), (Model::Gear, false)] {
            let mut m = Sms::new(&[0; 8192], model);
            m.connect(0, Some(Device::Mouse));
            assert_eq!((m.has_ports(), m.bus.plugs.any()), (ports, ports));
        }
    }

    #[test]
    fn checkpoint_restores_serial_phase_without_rolling_back_the_save() {
        let mut m = Sms::new(&vec![0; 65536], Model::Gear);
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
        for model in [Model::Sms, Model::Gear] {
            let mut batched = Sms::new(&rom, model);
            batched.frame([0; 2], Host::default(), &mut Vec::new());
            let checkpoint = snapshot(&batched);
            let mut stepped = Sms::new(&rom, model);
            let mut previous = None;
            for pad in [0, 1, 8] {
                for machine in [&mut batched, &mut stepped] {
                    machine.restore(Reader::new(&checkpoint)).unwrap();
                }
                let mut expected = Vec::new();
                batched.frame([pad, 0], Host::default(), &mut expected);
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
        for model in [Model::Sms, Model::Gear] {
            let mut rom = vec![0; 65536];
            // Store the incoming SP and A before changing them and halting.
            rom[..13].copy_from_slice(&[
                0xed, 0x73, 1, 0xc0, 0x32, 3, 0xc0, 0x31, 0x23, 0xd1, 0x3e, 0x56, 0x76,
            ]);
            let mut m = Sms::new(&rom, model);
            m.bus.output(0, 0x7f, 0x90);
            m.bus.output(0, 0xbf, 0x34);
            m.bus.output(0, 0xbf, 0x40);
            m.bus.output(0, 0xbe, 0xab);
            m.frame([0; 2], Host::default(), &mut Vec::new());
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
            assert_eq!(b.board.ram[0], if model.is_gear() { 0x55 } else { 0xa8 });
            assert_eq!([b.memory, b.control, b.h_latch, b.serial[3]], [1, 2, 3, 4]);
            let sound = Z80::SIZE + Vdp::SIZE;
            assert_eq!(
                snapshot(&m)[sound..sound + Sound::SIZE],
                before[sound..sound + Sound::SIZE]
            );
            m.frame([0; 2], Host::default(), &mut Vec::new());
            assert_eq!(m.bus.board.ram[1..4], [0x23, 0xd1, 0x56]);
            let at = m.cpu.ticks;
            m.bus.output(at, 0xbf, 0x34);
            m.bus.output(at, 0xbf, 0);
            assert_eq!(m.bus.input(at, 0xbe), 0xab);
        }
    }

    #[test]
    fn soft_reset_phase_is_local_and_survives_restore() {
        let mut a = Sms::new(&[0x76; 8192], Model::Gear);
        let mut b = Sms::new(&[0x76; 8192], Model::Gear);
        a.frame([0; 2], Host::default(), &mut Vec::new());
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
        let mut bus = Sms::new(&[], Model::Sms).bus;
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
        let mut bus = Sms::new(&[], Model::Gear).bus;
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

    #[test]
    fn a_japanese_paddle_refuses_a_nibble_count_it_never_reaches() {
        let mut kit: Kit = Model::Sms.into();
        kit.controller = Some(crate::catalog::Controller::Paddle);
        kit.region = Region::Japan;
        let mut m = Sms::new(&[0; 32768], kit);
        let count = |m: &mut Sms, count| m.bus.accessory.as_mut().unwrap().phase[1] = count;
        count(&mut m, 255);
        let bad = snapshot(&m);
        count(&mut m, 2);
        let good = snapshot(&m);
        assert!(m.restore(Reader::new(&bad)).is_err());
        m.restore(Reader::new(&good)).unwrap();
        m.bus.input(0, 0xdc);
    }

    #[test]
    fn a_reset_ends_fm_notes() {
        let mut kit: Kit = Model::Sms.into();
        kit.fm = true;
        // Do nothing forever.
        let mut rom = vec![0; 32768];
        rom[..2].copy_from_slice(&[0x18, 0xfe]);
        let mut m = Sms::new(&rom, kit);
        for (register, value) in [(0x30, 0x30), (0x10, 0x80), (0x20, 0x19)] {
            m.bus.output(0, 0xf0, register);
            m.bus.output(0, 0xf1, value);
        }
        m.bus.output(0, 0xf2, 1);
        let swing = |m: &mut Sms, frames| {
            let mut audio = Vec::new();
            for _ in 0..frames {
                audio.clear();
                m.frame([0; 2], Host::default(), &mut audio);
            }
            let levels = audio.iter().map(|sample| i32::from(sample[0]));
            levels.clone().max().unwrap() - levels.min().unwrap()
        };
        assert!(swing(&mut m, 5) > 1000);
        m.reset();
        assert!(swing(&mut m, 30) < 10);
        assert_eq!(m.bus.fm.as_ref().unwrap().status() & 1, 1);
    }

    #[test]
    fn a_special_board_keeps_its_pages_in_a_state() {
        let mut kit: Kit = Model::Sms.into();
        kit.board = Some(crate::sega8::Board::Msx8k);
        let rom: Vec<u8> = (0..32u8).flat_map(|page| [page; 8192]).collect();
        let mut m = Sms::new(&rom, kit);
        m.bus.board.write(0, 9);
        m.bus.board.write(3, 12);
        let state = snapshot(&m);
        let mut other = Sms::new(&rom, kit);
        other.restore(Reader::new(&state)).unwrap();
        let read = |addr| other.bus.board.read(addr);
        assert_eq!([read(0x8000), read(0x6000), read(0x2000)], [9, 12, 1]);
    }
}
