//! The drawing tablet built into the Terebi Oekaki cartridge, from Genesis Plus
//! GX 51348f6 core/input_hw/terebi_oekaki.c.
//! Copyright (C) 2007-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use std::cell::Cell;

/// Tells the program that an axis isn't measured yet.
const BUSY: u8 = 0x80;
const LIFTED: u8 = 1;

pub(crate) struct Tablet {
    /// The pen's position from 0 to 250.
    at: [u8; 2],
    pressed: bool,
    axis: u8,
    /// One read sees the measurement in progress.
    busy: Cell<bool>,
}

impl Tablet {
    pub const SIZE: usize = 2;

    pub fn new() -> Self {
        Self {
            at: [128; 2],
            pressed: false,
            axis: 1,
            busy: Cell::new(true),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Follow the host's pointer.
    pub fn draw(&mut self, pointer: [i16; 2], pressed: bool) {
        self.at = pointer.map(|p| ((i32::from(p) + 0x7fff).max(0) * 250 / 0xfffe) as u8);
        self.pressed = pressed;
    }

    /// The status, or the position with `low`.
    pub fn read(&self, low: bool) -> u8 {
        let busy = if self.busy.replace(false) { BUSY } else { 0 };
        if low {
            self.at[usize::from(self.axis)]
        } else {
            busy | if self.pressed { 0 } else { LIFTED }
        }
    }

    pub fn write(&mut self, value: u8) {
        self.axis = !value & 1;
        self.busy.set(true);
    }

    pub fn state(&self) -> [u8; Self::SIZE] {
        [self.axis, self.busy.get().into()]
    }

    pub fn restore(&mut self, [axis, busy]: [u8; Self::SIZE]) {
        self.axis = axis & 1;
        self.busy.set(busy != 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_axis_is_busy_for_one_read() {
        let mut tablet = Tablet::new();
        tablet.draw([-0x8000, 0x7fff], true);
        tablet.write(1);
        assert_eq!([tablet.read(false), tablet.read(false)], [BUSY, 0]);
        assert_eq!(tablet.read(true), 0);
        tablet.write(0);
        assert_eq!([tablet.read(true), tablet.read(false)], [250, 0]);
        tablet.draw([0; 2], false);
        assert_eq!([tablet.read(true), tablet.read(false)], [125, LIFTED]);
    }

    #[test]
    fn state_keeps_a_measurement_in_progress() {
        let mut tablet = Tablet::new();
        tablet.write(1);
        let mut other = Tablet::new();
        other.read(false);
        other.restore(tablet.state());
        assert_eq!(other.state(), [0, 1]);
    }
}
