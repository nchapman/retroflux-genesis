//! Genesis motherboard. Port of GX genesis.c, mem68k.c, memz80.c, io_ctrl.c
//! and system_frame_gen (see NOTICE-Genesis-Plus-GX.md).
use crate::{
    FRAME, POWER_ON,
    cartridge::Linear,
    m68k::{self, M68k},
    mode5::Vdp,
    pad::Pad,
    sound::Sound,
    ym2612::Ym2612,
    z80::{self, Z80},
};
use retroflux_state::{Reader, State, Writer};

pub(crate) struct Genesis {
    main: M68k,
    sub: Z80,
    pub bus: Bus,
    deadline: u64,
}

pub(crate) struct Bus {
    pub board: Linear,
    pub ram: Box<[u8]>,
    pub video: Vdp,
    zram: Box<[u8]>,
    bank: u32,
    request: bool,
    released: bool,
    restart: bool,
    zirq: bool,
    wait: u64,
    dispatch: u64,
    duration: u64,
    sound: Sound,
    fm: Ym2612,
    io: [u8; 16],
    pads: [Pad; 2],
    input: [u16; 2],
    six: bool,
}

const IO: [u8; 16] = [0xa0, 0, 0, 0, 0, 0, 0, 0xff, 0, 0, 0xff, 0, 0, 0xfb, 0, 0];

impl Genesis {
    pub fn new(rom: &[u8], six: bool) -> Self {
        let mut bus = Bus {
            board: Linear::new(rom),
            ram: vec![0; 65536].into_boxed_slice(),
            video: Vdp::default(),
            zram: vec![0; 8192].into_boxed_slice(),
            bank: 0,
            request: false,
            released: false,
            restart: false,
            zirq: false,
            wait: 0,
            dispatch: 0,
            duration: 0,
            sound: Sound::genesis(),
            fm: Ym2612::default(),
            io: IO,
            pads: [Pad::default(); 2],
            input: [0; 2],
            six,
        };
        let mut main = M68k::default();
        main.ticks = POWER_ON;
        main.reset(&mut bus);
        Self {
            main,
            sub: Z80::default(),
            bus,
            deadline: 0,
        }
    }

    pub fn reset(&mut self) {
        let b = &mut self.bus;
        b.io = IO;
        b.pads = [Pad::default(); 2];
        b.request = false;
        b.released = false;
        b.fm.reset(self.deadline);
        b.bank = 0;
        self.main.reset(b);
    }

    pub fn frame(&mut self, input: [u16; 2], audio: &mut Vec<[i16; 2]>) {
        self.deadline += FRAME;
        let b = &mut self.bus;
        b.input = input;
        loop {
            // A coincident bus grant wins over the next Z80 instruction.
            let run_z = b.running()
                && self.sub.ticks < self.main.dispatch_time()
                && self.sub.ticks < self.deadline;
            let now = if run_z {
                self.sub.ticks
            } else {
                self.main.ticks
            };
            if now >= self.deadline {
                break;
            }
            b.video.advance(now.min(self.main.ticks));
            if run_z {
                let delay = if b.video.width() == 320 { 788 } else { 770 };
                b.zirq = now >= FRAME && (delay..3420).contains(&(now % FRAME));
                self.sub.step(b);
                self.sub.ticks += std::mem::take(&mut b.wait);
            } else {
                let was_running = b.running();
                self.main.step(b);
                if std::mem::take(&mut b.restart) {
                    self.sub.reset();
                }
                if !was_running && b.running() {
                    self.sub.ticks = b.dispatch.div_ceil(15) * 15;
                }
                self.main.ticks +=
                    b.video.stall_after(self.main.ticks) + std::mem::take(&mut b.wait);
                b.duration = 0;
            }
        }
        b.video.advance(self.deadline);
        for (at, sample) in b.fm.finish_frame(self.deadline) {
            b.sound.fm(at, sample);
        }
        b.sound.end_frame(self.deadline, audio);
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
        + 2 * Pad::SIZE;
    pub fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        let b = &self.bus;
        w.write(&self.main)?;
        w.write(&self.sub)?;
        w.write(&b.video)?;
        w.write(&b.sound)?;
        w.write(&b.fm)?;
        w.write(&self.deadline)?;
        w.bytes(&b.ram)?;
        w.bytes(&b.zram)?;
        w.write(&b.bank)?;
        w.write(&b.request)?;
        w.write(&b.released)?;
        w.write(&b.board.control)?;
        w.bytes(&b.io)?;
        w.write(&b.pads)
    }
    pub fn restore(&mut self, r: &mut Reader<'_>) -> Result<(), retroflux_sdk::CoreError> {
        let main: M68k = r.read()?;
        let sub: Z80 = r.read()?;
        let video: Vdp = r.read()?;
        let sound: Sound = r.read()?;
        let fm: Ym2612 = r.read()?;
        let deadline: u64 = r.read()?;
        let ram = r.bytes(65536)?;
        let zram = r.bytes(8192)?;
        let bank: u32 = r.read()?;
        let request: bool = r.read()?;
        let released: bool = r.read()?;
        let control = r.read()?;
        let io = r.read()?;
        let pads = r.read()?;
        if !deadline.is_multiple_of(FRAME)
            || deadline > u64::MAX / 2
            || video.time() != deadline
            || !sound.at_boundary(deadline, false)
            || !fm.at_boundary(deadline)
            || !(deadline..=deadline + 32 * FRAME).contains(&main.ticks)
            || bank & !0xff8000 != 0
            || (released && !request && !(deadline..=deadline + FRAME).contains(&sub.ticks))
        {
            return Err("inconsistent Genesis state".into());
        }
        self.main = main;
        self.sub = sub;
        self.deadline = deadline;
        let b = &mut self.bus;
        b.video = video;
        b.sound = sound;
        b.fm = fm;
        b.ram.copy_from_slice(ram);
        b.zram.copy_from_slice(zram);
        b.bank = bank;
        b.request = request;
        b.released = released;
        b.board.control = control;
        b.io = io;
        b.pads = pads;
        Ok(())
    }
}

impl Bus {
    fn running(&self) -> bool {
        self.released && !self.request
    }
    fn granted(&self) -> bool {
        self.released && self.request
    }
    fn io_read(&self, at: u64, i: usize) -> u8 {
        if !(1..=3).contains(&i) {
            return self.io[i];
        }
        let mask = self.io[i + 3] | 128;
        let lines = if i == 3 {
            0x7f
        } else {
            self.pads[i - 1].read(at, self.input[i - 1])
        };
        (self.io[i] & mask) | (lines & !mask)
    }
    fn io_write(&mut self, at: u64, i: usize, value: u8) {
        self.io[i] = match i {
            1..=7 | 10 | 13 => value,
            9 | 12 | 15 => value & 0xf8,
            _ => return,
        };
        if matches!(i, 1 | 2 | 4 | 5) {
            let p = (i - 1) % 3;
            self.pads[p].drive(at, self.io[p + 1], self.io[p + 4], self.six);
        }
    }
    fn physical(&self, a: u32) -> u8 {
        match a {
            0..=0x7fffff => self.board.read(a),
            0xe00000..=0xffffff => self.ram[a as u16 as usize],
            _ => 0xff,
        }
    }
    fn data_word(&self, a: u32) -> u16 {
        u16::from_be_bytes([self.physical(a), self.physical(a + 1)])
    }
    fn vdp_read(&mut self, a: u32) -> u16 {
        match a & 0x1c {
            0 => self.video.read_data(),
            4 if self.duration != 0 => self
                .video
                .read_status_after(self.duration + self.dispatch.saturating_sub(self.video.time())),
            4 => self.video.read_status(),
            8 | 12 => self.video.hv(),
            _ => 0xffff,
        }
    }
    fn vdp_write(&mut self, at: u64, a: u32, value: u16) {
        // FIFO, DMA and display changes see the post-refresh bus time.
        // GX leaves scanline transitions to the outer scheduler.
        if at / 3420 == self.video.time() / 3420 {
            self.video.advance(at);
        }
        match a & 0x1c {
            0 => self.video.write_data(value),
            4 => {
                self.video.write_control(value);
                while let Some(addr) = self.video.dma_address() {
                    self.video.dma_word(self.data_word(addr));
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
    fn local_write(&mut self, at: u64, a: u16, v: u8) {
        match a {
            0..=0x3fff => self.zram[usize::from(a & 8191)] = v,
            0x4000..=0x5fff => self.fm.write(at, a as u8 & 3, v),
            0x6000..=0x60ff => self.bank = ((self.bank >> 1) | (u32::from(v & 1) << 23)) & 0xff8000,
            _ => (),
        }
    }
}

impl m68k::Bus for Bus {
    fn instruction(&mut self, at: u64, duration: u64) {
        self.dispatch = at;
        self.duration = duration;
    }
    fn irq(&self) -> u8 {
        self.video.irq()
    }
    fn acknowledge(&mut self, level: u8) {
        self.video.acknowledge(level);
    }
    fn read8(&mut self, at: u64, addr: u32) -> u8 {
        let a = addr & 0xffffff;
        match a {
            0xa00000..=0xa0ffff if self.granted() => {
                self.wait += 7;
                self.local_read(at + self.wait, a as u16 & 0x7fff)
            }
            0xa10000..=0xa1001f => self.io_read(at, (a as usize >> 1) & 15),
            0xa11100..=0xa111ff if a & 1 == 0 => u8::from(!self.granted()),
            0xc00000..=0xdfffff if a & 0xe0 == 0 => self.vdp_read(a).to_be_bytes()[a as usize & 1],
            _ => self.physical(a),
        }
    }
    fn read16(&mut self, at: u64, addr: u32) -> u16 {
        let a = addr & 0xffffff;
        match a {
            0xa00000..=0xa1001f => u16::from(self.read8(at, a)) * 0x101,
            0xa11100..=0xa111ff => u16::from(!self.granted()) << 8,
            0xc00000..=0xdfffff if a & 0xe0 == 0 => self.vdp_read(a),
            _ => self.data_word(a),
        }
    }
    fn write8(&mut self, at: u64, addr: u32, v: u8) {
        let a = addr & 0xffffff;
        match a {
            0..=0x7fffff => self.board.write(a, v),
            0xa00000..=0xa0ffff if self.granted() => {
                self.wait += 7;
                self.local_write(at + self.wait, a as u16 & 0x7fff, v)
            }
            0xa10000..=0xa1001f if a & 1 != 0 => self.io_write(at, (a as usize >> 1) & 15, v),
            0xa11100..=0xa111ff if a & 1 == 0 => self.request = v & 1 != 0,
            0xa11200..=0xa112ff if a & 1 == 0 => {
                let released = v & 1 != 0;
                if !released || !self.released {
                    self.fm.reset(at);
                }
                self.restart |= released && !self.released;
                self.released = released;
            }
            0xa130f1 => self.board.control = v,
            0xc00000..=0xdfffff if a & 0xe0 == 0 && (a & 16 == 0 || a & 1 != 0) => {
                self.vdp_write(at, a, u16::from(v) * 0x101)
            }
            0xe00000.. => self.ram[a as u16 as usize] = v,
            _ => (),
        }
    }
    fn write16(&mut self, at: u64, addr: u32, v: u16) {
        let a = addr & 0xffffff;
        match a {
            0xa00000..=0xa0ffff | 0xa11100..=0xa112ff => self.write8(at, a, (v >> 8) as u8),
            0xc00000..=0xdfffff if a & 0xe0 == 0 => self.vdp_write(at, a, v),
            _ => {
                self.write8(at, a, (v >> 8) as u8);
                self.write8(at, a + 1, v as u8);
            }
        }
    }
}

impl z80::Bus for Bus {
    fn irq(&self) -> bool {
        self.zirq
    }
    fn input(&mut self, _at: u64, _port: u16) -> u8 {
        0xff
    }
    fn output(&mut self, _at: u64, _port: u16, _value: u8) {}
    fn read(&mut self, at: u64, a: u16) -> u8 {
        if a < 0x7f00 {
            return self.local_read(at, a);
        }
        self.wait += 45;
        let addr = if a < 0x8000 {
            0xc00000 | u32::from(a & 31)
        } else {
            self.bank | u32::from(a & 0x7fff)
        };
        m68k::Bus::read8(self, at + self.wait, addr)
    }
    fn write(&mut self, at: u64, a: u16, v: u8) {
        if a < 0x7f00 {
            self.local_write(at, a, v);
            return;
        }
        self.wait += 45;
        let addr = if a < 0x8000 {
            0xc00000 | u32::from(a & 31)
        } else {
            self.bank | u32::from(a & 0x7fff)
        };
        m68k::Bus::write8(self, at + self.wait, addr, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::m68k::Bus as _;

    #[test]
    fn refresh_before_display_enable_shifts_the_first_visible_pixel() {
        let mut md = Genesis::new(&[0; 512], false);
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
        let mut md = Genesis::new(&rom, false);
        md.bus.released = true;
        md.bus.zram[..3].copy_from_slice(&[0x32, 0x10, 0]);
        md.bus.zram[16] = 1;
        md.main.ticks += 128 * 7;
        md.sub.ticks = md.main.ticks + 3;
        md.frame([0; 2], &mut Vec::new());
        assert!(md.bus.granted());
        assert_eq!(md.bus.zram[16], 0);
    }

    #[test]
    fn z80_psg_access_waits_for_the_main_bus_before_committing() {
        let mut md = Genesis::new(&[0; 512], false);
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
        let mut md = Genesis::new(&[0; 512], false);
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
        let mut md = Genesis::new(&[0; 512], false);
        let b = &mut md.bus;
        b.write16(0, 0xa11100, 0x100);
        b.write16(0, 0xa11200, 0x100);
        b.write16(0, 0xa00000, 0xabcd);
        assert_eq!(&b.zram[..2], &[0xab, 0]);
        assert_eq!(b.wait, 7);
        assert_eq!(b.read16(20, 0xa00000), 0xabab);
        assert_eq!(b.wait, 14);
    }
}
