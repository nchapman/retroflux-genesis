//! Master System controllers other than the pad, from Genesis Plus GX 51348f6
//! core/input_hw/{lightgun,paddle,sportspad}.c.
//! Copyright (C) 2007-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use crate::{catalog::Controller, gun::Aim, region::Region};

/// Host controls for one frame, whichever of them the accessory uses.
#[derive(Clone, Copy, Default)]
pub struct Host {
    pub aim: Aim,
    /// Signed analog stick axes.
    pub stick: [i16; 2],
    /// Pointer axes, and whether its button is down.
    pub pointer: [i16; 2],
    pub pen: bool,
}

/// What a port read sees: the seven input lines, and a counter value if the
/// light gun just caught the beam.
pub struct Lines {
    pub level: u8,
    pub latch: Option<u8>,
}

pub struct Accessory {
    kind: Controller,
    /// Whether it changes nibbles by itself, as sold in Japan.
    japanese: bool,
    /// Whether the accessory, not a pad, is plugged into port 1.
    pub attached: bool,
    /// Position in pixels, or in 256 steps for the analog controllers.
    at: [i32; 2],
    /// Buttons 1 and 2 on their port lines, active high.
    held: u8,
    /// The guest-visible part: last port lines or beam toggle, and nibble count.
    pub phase: [u8; 2],
}

impl Accessory {
    pub fn new(kind: Controller, region: Region) -> Self {
        Self {
            kind,
            japanese: matches!(region, Region::Japan | Region::JapanPal),
            attached: true,
            at: [128; 2],
            held: 0,
            phase: [0x40, 0],
        }
    }

    /// Take this frame's controls and return the pad bits the console still
    /// reads from this player, which is only Pause.
    pub fn update(&mut self, host: Host, pad: u16) -> u16 {
        const PAUSE: u16 = 0x80;
        if let Controller::Phaser(_) = self.kind {
            let scale = |at: i16, size: i32| (i32::from(at) + 0x7fff) * size / 0xfffe;
            self.at = match host.aim.at {
                Some([x, y]) => [scale(x, 256), scale(y, 192)],
                None => [-1000; 2],
            };
            self.held = (host.aim.buttons & 2) << 3;
            return u16::from(host.aim.buttons & 8) << 4;
        }
        self.at = host.stick.map(|axis| (i32::from(axis) + 0x8000) >> 8);
        self.held = pad as u8
            & match self.kind {
                Controller::Paddle => 0x10,
                _ => 0x30,
            };
        pad & PAUSE
    }

    /// Whether a state's `phase` is one that this controller reaches.
    pub fn accepts(&self, [_, count]: [u8; 2]) -> bool {
        !(self.japanese && self.kind == Controller::Paddle) || count <= 2
    }

    /// Console-driven levels on the TH and TR lines set as outputs.
    pub fn drive(&mut self, control: u8) {
        let mask = !control << 5 & 0x60;
        let [state, count] = &mut self.phase;
        let next = (*state & !mask) | (control << 1 & mask);
        match self.kind {
            Controller::Phaser(_) => return,
            Controller::Paddle => {}
            Controller::SportsPad => {
                if (next ^ *state) & 0x40 != 0 {
                    *count = count.wrapping_add(1);
                }
            }
        }
        *state = next;
    }

    /// `beam` holds the H counter and line while the light sensor's line is an input.
    pub fn read(&mut self, beam: Option<[i32; 2]>) -> Lines {
        if self.japanese && self.kind == Controller::Paddle {
            // Two reads see each nibble.
            let [state, count] = &mut self.phase;
            *count += 1;
            if *count > 2 {
                *count = 0;
                *state ^= 0x40;
            }
        }
        let level = 0x70 & !self.held;
        let nibble = |axis: i32, high: bool| (if high { axis >> 4 } else { axis } & 15) as u8;
        let level = match self.kind {
            Controller::Phaser(offset) => return self.sense(beam, offset),
            Controller::Paddle if self.phase[0] & 0x40 != 0 => level | nibble(self.at[0], true),
            Controller::Paddle => (level & !0x20) | nibble(self.at[0], false),
            Controller::SportsPad => {
                let phase = self.phase[1] & 3;
                level | nibble(self.at[usize::from(matches!(phase, 0 | 3))], phase & 1 != 0)
            }
        };
        Lines { level, latch: None }
    }

    fn sense(&mut self, beam: Option<[i32; 2]>, offset: u8) -> Lines {
        let level = 0x7f & !self.held;
        let [x, y] = self.at;
        if !beam.is_some_and(|[h, v]| (y - v).abs() <= 5 && (x - (h << 1)).abs() <= 60) {
            return Lines { level, latch: None };
        }
        // Polling loops read several times inside the spot: latch every other read.
        let armed = self.phase[0] != 0;
        self.phase[0] = u8::from(!armed);
        Lines {
            level: level & !0x40,
            latch: armed.then(|| offset.wrapping_add((x >> 1) as u8)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paddle_selects_a_nibble_of_its_position() {
        let mut paddle = Accessory::new(Controller::Paddle, Region::America);
        let host = Host {
            stick: [0x2500, 0],
            ..Host::default()
        };
        assert_eq!(paddle.update(host, 0x90), 0x80);
        assert_eq!(paddle.read(None).level, 0x6a);
        paddle.drive(0b1101); // TH out, low
        assert_eq!(paddle.read(None).level, 0x45);
        paddle.drive(0b10_1101); // TH out, high
        assert_eq!(paddle.read(None).level, 0x6a);
    }

    #[test]
    fn paddle_has_one_button() {
        let mut paddle = Accessory::new(Controller::Paddle, Region::America);
        paddle.update(Host::default(), 0x20);
        assert_eq!(paddle.read(None).level, 0x78);
        paddle.update(Host::default(), 0x10);
        assert_eq!(paddle.read(None).level, 0x68);
    }

    #[test]
    fn japanese_paddle_changes_nibbles_by_itself() {
        let mut paddle = Accessory::new(Controller::Paddle, Region::Japan);
        let host = Host {
            stick: [0x2500, 0],
            ..Host::default()
        };
        paddle.update(host, 0);
        let seen: [u8; 7] = std::array::from_fn(|_| paddle.read(None).level);
        assert_eq!(seen, [0x7a, 0x7a, 0x55, 0x55, 0x55, 0x7a, 0x7a]);
    }

    #[test]
    fn sports_pad_steps_through_both_axes_on_each_th_edge() {
        let mut pad = Accessory::new(Controller::SportsPad, Region::America);
        let host = Host {
            stick: [0x1200, 0x3400],
            ..Host::default()
        };
        pad.update(host, 0x20);
        let mut seen = vec![];
        for control in [0b1101, 0b10_1101, 0b1101, 0b10_1101] {
            pad.drive(control);
            seen.push(pad.read(None).level);
        }
        assert_eq!(seen, [0x59, 0x52, 0x5b, 0x54]);
    }

    #[test]
    fn phaser_sees_the_beam_only_near_its_aim() {
        let mut gun = Accessory::new(Controller::Phaser(20), Region::America);
        let host = Host {
            aim: Aim {
                at: Some([0, 0]),
                buttons: 0b1010,
            },
            ..Host::default()
        };
        assert_eq!(gun.update(host, 0xffff), 0x80);
        assert_eq!(gun.read(None).level, 0x6f);
        assert_eq!(gun.read(Some([64, 102])).level, 0x6f);
        let hit = gun.read(Some([64, 96]));
        assert_eq!((hit.level, hit.latch), (0x2f, Some(20 + 64)));
        assert_eq!(gun.read(Some([64, 96])).latch, None);
        assert!(gun.read(Some([64, 96])).latch.is_some());
        gun.update(Host::default(), 0);
        assert_eq!(gun.read(Some([0, 0])).level, 0x7f);
    }
}
