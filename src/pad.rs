//! TH multiplexing and direction-change delay, from GX input_hw/gamepad.c.
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

#[derive(Clone, Copy, Default)]
pub(crate) struct Pad {
    low: bool,
    rises: u8,
    expires: u64,
    pull_up: u64,
}

impl Pad {
    fn phase(&self, at: u64) -> u8 {
        if at >= self.expires { 0 } else { self.rises }
    }

    pub fn drive(&mut self, at: u64, value: u8, direction: u8, six: bool) {
        if direction & 0x40 == 0 {
            if self.low {
                self.pull_up = at + 172;
            }
            self.low = false;
            return;
        }
        self.pull_up = 0;
        let low = value & 0x40 == 0;
        let phase = self.phase(at);
        if six && self.low && !low && phase < 4 {
            self.rises = phase + 1;
            // GX refreshes once per scanline, resetting on the 27th refresh.
            self.expires = (at / 3420 + PATIENCE) * 3420;
        }
        self.low = low;
    }

    pub fn read(&self, at: u64, buttons: u16) -> u8 {
        let held = buttons as u8;
        let high = !self.low && at >= self.pull_up;
        let select = (held >> 2) & 0x30;
        let clear = match (self.phase(at), high) {
            (2, false) => select | 15,
            (3, true) => (held & 0x30) | ((buttons >> 8) as u8 & 15),
            (3, false) => select,
            (_, true) => held & 0x3f,
            (_, false) => select | 12 | (held & 3),
        };
        (if self.low { 0x3f } else { 0x7f }) & !clear
    }
}

/// Scanlines after which a six-button pad starts over.
const PATIENCE: u64 = 27;

impl Pad {
    /// The state as it matters after `now`, the start of a scanline.
    pub fn pack(&self, now: u64) -> [u8; 7] {
        let rises = self.phase(now);
        let lines = if rises == 0 {
            0
        } else {
            (self.expires - now).div_ceil(3420) as u16
        };
        let pull_up = self.pull_up.saturating_sub(now) as u32;
        let [a, b] = lines.to_le_bytes();
        let [c, d, e, f] = pull_up.to_le_bytes();
        [u8::from(self.low) | rises << 1, a, b, c, d, e, f]
    }

    pub fn unpack(&[flags, a, b, c, d, e, f]: &[u8; 7], now: u64) -> Option<Self> {
        // The caller has yet to check the time that a state gives.
        let after = |time: u64| {
            if time == 0 {
                Some(0)
            } else {
                now.checked_add(time)
            }
        };
        let rises = flags >> 1;
        if rises > 4 {
            return None;
        }
        Some(Self {
            low: flags & 1 != 0,
            rises,
            expires: after(u64::from(u16::from_le_bytes([a, b])) * 3420)?,
            pull_up: after(u32::from_le_bytes([c, d, e, f]).into())?,
        })
    }
}

impl State for Pad {
    const SIZE: usize = 18;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&self.low)?;
        w.write(&self.rises)?;
        w.write(&self.expires)?;
        w.write(&self.pull_up)
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let pad = Self {
            low: r.read()?,
            rises: r.read()?,
            expires: r.read()?,
            pull_up: r.read()?,
        };
        if pad.rises > 4 {
            return Err(Error::new(r.position(), Kind::Invariant("pad phase")));
        }
        Ok(pad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_six_button_pads_expose_extra_buttons_and_only_during_handshake() {
        for six in [true, false] {
            let mut pad = Pad::default();
            for i in 0..3 {
                pad.drive(i * 100, 0, 64, six);
                assert_eq!(pad.read(i * 100, 0) & 15, if six && i == 2 { 0 } else { 3 });
                pad.drive(i * 100 + 50, 64, 64, six);
            }
            assert_eq!(pad.read(251, 0x500) & 15, if six { 10 } else { 15 });
            assert_eq!(pad.read(27 * 3420, 0x500) & 15, 15);
        }
    }
    #[test]
    fn a_packed_pad_goes_on_with_its_handshake() {
        let now = 262 * 3420;
        let mut pad = Pad::default();
        for i in 0..3 {
            pad.drive(now - 300 + i * 20, 0, 64, true);
            pad.drive(now - 290 + i * 20, 64, 64, true);
        }
        pad.drive(now - 9, 0, 64, true);
        pad.drive(now - 8, 0, 0, true);
        let copy = Pad::unpack(&pad.pack(now), now).unwrap();
        for at in [0, 163, 164, 25 * 3420, 26 * 3420, 40 * 3420] {
            assert_eq!(copy.read(now + at, 0x500), pad.read(now + at, 0x500));
        }
        assert_eq!(copy.pack(now), pad.pack(now));
        assert!(Pad::unpack(&[10, 0, 0, 0, 0, 0, 0], now).is_none());
    }
    #[test]
    fn floating_th_has_a_delayed_internal_rising_edge() {
        let mut pad = Pad::default();
        pad.drive(10, 0, 64, false);
        pad.drive(30, 0, 0, false);
        assert_eq!(pad.read(201, 0), 0x73);
        assert_eq!(pad.read(202, 0), 0x7f);
    }
}
