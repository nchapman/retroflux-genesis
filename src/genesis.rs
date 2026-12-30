//! Genesis motherboard. Port of GX genesis.c, mem68k.c, memz80.c, io_ctrl.c
//! and system_frame_gen (see NOTICE-Genesis-Plus-GX.md).
mod paired;

#[cfg(feature = "diagnostics")]
use crate::diagnostics::{
    Action, Address, Event, Owner, Probe,
    Value::{Byte, Word},
    location,
};
use crate::{
    boxed,
    cartridge::Linear,
    controller::{Device, Plugs},
    disc::{Disc, Shelf},
    gun::{Aim, Gun},
    lock_on::LockOn,
    m68k::{self, M68k},
    mapper::Open,
    mcd::{self, Mcd},
    mode5::{LINE, Vdp},
    pad::Pad,
    pico::{self, Pico, Tablet},
    reset::ResetClock,
    sound::Sound,
    svp::Svp,
    timing::Locale,
    ym2612::Ym2612,
    z80::{self, Z80},
};
use paired::Paired;
use retroflux_state::{Reader, State, Writer};

pub(crate) struct Genesis {
    main: M68k,
    sub: Z80,
    pub bus: Bus,
    deadline: u64,
    reset_clock: ResetClock,
    default_six: bool,
    low_pass: Option<[i16; 2]>,
}

pub(crate) struct Bus {
    #[cfg(feature = "diagnostics")]
    pub probe: Probe,
    pub board: Linear,
    pub ram: Box<[u8; 65536]>,
    pub video: Vdp,
    zram: Box<[u8; 8192]>,
    bank: u32,
    request: bool,
    released: bool,
    restart: bool,
    zirq: bool,
    zhold: bool,
    zphase: u64,
    // Stable for the duration of each Z80 slice; used by banked open-bus reads.
    main_pc: u32,
    unmasked: u8,
    // End of the 68000's current timeslice.
    slice_end: u64,
    // Until when only the 68000 can change memory or raise an interrupt.
    horizon: u64,
    // The 68000 has used something other than memory, or written to it.
    disturbed: bool,
    // Until when what else it has read stays the same.
    steady: u64,
    #[cfg(test)]
    never_skips: bool,
    #[cfg(test)]
    device_reads: u64,
    wait: u64,
    dispatch: u64,
    duration: u64,
    sound: Sound,
    fm: Ym2612,
    io: [u8; 16],
    // The console's two ports, then the two on a J-Cart.
    pads: [Pad; 4],
    input: [u16; 4],
    six: [bool; 4],
    gun: Option<Gun>,
    // Set from the host before every frame, like `input`.
    aims: [Aim; 2],
    /// Controllers that a player chose instead of all those.
    pub plugs: Plugs,
    /// Set on a Pico, which has no controller ports or Z80.
    pub pico: Option<Pico>,
    /// The Sega CD below the console.
    pub mcd: Option<Box<Mcd>>,
}

/// Where the version register says that the console was sold.
const REGION: u8 = 0xc0;
const IO: [u8; 16] = [0xa0, 0, 0, 0, 0, 0, 0, 0xff, 0, 0, 0xff, 0, 0, 0xfb, 0, 0];

impl Genesis {
    pub fn new(rom: &[u8], locale: impl Into<Locale>, six: bool) -> Self {
        Self::with_lock_on(rom, None, locale, six)
    }

    /// A console with a device between it and the cartridge.
    pub fn with_lock_on(
        rom: &[u8],
        lock_on: Option<LockOn>,
        locale: impl Into<Locale>,
        six: bool,
    ) -> Self {
        let locale = locale.into();
        let gun = Gun::installed(rom);
        let board = match lock_on {
            Some(lock_on) => Linear::with_lock_on(rom, lock_on),
            None => Linear::new(rom),
        };
        let mut console = Self::build(board, gun, None, locale, six);
        // The line that an expansion unit pulls down is high.
        console.bus.io[0] = locale.region.version() | 0x20;
        console
    }

    /// The console started by a Sega CD's BIOS.
    pub fn sega_cd(bios: &[u8], mut disc: Disc, locale: impl Into<Locale>, six: bool) -> Self {
        let locale = locale.into();
        let gun = Gun::installed(&disc.header()).map(Gun::on_disc);
        let mcd = Box::new(Mcd::new(bios, disc, locale.timing));
        let mut console = Self::build(Linear::empty(), gun, Some(mcd), locale, six);
        // An expansion unit pulls down a line of the version register.
        console.bus.io[0] = locale.region.version();
        console
    }

    /// Put a Sega CD below a console that starts from its cartridge.
    pub fn attach_cd(&mut self, bios: &[u8], disc: Disc) {
        let timing = self.bus.video.timing;
        self.bus.mcd = Some(Box::new(Mcd::beside_cartridge(bios, disc, timing)));
        self.bus.io[0] &= !0x20;
        self.bus.gun = self.bus.gun.map(Gun::on_disc);
    }

    /// Tell the drive which discs the player has.
    pub fn stock(&mut self, shelf: Shelf) {
        if let Some(unit) = &mut self.bus.mcd {
            unit.shelf = shelf;
        }
    }

    fn build(
        board: Linear,
        gun: Option<Gun>,
        mcd: Option<Box<Mcd>>,
        Locale { region, timing }: Locale,
        six: bool,
    ) -> Self {
        let mut video = Vdp::default();
        video.timing = timing;
        let mut bus = Bus {
            #[cfg(feature = "diagnostics")]
            probe: Probe::default(),
            board,
            ram: boxed(),
            video,
            zram: boxed(),
            bank: 0,
            request: false,
            released: false,
            restart: false,
            zirq: false,
            zhold: false,
            zphase: 0,
            main_pc: 0,
            unmasked: 0,
            slice_end: 0,
            horizon: 0,
            disturbed: false,
            steady: 0,
            #[cfg(test)]
            never_skips: false,
            #[cfg(test)]
            device_reads: 0,
            wait: 0,
            dispatch: 0,
            duration: 0,
            sound: Sound::genesis().with_timing(timing),
            fm: Ym2612::default(),
            io: IO,
            pads: [Pad::default(); 4],
            input: [0; 4],
            six: [six; 4],
            gun,
            aims: [Aim::default(); 2],
            plugs: Plugs::new(region, false),
            pico: None,
            mcd,
        };
        let mut main = M68k::default();
        main.ticks = timing.power_on();
        main.reset(&mut bus);
        Self {
            main,
            sub: Z80::default(),
            bus,
            deadline: 0,
            reset_clock: ResetClock::NEW,
            default_six: six,
            low_pass: None,
        }
    }

    pub fn pico(rom: &[u8], locale: impl Into<Locale>) -> Self {
        let locale = locale.into();
        let mut console = Self::new(rom, locale, false);
        console.bus.pico = Some(Pico::new(locale.region));
        console.bus.gun = None;
        console
    }

    pub fn draw(&mut self, tablet: Tablet) {
        if let Some(pico) = &mut self.bus.pico {
            pico.update(tablet);
        }
    }

    pub fn enable_low_pass(&mut self) {
        self.low_pass = Some([0; 2]);
    }

    pub fn pad_types(&self) -> [bool; 2] {
        [self.bus.six[0], self.bus.six[1]]
    }

    pub fn aim(&mut self, aims: [Aim; 2]) {
        self.bus.aims = aims;
    }

    /// The players on the console's two ports, then a J-Cart's.
    pub fn players(&self) -> [u32; 4] {
        let [second, after] = self.bus.plugs.players();
        [0, second, after, after + 1]
    }

    /// Plug something into a port, or put back what was there at first.
    pub fn connect(&mut self, port: usize, device: Option<Device>) {
        if self.bus.pico.is_some() {
            return;
        }
        if port > 1 {
            // Only pads fit on a J-Cart.
            return match device {
                None => self.select_pad(port, None),
                Some(Device::Pad { six }) => self.select_pad(port, Some(six)),
                _ => (),
            };
        }
        let (own, on_disc) = (self.bus.gun, self.bus.mcd.is_some());
        let had = [0, 1].map(|port| self.bus.plugs.has(port));
        let pads = self.bus.plugs.choose(port, device, |device| {
            let gun = Gun::chosen(device, own)?;
            Some(if on_disc { gun.on_disc() } else { gun })
        });
        for (port, six) in (0..).zip(pads) {
            self.select_pad(port, six);
            // A state does not keep the pad that a plug took the place of.
            if had[port] && !self.bus.plugs.has(port) {
                self.replace_pad(port);
            }
        }
    }

    /// A new pad starts its handshake on the existing TH line.
    fn replace_pad(&mut self, port: usize) {
        let mut pad = Pad::default();
        if port < 2 {
            let (value, direction) = (self.bus.io[port + 1], self.bus.io[port + 4]);
            pad.drive(self.deadline, value, direction, self.bus.six[port]);
        }
        self.bus.pads[port] = pad;
    }

    pub fn select_pad(&mut self, port: usize, six: Option<bool>) {
        let Some(current) = self.bus.six.get_mut(port) else {
            return;
        };
        let next = six.unwrap_or(self.default_six);
        let changed = *current != next;
        *current = next;
        let mut unplugged = false;
        if port == 1
            && let Some(gun) = &mut self.bus.gun
        {
            // The game's gun is the default; asking for a pad replaces it.
            unplugged = gun.attached && six.is_some();
            gun.attached = six.is_none();
        }
        if changed || unplugged {
            self.replace_pad(port);
        }
    }

    pub fn reset(&mut self) {
        let b = &mut self.bus;
        let phase = self.reset_clock.next(b.video.timing);
        self.main.ticks = self.deadline + phase;
        self.sub.ticks = self.deadline + phase / 15 * 15;
        self.sub.reset();
        b.request = false;
        b.released = false;
        b.video.request(0);
        b.fm.reset(self.deadline);
        b.bank = 0;
        b.board.reset();
        if let Some(pico) = &mut b.pico {
            pico.reset();
        }
        // The button resets the console alone.
        if let Some(mcd) = &mut b.mcd {
            mcd.wake_main();
        }
        self.main.reset(b);
    }

    /// How much memory the host keeps between sessions in the cartridge, then
    /// in a Sega CD.
    pub fn save_sizes(&self) -> [usize; 2] {
        let unit = self.bus.mcd.as_ref().map_or(0, |mcd| mcd.io.save.len());
        [self.bus.board.save.len(), unit]
    }

    pub fn save_ram_mut(&mut self) -> [&mut [u8]; 2] {
        let unit = match &mut self.bus.mcd {
            Some(mcd) => &mut mcd.io.save[..],
            None => &mut [],
        };
        [&mut self.bus.board.save, unit]
    }

    /// The same memory, leaving out what is sure to be as it was at the last
    /// call.
    pub fn take_unsaved(&mut self) -> [Option<&[u8]>; 2] {
        let unit = self.bus.mcd.as_mut().and_then(|mcd| mcd.io.take_unsaved());
        [Some(&self.bus.board.save), unit]
    }

    pub fn frame(&mut self, input: [u16; 4], audio: &mut Vec<[i16; 2]>) {
        #[cfg(feature = "profile")]
        crate::profile::select(crate::profile::Family::Genesis);
        let timing = self.bus.video.timing;
        let start = self.deadline;
        self.deadline += timing.frame();
        self.bus.input = input;
        // GX runs the 68000 first in each scanline (split at VINT). Even
        // an earlier bank access in that slice sees the resulting DMA end.
        if let Some(mcd) = &mut self.bus.mcd {
            mcd.begin_frame(start);
        }
        if start != 0 {
            let vint = start + self.bus.video.vint_delay();
            self.run_until(vint);
            #[cfg(feature = "diagnostics")]
            self.bus
                .probe
                .irq(vint, Owner::Z80, self.bus.zirq.into(), 1);
            self.bus.zirq = true;
        }
        for line in 1..=u64::from(timing.lines()) {
            self.run_until(start + line * LINE);
            #[cfg(feature = "diagnostics")]
            self.bus
                .probe
                .irq(start + line * LINE, Owner::Z80, self.bus.zirq.into(), 0);
            self.bus.zirq = false;
            self.bus.track_gun();
            if let Some(pico) = &mut self.bus.pico {
                pico.play(line);
            }
        }
        let b = &mut self.bus;
        for (at, sample) in b.fm.finish_frame(self.deadline) {
            b.sound.fm(at, sample);
        }
        if let Some(mcd) = &mut b.mcd {
            mcd.end_frame();
            let samples = b.sound.samples(self.deadline);
            let (pcm, cd) = mcd.io.end_frame(samples);
            b.sound.mix(samples, pcm);
            b.sound.mix(samples, cd);
        }
        b.sound.end_frame(self.deadline, audio);
        if let Some(history) = &mut self.low_pass {
            crate::sound::model_one_low_pass(history, audio);
        }
    }

    fn run_until(&mut self, end: u64) {
        if self.bus.mcd.is_none() {
            self.run_main::<false>(end);
        } else if end.is_multiple_of(LINE) {
            self.run_with_cd(end);
        } else {
            self.run_main::<true>(end);
        }
        if self.bus.running() {
            self.run_sub(end);
        }
        if end.is_multiple_of(LINE) {
            self.bus.refresh_dma(end);
        }
        self.bus.advance(end);
    }

    /// Run a scanline on both 68000s. Each catches up with the other when it
    /// uses something that they share.
    fn run_with_cd(&mut self, end: u64) {
        let Some(mcd) = &self.bus.mcd else { return };
        let last = mcd.line_end();
        loop {
            let Some(mcd) = &self.bus.mcd else { return };
            let (main_end, sub_end) = mcd.next_stop(end, last);
            self.run_main::<true>(main_end);
            let Some(mcd) = &mut self.bus.mcd else { return };
            if let Some(at) = mcd.run(sub_end) {
                self.wake_main(at);
                self.finish_sub_slice(sub_end);
            }
            if let Some(mcd) = &mut self.bus.mcd {
                mcd.advance(sub_end);
                if self.main.ticks >= end && mcd.caught_up_to(last) {
                    mcd.end_line();
                    return;
                }
            }
        }
    }

    /// The sub CPU has released the main CPU from a polling loop.
    fn wake_main(&mut self, at: u64) {
        self.main.ticks = at;
        self.bus.video.rewind(at);
    }

    /// Run the rest of the sub CPU's timeslice once it has released the main
    /// CPU. As in GX, the main CPU only catches up when the sub CPU uses a
    /// register that they share, and has its own turn afterwards.
    fn finish_sub_slice(&mut self, sub_end: u64) {
        while let Some(mcd) = &mut self.bus.mcd
            && let Some(mut cpu) = mcd.begin_step(sub_end)
        {
            if let Some(mut bus) = Paired::new(self) {
                cpu.step(&mut bus);
            }
            if let Some(mcd) = &mut self.bus.mcd {
                mcd.end_step(cpu, sub_end);
            }
        }
    }

    /// Whether the main CPU sleeps for the whole of a new timeslice.
    fn sleeps(&mut self) -> bool {
        let level = m68k::Bus::irq(&self.bus);
        let Some(mcd) = &mut self.bus.mcd else {
            return false;
        };
        if mcd.main_sleeps() && self.main.accepts(level) {
            mcd.wake_main();
        }
        mcd.main_sleeps()
    }

    fn run_main<const CD: bool>(&mut self, end: u64) {
        self.bus.slice_end = end;
        if CD && self.main.ticks < end && self.sleeps() {
            self.main.ticks = end;
            return;
        }
        // The VINT falls on the first line of a frame, where a bus access can
        // also cross it and leave it due. On any other line, the video has no
        // event until the slice ends.
        let phase = self.bus.video.timing.phase(end);
        let quiet = phase > LINE || phase == 0;
        self.bus.horizon = if quiet { end } else { 0 };
        // Memory may have changed since the last timeslice.
        self.bus.disturbed = true;
        if self.main.ticks < end {
            self.main.poll(&mut self.bus);
        }
        // An interrupt latency slot belongs to the instruction before it:
        // GX runs it before returning to the raster, even past the end.
        while self.main.ticks < end || self.main.in_latency_slot() {
            let b = &mut self.bus;
            if !self.main.in_latency_slot() {
                if quiet {
                    b.video.advance_quietly(self.main.ticks);
                } else {
                    b.advance(self.main.ticks);
                }
            }
            let was_running = b.running();
            self.main.step(b);
            let done = self.main.ticks + std::mem::take(&mut b.wait);
            let resume = b.video.resume_after(done);
            count!(stall, resume.saturating_sub(self.main.ticks));
            #[cfg(feature = "diagnostics")]
            if resume > done {
                b.probe.event(done, Action::Stall(resume - done));
            }
            self.main.ticks = if self.main.idle() { end } else { resume };
            if CD && b.mcd.as_ref().is_some_and(|mcd| mcd.main_sleeps()) {
                self.main.ticks = end + b.duration;
            }
            b.duration = 0;
            if std::mem::take(&mut b.restart) {
                self.sub.reset();
            }
            if !was_running && b.running() {
                self.sub.ticks = b.dispatch.div_ceil(15) * 15;
            } else if was_running && !b.running() {
                // A bus grant or reset is a synchronization point. A grant
                // exactly on an instruction boundary wins the tie.
                let dispatch = b.dispatch;
                self.run_sub(dispatch);
                if !self.bus.released {
                    self.bus.fm.reset(dispatch);
                }
            }
        }
    }

    fn run_sub(&mut self, end: u64) {
        let b = &mut self.bus;
        b.main_pc = self.main.pc();
        let mut parked = None;
        while self.sub.ticks < end {
            let pc = self.sub.pc();
            self.sub.step(b);
            b.zphase = 0;
            self.sub.ticks += std::mem::take(&mut b.wait);
            if std::mem::take(&mut b.zhold) {
                // Both CPUs resume together at the precomputed release of
                // an external DMA spanning multiple VDP batches.
                self.sub.ticks = self.main.ticks;
            }
            // Drivers wait for interrupts in a jump to itself. Fetches from
            // the Z80's own RAM have no wait states or side effects.
            if self.sub.pc() == pc && pc < 0x4000 && !cfg!(feature = "diagnostics") {
                if let Some(before) = &parked {
                    self.sub.wait_in_place(before, end);
                }
                parked = Some(self.sub.clone());
            } else {
                parked = None;
            }
        }
    }

    pub const SIZE: usize = M68k::SIZE
        + Z80::SIZE
        + Vdp::SIZE
        + Sound::SIZE
        + Ym2612::SIZE
        + 8
        + 65536
        + 8192
        + 4
        + 3
        + 16
        + 2 * Pad::SIZE
        + ResetClock::SIZE;

    // Only filtered snapshots carry the stereo tail. The envelope checks
    // exact length before decoding, keeping unfiltered v2 states unchanged.
    pub fn state_bytes(&self) -> usize {
        Self::SIZE
            + self.low_pass.map_or(0, |_| <[i16; 2]>::SIZE)
            + self
                .bus
                .board
                .serial
                .as_ref()
                .map_or(0, crate::i2c::Port::state_bytes)
            + self.bus.board.banks.map_or(0, |_| <[u8; 7]>::SIZE)
            + self.bus.board.bank.len()
            + usize::from(self.bus.board.j_cart) * (2 * bool::SIZE + 2 * Pad::SIZE)
            + self.bus.gun.map_or(0, |_| bool::SIZE + u8::SIZE)
            + self.bus.board.svp.as_ref().map_or(0, |_| Svp::SIZE)
            + self
                .bus
                .board
                .mapper
                .as_ref()
                .map_or(0, |m| m.state_bytes())
            + self
                .bus
                .board
                .lock_on
                .as_ref()
                .map_or(0, |l| l.state_bytes())
            + self.bus.pico.as_ref().map_or(0, |_| Pico::SIZE)
            + self.bus.mcd.as_ref().map_or(0, |_| Mcd::SIZE)
    }

    pub fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        let b = &self.bus;
        w.write(&self.main)?;
        w.write(&self.sub)?;
        w.write(&b.video)?;
        w.write(&b.sound)?;
        w.write(&b.fm)?;
        w.write(&self.deadline)?;
        w.bytes(&b.ram[..])?;
        w.bytes(&b.zram[..])?;
        w.write(&b.bank)?;
        w.write(&b.request)?;
        w.write(&b.released)?;
        w.write(&b.board.control)?;
        if let Some(banks) = &b.board.banks {
            w.write(banks)?;
        }
        if let Some(port) = &b.board.serial {
            port.encode(w)?;
        }
        w.bytes(&b.board.bank)?;
        if b.board.j_cart {
            for port in 2..4 {
                w.write(&b.six[port])?;
                w.write(&b.pads[port])?;
            }
        }
        if let Some(gun) = &b.gun {
            w.write(&gun.attached)?;
            w.write(&gun.lines)?;
        }
        if let Some(svp) = &b.board.svp {
            svp.encode(w)?;
        }
        b.board.encode_mapper(w)?;
        if let Some(lock_on) = &b.board.lock_on {
            lock_on.encode(w)?;
        }
        if let Some(pico) = &b.pico {
            pico.encode(w)?;
        }
        if let Some(mcd) = &b.mcd {
            mcd.encode(w)?;
        }
        w.bytes(&b.io)?;
        for port in 0..2 {
            let mut bytes = [0; Pad::SIZE];
            if b.plugs.encode(port, self.deadline, &mut bytes) {
                w.bytes(&bytes)?;
            } else {
                w.write(&b.pads[port])?;
            }
        }
        w.write(&self.reset_clock)?;
        if let Some(history) = &self.low_pass {
            w.write(history)?;
        }
        Ok(())
    }
    pub fn restore(&mut self, mut r: Reader<'_>) -> Result<(), retroflux_sdk::CoreError> {
        let main: M68k = r.read()?;
        let sub: Z80 = r.read()?;
        let timing = self.bus.video.timing;
        let mut video: Vdp = r.read()?;
        video.timing = timing;
        let sound = r.read::<Sound>()?.resume(timing);
        let fm: Ym2612 = r.read()?;
        let deadline: u64 = r.read()?;
        let ram = r.bytes(65536)?;
        let zram = r.bytes(8192)?;
        let bank: u32 = r.read()?;
        let request: bool = r.read()?;
        let released: bool = r.read()?;
        let control = r.read()?;
        let banks = self
            .bus
            .board
            .banks
            .map(|_| r.read::<[u8; 7]>())
            .transpose()?;
        if banks.is_some_and(|b| b.iter().any(|&page| page > 15)) {
            return Err("invalid SSF page".into());
        }
        let serial = self
            .bus
            .board
            .serial
            .map(|port| port.decode(&mut r))
            .transpose()?;
        let cells = r.bytes(self.bus.board.bank.len())?;
        let mut pads = self.bus.pads;
        let mut plugs = self.bus.plugs.clone();
        if self.bus.board.j_cart {
            for (port, pad) in pads.iter_mut().enumerate().skip(2) {
                if r.read::<bool>()? != self.bus.six[port] {
                    return Err("different J-Cart pads".into());
                }
                *pad = r.read()?;
            }
        }
        let mut gun = self.bus.gun;
        if let Some(gun) = &mut gun {
            if r.read::<bool>()? != gun.attached {
                return Err("different device on port 2".into());
            }
            gun.lines = r.read()?;
        }
        let svp = self.bus.board.restore_svp(&mut r)?;
        let mapper = self.bus.board.decode_mapper(&mut r)?;
        let lock_on = self.bus.board.decode_lock_on(&mut r)?;
        let pico = match &self.bus.pico {
            Some(pico) => Some(pico.decode(&mut r)?),
            None => None,
        };
        let mcd = match &self.bus.mcd {
            Some(mcd) => Some(mcd.decode(&mut r, deadline)?),
            None => None,
        };
        let io: [u8; 16] = r.read()?;
        if (io[0] ^ self.bus.io[0]) & REGION != 0 {
            return Err("state from a console of another region".into());
        }
        for (port, pad) in pads[..2].iter_mut().enumerate() {
            // Other devices take the place of a pad, whose first byte is a
            // flag, so neither takes the other's.
            if plugs.has(port) {
                if !plugs.decode(port, deadline, r.bytes(Pad::SIZE)?) {
                    return Err("different device on a controller port".into());
                }
            } else {
                *pad = r.read()?;
            }
        }
        let reset_clock = r.read()?;
        let low_pass = self.low_pass.map(|_| r.read()).transpose()?;
        if timing.phase(deadline) != 0
            || deadline > u64::MAX / 2
            || video.time() != deadline
            || !video.dma_can_finish()
            || !sound.at_boundary(deadline, crate::model::Model::Sms)
            || !fm.at_boundary(deadline)
            || !(deadline..=deadline + 32 * timing.frame()).contains(&main.ticks)
            || bank & !0xff8000 != 0
            || (released
                && !request
                && !(deadline..=deadline + timing.frame()).contains(&sub.ticks)
                && !(sub.ticks == main.ticks && video.external_dma_until(sub.ticks)))
        {
            return Err("inconsistent Genesis state".into());
        }
        r.finish()?;
        self.main = main;
        self.sub = sub;
        self.deadline = deadline;
        self.reset_clock = reset_clock;
        self.low_pass = low_pass;
        let b = &mut self.bus;
        b.video = video;
        b.sound = sound;
        b.fm = fm;
        b.ram.copy_from_slice(ram);
        b.zram.copy_from_slice(zram);
        b.bank = bank;
        b.request = request;
        b.released = released;
        b.board.restore(control, mapper, lock_on);
        b.board.banks = banks;
        b.board.serial = serial;
        b.board.bank.copy_from_slice(cells);
        b.gun = gun;
        b.board.svp = svp;
        b.pico = pico;
        if let (Some(mcd), Some(snapshot)) = (&mut b.mcd, mcd) {
            mcd.commit(snapshot);
        }
        b.io = io;
        b.pads = pads;
        b.plugs = plugs;
        Ok(())
    }
}

impl Bus {
    fn main_address(&self, a: u16) -> u32 {
        if a < 0x8000 {
            0xc00000 | u32::from(a & 0xff)
        } else {
            self.bank | u32::from(a & 0x7fff)
        }
    }
    fn request_main_bus(&mut self, at: u64) -> u64 {
        let (delay, continuing) = self.video.z80_dma_wait(at + self.wait);
        self.zhold |= continuing;
        #[cfg(feature = "diagnostics")]
        self.probe.event(at + self.wait, Action::Stall(delay + 45));
        self.wait += delay + 45;
        at + self.wait
    }
    fn running(&self) -> bool {
        self.released && !self.request
    }
    fn granted(&self) -> bool {
        self.released && self.request
    }
    // GX 51348f6 mem68k.c: only D8 is connected to BUSACK. The
    // other lines retain the instruction stream at the operand's PC.
    fn bus_ack(&self, pc: u32) -> u16 {
        (self.data_word(pc & 0xff_fffe) & !0x0100) | (u16::from(!self.granted()) << 8)
    }
    fn io_read(&mut self, at: u64, i: usize) -> u8 {
        if !(1..=3).contains(&i) {
            return self.io[i];
        }
        let mask = self.io[i + 3] | 128;
        let lines = if i == 3 {
            0x7f
        } else if let Some(lines) = self.plugs.read(i - 1, at, None) {
            lines.level
        } else {
            match &self.gun {
                Some(gun) if i == 2 && gun.attached => gun.read(&self.aims),
                _ => self.pads[i - 1].read(at, self.input[i - 1]),
            }
        };
        (self.io[i] & mask) | (lines & !mask)
    }
    fn io_write(&mut self, at: u64, i: usize, value: u8) {
        // GX io_68k_write: a port only notices a new direction.
        if matches!(i, 4..=6) && self.io[i] == value {
            return;
        }
        self.io[i] = match i {
            1..=7 | 10 | 13 => value,
            9 | 12 | 15 => value & 0xf8,
            _ => return,
        };
        if matches!(i, 1 | 2 | 4 | 5) {
            let p = (i - 1) % 3;
            self.plugs.drive(p, at, self.io[p + 1], self.io[p + 4]);
            self.pads[p].drive(at, self.io[p + 1], self.io[p + 4], self.six[p]);
            if p == 1
                && let Some(gun) = &mut self.gun
            {
                gun.drive(self.io[2], self.io[5]);
            }
        }
    }
    fn track_gun(&mut self) {
        let own = || Some((self.gun?, self.aims));
        let gun = if self.plugs.has(1) {
            self.plugs.gun()
        } else {
            own().filter(|(gun, _)| gun.attached)
        };
        if let Some((gun, aims)) = gun {
            let (width, height) = self.video.picture();
            let target = gun.target(&aims, width, height);
            self.video.track_gun(target, self.io[5] & 0x80 != 0);
        }
    }
    // GX gamepad.c jcart_read: the serial data line replaces D7, D6 returns
    // TH and D14 is fixed low.
    fn j_cart_read(&self, at: u64) -> u16 {
        let [low, high] = [2, 3].map(|i| self.pads[i].read(at, self.input[i]));
        let data = match &self.board.serial {
            Some(port) => port.read(0x380001, &self.board.save),
            None => 0x80, // no chip pulls the line down
        };
        u16::from_be_bytes([high & 0x3f, (low & 0x7f) | data])
    }
    fn j_cart_write(&mut self, at: u64, value: u8) {
        for i in 2..4 {
            self.pads[i].drive(at, (value & 1) << 6, 0x40, self.six[i]);
        }
    }
    /// GX m68k_read_bus: nothing drives the data lines, so the 68000 reads
    /// back its prefetched word. The Z80's bank window floats high.
    fn undriven(&self, pc: u32) -> u16 {
        if self.duration == 0 {
            0xffff
        } else {
            self.data_word(pc & 0xff_fffe)
        }
    }
    /// The Pico's tablet, and the hole left by the missing controller ports.
    #[cold]
    fn pico_read(&self, a: u32, pc: u32) -> u8 {
        self.pico
            .as_ref()
            .filter(|_| a < 0xa00000)
            .and_then(|pico| pico.read(a))
            .unwrap_or_else(|| self.undriven(pc).to_be_bytes()[a as usize & 1])
    }
    /// GX runs the DSP after both CPUs and before the next line's DMA, which
    /// can then transfer what it has just drawn.
    fn refresh_dma(&mut self, end: u64) {
        self.board.run_svp();
        if let Some(svp) = &self.board.svp {
            self.video.refresh_dma(end, |addr| svp.read_word(addr));
        }
        if let Some(mcd) = &self.mcd {
            self.video.refresh_dma(end, |addr| {
                mcd.word_window()
                    .contains(&addr)
                    .then(|| mcd.io.main_peek(addr - mcd.base()))?
            });
        }
    }
    /// Whether a Sega CD's memory or registers answer, whatever the cartridge
    /// has there.
    fn on_cd(&self, a: u32) -> bool {
        self.mcd.as_ref().is_some_and(|mcd| {
            (mcd.base()..0x800000).contains(&a) || (0xa12000..0xa12100).contains(&a)
        })
    }
    fn cd_access(&self, at: u64, pc: u32) -> mcd::Access {
        mcd::Access {
            at,
            pc,
            duration: self.duration,
        }
    }
    /// The Sega CD's memory and registers. These take what `on_cd` accepts.
    fn cd_read(&mut self, at: u64, a: u32, pc: u32) -> u16 {
        let access = self.cd_access(at, pc);
        let value = self.mcd.as_mut().and_then(|mcd| match a {
            0..=0x7fffff => mcd.io.main_peek((a - mcd.base()) & !1),
            // The Z80 can't reach the registers.
            _ if access.duration == 0 => None,
            _ => mcd.read_register(a, access),
        });
        value.unwrap_or_else(|| self.undriven(pc))
    }
    fn cd_read8(&mut self, at: u64, a: u32, pc: u32) -> u8 {
        let access = self.cd_access(at, pc);
        if a > 0x7fffff
            && access.duration != 0
            && let Some(mcd) = &mut self.mcd
            && let Some(value) = mcd.read_register8(a, access)
        {
            return value;
        }
        let word = if a > 0x7fffff {
            self.undriven(pc)
        } else {
            self.cd_read(at, a, pc)
        };
        word.to_be_bytes()[a as usize & 1]
    }
    fn cd_write8(&mut self, at: u64, a: u32, value: u8) {
        let access = self.cd_access(at, 0);
        let Some(mcd) = &mut self.mcd else { return };
        if a <= 0x7fffff {
            mcd.io.main_poke8(a - mcd.base(), value);
        } else if access.duration != 0 {
            mcd.write_register8(a, value, access);
        }
    }
    fn cd_write(&mut self, at: u64, a: u32, value: u16) {
        let access = self.cd_access(at, 0);
        let Some(mcd) = &mut self.mcd else { return };
        if a <= 0x7fffff {
            mcd.io.main_poke(a - mcd.base(), value);
        } else {
            mcd.write_register(a, value, access);
        }
    }
    /// A read no memory answers. The SVP's registers are here, but the Z80
    /// cannot reach them.
    #[cold]
    fn unmapped(&mut self, a: u32, pc: u32) -> u16 {
        if matches!(a, 0xa15000..=0xa150ff)
            && self.duration != 0
            && let Some(svp) = &mut self.board.svp
            && let Some(value) = svp.read_register(a)
        {
            return value;
        }
        self.undriven(pc)
    }
    /// Word writes that the SVP tells apart from two bytes.
    #[cold]
    fn svp_write(&mut self, a: u32, value: u16) -> bool {
        match (&mut self.board.svp, a) {
            (Some(svp), 0x300000..=0x31ffff) => svp.write_word(a, value),
            (Some(svp), 0xa15000..=0xa150ff) => svp.write_register(a, value),
            _ => return false,
        }
        true
    }
    fn physical(&self, a: u32) -> u8 {
        match a {
            0..=0x7fffff => self.board.read(a),
            0x800000..=0x9fffff if self.is_mapped(a) || self.board.drives(a) => self.board.read(a),
            0xe00000..=0xffffff => self.ram[a as u16 as usize],
            _ => 0xff,
        }
    }
    fn ram_word(&self, a: u32) -> u16 {
        let i = a as u16;
        u16::from_be_bytes([
            self.ram[usize::from(i)],
            self.ram[usize::from(i.wrapping_add(1))],
        ])
    }
    pub(crate) fn data_word(&self, a: u32) -> u16 {
        if a < 0x800000
            && let Some(mcd) = &self.mcd
            && a >= mcd.base()
        {
            return mcd.io.main_peek(a - mcd.base()).unwrap_or(0xffff);
        }
        if let Some(word) = self.board.direct_word(a) {
            return word;
        }
        if a >= 0xe00000 {
            return self.ram_word(a);
        }
        u16::from_be_bytes([self.physical(a), self.physical(a + 1)])
    }
    fn vdp_read(&mut self, at: u64, a: u32, pc: u32) -> u16 {
        match a & 0x1c {
            0 => self.video.read_data(),
            // GX vdp_read_word: the six undriven lines keep the 68000's
            // prefetched word. The Z80's bank window pulls them high.
            4 if self.duration != 0 => {
                self.video.read_status_after(self.status_delay())
                    | (self.data_word(pc & 0xff_fffe) & 0xfc00)
            }
            4 => self.video.read_status() | 0xfc00,
            8 | 12 => self.video.hv(at),
            _ => self.undriven(pc),
        }
    }
    fn vdp_write(&mut self, at: u64, a: u32, value: u16) {
        // FIFO, DMA and display changes see the post-refresh bus time.
        // GX leaves scanline transitions to the outer scheduler.
        if at / 3420 == self.video.time() / 3420 {
            self.video.advance_access(at);
        }
        match a & 0x1c {
            0 => self.video.write_data(value),
            4 => {
                #[cfg(feature = "diagnostics")]
                let irq = self.video.irq();
                let level = self.video.write_control(value);
                // The Z80 has no latency slot to delay a request by.
                if level != 0 && self.duration == 0 {
                    self.video.request(level);
                } else if level != 0 {
                    self.unmasked = level;
                }
                #[cfg(feature = "diagnostics")]
                self.probe.irq(at, Owner::M68k, irq, self.video.irq());
                if self.board.svp.is_some() {
                    self.video.delay_dma_source(0..0x400000);
                }
                if let Some(mcd) = &self.mcd {
                    self.video.delay_dma_source(mcd.word_window());
                }
                while let Some(addr) = self.video.dma_address() {
                    let word = self.data_word(addr);
                    #[cfg(feature = "diagnostics")]
                    self.probe.push(Event {
                        ticks: at,
                        owner: Owner::VdpDma,
                        pc: None,
                        action: Action::Read(
                            Address {
                                logical: addr,
                                main: Some(addr),
                                physical: self.memory_location(addr),
                            },
                            Word(word),
                        ),
                    });
                    self.video.external_word(at, word);
                }
            }
            16 | 20 => self.sound.write(at, value as u8),
            _ => (),
        }
    }
    fn local_read(&mut self, at: u64, a: u16) -> u8 {
        match a {
            0..=0x3fff => self.zram[usize::from(a & 8191)],
            0x4000..=0x5fff => self.fm.read(at, a as u8 & 3),
            _ => 0xff,
        }
    }
    fn local_write(&mut self, at: u64, addr: u32, v: u8) {
        let a = addr as u16 & 0x7fff;
        match a {
            0..=0x3fff => {
                let i = usize::from(a & 8191);
                #[cfg(feature = "diagnostics")]
                let before = self.zram[i];
                self.zram[i] = v;
                #[cfg(feature = "diagnostics")]
                {
                    let address = if addr > 0xffff {
                        self.main_mapping(addr)
                    } else {
                        Self::local_mapping(a)
                    };
                    self.probe.store(at, address, before, v);
                }
            }
            0x4000..=0x5fff => self.fm.write(at, self.video.frame_start(), a as u8 & 3, v),
            0x6000..=0x60ff => self.bank = ((self.bank >> 1) | (u32::from(v & 1) << 23)) & 0xff8000,
            _ => (),
        }
    }

    fn advance(&mut self, at: u64) {
        #[cfg(feature = "diagnostics")]
        let irq = self.video.irq();
        self.video.advance(at);
        #[cfg(feature = "diagnostics")]
        self.probe.irq(at, Owner::M68k, irq, self.video.irq());
    }

    #[cfg(feature = "diagnostics")]
    fn local_mapping(a: u16) -> Address {
        let physical = match a {
            0..=0x3fff => location("zram", usize::from(a & 8191)),
            0x4000..=0x5fff => location("fm", usize::from(a & 3)),
            0x6000..=0x60ff => location("bank", 0),
            _ => location("unmapped", usize::from(a)),
        };
        Address::new(a, physical)
    }

    #[cfg(feature = "diagnostics")]
    fn memory_location(&self, a: u32) -> retroflux_sdk::Location {
        match a {
            _ if self.on_cd(a) => location("cd", a as usize),
            0..=0x7fffff => self.board.location(a),
            0x800000..=0x9fffff if self.is_mapped(a) || self.board.drives(a) => {
                self.board.location(a)
            }
            0xe00000.. => location("system", a as u16 as usize),
            _ => location("unmapped", a as usize),
        }
    }

    #[cfg(feature = "diagnostics")]
    fn main_mapping(&self, a: u32) -> Address {
        let physical = match a {
            0xa00000..=0xa0ffff if self.granted() => {
                Self::local_mapping(a as u16 & 0x7fff).physical
            }
            0xa10000..=0xa1001f => location("io", (a as usize >> 1) & 15),
            0xa11100..=0xa112ff | 0xa13000..=0xa130ff => location("control", a as usize),
            0xc00000..=0xdfffff if a & 0xe0 == 0 => location("vdp", (a & 31) as usize),
            _ => self.memory_location(a),
        };
        Address {
            logical: self.probe.banked.map_or(a, u32::from),
            main: Some(a),
            physical,
        }
    }

    // Granted accesses complete after the accumulated Z80-bus waits.
    #[cfg(feature = "diagnostics")]
    fn trace_read(&mut self, at: u64, a: u32, value: crate::diagnostics::Value) {
        let ticks = if (0xa00000..=0xa0ffff).contains(&a) && self.granted() {
            at + self.wait
        } else {
            at
        };
        self.probe
            .event(ticks, Action::Read(self.main_mapping(a), value));
    }

    /// Note what a read by the 68000 of anything but plain memory means for a
    /// loop that it repeats.
    fn note_device(&mut self, a: u32) {
        #[cfg(test)]
        {
            self.device_reads += 1;
        }
        if matches!(a, 0xc00000..=0xdfffff) && a & 0xfc == 4 && self.duration != 0 {
            let steady = self.video.status_steady(self.status_delay());
            self.steady = self.steady.min(steady);
        } else {
            self.disturbed = true;
        }
    }
    /// Whether work RAM already has these bytes, so that writing them again
    /// changes nothing.
    fn holds(&self, addr: u32, bytes: &[u8]) -> bool {
        addr & 0xffffff >= 0xe00000
            && (0..).zip(bytes).all(|(i, &byte)| {
                let a = (addr as u16).wrapping_add(i);
                self.ram[usize::from(a)] == byte
            })
    }

    /// How long after the video chip's time a status read samples it.
    fn status_delay(&self) -> u64 {
        self.duration + self.dispatch.saturating_sub(self.video.time())
    }

    /// Whether the cartridge's mapper decodes this address. A Pico's own
    /// devices are where it would have more ROM and its registers.
    fn is_mapped(&self, a: u32) -> bool {
        self.board.is_mapped(a) && (a < 0x800000 || self.pico.is_none())
    }

    /// Word reads of anything but plain memory.
    fn read_device(&mut self, at: u64, a: u32, pc: u32) -> u16 {
        self.note_device(a);
        if self.on_cd(a) {
            return self.cd_read(at, a, pc);
        }
        if self.is_mapped(a) {
            return match self.board.mapped_read(a, true, self.input[0]) {
                Ok(value) => value,
                Err(Open::Narrow) => self.undriven(pc) >> 8,
                Err(Open::Bus | Open::Wide) => self.undriven(pc),
            };
        }
        match a {
            0x800000..=0x80ffff | 0xa10000..=0xa1ffff if self.pico.is_some() => {
                u16::from_be_bytes([a, a | 1].map(|a| self.pico_read(a, pc)))
            }
            0xa00000..=0xa0ffff if !self.granted() => self.undriven(pc),
            0xa00000..=0xa1001f => u16::from(self.read_byte(at, a, pc)) * 0x101,
            0xa11100..=0xa111ff => self.bus_ack(pc),
            0xc00000..=0xdfffff if a & 0xe0 == 0 => self.vdp_read(at, a, pc),
            0x380000..=0x3fffff if self.board.j_cart => self.j_cart_read(at),
            0x400000..=0xdfffff if !self.board.drives(a) => self.unmapped(a, pc),
            _ => self.data_word(a),
        }
    }
    // Word operations can use byte handlers without issuing extra attempts.
    pub(crate) fn read_byte(&mut self, at: u64, addr: u32, pc: u32) -> u8 {
        let a = addr & 0xffffff;
        if self.on_cd(a) {
            return self.cd_read8(at, a, pc);
        }
        if self.is_mapped(a) {
            return match self.board.mapped_read(a, false, self.input[0]) {
                Ok(value) => value as u8,
                Err(Open::Wide) => self.undriven(pc) as u8,
                Err(Open::Bus | Open::Narrow) => self.undriven(pc).to_be_bytes()[a as usize & 1],
            };
        }
        match a {
            0x800000..=0x80ffff | 0xa10000..=0xa1ffff if self.pico.is_some() => {
                self.pico_read(a, pc)
            }
            0xa00000..=0xa0ffff if self.granted() => {
                #[cfg(feature = "diagnostics")]
                self.probe.event(at + self.wait, Action::Stall(7));
                self.wait += 7;
                self.local_read(at + self.wait, a as u16 & 0x7fff)
            }
            0xa10000..=0xa1001f => self.io_read(at, (a as usize >> 1) & 15),
            0xa11100..=0xa111ff => self.bus_ack(pc).to_be_bytes()[a as usize & 1],
            0xc00000..=0xdfffff if a & 0xe0 == 0 => {
                self.vdp_read(at, a, pc).to_be_bytes()[a as usize & 1]
            }
            0x380000..=0x3fffff if self.board.j_cart => {
                self.j_cart_read(at).to_be_bytes()[a as usize & 1]
            }
            0x400000..=0xdfffff if !self.board.drives(a) => {
                self.unmapped(a, pc).to_be_bytes()[a as usize & 1]
            }
            _ => self.physical(a),
        }
    }
    #[cfg_attr(
        not(feature = "diagnostics"),
        allow(unused_variables, reason = "only diagnostics record saves")
    )]
    fn trace_save(&mut self, at: u64, a: u32, change: Option<(usize, u8, u8)>) {
        #[cfg(feature = "diagnostics")]
        if let Some((i, before, after)) = change {
            let mut address = self.main_mapping(a);
            address.physical = location("save", i);
            self.probe.store(at, address, before, after);
        }
    }
    pub(crate) fn write_byte(&mut self, at: u64, addr: u32, v: u8) {
        let a = addr & 0xffffff;
        if self.on_cd(a) {
            return self.cd_write8(at, a, v);
        }
        if self.board.lock_on_write(a, v.into(), false) {
            return;
        }
        if self.is_mapped(a) {
            return self.board.mapped_write(a, v.into(), false);
        }
        match a {
            0x380000..=0x3fffff if self.board.j_cart => self.j_cart_write(at, v),
            0..=0x7fffff => {
                let change = self.board.write(a, v);
                self.trace_save(at, a, change);
            }
            0xa00000..=0xa0ffff if self.granted() => {
                #[cfg(feature = "diagnostics")]
                self.probe.event(at + self.wait, Action::Stall(7));
                self.wait += 7;
                self.local_write(at + self.wait, a, v)
            }
            0x800000..=0x80ffff if let Some(pico) = &mut self.pico => pico.write(a, v),
            0xa10000..=0xa1ffff if self.pico.is_some() => (),
            0xa10000..=0xa1001f if a & 1 != 0 => self.io_write(at, (a as usize >> 1) & 15, v),
            0xa11100..=0xa111ff if a & 1 == 0 => self.request = v & 1 != 0,
            0xa11200..=0xa112ff if a & 1 == 0 => {
                let released = v & 1 != 0;
                if !self.running() && (!released || !self.released) {
                    self.fm.reset(at);
                }
                self.restart |= released && !self.released;
                self.released = released;
            }
            0xa13000..=0xa130ff => self.board.write_control(a, v),
            0xc00000..=0xdfffff if a & 0xe0 == 0 && (a & 16 == 0 || a & 1 != 0) => {
                self.vdp_write(at, a, u16::from(v) * 0x101)
            }
            0xe00000.. => {
                let cell = &mut self.ram[a as u16 as usize];
                #[cfg(feature = "diagnostics")]
                let before = *cell;
                *cell = v;
                #[cfg(feature = "diagnostics")]
                self.probe.store(at, self.main_mapping(a), before, v);
            }
            _ => (),
        }
    }
}

impl m68k::Bus for Bus {
    fn phase(&self, ticks: u64) -> u64 {
        self.video.timing.phase(ticks)
    }
    #[cfg(feature = "diagnostics")]
    fn trace_pc(&mut self, pc: Option<u32>) {
        self.probe.instruction(Owner::M68k, pc);
    }
    #[cfg(feature = "diagnostics")]
    fn trace_refresh(&mut self, at: u64, wait: u64) {
        self.probe.event(at, Action::Stall(wait));
    }
    fn instruction(&mut self, at: u64, duration: u64) {
        self.dispatch = at;
        self.duration = duration;
        self.unmasked = 0;
    }
    /// As `read16`, with the usual place for a program at hand.
    #[cfg(not(feature = "diagnostics"))]
    #[inline(always)]
    fn fetch16(&mut self, at: u64, a: u32, pc: u32) -> u16 {
        match a {
            0..0x380000 if let Some(word) = self.board.direct_word(a) => {
                count!(long_read);
                word
            }
            0xe00000.. => {
                count!(long_read);
                self.ram_word(a)
            }
            _ => self.read16(at, a, pc),
        }
    }
    fn unmasked_irq(&self) -> u8 {
        self.unmasked
    }
    fn request(&mut self, level: u8) {
        self.video.request(level);
    }
    fn watch(&mut self, _at: u64) {
        self.disturbed = false;
        self.steady = u64::MAX;
    }
    fn steady_until(&self, _at: u64) -> u64 {
        #[cfg(test)]
        if self.never_skips {
            return 0;
        }
        if self.disturbed {
            0
        } else {
            self.horizon.min(self.steady)
        }
    }
    fn counted(&mut self) {
        if let Some(mcd) = &mut self.mcd {
            mcd.main_counted();
        }
    }
    fn slice_end(&self) -> u64 {
        self.slice_end
    }
    fn irq(&self) -> u8 {
        let speech = self.pico.as_ref().map_or(0, Pico::irq);
        self.video.irq().max(speech)
    }
    fn acknowledge(&mut self, level: u8) {
        if let Some(pico) = &mut self.pico
            && level == pico::INTERRUPT
        {
            pico.acknowledge();
            return;
        }
        #[cfg(feature = "diagnostics")]
        let irq = self.video.irq();
        self.video.acknowledge();
        #[cfg(feature = "diagnostics")]
        self.probe
            .irq(self.video.time(), Owner::M68k, irq, self.video.irq());
    }
    fn read8(&mut self, at: u64, addr: u32, pc: u32) -> u8 {
        count!(short_read);
        let a = addr & 0xffffff;
        #[cfg(not(feature = "diagnostics"))]
        if a >= 0xe00000 {
            return self.ram[a as u16 as usize];
        }
        #[cfg(not(feature = "diagnostics"))]
        if let Some(mcd) = &self.mcd
            && let Some(own) = mcd.memory(a)
        {
            let word = mcd.io.main_peek(own & !1);
            return word.unwrap_or_else(|| self.undriven(pc)).to_be_bytes()[a as usize & 1];
        }
        if a >= 0x380000 || self.board.direct_word(a & !1).is_none() {
            self.note_device(a);
        }
        // GX mem68k.c m68k_read_bus_8: only a byte access on the undriven
        // upper lane sees the instruction stream. Word reads return D0 alone.
        let v = if addr & 1 == 0 && !self.board.j_cart && self.board.serial_reads(addr & 0xffffff) {
            self.data_word(pc & 0xff_fffe).to_be_bytes()[0]
        } else {
            self.read_byte(at, addr, pc)
        };
        #[cfg(feature = "diagnostics")]
        self.trace_read(at, addr & 0xffffff, Byte(v));
        v
    }
    fn read16(&mut self, at: u64, addr: u32, pc: u32) -> u16 {
        count!(long_read);
        let a = addr & 0xffffff;
        let value = match a {
            // Most reads are program fetches or work RAM.
            0..0x380000 if let Some(word) = self.board.direct_word(a) => word,
            0xe00000.. => self.ram_word(a),
            0..0x800000
                if let Some(mcd) = &self.mcd
                    && let Some(own) = mcd.memory(a) =>
            {
                let word = mcd.io.main_peek(own & !1);
                word.unwrap_or_else(|| self.undriven(pc))
            }
            _ => self.read_device(at, a, pc),
        };
        #[cfg(feature = "diagnostics")]
        self.trace_read(at, a, Word(value));
        value
    }
    fn write8(&mut self, at: u64, addr: u32, v: u8) {
        count!(short_write);
        self.disturbed |= !self.holds(addr, &[v]);
        #[cfg(feature = "diagnostics")]
        self.probe.event(
            at,
            Action::Write(self.main_mapping(addr & 0xffffff), Byte(v)),
        );
        self.write_byte(at, addr, v);
    }
    fn write16(&mut self, at: u64, addr: u32, v: u16) {
        count!(long_write);
        self.disturbed |= !self.holds(addr, &v.to_be_bytes());
        let a = addr & 0xffffff;
        #[cfg(feature = "diagnostics")]
        self.probe
            .event(at, Action::Write(self.main_mapping(a), Word(v)));
        match a {
            #[cfg(not(feature = "diagnostics"))]
            0xe00000.. => {
                let i = a as u16;
                let [high, low] = v.to_be_bytes();
                self.ram[usize::from(i)] = high;
                self.ram[usize::from(i.wrapping_add(1))] = low;
            }
            _ if self.on_cd(a) => self.cd_write(at, a, v),
            _ if self.board.lock_on_write(a, v, true) => (),
            _ if self.is_mapped(a) => self.board.mapped_write(a, v, true),
            // One strobe, which cartridges tell apart by its address.
            0xa13000..=0xa130ff if self.pico.is_none() => {
                self.board
                    .write_control(a & !1 | u32::from(a & 0xff >= 0x60), v as u8);
            }
            0xa00000..=0xa0ffff | 0xa11100..=0xa112ff => self.write_byte(at, a, (v >> 8) as u8),
            0xc00000..=0xdfffff if a & 0xe0 == 0 => self.vdp_write(at, a, v),
            0x380000..=0x3fffff if self.board.j_cart => self.j_cart_write(at, v as u8),
            0x300000..=0xdfffff if self.board.svp.is_some() && self.svp_write(a, v) => {}
            // Serial boards can distinguish a word from two byte strobes.
            0..=0x7fffff if self.board.serial.is_some() => {
                let change = self.board.write_serial_word(a, v);
                self.trace_save(at, a | 1, change);
            }
            _ => {
                self.write_byte(at, a, (v >> 8) as u8);
                self.write_byte(at, a + 1, v as u8);
            }
        }
    }
}

impl z80::Bus for Bus {
    #[cfg(feature = "diagnostics")]
    fn trace_pc(&mut self, pc: Option<u16>) {
        self.probe.instruction(Owner::Z80, pc.map(u32::from));
    }
    fn data_phase(&mut self, at: u64) {
        self.zphase = at;
    }

    // GX's opcode and immediate-byte map mirrors ZRAM over the entire PC
    // space. Only data transfers decode the bank and hardware windows.
    fn fetch(&mut self, _at: u64, addr: u16) -> u8 {
        let i = usize::from(addr & 8191);
        let value = self.zram[i];
        #[cfg(feature = "diagnostics")]
        self.probe.event(
            _at,
            Action::Read(Address::new(addr, location("zram", i)), Byte(value)),
        );
        value
    }
    fn irq(&self) -> bool {
        self.zirq
    }
    fn input(&mut self, _at: u64, _port: u16) -> u8 {
        #[cfg(feature = "diagnostics")]
        self.probe
            .event(_at, Action::Read(Address::port(_port), Byte(0xff)));
        0xff
    }
    fn output(&mut self, _at: u64, _port: u16, _value: u8) {
        #[cfg(feature = "diagnostics")]
        self.probe
            .event(_at, Action::Write(Address::port(_port), Byte(_value)));
    }
    fn read(&mut self, at: u64, a: u16) -> u8 {
        let at = at.max(self.zphase);
        if a < 0x7f00 {
            let value = self.local_read(at + self.wait, a);
            #[cfg(feature = "diagnostics")]
            self.probe.event(
                at + self.wait,
                Action::Read(Self::local_mapping(a), Byte(value)),
            );
            return value;
        }
        let at = self.request_main_bus(at);
        #[cfg(feature = "diagnostics")]
        {
            self.probe.banked = Some(a);
        }
        let addr = self.main_address(a);
        if addr >= 0xe00000 {
            // GX: the Z80 can write work RAM but not read it.
            #[cfg(feature = "diagnostics")]
            self.trace_read(at, addr, Byte(0xff));
            return 0xff;
        }
        m68k::Bus::read8(self, at, addr, self.main_pc)
    }
    fn write(&mut self, at: u64, a: u16, v: u8) {
        let at = at.max(self.zphase);
        if a < 0x7f00 {
            #[cfg(feature = "diagnostics")]
            self.probe.event(
                at + self.wait,
                Action::Write(Self::local_mapping(a), Byte(v)),
            );
            self.local_write(at + self.wait, a.into(), v);
            return;
        }
        let addr = self.main_address(a);
        #[cfg(feature = "diagnostics")]
        {
            self.probe.banked = Some(a);
            self.probe.event(
                at + self.wait,
                Action::Write(self.main_mapping(addr), Byte(v)),
            );
        }
        let at = self.request_main_bus(at);
        self.write_byte(at, addr, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::m68k::Bus as _;
    use crate::{region::Region, timing::FRAME};

    #[test]
    fn cartridge_words_follow_both_lanes_across_an_sram_overlay() {
        let mut rom = vec![0; 0x200400];
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\0\x20\0\x01\0\x20\0\x07");
        rom[0x1ffffe..0x200002].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
        let mut md = Genesis::new(&rom, Region::America, false);
        assert_eq!(md.bus.read16(0, 0x200000, 0), 0x5678);
        md.bus.write_byte(0, 0xa130f1, 1);
        md.bus.write_byte(0, 0x200001, 0xab);
        assert_eq!(md.bus.read16(0, 0x1ffffe, 0), 0x1234);
        // RAM backs both lanes of its bank, so the even byte isn't ROM.
        assert_eq!(md.bus.read16(0, 0x200000, 0), 0xffab);
        md.bus.write_byte(0, 0xa130f1, 0);
        assert_eq!(md.bus.read16(0, 0x200000, 0), 0x5678);
    }

    // Write 1, 2, 3... to DRAM, one word each trip round the loop.
    const COUNT_THROUGH_DRAM: &[u16] = &[
        0x08e0, 0, 0x08e0, 0x0818, 0x00c0, // PM4 writes DRAM from 0
        0x9801, 0x00c3, 0x4c00, 0x0405, // add A, 1; ld PM4, A; bra
    ];

    fn svp_cartridge(dsp: &[u16]) -> Vec<u8> {
        let mut rom = vec![0; 0x1000];
        rom[0x1c8..0x1ca].copy_from_slice(b"SV");
        for (i, word) in dsp.iter().enumerate() {
            rom[0x800 + 2 * i..][..2].copy_from_slice(&word.to_be_bytes());
        }
        rom
    }

    #[test]
    fn svp_dma_starts_one_word_late_and_drops_the_last() {
        // Three words to VRAM $100 from SVP DRAM, then from work RAM.
        for (bank, expected) in [
            (0x18, [0, 0x1111, 0x2222]),
            (0x7f, [0x1111, 0x2222, 0x3333]),
        ] {
            let mut md = Genesis::new(&svp_cartridge(&[]), Region::America, false);
            for (i, word) in [0x1111, 0x2222, 0x3333].into_iter().enumerate() {
                let i = 2 * i as u32;
                md.bus.write16(0, 0x300000 + i, word);
                md.bus.write16(0, 0xfe0000 + i, word);
            }
            for value in [
                0x8154,
                0x8f02,
                0x9303,
                0x9400,
                0x9500,
                0x9600,
                0x9700 | bank,
            ] {
                md.bus.write16(0, 0xc00004, value);
            }
            md.bus.write16(0, 0xc00004, 0x4100);
            md.bus.write16(0, 0xc00004, 0x0080);
            md.bus.write16(0, 0xc00004, 0x0100);
            md.bus.write16(0, 0xc00004, 0);
            assert_eq!(
                [(); 3].map(|()| md.bus.video.read_data()),
                expected,
                "{bank:x}"
            );
        }
    }

    /// VRAM after a 32-word DMA that starts in active display on an SVP board.
    fn vram_after_multi_line_dma(bank: u16) -> Vec<u16> {
        // The DSP writes n + 1 to DRAM word n, 200 words a line.
        let mut md = Genesis::new(&svp_cartridge(COUNT_THROUGH_DRAM), Region::America, false);
        for i in 0..32 {
            md.bus.write16(0, 0xfe0000 + 2 * i, 0x7700);
        }
        let start = FRAME + 50 * LINE;
        md.bus.video.write_control(0x8154);
        md.bus.video.advance(start);
        for value in [
            0x8f02,
            0x9320,
            0x9400,
            0x9500,
            0x9600,
            0x9700 | bank,
            0x4000,
            0x0080,
        ] {
            md.bus.write16(start, 0xc00004, value);
        }
        md.main.ticks = u64::MAX; // held by the transfer
        for line in 1..=8 {
            md.run_until(start + line * LINE);
        }
        for value in [0x8f02, 0, 0] {
            md.bus.write16(start, 0xc00004, value);
        }
        (0..32).map(|_| md.bus.video.read_data()).collect()
    }

    #[test]
    fn svp_dma_reads_each_lines_words_after_the_dsp_has_run() {
        // Eight words fit in the first line, before the DSP has written any.
        let expected: Vec<u16> = (0..32).map(|n| if n <= 8 { 0 } else { n }).collect();
        assert_eq!(vram_after_multi_line_dma(0x18), expected);
        assert_eq!(vram_after_multi_line_dma(0x7f), [0x7700; 32]);
    }

    #[test]
    fn svp_dram_covers_a_larger_rom() {
        let mut rom = svp_cartridge(&[]);
        rom.resize(0x400000, 0x55);
        let mut md = Genesis::new(&rom, Region::America, false);
        md.bus.write16(0, 0x300000, 0x1234);
        assert_eq!(md.bus.read16(0, 0x300000, 0), 0x1234);
    }

    #[test]
    fn svp_registers_answer_only_the_68000() {
        let mut md = Genesis::new(&svp_cartridge(&[]), Region::America, false);
        md.bus.instruction(0, 28);
        md.bus.write16(0, 0xa15000, 0x1234);
        assert_eq!(md.bus.read16(0, 0xa15002, 0), 0x1234);
        assert_eq!(md.bus.read8(0, 0xa15003, 0), 0x34);
        assert_eq!(md.bus.read16(0, 0xa15004, 0), 2);
        // Byte writes and the Z80 don't reach them; the rest are undriven.
        md.bus.write8(0, 0xa15000, 0xff);
        assert_eq!(md.bus.read16(0, 0xa15000, 0), 0x1234);
        assert_eq!(md.bus.read16(0, 0xa15006, 0x1c8), 0x5356);
        md.bus.duration = 0;
        assert_eq!(md.bus.read8(0, 0xa15000, 0), 0xff);
    }

    #[test]
    fn svp_runs_every_line_and_restarts_on_reset_with_its_memory() {
        let mut md = Genesis::new(&svp_cartridge(COUNT_THROUGH_DRAM), Region::America, false);
        md.frame([0; 4], &mut Vec::new());
        // Three setup instructions, then four cycles a trip, on 262 lines.
        let written = (800 * 262 - 3) / 4;
        assert_eq!(md.bus.data_word(0x300000), 1);
        assert_eq!(
            md.bus.data_word(0x300000 + 2 * (written - 1)),
            written as u16
        );
        assert_eq!(md.bus.data_word(0x300000 + 2 * (written + 1)), 0);
        md.reset();
        md.frame([0; 4], &mut Vec::new());
        // The frame ended between an addition and its store.
        assert_eq!(md.bus.data_word(0x300000), written as u16 + 2);
    }

    #[test]
    fn enabling_vint_in_the_hint_latency_slot_keeps_the_sampled_vector() {
        let mut rom = vec![0; 1024];
        rom[..8].copy_from_slice(&[0, 0xff, 0x10, 0, 0, 0, 2, 0]);
        rom[28 * 4..28 * 4 + 4].copy_from_slice(&0x300u32.to_be_bytes());
        rom[30 * 4..30 * 4 + 4].copy_from_slice(&0x380u32.to_be_bytes());
        rom[0x200..0x214].copy_from_slice(&[
            0x46, 0xfc, 0x20, 0, // MOVE #$2000,SR
            0x33, 0xfc, 0x80, 0x14, 0, 0xc0, 0, 4, // enable HINT
            0x33, 0xfc, 0x81, 0x64, 0, 0xc0, 0, 4, // enable VINT
        ]);
        let mut md = Genesis::new(&rom, Region::America, false);
        md.bus.video.write_control(0x8104);
        md.bus.video.write_control(0x8a00);
        md.bus.video.advance(FRAME + 1000);
        md.main.ticks = md.bus.video.time();
        for _ in 0..3 {
            md.main.step(&mut md.bus);
        }
        assert_eq!(md.main.pc(), 0x300);
        assert_eq!(md.bus.video.irq(), 4); // VINT won IACK, HINT still pending
        md.main.step(&mut md.bus);
        assert_eq!(md.main.pc(), 0x304); // no level-6 preemption
    }

    /// Random loops that poll the video status after random work for the chip,
    /// against a console that never skips.
    #[test]
    fn random_status_waits_end_at_the_same_time() {
        const WORK: [&[u16]; 7] = [
            &[0x33c1, 0xc0, 0],                  // MOVE.W D1,$C00000
            &[0x23c1, 0xc0, 0, 0x33c1, 0xc0, 0], // MOVE.L, then MOVE.W
            &[0x33fc, 0x8f01, 0xc0, 4],          // increment
            &[0x33fc, 0x8c00, 0xc0, 4],          // H32
            &[0x33fc, 0x8c81, 0xc0, 4],          // H40
            &[0x33fc, 0x8114, 0xc0, 4],          // display off
            // A fill of 256 bytes.
            &[
                0x33fc, 0x93ff, 0xc0, 4, 0x33fc, 0x9400, 0xc0, 4, 0x33fc, 0x9780, 0xc0, 4, 0x23fc,
                0x4000, 0x0080, 0xc0, 4, 0x33c1, 0xc0, 0,
            ],
        ];
        let mut random = 1u32;
        let mut next = move |n: u32| {
            random = random.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
            (random >> 8) % n
        };
        let (mut long, mut short) = (0, 0);
        for case in 0..60 {
            let mut code = vec![0x46fc, 0x2000]; // MOVE #$2000,SR
            for register in [0x8004, 0x8174, 0x8a00 | next(9) as u16, 0x8f02] {
                code.extend([0x33fc, register, 0xc0, 4]);
            }
            let top = code.len();
            for _ in 0..8 {
                (0..next(3)).for_each(|_| code.extend(WORK[next(7) as usize]));
                code.push(0x5241); // ADDQ.W #1,D1
                let bit = [9, 8, 7, 3, 3, 2, 2, 1, 5][next(9) as usize];
                let branch = 0x6600 | (next(2) as u16) << 8;
                let start = code.len();
                if next(2) == 0 {
                    code.extend([0x3039, 0xc0, 4]); // MOVE.W $C00004,D0
                    (0..next(3)).for_each(|_| code.push(0x4e71));
                    code.extend([0x0240, 1 << bit]); // ANDI.W #bit,D0
                } else {
                    let (at, bit) = (5 - bit / 8, bit % 8);
                    code.extend([0x0839, bit, 0xc0, at]); // BTST #bit,$C0000x
                }
                // Leave in the end, as some bits never change.
                let test = code.len();
                code.push(branch | (2 * (start as i32 - test as i32 - 1)) as u8 as u16);
            }
            code.push(0x6000); // BRA
            code.push((2 * (top as i32 - code.len() as i32)) as u16);
            let mut rom = vec![0; 2048];
            rom[..8].copy_from_slice(&[0, 0xff, 0x10, 0, 0, 0, 2, 0]);
            for level in [28, 30] {
                rom[level * 4 + 2..level * 4 + 4].copy_from_slice(&[7, 0]);
            }
            for (i, word) in code.into_iter().enumerate() {
                rom[0x200 + 2 * i..][..2].copy_from_slice(&u16::to_be_bytes(word));
            }
            // An interrupt gets it out of its wait: ADDQ.W #1,D1; RTE, or on to
            // the next one: ADDQ.L #2,2(SP); RTE
            let out: &[u8] = if next(2) == 0 {
                &[0x52, 0x41, 0x4e, 0x73]
            } else {
                &[0x54, 0xaf, 0, 2, 0x4e, 0x73]
            };
            rom[0x700..0x700 + out.len()].copy_from_slice(out);
            let [mut fast, mut slow] = [(); 2].map(|()| Genesis::new(&rom, Region::America, false));
            slow.bus.never_skips = true;
            for frame in 0..12 {
                for m in [&mut fast, &mut slow] {
                    m.frame([0; 4], &mut Vec::new());
                }
                assert!(
                    snapshot(&fast) == snapshot(&slow),
                    "case {case}, frame {frame}"
                );
            }
            long += slow.bus.device_reads;
            short += fast.bus.device_reads;
        }
        assert!(
            cfg!(feature = "diagnostics") || short * 4 < long * 3,
            "{short} reads of {long}"
        );
    }

    /// Such a loop calls a routine or stores what it read on every pass.
    #[test]
    fn a_wait_that_stores_the_same_values_again_is_skipped() {
        let mut rom = vec![0; 1024];
        rom[..8].copy_from_slice(&[0, 0xff, 0x10, 0, 0, 0, 2, 0]);
        let code: [u16; 20] = [
            0x33fc, 0x8174, 0xc0, 4, // enable VINT
            0x46fc, 0x2000, // MOVE #$2000,SR
            0x4eb9, 0, 0x224, // JSR $224
            0x13fc, 1, 0xff, 0x20, // MOVE.B #1,$FF0020
            0x0839, 3, 0xc0, 5,      // BTST #3,$C00005
            0x60e8, // BRA back to the JSR
            0x7001, 0x4e75, // $224: MOVEQ #1,D0; RTS
        ];
        for (i, word) in code.iter().enumerate() {
            rom[0x200 + 2 * i..][..2].copy_from_slice(&word.to_be_bytes());
        }
        rom[30 * 4 + 2..30 * 4 + 4].copy_from_slice(&[3, 0]);
        rom[0x300..0x302].copy_from_slice(&[0x4e, 0x73]); // RTE
        let [mut fast, mut slow] = [(); 2].map(|()| Genesis::new(&rom, Region::America, false));
        slow.bus.never_skips = true;
        for _ in 0..4 {
            for m in [&mut fast, &mut slow] {
                m.frame([0; 4], &mut Vec::new());
            }
            assert!(snapshot(&fast) == snapshot(&slow));
        }
        assert_eq!(fast.bus.ram[0x20], 1);
        let [short, long] = [&fast, &slow].map(|m| m.bus.device_reads);
        assert!(
            cfg!(feature = "diagnostics") || short * 3 < long * 2,
            "{short} reads of {long}"
        );
    }

    /// Loops of random instructions that mostly change nothing, against a
    /// console that never skips.
    #[test]
    fn random_waits_end_at_the_same_time() {
        const BODY: [&[u16]; 14] = [
            &[0x0839, 3, 0xc0, 5],             // BTST #3,$C00005
            &[0x3039, 0xc0, 4],                // MOVE.W $C00004,D0
            &[0x4a38, 0x8000],                 // TST.B $FFFF8000
            &[0x13fc, 1, 0xff, 0x20],          // MOVE.B #1,$FF0020
            &[0x33c0, 0xff, 0x22],             // MOVE.W D0,$FF0022
            &[0x4eb9, 0, 0x310],               // JSR to an RTS
            &[0x4e40],                         // TRAP #0
            &[0x4e70],                         // RESET
            &[0x48e7, 0xc0c0, 0x4cdf, 0x0303], // MOVEM.L out and back
            &[0x82fc, 3],                      // DIVU #3,D1
            &[0xc4fc, 0x5555],                 // MULU #$5555,D2
            &[0xe3bb],                         // ROL.L D1,D3
            &[0x46fc, 0x2000],                 // MOVE #$2000,SR
            &[0x4e71],                         // NOP
        ];
        let mut random = 1u32;
        let mut next = move |n: u32| {
            random = random.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
            (random >> 8) % n
        };
        for case in 0..150 {
            let mut code = vec![0x33fc, 0x8174, 0xc0, 4, 0x46fc, 0x2000]; // enable VINT
            let top = code.len();
            (0..=next(7)).for_each(|_| code.extend(BODY[next(14) as usize]));
            code.push(0x6000); // BRA
            code.push((2 * (top as i32 - code.len() as i32)) as u16);
            let mut rom = vec![0; 1024];
            rom[..8].copy_from_slice(&[0, 0xff, 0x10, 0, 0, 0, 2, 0]);
            for vector in [30, 32] {
                rom[vector * 4 + 2..vector * 4 + 4].copy_from_slice(&[3, 0]);
            }
            for (i, word) in code.into_iter().enumerate() {
                rom[0x200 + 2 * i..][..2].copy_from_slice(&u16::to_be_bytes(word));
            }
            rom[0x300..0x302].copy_from_slice(&[0x4e, 0x73]); // RTE
            rom[0x310..0x312].copy_from_slice(&[0x4e, 0x75]); // RTS
            let [mut fast, mut slow] = [(); 2].map(|()| Genesis::new(&rom, Region::America, false));
            slow.bus.never_skips = true;
            for frame in 0..3 {
                for m in [&mut fast, &mut slow] {
                    m.frame([0; 4], &mut Vec::new());
                }
                assert!(
                    snapshot(&fast) == snapshot(&slow),
                    "case {case}, frame {frame}"
                );
            }
        }
    }

    /// The trap pushes what the last one left on the stack, so it changes
    /// nothing, but it does take time.
    #[test]
    fn a_wait_that_takes_a_trap_ends_at_the_same_time() {
        let mut rom = vec![0; 1024];
        rom[..8].copy_from_slice(&[0, 0xff, 0x10, 0, 0, 0, 2, 0]);
        let code: [u16; 6] = [
            0x4e40, // TRAP #0
            0x0839, 3, 0xc0, 5,      // BTST #3,$C00005
            0x60f4, // BRA back to the trap
        ];
        for (i, word) in code.iter().enumerate() {
            rom[0x200 + 2 * i..][..2].copy_from_slice(&word.to_be_bytes());
        }
        rom[32 * 4 + 2..32 * 4 + 4].copy_from_slice(&[3, 0]);
        rom[0x300..0x302].copy_from_slice(&[0x4e, 0x73]); // RTE
        let [mut fast, mut slow] = [(); 2].map(|()| Genesis::new(&rom, Region::America, false));
        slow.bus.never_skips = true;
        for frame in 0..4 {
            for m in [&mut fast, &mut slow] {
                m.frame([0; 4], &mut Vec::new());
            }
            assert!(snapshot(&fast) == snapshot(&slow), "frame {frame}");
        }
    }

    #[test]
    fn latency_slot_status_write_sees_the_interrupt_level_from_before_the_enable() {
        let mut rom = vec![0; 1024];
        rom[..8].copy_from_slice(&[0, 0xff, 0x10, 0, 0, 0, 2, 0]);
        rom[28 * 4..28 * 4 + 4].copy_from_slice(&0x300u32.to_be_bytes());
        rom[30 * 4..30 * 4 + 4].copy_from_slice(&0x380u32.to_be_bytes());
        rom[0x200..0x20c].copy_from_slice(&[
            0x33, 0xfc, 0x81, 0x64, 0, 0xc0, 0, 4, // enable VINT
            0x46, 0xfc, 0x20, 0, // MOVE #$2000,SR
        ]);
        let mut md = Genesis::new(&rom, Region::America, false);
        for value in [0x8104, 0x8a00, 0x8014] {
            md.bus.video.write_control(value);
        }
        md.bus.video.advance(FRAME + 1000);
        md.main.ticks = md.bus.video.time();
        md.main.step(&mut md.bus);
        md.main.step(&mut md.bus);
        // The SR write takes HINT, whose acknowledge clears VINT. The level
        // requested before the slot then arrives and preempts the handler.
        assert_eq!(md.main.pc(), 0x380);
        assert_eq!(md.bus.ram[0xffa..0x1000], [0x20, 0, 0, 0, 2, 0x0c]);
        assert_eq!(md.bus.ram[0xff4..0xffa], [0x24, 0, 0, 0, 3, 0]);
        assert_eq!(md.bus.video.irq(), 0);
    }

    /// Enable a pending HINT with VINT due during the next instruction. Each
    /// handler counts its runs in work RAM.
    fn hint_enabled_just_before_vint(slot: [u16; 4]) -> Genesis {
        let mut code = vec![0x46fc, 0x2000, 0x33fc, 0x8014, 0xc0, 4]; // SR; HINT on
        code.extend(slot);
        code.push(0x60fe); // BRA.S *
        let mut rom = vec![0; 1024];
        rom[..8].copy_from_slice(&[0, 0xff, 0x10, 0, 0, 0, 2, 0]);
        for (level, handler, count) in [(28, 0x300, 0), (30, 0x380, 1)] {
            rom[level * 4 + 2..level * 4 + 4].copy_from_slice(&(handler as u16).to_be_bytes());
            let words = [0x5239, 0xff, count, 0x4e73]; // ADDQ.B #1,$ff000n; RTE
            for (i, word) in words.into_iter().enumerate() {
                rom[handler + 2 * i..][..2].copy_from_slice(&u16::to_be_bytes(word));
            }
        }
        for (i, word) in code.into_iter().enumerate() {
            rom[0x200 + 2 * i..][..2].copy_from_slice(&u16::to_be_bytes(word));
        }
        let mut md = Genesis::new(&rom, Region::America, false);
        for value in [0x8124, 0x8a00] {
            md.bus.video.write_control(value);
        }
        md.bus.video.advance(FRAME);
        md
    }

    #[test]
    fn vint_during_a_hint_latency_slot_is_neither_lost_nor_acknowledged_early() {
        for slot in [[0x4e71; 4], [0x33fc, 0x8f02, 0xc0, 4]] {
            for before in (100..500).step_by(20) {
                let mut md = hint_enabled_just_before_vint(slot);
                md.main.ticks = FRAME + 770 - before;
                md.run_until(FRAME + 770);
                md.run_until(FRAME + LINE);
                assert_eq!(md.bus.ram[..2], [1, 1], "{slot:x?} {before}");
            }
        }
    }

    #[test]
    fn stop_in_a_latency_slot_sleeps_to_the_end_of_the_timeslice() {
        let mut md = hint_enabled_just_before_vint([0x4e72, 0x2000, 0x4e71, 0x4e71]);
        md.main.ticks = FRAME + 1000;
        let end = FRAME + LINE;
        md.bus.video.advance(FRAME + 1000);
        md.bus.video.acknowledge(); // only HINT is left
        md.run_until(end);
        assert_eq!(md.main.pc(), 0x300);
        // Interrupt entry: 50 cycles and 6 more to the next E-clock edge.
        assert_eq!(md.main.ticks, end + 56 * 7);
    }

    #[test]
    fn soft_reset_drops_the_latched_interrupt_level() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        md.bus.video.write_control(0x8124);
        md.bus.video.advance(FRAME + 1000);
        assert_eq!(md.bus.video.irq(), 6);
        md.deadline = FRAME + 1000;
        md.reset();
        assert_eq!(md.bus.video.irq(), 0);
    }

    #[test]
    fn latency_slot_finishes_before_the_raster_advances() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        for value in [0x8104, 0x8a00] {
            md.bus.video.write_control(value);
        }
        let end = FRAME + 100 * LINE;
        // MOVE.W D0,(A0) ends on the line; the NOP in its slot runs past it.
        control_write(&mut md, 0x8014, end - 8 * 7, end);
        assert!(md.main.ticks > end);
        assert_ne!(md.main.pc(), 0xff000c);
    }

    #[test]
    fn busack_drives_only_d8_over_the_next_instruction_word() {
        let mut rom = vec![0; 1024];
        rom[4..8].copy_from_slice(&0x200u32.to_be_bytes());
        rom[0x200..0x222].copy_from_slice(&[
            0x33, 0xf9, 0, 0xa1, 0x11, 0, 0xaa, 0xff, 0, 0, // MOVE.W BUSACK,$aaff0000
            0x13, 0xf9, 0, 0xa1, 0x11, 0, 0xcd, 0xff, 0, 2, // MOVE.B BUSACK,$cdff0002
            0x10, 0x39, 0, 0xa1, 0x11, 1, // MOVE.B BUSACK+1,D0
            0x13, 0xc0, 0, 0xff, 0, 3, // MOVE.B D0,$ff0003
            0x60, 0xfe,
        ]);
        for grant in [false, true] {
            let mut md = Genesis::new(&rom, Region::America, false);
            md.bus.released = grant;
            md.bus.request = true;
            md.frame([0; 4], &mut vec![]);
            let busy = u8::from(!grant);
            assert_eq!(&md.bus.ram[..4], &[0xaa | busy, 0xff, 0xcc | busy, 0xc0]);
        }
    }

    #[test]
    fn serial_upper_byte_floats_but_word_reads_only_drive_d0() {
        let mut rom = vec![0; 1024];
        rom[4..8].copy_from_slice(&0x200u32.to_be_bytes());
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xe8\x40\0\x20\0\x01\0\x20\0\x01");
        rom[0x200..0x20c].copy_from_slice(&[
            0x13, 0xf9, 0, 0x20, 0, 0, // MOVE.B $200000,...
            0xab, 0xff, 0, 4, // ...$abff0004
            0x60, 0xfe,
        ]);
        let mut md = Genesis::new(&rom, Region::America, false);
        md.frame([0; 4], &mut vec![]);
        assert_eq!(md.bus.ram[4], 0xab); // destination extension word
        assert_eq!(md.bus.read16(0, 0x200000, 0), 1);
    }

    #[test]
    fn unmapped_reads_return_the_prefetched_word_and_float_high_for_the_z80() {
        let mut md = Genesis::new(&[0x11; 512], Region::America, false);
        let b = &mut md.bus;
        b.ram[..2].copy_from_slice(&0xabcd_u16.to_be_bytes());
        b.instruction(0, 112);
        for addr in [
            0x400000, 0x7ffffe, 0x9ffffe, 0xa00000, 0xa10020, 0xa11200, 0xc0001c,
        ] {
            assert_eq!(b.read16(0, addr, 0xff0000), 0xabcd, "{addr:#x}");
            assert_eq!(b.read8(0, addr, 0xff0000), 0xab);
            assert_eq!(b.read8(0, addr + 1, 0xff0000), 0xcd);
        }
        b.duration = 0;
        // Banks $400000 and $FF0000: the Z80 cannot read work RAM either.
        for bank in [0x400000, 0xff0000] {
            b.bank = bank;
            assert_eq!(z80::Bus::read(b, 0, 0x8000), 0xff);
        }
    }

    #[test]
    fn codemasters_eeprom_is_written_and_read_through_separate_windows() {
        let cricket: &[u8; 12] = b" T-120106-50";
        for (product, start, checksum, size) in [
            (cricket, 0, 0, 1024),
            (b" T-120146-50", 0, 0, 8192),
            (b" T-120096-50", 0, 0, 2048),
            (b" 00000000-00", 0x444e_4c44_u32, 0x168b_u16, 1024),
            (b" 00000000-00", 0x444e_4c44, 0x165e, 2048),
        ] {
            let mut rom = vec![0; 0x100000];
            rom[..4].copy_from_slice(&start.to_be_bytes());
            rom[0x182..0x18e].copy_from_slice(product);
            rom[0x18e..0x190].copy_from_slice(&checksum.to_be_bytes());
            let mut i2c = Wires {
                bus: Genesis::new(&rom, Region::America, false).bus,
                // Either byte lane reaches the chip.
                drive: |bus, scl, sda| {
                    bus.write8(0, 0x300000 + u32::from(sda), (scl << 1) | sda);
                },
                sense: |bus| bus.read8(0, 0x380001, 0) >> 7,
            };
            assert_eq!(i2c.bus.board.save.len(), size, "{product:?}");
            let address = |i2c: &mut Wires| {
                i2c.start();
                i2c.send(0xa0);
                if size > 2048 {
                    i2c.send(0);
                }
                i2c.send(0x42);
            };
            address(&mut i2c);
            i2c.send(0x5a);
            address(&mut i2c);
            i2c.start();
            i2c.send(0xa1);
            assert_eq!(i2c.receive(1), 0x5a);
            assert_eq!(i2c.bus.board.save[0x42], 0x5a);
        }
    }

    /// Move SCL and SDA through a board's own data lines.
    struct Wires {
        bus: Bus,
        drive: fn(&mut Bus, u8, u8),
        sense: fn(&mut Bus) -> u8,
    }

    impl Wires {
        fn new(product: &[u8; 12], len: usize, drive: fn(&mut Bus, u8, u8)) -> Self {
            let mut rom = vec![0; len];
            rom[0x182..0x18e].copy_from_slice(product);
            Self {
                bus: Genesis::new(&rom, Region::America, false).bus,
                drive,
                sense: |bus| bus.read8(0, 0x200001, 0),
            }
        }
        fn pins(&mut self, scl: u8, sda: u8) {
            (self.drive)(&mut self.bus, scl, sda);
        }
        fn start(&mut self) {
            for (scl, sda) in [(0, 1), (1, 1), (1, 0)] {
                self.pins(scl, sda);
            }
        }
        fn bit(&mut self, sda: u8) -> u8 {
            self.pins(0, sda);
            self.pins(1, sda);
            (self.sense)(&mut self.bus)
        }
        fn send(&mut self, byte: u8) {
            for shift in (0..8).rev() {
                self.bit((byte >> shift) & 1);
            }
            assert_eq!(self.bit(1), 0, "acknowledge {byte:#x}");
        }
        fn receive(&mut self, ack: u8) -> u8 {
            let byte = (0..8).fold(0, |v, _| (v << 1) | u8::from(self.bit(1) != 0));
            self.bit(ack);
            byte
        }
    }

    #[test]
    fn ea_serial_board_uses_the_top_two_data_lines() {
        for product in [b" T-50176 -00", b" T-50446 -01"] {
            let mut i2c = Wires::new(product, 0x100000, |bus, scl, sda| {
                bus.write8(0, 0x200001, (scl << 6) | (sda << 7));
            });
            i2c.start();
            i2c.send(5 << 1); // write cell five
            i2c.send(0xa7);
            i2c.start();
            i2c.send((5 << 1) | 1);
            assert_eq!(i2c.receive(1), 0xa7);
            assert_eq!(i2c.bus.board.save.len(), 128);
            assert_eq!(i2c.bus.read16(0, 0x200000, 0) & 0xff7f, 0);
        }
    }

    #[test]
    fn acclaim_16m_board_returns_data_on_the_clock_line_and_ignores_the_byte_lane() {
        let mut i2c = Wires::new(b" T-081326 01", 0x200000, |bus, scl, sda| {
            bus.write8(0, 0x200000 + u32::from(sda), (scl << 1) | sda);
        });
        i2c.start();
        for byte in [0xa0, 0x83, 0x5a, 0x6b] {
            i2c.send(byte);
        }
        assert_eq!(i2c.bus.board.save.len(), 256);
        assert_eq!(i2c.bus.board.save[0x83], 0x5a);
        assert_eq!(i2c.bus.board.save[0x80], 0x6b); // four-byte page
        i2c.drive = |bus, scl, sda| bus.write16(0, 0x200000, 0xff00 | u16::from((scl << 1) | sda));
        i2c.start();
        for byte in [0xa0, 0x83] {
            i2c.send(byte);
        }
        i2c.start();
        i2c.send(0xa1);
        assert_eq!(i2c.receive(0), 0x5a);
        assert_eq!(i2c.receive(1), 0xff);
    }

    #[test]
    fn acclaim_32m_board_splits_the_lines_and_banks_the_port_over_rom() {
        let drive = |bus: &mut Bus, scl, sda| {
            // Lower the clock before moving data; raise it afterwards.
            if scl == 0 {
                bus.write8(0, 0x200000, 0xfe);
            }
            bus.write8(0, 0x200001, 0xfe | sda);
            bus.write8(0, 0x200000, 0xfe | scl);
        };
        for (product, len, size) in [
            (b" T-081276 00", 0x400000, 256),
            (b" T-81406 -00", 0x300000, 512),
            (b" T-081586-00", 0x400000, 2048),
            (b" T-81576 -00", 0x400000, 8192),
        ] {
            let mut i2c = Wires::new(product, len, drive);
            assert_eq!(i2c.bus.board.save.len(), size);
            assert_eq!(i2c.bus.read16(0, 0x200000, 0), 0); // ROM at power-on
            i2c.bus.write16(0, 0x200000, 0);
            assert_eq!(i2c.bus.read16(0, 0x200000, 0), 1); // idle data line
            assert_eq!(i2c.bus.read16(0, 0x2ffffe, 0), 1);
            let cell = size - 1;
            let block = ((cell >> 8) as u8 & 7) << 1;
            let address = |i2c: &mut Wires| {
                i2c.start();
                if size > 2048 {
                    i2c.send(0xa0);
                    i2c.send((cell >> 8) as u8);
                } else {
                    i2c.send(0xa0 | block);
                }
                i2c.send(cell as u8);
            };
            address(&mut i2c);
            i2c.send(0x96);
            assert_eq!(i2c.bus.board.save[cell], 0x96);
            address(&mut i2c);
            i2c.start();
            i2c.send(if size > 2048 { 0xa1 } else { 0xa1 | block });
            assert_eq!(i2c.receive(1), 0x96);
            i2c.bus.write16(0, 0x200000, 1);
            assert_eq!(i2c.bus.read16(0, 0x200000, 0), 0);
        }
    }

    #[test]
    fn serial_transfer_resumes_mid_byte_without_rewinding_storage() {
        let mut rom = vec![0; 512];
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xe8\x40\0\x20\0\x01\0\x20\0\x01");
        let mut md = Genesis::new(&rom, Region::America, false);
        md.bus.write8(0, 0x200000, 2); // upper lane disconnected
        assert_eq!(md.bus.read16(0, 0x200000, 0), 1);
        md.bus.write16(0, 0x200000, 2); // START
        let send = |bus: &mut Bus, byte: u8, bits: u8| {
            for shift in (0..bits).rev() {
                let bit = (byte >> shift) & 1;
                bus.write8(0, 0x3fffff, bit);
                bus.write8(0, 0x200001, bit | 2);
            }
        };
        let ack = |bus: &mut Bus| {
            bus.write16(0, 0x200000, 1);
            bus.write16(0, 0x200000, 3);
            assert_eq!(bus.read16(0, 0x200000, 0), 0);
        };
        send(&mut md.bus, 14, 8); // write address 7
        ack(&mut md.bus);
        send(&mut md.bus, 0xa, 4);
        let mut state = vec![0; md.state_bytes()];
        let mut writer = Writer::new(&mut state);
        md.encode(&mut writer).unwrap();
        writer.finish().unwrap();
        send(&mut md.bus, 5, 4);
        assert_eq!(md.bus.board.save[7], 0xff);
        ack(&mut md.bus);
        send(&mut md.bus, 0x42, 8);
        ack(&mut md.bus);
        md.restore(Reader::new(&state)).unwrap();
        assert_eq!(md.bus.board.save[7], 0xa5);
        assert_eq!(md.bus.board.save[4], 0x42); // page wrap
        send(&mut md.bus, 3, 4);
        ack(&mut md.bus);
        assert_eq!(md.bus.board.save[7], 0xa3);
    }

    #[test]
    fn forty_megabit_board_pages_reset_and_restore_independently() {
        let mut rom = vec![0; 0x500000];
        for (index, bank) in rom.as_chunks_mut::<0x80000>().0.iter_mut().enumerate() {
            bank[32] = index as u8;
        }
        rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
        rom[0x120..0x135].copy_from_slice(b"SUPER STREET FIGHTER2");
        assert_eq!(
            crate::cartridge::System::resolve(&rom, "auto", ""),
            Ok(crate::cartridge::System::Genesis)
        );
        let mut md = Genesis::new(&rom, Region::America, false);
        md.bus.write_byte(0, 0xa130f1, 9);
        md.bus.write_byte(0, 0xa130f3, 8);
        md.bus.write16(0, 0xa130fe, 9);
        assert_eq!(md.bus.board.read(32), 0);
        assert_eq!(md.bus.read16(0, 0x80020, 0), 0x0800);
        assert_eq!(md.bus.board.read(0x380020), 9);
        let mut state = vec![0; md.state_bytes()];
        let mut writer = Writer::new(&mut state);
        md.encode(&mut writer).unwrap();
        writer.finish().unwrap();
        md.reset();
        assert_eq!(md.bus.board.read(0x80020), 1);
        md.restore(Reader::new(&state)).unwrap();
        assert_eq!(md.bus.board.read(0x380020), 9);
    }

    #[test]
    fn splitting_main_cpu_slices_around_raster_events_preserves_continuation() {
        let mut rom = vec![0; 512];
        rom[7] = 8;
        // Read port A, set PSG attenuation, and save HV in work RAM. No bus
        // contention: a competing Z80 would make the slice order observable.
        let program = [
            0x10, 0x39, 0, 0xa1, 0, 3, 0x02, 0, 0, 15, 0, 0, 0, 0x90, 0x13, 0xc0, 0, 0xc0, 0, 0x11,
            0x33, 0xf9, 0, 0xc0, 0, 8, 0, 0xff, 0, 0, 0x60, 0xe0,
        ];
        rom[8..8 + program.len()].copy_from_slice(&program);
        let mut batched = Genesis::new(&rom, Region::America, false);
        let mut split = Genesis::new(&rom, Region::America, false);
        batched.frame([0; 4], &mut Vec::new());
        let checkpoint = snapshot(&batched);
        let mut previous = None;
        for pad in [0, 1, 8] {
            for machine in [&mut batched, &mut split] {
                machine.restore(Reader::new(&checkpoint)).unwrap();
            }
            let mut expected = Vec::new();
            batched.frame([pad, 0, 0, 0], &mut expected);
            split.bus.input = [pad, 0, 0, 0];
            split.deadline += FRAME;
            for line in 0..FRAME / LINE {
                let start = FRAME + line * LINE;
                let vint = split.bus.video.vint_delay();
                for offset in [1, vint - 1, vint, vint + 1, LINE - 1, LINE] {
                    split.run_until(start + offset);
                }
            }
            let mut actual = Vec::new();
            let b = &mut split.bus;
            for (at, sample) in b.fm.finish_frame(split.deadline) {
                b.sound.fm(at, sample);
            }
            b.sound.end_frame(split.deadline, &mut actual);
            assert_eq!(expected, actual);
            assert_eq!(b.video.pixels(), batched.bus.video.pixels());
            let state = snapshot(&batched);
            assert!(state == snapshot(&split));
            assert!(previous.as_ref() != Some(&state), "guest ignored pad input");
            previous = Some(state);
        }
    }

    fn snapshot(md: &Genesis) -> Vec<u8> {
        let mut bytes = vec![0; md.state_bytes()];
        let mut writer = Writer::new(&mut bytes);
        md.encode(&mut writer).unwrap();
        writer.finish().unwrap();
        bytes
    }

    #[test]
    fn a_pico_has_a_tablet_instead_of_controller_ports() {
        let mut rom = vec![0; 0x400];
        rom[..12].copy_from_slice(&[0, 0xff, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0]);
        rom[0x200..0x204].copy_from_slice(&[0x60, 0xfe, 0x4e, 0x71]);
        let mut pico = Genesis::pico(&rom, Region::Japan);
        pico.draw(Tablet {
            at: [i16::MAX; 2],
            buttons: Tablet::buttons(0, false, true),
            hold: [false, true],
            ..Tablet::default()
        });
        let b = &mut pico.bus;
        b.instruction(0, 28);
        assert_eq!(b.read8(0, 0x800003, 0x200), 0x7f);
        assert_eq!(b.read16(0, 0x80000c, 0x200), 0x6001);
        // Nothing answers where a Genesis has its ports and Z80 bus.
        b.write16(0, 0xa11200, 0x100);
        for a in [0xa10002, 0xa11100, 0xa15000, 0x800020] {
            assert_eq!(b.read16(0, a, 0x200), 0x60fe);
        }
        pico.frame([0; 4], &mut Vec::new());
        assert!(!pico.bus.running());
        let state = snapshot(&pico);
        let mut restored = Genesis::pico(&rom, Region::Japan);
        restored.restore(Reader::new(&state)).unwrap();
        assert_eq!(snapshot(&restored), state);
        assert_eq!(restored.bus.pico.unwrap().read(0x0d), Some(1));
    }

    #[test]
    fn a_pico_keeps_its_tablet_beside_a_mapper() {
        let mut rom = vec![0; 0x400];
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\0\x80\0\x01\0\x80\xff\xff");
        let mut pico = Genesis::pico(&rom, Region::Japan);
        assert!(pico.bus.board.mapper.is_some());
        let version = pico.bus.pico.as_ref().unwrap().read(1).unwrap();
        assert_eq!(pico.bus.read8(0, 0x800001, 0), version);
        pico.bus.write8(0, 0x200000, 7);
        assert_eq!(pico.bus.read8(0, 0x200000, 0), 7);
    }

    #[test]
    fn a_reset_silences_the_speech_of_a_pico() {
        let mut m = Genesis::pico(&[0; 1024], Region::Japan);
        let pico = m.bus.pico.as_mut().unwrap();
        pico.write(0x12, 0x40);
        pico.write(0x10, 0);
        (0..8).for_each(|line| pico.play(line));
        pico.write(0x10, 0);
        assert_eq!((pico.irq(), pico.read(0x11)), (3, Some(62)));
        m.reset();
        let pico = m.bus.pico.as_ref().unwrap();
        assert_eq!((pico.irq(), pico.read(0x11)), (0, Some(63)));
        assert_eq!(pico.read(0x12).unwrap() & 0x40, 0);
    }

    #[test]
    fn a_pico_game_feeds_its_speech_from_interrupts() {
        let mut rom = vec![0; 0x400];
        rom[..8].copy_from_slice(&[0, 0xff, 0, 0, 0, 0, 2, 0]);
        rom[0x6c..0x70].copy_from_slice(&[0, 0, 3, 0]); // level 3
        let mut put = |at: usize, words: &[u16]| {
            for (bytes, word) in rom[at..].as_chunks_mut::<2>().0.iter_mut().zip(words) {
                *bytes = word.to_be_bytes();
            }
        };
        put(
            0x200,
            &[
                0x33fc, 0x49c6, 0x0080, 0x0012, // MOVE.W #$49c6,$800012
                0x33fc, 0, 0x0080, 0x0010, // MOVE.W #0,$800010
                0x46fc, 0x2000, // MOVE #$2000,SR
                0x60fe, // BRA to self
            ],
        );
        put(
            0x300,
            &[
                0x5279, 0x00ff, 0x0000, // ADDQ.W #1,$ff0000
                0x33fc, 0, 0x0080, 0x0010, // MOVE.W #0,$800010
                0x4e73, // RTE
            ],
        );
        let mut pico = Genesis::pico(&rom, Region::Japan);
        for _ in 0..10 {
            pico.frame([0; 4], &mut Vec::new());
        }
        let served = u16::from_be_bytes([pico.bus.ram[0], pico.bus.ram[1]]);
        // Each brings two bytes, so they keep up with the chip at half its pace.
        assert!((280..340).contains(&served), "{served} interrupts");
        let free = pico.bus.pico.as_ref().unwrap().read(0x11).unwrap();
        assert!((45..50).contains(&free), "{free} bytes free");
    }

    #[test]
    fn snapshots_keep_bank_ram_j_cart_pads_and_the_guns_port() {
        let mut rom = vec![0; 0x200000];
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\0\x20\0\x01\0\x20\x3f\xff");
        rom[0x150..0x160].copy_from_slice(b"LETHAL ENFORCERS");
        rom[0x182..0x18e].copy_from_slice(b" T-120066-50");
        let mut md = Genesis::new(&rom, Region::America, false);
        md.bus.write8(0, 0x204000, 0x5a);
        md.bus.write8(0, 0x380001, 1);
        md.bus.gun.as_mut().unwrap().lines = 0x20;
        let state = snapshot(&md);

        let mut other = Genesis::new(&rom, Region::America, false);
        assert!(snapshot(&other) != state);
        other.restore(Reader::new(&state)).unwrap();
        assert!(snapshot(&other) == state);
        assert_eq!(other.bus.read8(0, 0x204000, 0), 0x5a);
        assert_eq!(other.bus.read8(0, 0x380001, 0), 0xff);

        // A different device on either kind of port is another machine.
        other.select_pad(1, Some(false));
        assert!(other.restore(Reader::new(&state)).is_err());
        other.select_pad(1, None);
        other.select_pad(3, Some(true));
        assert!(other.restore(Reader::new(&state)).is_err());
        other.select_pad(3, None);
        other.restore(Reader::new(&state)).unwrap();
    }

    #[test]
    fn a_chosen_device_keeps_its_place_in_a_state() {
        let team = Some(Device::TeamPlayer { six: false });
        let console = || Genesis::new(&[0; 512], Region::America, false);
        let mut md = console();
        let size = md.state_bytes();
        md.connect(1, team);
        md.bus.io_write(0, 5, 0x60); // TH and TR driven, both low
        let state = snapshot(&md);
        assert_eq!(state.len(), size);

        for wrong in [None, Some(Device::Mouse)] {
            let mut other = console();
            other.connect(1, wrong);
            let before = snapshot(&other);
            assert!(other.restore(Reader::new(&state)).is_err(), "{wrong:?}");
            assert!(snapshot(&other) == before, "{wrong:?}");
        }
        let mut other = console();
        other.connect(1, team);
        other.restore(Reader::new(&state)).unwrap();
        assert!(snapshot(&other) == state);
        for lines in [0x20, 0, 0x20] {
            for md in [&mut md, &mut other] {
                md.bus.io_write(0, 2, lines);
            }
            assert_eq!(md.bus.io_read(0, 2), other.bus.io_read(0, 2));
        }
    }

    #[test]
    fn a_pad_plugged_back_in_starts_a_new_handshake() {
        let mut md = Genesis::new(&[0; 512], Region::America, true);
        let later = md.deadline + 600 * 262 * LINE;
        md.connect(0, Some(Device::Nothing));
        // The console goes on polling with nothing there.
        md.bus.io_write(later, 4, 0x40);
        for lines in [0x40, 0, 0x40, 0, 0x40, 0, 0x40, 0, 0x40] {
            md.bus.io_write(later, 1, lines);
        }
        // As if a state from before that had been loaded.
        md.connect(0, None);
        md.bus.input[0] = 1 << 10; // X
        let now = md.deadline;
        for lines in [0, 0x40, 0, 0x40, 0, 0x40] {
            md.bus.io_write(now, 1, lines);
        }
        assert_eq!(md.bus.io_read(now, 1) & 15, 11);
    }

    #[test]
    fn a_direction_write_that_changes_nothing_does_not_reach_the_port() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        md.connect(1, Some(Device::Justifier));
        md.bus.io_write(0, 5, 0);
        assert_eq!(md.bus.io_read(0, 2), 0x30, "still says that it is a gun");
        md.bus.io_write(0, 5, 0x60);
        assert_eq!(md.bus.io_read(0, 2) & 0x1f, 0x13);
    }

    #[test]
    fn a_j_cart_takes_only_pads_on_its_own_ports() {
        let mut rom = vec![0; 0x200000];
        rom[0x180..0x18e].copy_from_slice(b"GM T-120066-50");
        let mut md = Genesis::new(&rom, Region::America, false);
        md.connect(2, Some(Device::Mouse));
        md.connect(3, Some(Device::Pad { six: true }));
        assert!(!md.bus.plugs.any());
        assert_eq!(md.players(), [0, 1, 2, 3]);
        md.connect(0, Some(Device::MasterTap));
        assert_eq!(md.players(), [0, 4, 5, 6]);
    }

    #[test]
    fn swapping_a_pad_discards_only_its_handshake_and_preserves_driven_th() {
        let mut md = Genesis::new(&[0; 512], Region::America, true);
        for port in [1, 2] {
            md.bus.io_write(0, port + 3, 64); // TH output, initially low
            for _ in 0..2 {
                md.bus.io_write(0, port, 64);
                md.bus.io_write(0, port, 0);
            }
            assert_eq!(md.bus.io_read(0, port), 0x30); // third low
        }
        md.select_pad(0, Some(false));
        md.select_pad(1, Some(true)); // reasserting the type is not a swap
        assert_eq!(md.bus.io_read(0, 1), 0x33);
        assert_eq!(md.bus.io_read(0, 2), 0x30);
        md.select_pad(0, None);
        assert_eq!(md.bus.io_read(0, 1), 0x33);
    }

    #[test]
    fn soft_reset_preserves_ports_and_rephases_both_cpus() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        md.bus.io[4] = 0x40;
        md.bus.bank = 0xff8000;
        md.bus.request = true;
        md.bus.released = true;
        for (m, z) in [(287, 0), (118139, 117855), (677327, 677040)] {
            md.reset();
            assert_eq!((md.main.ticks, md.sub.ticks), (m, z));
            assert_eq!(md.bus.io[4], 0x40);
            assert_eq!(md.bus.bank, 0);
            assert!(!md.bus.released && !md.bus.request);
        }
    }

    fn dma_machine(words: u16) -> Genesis {
        let mut md = Genesis::new(&[0x55; 512], Region::America, false);
        let b = &mut md.bus;
        for value in [0x8004, 0x8154, 0x8f02] {
            b.write16(0, 0xc00004, value);
        }
        let start = 70 * LINE;
        b.video.advance(start);
        for value in [0x9300 | words, 0x4000, 0x0080] {
            b.write16(start, 0xc00004, value);
        }
        md.main.ticks = b.video.resume_after(start + 84);
        md.sub.ticks = start;
        md
    }

    #[test]
    fn long_external_dma_preserves_a_waiting_z80_across_checkpoints() {
        let mut md = dma_machine(0); // zero encodes 65536 words
        md.bus.released = true;
        md.bus.zram[..3].copy_from_slice(&[0x3a, 0, 0x80]);
        md.frame([0; 4], &mut Vec::new());
        assert!(md.main.ticks > 2 * FRAME);
        assert_eq!(md.sub.ticks, md.main.ticks);
        let mut state = vec![0; Genesis::SIZE];
        md.encode(&mut Writer::new(&mut state[..])).unwrap();
        let mut restored = Genesis::new(&[0x55; 512], Region::America, false);
        restored.restore(Reader::new(&state[..])).unwrap();
        assert_eq!(restored.sub.ticks, md.main.ticks);
        assert_eq!(
            restored.bus.video.z80_dma_wait(FRAME),
            md.bus.video.z80_dma_wait(FRAME)
        );

        // Equal clocks alone do not authorize skipping several frames.
        md.main.ticks += 15;
        md.sub.ticks += 15;
        md.encode(&mut Writer::new(&mut state[..])).unwrap();
        assert!(restored.restore(Reader::new(&state[..])).is_err());
    }

    #[test]
    fn restore_rejects_a_dma_that_would_hang_the_68000() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        md.frame([0; 4], &mut Vec::new());
        let mut state = vec![0; Genesis::SIZE];
        // Bypass the bus, which would supply the word at once.
        for value in [0x8004, 0x8114, 0x9301, 0x4000, 0x0080] {
            md.encode(&mut Writer::new(&mut state[..])).unwrap();
            md.restore(Reader::new(&state[..])).unwrap();
            md.bus.video.write_control(value);
        }
        md.encode(&mut Writer::new(&mut state[..])).unwrap();
        assert!(md.restore(Reader::new(&state[..])).is_err());
    }

    #[test]
    fn frame_boundary_releases_the_z80_but_not_the_68000_from_a_late_dma() {
        let mut md = Genesis::new(&[0x55; 512], Region::America, false);
        let b = &mut md.bus;
        for value in [0x8004, 0x8154, 0x8f02, 0x9310, 0x4000] {
            b.write16(0, 0xc00004, value);
        }
        // Refresh pushes the trigger past the last active line, where GX
        // completes the whole transfer in one batch.
        let last = 2 * FRAME - 6;
        b.video.advance(last);
        b.write16(last + 14, 0xc00004, 0x0080);
        let end = last + 14 + 16 * LINE / 8;
        assert_eq!(b.video.resume_after(last + 14), end);
        assert_eq!(b.video.z80_dma_wait(last), (end - last, false));
        b.video.advance(2 * FRAME);
        assert_eq!(b.video.z80_dma_wait(2 * FRAME + 100), (0, false));
    }

    // Runs MOVE.W D0,(A0) at `at`, with A0 on the VDP control port.
    fn control_write(md: &mut Genesis, value: u16, at: u64, end: u64) {
        let mut program = vec![0x207c, 0x00c0, 0x0004, 0x303c, value, 0x3080];
        program.resize(32, 0x4e71);
        for (i, word) in program.into_iter().enumerate() {
            md.bus.ram[i * 2..][..2].copy_from_slice(&word.to_be_bytes());
        }
        md.main.start_at(0xff0000);
        md.main.step(&mut md.bus);
        md.main.step(&mut md.bus);
        md.bus.video.advance(at);
        md.main.ticks = at;
        md.run_until(end);
    }

    #[test]
    fn dma_continuation_discards_the_trigger_cycles_past_the_line() {
        let mut md = Genesis::new(&[0x55; 512], Region::America, false);
        // One VRAM word, display off, H40: 102 words per line.
        for value in [0x8004, 0x8114, 0x8c81, 0x8f02, 0x9301, 0x4000] {
            md.bus.write16(0, 0xc00004, value);
        }
        // Eighteen ticks cannot carry a word, so the next line's batch
        // replaces the clock even though MOVE.W was going to end later.
        let line = 80 * LINE;
        control_write(&mut md, 0x0080, line - 18, line - 17);
        assert_eq!(md.main.ticks, line + LINE / 102);
    }

    #[test]
    fn vint_during_a_control_write_is_not_an_unmasked_irq() {
        let mut rom = [0; 512];
        rom[0x78..0x7c].copy_from_slice(&0x00ff_0100_u32.to_be_bytes());
        let mut md = Genesis::new(&rom, Region::America, false);
        for value in [0x8004, 0x8c81, 0x8164] {
            md.bus.write16(0, 0xc00004, value);
        }
        // Refresh delays the write onto the VINT edge. GX raises VINT only
        // once the instruction is over, so no latency slot follows.
        let vint = FRAME + md.bus.video.vint_delay();
        control_write(&mut md, 0x8f02, vint - 14, vint);
        assert_eq!(md.main.pc(), 0xff000c);
        md.run_until(md.main.ticks + 1);
        assert_eq!(md.main.pc(), 0xff0100);
        // The handler returns to the instruction after the write.
        assert_eq!(md.bus.ram[0xfffc..], 0x00ff_000c_u32.to_be_bytes());
    }

    #[test]
    fn stopped_68000_idles_to_the_exact_end_of_the_slice() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        md.bus.ram[..4].copy_from_slice(&[0x4e, 0x72, 0x27, 0x00]);
        md.main.start_at(0xff0000);
        md.main.ticks = LINE - 103;
        for end in [LINE, LINE + 788, 2 * LINE] {
            md.run_until(end);
            assert_eq!(md.main.ticks, end);
        }
    }

    #[test]
    fn status_reads_leave_the_prefetched_word_on_the_undriven_lines() {
        let mut b = Genesis::new(&[0; 512], Region::America, false).bus;
        b.ram[..2].copy_from_slice(&0xabcd_u16.to_be_bytes());
        b.instruction(0, 112);
        assert_eq!(b.read16(0, 0xc00004, 0xff0000) & 0xfc00, 0xa800);
        assert_eq!(b.read8(0, 0xc00004, 0xff0000) & 0xfc, 0xa8);
        // The Z80 has no 68000 prefetch to expose.
        b.duration = 0;
        assert_eq!(b.read8(0, 0xc00004, 0xff0000) & 0xfc, 0xfc);
    }

    #[test]
    fn late_fm_write_rounds_busy_from_the_frame_it_started_in() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        let b = &mut md.bus;
        b.released = true;
        b.video.advance(FRAME - 10);
        let at = FRAME + 30; // on the old frame's FM clock, not the new one's
        z80::Bus::write(b, at, 0x4000, 0x2b);
        z80::Bus::write(b, at, 0x4001, 0);
        let end = at + 32 * 42;
        assert_ne!(z80::Bus::read(b, end - 1, 0x4000) & 128, 0);
        assert_eq!(z80::Bus::read(b, end, 0x4000) & 128, 0);
    }

    #[test]
    fn dma_overlapping_block_transfer_waits_at_t16_before_repeat_penalty() {
        let mut md = dma_machine(4);
        let start = 70 * LINE;
        md.bus.zram[..5].copy_from_slice(&[0x21, 0, 0x80, 0xed, 0xb0]); // LD HL,$8000; LDIR
        md.run_sub(start + 10 * 15 + 1);
        assert_eq!(md.sub.ticks, start + 4 * LINE / 8 + 45 + 5 * 15);
    }

    #[test]
    fn continuation_replaces_wait_states_until_the_last_dma_batch() {
        let mut md = dma_machine(9);
        let start = 70 * LINE;
        md.bus.zram[..3].copy_from_slice(&[0x3a, 0, 0x80]); // LD A,($8000)
        assert_eq!(md.main.ticks, start + LINE + LINE / 8);
        md.run_sub(start + LINE);
        assert_eq!(md.sub.ticks, md.main.ticks);
    }

    #[test]
    fn both_bytes_of_a_banked_load_request_the_bus_at_opcode_completion() {
        let mut md = dma_machine(4);
        let start = 70 * LINE;
        md.bus.zram[..3].copy_from_slice(&[0x2a, 0, 0x80]); // LD HL,($8000)
        md.run_sub(start + 1);
        assert_eq!(md.sub.ticks, start + 4 * LINE / 8 + 2 * 45);
    }

    #[test]
    fn bank_access_waits_for_external_dma_but_not_the_triggering_instruction() {
        let mut b = dma_machine(4).bus;
        let start = 70 * LINE;
        let end = start + 4 * LINE / 8;
        assert_eq!(z80::Bus::read(&mut b, start + 100, 0), 0);
        assert_eq!(b.wait, 0);
        assert_eq!(z80::Bus::read(&mut b, start + 100, 0x8000), 0x55);
        assert_eq!(start + 100 + b.wait, end + 45);
        b.wait = 0;
        z80::Bus::write(&mut b, end, 0x7f11, 0x90);
        assert_eq!(b.wait, 45);
    }

    #[test]
    fn instruction_stream_uses_zram_mirrors_not_the_data_bank() {
        let mut md = Genesis::new(&[0x55; 512], Region::America, false);
        md.bus.zram[..3].copy_from_slice(&[0xc3, 0x03, 0x80]); // JP $8003
        md.bus.zram[3] = 0x00; // NOP
        md.sub.step(&mut md.bus);
        md.sub.step(&mut md.bus);
        assert_eq!(md.bus.wait, 0);
        assert_eq!(md.sub.ticks, 14 * 15);
    }

    #[test]
    fn hv_reads_sample_after_refresh_without_advancing_the_raster() {
        let mut b = Genesis::new(&[0; 512], Region::America, false).bus;
        b.write16(0, 0xc00004, 0x8104);
        b.write16(0, 0xc00004, 0x8c81);
        // H40 wraps from $ff to $00 at tick 780.
        let line = 70 * LINE;
        b.video.advance(line + 770);
        b.instruction(line + 784, 112);
        assert_eq!(b.read16(line + 784, 0xc00008, 0), 0x0000);

        let next = line + LINE;
        b.video.advance(next - 10);
        b.instruction(next + 4, 112);
        assert_eq!(b.read8(next + 4, 0xc00008, 0), 1);
        assert_eq!(b.read8(next + 4, 0xc00009, 0), 0xa5);
        assert_eq!(b.video.time(), next - 10);
    }

    #[test]
    fn refresh_crossing_a_scanline_starts_dma_at_the_delayed_bus_cycle() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        let b = &mut md.bus;
        let fetch = 80 * LINE - 6;
        b.video.advance(fetch);
        for word in [0x8004, 0x8114, 0x8c81, 0x8f02, 0x9310, 0x4000] {
            b.write16(fetch, 0xc00004, word);
        }
        let dispatch = fetch + 14;
        b.instruction(dispatch, 168);
        b.write16(dispatch, 0xc00004, 0x80);
        let duration = 16 * LINE / 102;
        assert_eq!(
            b.video.resume_after(dispatch + 168),
            dispatch + 168 + duration
        );
        assert_eq!(b.video.z80_dma_wait(dispatch), (duration, false));
    }

    #[test]
    fn refresh_before_display_enable_shifts_the_first_visible_pixel() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        let b = &mut md.bus;
        for word in [
            0x8004, 0x8114, 0x8f02, 0x8230, 0x8407, 0x8c81, 0x8d3f, 0xc002, 0,
        ] {
            b.write16(0, 0xc00004, word);
        }
        b.write16(0, 0xc00000, 14);
        b.write16(0, 0xc00004, 0x4000);
        b.write16(0, 0xc00004, 0);
        for _ in 0..16 {
            b.write16(0, 0xc00000, 0x1111);
        }
        // H40: 8 ticks/dot after tick 860, with 16 dots of pipeline delay.
        let fetch = 70 * 3420 + 940;
        b.video.advance(fetch);
        b.instruction(fetch + 14, 84);
        b.write16(fetch + 14, 0xc00004, 0x8154);
        b.video.advance(FRAME);
        assert_eq!(&b.video.pixels()[26..28], &[0, 0xe800]);
    }

    #[test]
    fn z80_starts_before_a_bus_request_delayed_by_refresh() {
        let mut rom = [0; 512];
        rom[7] = 8;
        // MOVE.W #$100,$a11100; BRA.S *
        rom[8..18].copy_from_slice(&[0x33, 0xfc, 1, 0, 0, 0xa1, 0x11, 0, 0x60, 0xfe]);
        let mut md = Genesis::new(&rom, Region::America, false);
        md.bus.released = true;
        md.bus.zram[..3].copy_from_slice(&[0x32, 0x10, 0]);
        md.bus.zram[16] = 1;
        md.main.ticks += 128 * 7;
        md.sub.ticks = md.main.ticks + 3;
        md.frame([0; 4], &mut Vec::new());
        assert!(md.bus.granted());
        assert_eq!(md.bus.zram[16], 0);
    }

    #[test]
    fn z80_psg_access_waits_for_the_main_bus_before_committing() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        let mut expected = Sound::genesis();
        z80::Bus::write(&mut md.bus, 215, 0x7f11, 0x90);
        expected.write(260, 0x90);
        let mut a = vec![0; Sound::SIZE];
        let mut b = a.clone();
        retroflux_state::encode(&md.bus.sound, &mut a).unwrap();
        retroflux_state::encode(&expected, &mut b).unwrap();
        assert!(a == b);
    }

    #[test]
    fn zreset_synchronizes_fm_before_clearing_busy() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        let b = &mut md.bus;
        b.write16(0, 0xa11100, 0x100);
        b.write16(0, 0xa11200, 0x100);
        b.write8(1050, 0xa04000, 0x2b);
        b.write8(1100, 0xa04001, 128);
        assert_ne!(b.fm.read(1140, 0) & 128, 0);
        b.write16(1150, 0xa11200, 0);
        assert_eq!(b.fm.read(1160, 0), 0);
        assert_eq!(b.fm.drain().count(), 2);
    }

    #[test]
    fn granted_word_access_is_one_delayed_eight_bit_transfer() {
        let mut md = Genesis::new(&[0; 512], Region::America, false);
        let b = &mut md.bus;
        b.write16(0, 0xa11100, 0x100);
        b.write16(0, 0xa11200, 0x100);
        b.write16(0, 0xa00000, 0xabcd);
        assert_eq!(&b.zram[..2], &[0xab, 0]);
        assert_eq!(b.wait, 7);
        assert_eq!(b.read16(20, 0xa00000, 0), 0xabab);
        assert_eq!(b.wait, 14);
    }
}
