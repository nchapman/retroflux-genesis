//! Light guns on control port 2, GX 51348f6 core/input_hw/lightgun.c.
//! Copyright (C) 2007–2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Sega's gun, four active-high buttons.
    Menacer,
    /// Konami's pair of guns, chosen by the console through TR.
    Justifier,
}

/// Host aim and buttons for one frame.
#[derive(Clone, Copy, Default)]
pub struct Aim {
    /// Signed host coordinates across the picture, or `None` off screen.
    pub at: Option<[i16; 2]>,
    /// Aux A, trigger, aux B and Start, from bit 0 upwards.
    pub buttons: u8,
}

#[derive(Clone, Copy)]
pub struct Gun {
    kind: Kind,
    /// Calibration built into each game: half-pixels and lines.
    offset: (u32, i32),
    /// Port lines last driven by the console. TR (bit 5) picks a Justifier.
    pub lines: u8,
    /// Whether the gun, not a pad, is plugged into the port.
    pub attached: bool,
}

impl Gun {
    // GX loadrom.c attaches a gun by the overseas title. Titles there have
    // runs of spaces reduced to one.
    pub fn installed(rom: &[u8]) -> Option<Self> {
        let mut title = rom[0x150..0x180].to_vec();
        title.dedup_by(|a, b| *a == b' ' && *b == b' ');
        let names = |name: &[u8]| title.windows(name.len()).any(|part| part == name);
        let (kind, offset) = if names(b"MENACER") {
            (Kind::Menacer, (82, 0))
        } else if names(b"T2 ; THE ARCADE GAME") {
            (Kind::Menacer, (133, -8))
        } else if names(b"BODY COUNT") {
            (Kind::Menacer, (68, -24))
        } else if names(b"LETHAL ENFORCERS") {
            let x = if names(b"GUN FIGHTERS") { 24 } else { 0 };
            (Kind::Justifier, (x, 0))
        } else {
            return None;
        };
        Some(Self {
            kind,
            offset,
            lines: 0x40,
            attached: true,
        })
    }

    pub fn drive(&mut self, value: u8, direction: u8) {
        if self.kind == Kind::Justifier {
            self.lines = value & direction;
        }
    }

    /// The gun whose photodiode and buttons reach the port.
    fn selected(&self) -> usize {
        usize::from(self.lines >> 5 & 1)
    }

    pub fn read(&self, aims: &[Aim; 2]) -> u8 {
        let held = aims[self.selected()].buttons;
        match self.kind {
            Kind::Menacer => 0x40 | (held & 15),
            Kind::Justifier if self.lines & 0x40 != 0 => 0x30,
            // Trigger and Start, active low.
            Kind::Justifier => 0x70 | (!(held >> 1 & 1 | held >> 2 & 2) & 3),
        }
    }

    /// The line the beam must reach, and the index of its H counter value.
    pub fn target(&self, aims: &[Aim; 2], width: u16, height: u16) -> Option<(i32, u32)> {
        let [x, y] = aims[self.selected()].at?;
        let scale = |at: i16, size: u16| (i32::from(at) + 0x7fff) * i32::from(size) / 0xfffe;
        let mut x = scale(x, width).max(0) as u32;
        if self.kind == Kind::Menacer {
            x = x * 289 / 320; // games scale it back up
        }
        Some((scale(y, height) + self.offset.1, x / 2 + self.offset.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gun(title: &[u8]) -> Option<Gun> {
        let mut rom = vec![b' '; 512];
        rom[0x150..0x150 + title.len()].copy_from_slice(title);
        Gun::installed(&rom)
    }

    #[test]
    fn titles_choose_the_gun_after_collapsing_spaces() {
        assert!(gun(b"MENACER 6-GAME CARTRIDGE").unwrap().kind == Kind::Menacer);
        assert_eq!(gun(b"T2 ;   THE ARCADE GAME").unwrap().offset, (133, -8));
        let west = gun(b"LETHAL ENFORCERS II GUN  FIGHTERS").unwrap();
        assert!(west.kind == Kind::Justifier);
        assert_eq!(west.offset, (24, 0));
        assert!(gun(b"SONIC THE HEDGEHOG").is_none());
    }

    #[test]
    fn justifier_identifies_itself_then_returns_the_selected_guns_buttons() {
        let mut gun = gun(b"LETHAL ENFORCERS").unwrap();
        let aims = [2, 8].map(|buttons| Aim { at: None, buttons });
        assert_eq!(gun.read(&aims), 0x30);
        gun.drive(0, 0x60);
        assert_eq!(gun.read(&aims), 0x72); // trigger down
        gun.drive(0xff, 0x20);
        assert_eq!(gun.read(&aims), 0x71); // second gun's Start
    }

    #[test]
    fn menacer_buttons_are_active_high_and_ignore_the_port_lines() {
        let mut gun = gun(b"MENACER").unwrap();
        gun.drive(0, 0x60);
        let aim = |buttons| [Aim { at: None, buttons }, Aim::default()];
        assert_eq!(gun.read(&aim(0)), 0x40);
        assert_eq!(gun.read(&aim(0b1010)), 0x4a);
    }

    #[test]
    fn aim_maps_the_host_range_to_the_picture_and_calibration() {
        let at = |x, y| {
            let aim = Aim {
                at: Some([x, y]),
                buttons: 0,
            };
            [aim; 2]
        };
        let justifier = gun(b"LETHAL ENFORCERS").unwrap();
        assert_eq!(justifier.target(&at(0, 0), 320, 224), Some((112, 80)));
        let corner = at(0x7fff, 0x7fff);
        assert_eq!(justifier.target(&corner, 256, 224), Some((224, 128)));
        assert_eq!(justifier.target(&[Aim::default(); 2], 320, 224), None);
        let t2 = gun(b"T2 ; THE ARCADE GAME").unwrap();
        assert_eq!(t2.target(&at(0, 0), 320, 224), Some((104, 72 + 133)));
    }
}
