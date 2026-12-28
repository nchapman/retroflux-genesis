//! Fixed-size snapshots, including the already emitted part of a frame.

use super::{SCREEN, VRAM, Vdp};
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

impl State for Vdp {
    const SIZE: usize = 28 + VRAM + 32 * 2 + 21 + 2 * (8 * 3 + 1) + 256 + 2 * SCREEN;

    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&self.model)?;
        w.write(&self.now)?;
        w.write(&self.height)?;
        w.write(&self.reg)?;
        w.write(&self.addr)?;
        w.write(&self.code)?;
        w.write(&self.pending)?;
        w.write(&self.buffer)?;
        w.write(&self.low)?;
        w.bytes(&*self.vram)?;
        w.write(&self.palette)?;
        w.write(&self.status)?;
        w.write(&self.hint)?;
        w.write(&self.hint_at)?;
        w.write(&self.delayed_hint)?;
        w.write(&self.hint_irq)?;
        w.write(&self.remaining)?;
        w.write(&self.vscroll)?;
        w.write(&self.hscroll)?;
        w.write(&self.crossed_line)?;
        w.write(&self.crossed_hint)?;
        w.write(&self.previous_vscroll)?;
        w.write(&self.overflow)?;
        w.write(&self.collision)?;
        w.write(&self.sprites)?;
        w.write(&self.counts)?;
        w.bytes(&self.row)?;
        for pixel in &self.screen[..SCREEN] {
            w.write(pixel)?;
        }
        Ok(())
    }

    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let mut vdp = Self::new(r.read()?);
        let now: u64 = r.read()?;
        // Leaves room to run on. The console checks the exact time.
        if now > u64::MAX / 2 + u64::from(u32::MAX) {
            return Err(Error::new(
                r.position(),
                Kind::Invariant("impossible Mode 4 VDP time"),
            ));
        }
        vdp.set_time(now);
        vdp.height = r.read()?;
        vdp.reg = r.read()?;
        vdp.addr = r.read()?;
        vdp.code = r.read()?;
        vdp.pending = r.read()?;
        vdp.buffer = r.read()?;
        vdp.low = r.read()?;
        r.bytes_into(&mut *vdp.vram)?;
        vdp.palette = r.read()?;
        vdp.status = r.read()?;
        vdp.hint = r.read()?;
        vdp.hint_at = r.read()?;
        vdp.delayed_hint = r.read()?;
        vdp.hint_irq = r.read()?;
        vdp.remaining = r.read()?;
        vdp.vscroll = r.read()?;
        vdp.hscroll = r.read()?;
        vdp.crossed_line = r.read()?;
        vdp.crossed_hint = r.read()?;
        vdp.previous_vscroll = r.read()?;
        vdp.overflow = r.read()?;
        vdp.collision = r.read()?;
        vdp.sprites = r.read()?;
        vdp.counts = r.read()?;
        if !(vdp.height == 192
            || (vdp.model.handheld() || vdp.model.tall()) && matches!(vdp.height, 224 | 240))
            || vdp.addr >= 0x4000
            || vdp.code > 3
            || vdp.counts.iter().any(|&count| count > 8)
            || vdp.hint_at > vdp.now
        {
            return Err(Error::new(
                r.position(),
                Kind::Invariant("invalid Mode 4 VDP state"),
            ));
        }
        r.bytes_into(&mut vdp.row)?;
        for pixel in &mut vdp.screen[..SCREEN] {
            *pixel = r.read()?;
        }
        Ok(vdp)
    }
}
