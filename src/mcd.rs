//! Sega CD (Mega CD) expansion, from GX 51348f6 core/cd_hw and the CD parts
//! of core/mem68k.c. Copyright (C) 2012–2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
//!
//! The unit has its own 68000 and clock. Like the console's, that clock never
//! restarts: a scanline is a whole number of cycles on both sides, so times
//! convert exactly as they do in GX, which restarts both every frame.
mod cartridge;
mod cdc;
mod cdd;
mod console;
mod drive;
mod gate;
mod gfx;
mod memory;
mod model;
mod pcm;
mod sub;
pub(crate) use sub::{Shared, meets_main};
#[cfg(test)]
mod tests;

use crate::{
    disc::{Disc, Shelf},
    m68k::{Bus as _, SubM68k},
    region::Region,
    sound::{CD_FACTOR, PCM_FACTOR, Stream},
    timing::Timing,
};
use cdc::Cdc;
use cdd::{Cdd, NO_DISC};
use gate::Gate;
use gfx::Gfx;
use model::Model;
use pcm::Pcm;
use retroflux_sdk::CoreError;
use retroflux_state::{Reader, State, Writer};

pub(crate) use cartridge::format_save;
pub(crate) use console::Access;

/// The BIOS that a region's unit has.
pub(crate) const fn bios_name(region: Region) -> &'static str {
    match region {
        Region::Japan | Region::JapanPal => "bios_CD_J.bin",
        Region::America => "bios_CD_U.bin",
        Region::Europe => "bios_CD_E.bin",
    }
}

pub(crate) const BIOS_BYTES: usize = 0x20000;

/// Whether a cartridge is a copy of a unit's BIOS.
pub(crate) fn is_bios(rom: &[u8]) -> bool {
    rom.len() <= 0x800000 && rom[0x180..].starts_with(b"BR")
}

/// Whether a cartridge uses a unit below it.
pub(crate) fn wanted_by(rom: &[u8]) -> bool {
    // Some games list every device there is, down to the unreleased floppy
    // drive, and use none of them.
    let devices = &rom[0x190..0x19e];
    let listed = devices.contains(&b'C') && !devices.contains(&b'F');
    listed || rom[0x120..0x150].windows(4).any(|name| name == b"FLUX")
}

/// The largest cartridge that can have a unit below it.
pub(crate) const LARGEST_PARTNER: usize = 0x800000;

/// The part of a BIOS cartridge that a unit would have.
pub(crate) fn cartridge_bios(rom: &[u8]) -> Vec<u8> {
    let mut bios = rom[..rom.len().min(BIOS_BYTES)].to_vec();
    bios.resize(BIOS_BYTES, 0xff);
    bios
}

const PRG_BYTES: usize = 0x80000;
const WORD_BYTES: usize = 0x40000;

pub(crate) struct Mcd {
    cpu: SubM68k,
    /// Where the unit is for the main CPU: above a cartridge that it starts
    /// from, or below its own.
    base: u32,
    pub io: Io,
    /// The discs that can go in the drive.
    pub shelf: Shelf,
    /// The sub CPU has started an instruction and is away from here, so the
    /// main CPU's accesses can't run it.
    lent: bool,
    /// The main CPU has reset it during that instruction.
    was_reset: bool,
    /// How far a parked CPU's timeslices have reached.
    owed: u64,
}

/// Everything on the sub CPU's bus.
pub(crate) struct Io {
    timing: Timing,
    model: Model,
    gate: Gate,
    cdc: Cdc,
    cdd: Cdd,
    gfx: Gfx,
    pcm: Pcm,
    prg: Box<[u8; PRG_BYTES]>,
    /// Laid out as one bank. The two half-size banks are its alternate words.
    word: Box<[u8; WORD_BYTES]>,
    bios: Box<[u8]>,
    /// Internal backup RAM, then the backup cartridge.
    pub save: Box<[u8]>,
    /// The host's copy of `save` is out of date.
    unsaved: bool,
    pub disc: Disc,
    /// Duration of the sub CPU's current instruction, and the end of its
    /// timeslice.
    duration: u64,
    until: u64,
    /// Until when passes of a waiting loop can be skipped.
    horizon: u64,
    /// Until when the sub CPU's reads since `watched` give the same results,
    /// if nothing disturbs them.
    steady: u64,
    watched: (u64, gate::Poll),
    /// Whether it has read a register that a CPU can sleep on since then.
    polled: bool,
    /// The program RAM it has written since then, and what that held.
    written: sub::Written,
    #[cfg(test)]
    parking: tests::Parking,
    /// When the sub CPU released the main CPU from polling.
    woken: Option<u64>,
    /// When a finished transfer or drawing released the sub CPU from polling.
    resume: Option<u64>,
}

/// A validated snapshot that has yet to replace the running machine.
pub(crate) struct Snapshot<'a> {
    cpu: SubM68k,
    gate: Gate,
    cdc: Cdc,
    cdd: Cdd,
    gfx: Gfx,
    pcm: Pcm,
    prg: &'a [u8],
    word: &'a [u8],
    hint: [u8; 2],
    /// The disc to put in, if it isn't the one in the drive.
    disc: Option<Disc>,
}

/// The level 4 vector that the main CPU sees, which it can also replace.
const HINT: usize = 0x72;

impl Mcd {
    pub fn new(bios: &[u8], disc: Disc, timing: Timing) -> Self {
        let model = Model::of(bios);
        let mut bios: Box<[u8]> = bios.into();
        bios[HINT - 2..HINT + 2].fill(0xff);
        let mut save = vec![0; cartridge::SAVE_BYTES].into_boxed_slice();
        format_save(&mut save);
        let mut mcd = Self {
            cpu: SubM68k::default(),
            io: Io {
                timing,
                model,
                gate: Gate::default(),
                cdc: Cdc::default(),
                cdd: Cdd::default(),
                gfx: Gfx::default(),
                pcm: Pcm::default(),
                prg: crate::boxed(),
                word: crate::boxed(),
                bios,
                save,
                unsaved: true,
                disc,
                duration: 0,
                until: 0,
                horizon: 0,
                steady: 0,
                watched: Default::default(),
                polled: false,
                written: Default::default(),
                #[cfg(test)]
                parking: Default::default(),
                woken: None,
                resume: None,
            },
            shelf: Shelf::default(),
            base: 0,
            lent: false,
            was_reset: false,
            owed: 0,
        };
        mcd.cpu.reset(&mut mcd.io);
        // The devices start once the reset exception is over.
        mcd.io.power_on(mcd.cpu.ticks);
        mcd
    }

    /// A unit below a console that starts from a cartridge. It has no room
    /// for a backup cartridge.
    pub fn beside_cartridge(bios: &[u8], disc: Disc, timing: Timing) -> Self {
        let mut mcd = Self::new(bios, disc, timing);
        mcd.base = 0x400000;
        mcd.io.save = mcd.io.save[..cartridge::INTERNAL].into();
        mcd
    }

    pub fn tray_open(&self) -> bool {
        self.io.cdd.tray_open()
    }

    /// The number of the disc in the drive, from one.
    pub fn inserted_disc(&self) -> Option<u8> {
        (!self.io.disc.is_none()).then_some(self.io.cdd.disc + 1)
    }

    pub fn open_tray(&mut self) {
        self.disturb();
        self.io.open_tray();
    }

    /// Put in a disc, by its number from one, and close the tray.
    pub fn insert(&mut self, number: Option<u8>) -> Result<(), CoreError> {
        let index = number.map_or(NO_DISC, |number| number - 1);
        let disc = self.open_disc(index)?;
        self.disturb();
        self.io.insert(index, disc);
        Ok(())
    }

    fn open_disc(&self, index: u8) -> Result<Disc, CoreError> {
        match index {
            NO_DISC => Ok(Disc::none()),
            index => self.shelf.open(index.into()),
        }
    }

    pub fn base(&self) -> u32 {
        self.base
    }

    /// The unit's own address for its BIOS and RAM, if one is at the main
    /// CPU's address.
    pub fn memory(&self, a: u32) -> Option<u32> {
        let own = a.wrapping_sub(self.base);
        (own < 0x400000).then_some(own)
    }

    /// Where the main CPU has word RAM.
    pub fn word_window(&self) -> std::ops::Range<u32> {
        self.base + 0x200000..self.base + 0x400000
    }

    pub fn begin_frame(&mut self, main: u64) {
        self.io.gate.main_poll.until = main;
        self.io.gate.sub_poll.until = self.io.timing.to_cd(main);
    }

    /// The end of the scanline that starts now.
    pub fn line_end(&self) -> u64 {
        self.io.gate.clock + self.io.timing.cd_line()
    }

    /// Where both CPUs next have to stop, no later than `end` in main ticks
    /// and `last` in the unit's: the main CPU's time, then the sub CPU's.
    pub fn next_stop(&self, end: u64, last: u64) -> (u64, u64) {
        let gate = &self.io.gate;
        let timer = gate.clock + gate.timer;
        if gate.timer > 0 && timer < last {
            (self.io.timing.main_time(timer), timer)
        } else {
            (end, last)
        }
    }

    /// Advance the drive and the timer once both CPUs have run.
    pub fn advance(&mut self, until: u64) {
        let ran = until - self.io.gate.clock;
        let timer = self.io.gate.timer;
        // A loop that unmasks interrupts notices when the timer raises one.
        if self.io.cdd.due(ran) || (1..=ran).contains(&timer) {
            self.disturb();
        }
        let now = self.cpu.ticks;
        self.io.advance(until, now);
    }

    /// Transfers and drawing progress a scanline at a time.
    pub fn end_line(&mut self) {
        if self.io.cdc.transferring() || self.io.drawing() {
            self.disturb();
        }
        let now = self.io.gate.clock;
        self.io.dma_update(now);
        self.io.gfx_update(now);
        self.resume();
    }

    /// GX ends a scanline as soon as both CPUs pass it, even if the unit's own
    /// clock stopped just short for a timer. Its next frame starts from that
    /// clock, so the time is lost.
    pub fn end_frame(&mut self) {
        self.disturb();
        let frame = self.io.timing.cd_frame();
        let clock = &mut self.io.gate.clock;
        let lost = clock.next_multiple_of(frame) - *clock;
        if lost > 0 {
            *clock += lost;
            self.io.gate.stopwatch += lost;
            self.cpu.ticks += lost;
            self.io.gfx.at += lost;
            self.io.cdc.delay(lost);
        }
    }

    /// Whether the sub CPU has reached one of `next_stop`'s times.
    pub fn caught_up_to(&mut self, sub_end: u64) -> bool {
        if self.cpu.parked() {
            if self.owed >= sub_end {
                return true;
            }
            // Its last instruction can still have gone that far.
            self.settle();
        }
        self.cpu.ticks >= sub_end
    }

    /// Run a parked CPU up to where its timeslices have reached.
    fn settle(&mut self) {
        if self.cpu.parked() {
            self.cpu.unpark(&mut self.io, self.owed);
            self.io.steady = 0;
            while self.cpu.ticks < self.owed {
                self.step(self.owed);
            }
        }
    }

    /// Something that the sub CPU can notice is about to change.
    fn disturb(&mut self) {
        self.settle();
        self.io.steady = 0;
    }

    fn resume(&mut self) {
        if let Some(at) = self.io.resume.take() {
            self.cpu.ticks = self.cpu.ticks.max(at);
        }
    }

    /// Whether the sub CPU is held, stopped or waiting for a register.
    fn idle(&self) -> bool {
        self.io.gate.idle != 0 || self.cpu.idle()
    }

    /// Begin a timeslice: take a pending interrupt, or sleep through it.
    fn wake(&mut self, target: u64) {
        self.io.until = target;
        let level = self.io.irq();
        if self.cpu.accepts(level) {
            self.io.gate.idle &= gate::HALT | gate::WAIT;
            if self.io.gate.idle == 0 {
                self.cpu.poll(&mut self.io);
            } else {
                self.cpu.wake();
            }
        }
        if self.idle() {
            self.io.steady = 0;
            self.cpu.ticks = target;
        }
    }

    fn step(&mut self, target: u64) {
        self.io.until = target;
        self.cpu.step(&mut self.io);
        self.after_step(target);
    }

    fn after_step(&mut self, target: u64) {
        if self.idle() {
            self.io.steady = 0;
        }
        let idle = self.io.gate.idle;
        if idle & gate::WAIT != 0 {
            self.cpu.ticks = target;
        } else if idle != 0 {
            self.cpu.ticks = target + self.io.duration;
        } else if self.cpu.idle() {
            self.cpu.ticks = self.cpu.ticks.max(target);
        }
    }

    /// Run the sub CPU up to `target`, or until it releases the main CPU.
    /// Returns when it did so, in main ticks.
    pub fn run(&mut self, target: u64) -> Option<u64> {
        if self.io.irq() != 0 {
            self.disturb();
        }
        if self.cpu.parked() {
            self.owed = self.owed.max(target);
        } else if self.cpu.ticks < target {
            self.wake(target);
            self.io.horizon = target;
            while self.cpu.ticks < target && self.io.woken.is_none() {
                self.step(target);
                if self.cpu.parked() {
                    #[cfg(test)]
                    {
                        self.io.parking.times += 1;
                    }
                    self.owed = target;
                    break;
                }
            }
        }
        self.released()
    }

    /// Lend out the CPU for its next instruction before `target`, during which
    /// the main CPU can run.
    pub fn begin_step(&mut self, target: u64) -> Option<SubM68k> {
        self.disturb();
        self.io.horizon = 0;
        if self.cpu.ticks >= target {
            return None;
        }
        if self.idle() {
            self.cpu.ticks = target;
            return None;
        }
        self.io.until = target;
        self.lent = true;
        self.was_reset = false;
        let cpu = std::mem::take(&mut self.cpu);
        // A reset starts from the time in here.
        self.cpu.ticks = cpu.ticks;
        Some(cpu)
    }

    pub fn end_step(&mut self, cpu: SubM68k, target: u64) {
        self.lent = false;
        // The main CPU may have reset this one in the meantime.
        if !self.was_reset {
            self.cpu = cpu;
        }
        self.after_step(target);
    }

    /// When the sub CPU released the main CPU, if it did.
    pub fn released(&mut self) -> Option<u64> {
        let at = self.io.woken.take()?;
        Some(self.io.timing.main_time(at))
    }

    /// A time on the sub CPU's clock in main ticks.
    pub fn main_time(&self, at: u64) -> u64 {
        self.io.timing.main_time(at)
    }

    /// Let the sub CPU catch up with an access by the main CPU.
    fn sync(&mut self, at: u64) {
        if !self.idle() && !self.lent {
            // The main CPU is running, so there is nothing to release.
            let _ = self.run(self.io.timing.to_cd(at));
        }
    }

    pub const SIZE: usize = SubM68k::SIZE
        + Gate::SIZE
        + Cdc::SIZE
        + Cdd::SIZE
        + Gfx::SIZE
        + Pcm::SIZE
        + PRG_BYTES
        + WORD_BYTES
        + 2;

    pub fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.cpu)?;
        w.write(&self.io.gate)?;
        w.write(&self.io.cdc)?;
        w.write(&self.io.cdd)?;
        w.write(&self.io.gfx)?;
        w.write(&self.io.pcm)?;
        w.bytes(&self.io.prg[..])?;
        w.bytes(&self.io.word[..])?;
        w.bytes(&self.io.bios[HINT..HINT + 2])
    }

    pub fn decode<'a>(&self, r: &mut Reader<'a>, deadline: u64) -> Result<Snapshot<'a>, CoreError> {
        let mut snapshot = Snapshot {
            cpu: r.read()?,
            gate: r.read()?,
            cdc: r.read()?,
            cdd: r.read()?,
            gfx: r.read()?,
            pcm: r.read()?,
            prg: r.bytes(PRG_BYTES)?,
            word: r.bytes(WORD_BYTES)?,
            hint: r.read()?,
            disc: None,
        };
        let index = snapshot.cdd.disc;
        if index != self.io.cdd.disc {
            snapshot.disc = Some(self.open_disc(index)?);
        }
        // Leave room to convert between the clocks.
        if deadline > u64::MAX / 8192 {
            return Err("inconsistent Sega CD state".into());
        }
        let now = self.io.timing.to_cd(deadline);
        let frame = self.io.timing.cd_frame();
        // A device can finish work a little ahead of the CPUs.
        let ahead = now + 16 * frame;
        let clocks = [
            snapshot.gate.stopwatch,
            snapshot.cdc.moved,
            snapshot.cdc.decoded,
            snapshot.gfx.at,
        ];
        if snapshot.gate.clock != now
            || snapshot.gate.timer > 256 * gate::TICK + frame
            || clocks.iter().any(|&clock| clock > ahead)
            || !(now..=now + frame).contains(&snapshot.cpu.ticks)
            || !snapshot.pcm.at_boundary(now)
            || !snapshot
                .cdd
                .fits(snapshot.disc.as_ref().unwrap_or(&self.io.disc))
        {
            return Err("inconsistent Sega CD state".into());
        }
        Ok(snapshot)
    }

    pub fn commit(&mut self, snapshot: Snapshot<'_>) {
        self.cpu = snapshot.cpu;
        let io = &mut self.io;
        io.steady = 0;
        io.gate = snapshot.gate;
        io.cdc = snapshot.cdc;
        io.cdd = snapshot.cdd;
        if let Some(disc) = snapshot.disc {
            io.disc = disc;
        }
        io.gfx = snapshot.gfx;
        io.pcm = snapshot.pcm;
        io.prg.copy_from_slice(snapshot.prg);
        io.word.copy_from_slice(snapshot.word);
        io.bios[HINT..HINT + 2].copy_from_slice(&snapshot.hint);
    }
}

impl Io {
    fn power_on(&mut self, now: u64) {
        self.gate = Gate::default();
        self.gate.idle = gate::HALT;
        self.gate.set(0, 0x0002);
        self.gate.set(2, 0x0001);
        self.reset_devices(now);
    }

    /// GX scd_reset, for the parts that the sub CPU can also reset.
    fn reset_devices(&mut self, now: u64) {
        let gate = &mut self.gate;
        gate.set(0x08, 0xffff);
        gate.set(0x0a, 0xffff);
        gate.set(0x36, 0x0100);
        gate.set(0x40, 0x000f);
        for command in (0x42..=0x4a).step_by(2) {
            gate.set(command, 0xffff);
        }
        gate.set8(0x07, 1);
        gate.timer = 0;
        gate.stopwatch = now;
        gate.pending = 0;
        gate.main_poll = Default::default();
        gate.sub_poll = Default::default();
        self.cdd.reset(self.gate.clock, now, &self.disc);
        self.cdc_reset();
        self.gfx.at = now;
        let frame = self.timing.cd_frame();
        self.pcm.reset(self.gate.clock / frame * frame);
    }

    fn advance(&mut self, until: u64, now: u64) {
        let ran = until - self.gate.clock;
        self.gate.clock = until;
        if self.cdd.tick(ran) {
            self.cdd_update(now);
            if self.gate.get8(0x37) & 4 != 0 {
                self.gate.pending |= 1 << 4;
            }
        }
        let gate = &mut self.gate;
        if gate.timer > 0 {
            if gate.timer > ran {
                gate.timer -= ran;
            } else {
                // One set during these cycles can already be over, which
                // counts towards the next.
                let over = ran - gate.timer;
                let reload = (u64::from(gate.get8(0x31)) + 1) * gate::TICK;
                gate.timer = reload.saturating_sub(over);
                if gate.get8(0x33) & 8 != 0 {
                    gate.pending |= 1 << 3;
                }
            }
        }
    }

    /// Render the frame's samples from both of the unit's sources.
    pub fn end_frame(
        &mut self,
        samples: usize,
    ) -> (&mut Stream<PCM_FACTOR>, &mut Stream<CD_FACTOR>) {
        self.pcm.finish(self.gate.clock, samples);
        self.cdd_render(samples);
        (&mut self.pcm.stream, &mut self.cdd.stream)
    }
}
