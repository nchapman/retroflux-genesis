//! Controllers that a player chooses instead of the console's own pads, from
//! Genesis Plus GX 51348f6 core/input_hw/{gamepad,teamplayer,mouse,xe_1ap,
//! graphic_board}.c. Copyright (C) 2007-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use crate::{
    accessory::{Accessory, Lines},
    catalog::Controller,
    gun::{Aim, Gun},
    host::Host,
    pad::Pad,
    region::Region,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Device {
    /// Genesis pads, which the Genesis itself has built in here.
    Pad {
        six: bool,
    },
    TwoButton,
    /// Electronic Arts' adapter, which takes both ports.
    WayPlay {
        six: bool,
    },
    /// Sega's adapter.
    TeamPlayer {
        six: bool,
    },
    /// Furrtek's adapter for the Master System.
    MasterTap,
    Mouse,
    Xe1ap,
    Menacer,
    Justifier,
    Phaser,
    Paddle,
    SportsPad,
    GraphicBoard,
    Nothing,
}

/// In the order of their libretro device numbers. The first eight have the
/// numbers that Genesis Plus GX gives them.
const DEVICES: [(Device, &str); 17] = [
    (Device::Pad { six: false }, "MD Joypad 3 Button"),
    (Device::Pad { six: true }, "MD Joypad 6 Button"),
    (Device::TwoButton, "MS Joypad 2 Button"),
    (
        Device::WayPlay { six: false },
        "MD Joypad 3 Button + 4-WayPlay",
    ),
    (
        Device::WayPlay { six: true },
        "MD Joypad 6 Button + 4-WayPlay",
    ),
    (
        Device::TeamPlayer { six: false },
        "MD Joypad 3 Button + Teamplayer",
    ),
    (
        Device::TeamPlayer { six: true },
        "MD Joypad 6 Button + Teamplayer",
    ),
    (Device::MasterTap, "MS Joypad 2 Button + Master Tap"),
    (Device::Mouse, "MD Mouse"),
    (Device::Xe1ap, "MD XE-1AP"),
    (Device::Menacer, "MD Menacer (port 2)"),
    (Device::Justifier, "MD Justifiers (port 2)"),
    (Device::Phaser, "MS Light Phaser"),
    (Device::Paddle, "MS Paddle Control"),
    (Device::SportsPad, "MS Sports Pad"),
    (Device::GraphicBoard, "MS Graphic Board"),
    (Device::Nothing, "Nothing connected"),
];

pub(crate) const NAMES: [&str; DEVICES.len()] = {
    let mut names = [""; DEVICES.len()];
    let mut i = 0;
    while i < names.len() {
        names[i] = DEVICES[i].1;
        i += 1;
    }
    names
};

const TH: u8 = 0x40;
const TR: u8 = 0x20;
/// Reads for which the XE-1AP keeps each nibble back.
const XE_DELAY: u8 = 3;
/// The XE-1AP's nibble between transfers.
const XE_IDLE: u8 = 11;

impl Device {
    pub fn numbered(id: u8) -> Option<Self> {
        DEVICES.get(usize::from(id)).map(|&(device, _)| device)
    }

    /// What tells it from a pad in a snapshot, where that has a 0 or 1.
    fn code(self) -> u8 {
        let index = DEVICES.iter().position(|&(device, _)| device == self);
        2 + index.unwrap_or(DEVICES.len()) as u8
    }

    /// How many players it takes on this port.
    fn players(self, port: usize) -> u32 {
        match self {
            Self::WayPlay { .. } if port == 1 => 0,
            Self::WayPlay { .. } | Self::TeamPlayer { .. } | Self::MasterTap => 4,
            Self::Justifier => 2,
            // An empty port keeps its player, unlike in GX, so that the
            // second player's controls don't move to the first.
            _ => 1,
        }
    }
}

/// Devices shared with the consoles' own handling of recognized games.
#[derive(Clone)]
enum Shared {
    None,
    Accessory(Accessory),
    Gun(Gun),
}

/// Something plugged into a port.
#[derive(Clone)]
pub(crate) struct Plug {
    device: Device,
    port: usize,
    /// The guest-visible part: lines last driven, or the 4-Way Play's
    /// selection, then the step of a transfer and the reads that it waits.
    state: u8,
    step: u8,
    wait: u8,
    pads: [Pad; 4],
    shared: Shared,
    /// The players' buttons, and one's position or movement.
    held: [u16; 4],
    at: [i32; 3],
    aims: [Aim; 2],
}

impl Plug {
    fn new(device: Device, port: usize, shared: Shared) -> Self {
        let (state, step) = match device {
            Device::TeamPlayer { .. } | Device::Mouse => (TH | TR, 0),
            Device::Xe1ap => (TH, XE_IDLE),
            Device::GraphicBoard => (0x7f, 0),
            _ => (0, 0),
        };
        Self {
            device,
            port,
            state,
            step,
            wait: 0,
            pads: [Pad::default(); 4],
            shared,
            held: [0; 4],
            at: [128; 3],
            aims: [Aim::default(); 2],
        }
    }

    /// Take a player's controls for this frame.
    fn hold(&mut self, player: usize, host: &Host) {
        self.aims[player & 1] = host.aim;
        let axis = |value: i16| (i32::from(value) + 0x8000) >> 8;
        self.held[player] = match self.device {
            Device::TwoButton | Device::MasterTap => host.pad & 0xbf,
            Device::Mouse => {
                let [x, y] = host.mouse.map(i32::from);
                self.at = [x.clamp(-255, 255), (-y).clamp(-255, 255), 0];
                u16::from(host.clicks) << 4
            }
            Device::Xe1ap => {
                let [x, y] = host.right_stick.map(i32::from);
                let throttle = if x.abs() > y.abs() {
                    x + 0x8000
                } else {
                    0x7fff - y
                };
                let [across, down] = host.stick.map(axis);
                self.at = [across, down, throttle >> 8];
                xe_buttons(host)
            }
            Device::GraphicBoard => {
                let [x, y] = host
                    .pointer
                    .map(|at| (i32::from(at) + 0x7fff) * 255 / 0xfffe);
                self.at = [x, y, 0];
                let clicked = |bit: u8| u16::from(host.clicks >> bit & 1);
                u16::from(host.pen) << 2 | clicked(3) << 1 | clicked(1)
            }
            _ => match &mut self.shared {
                Shared::Accessory(accessory) => accessory.update(host),
                Shared::Gun(_) => 0,
                Shared::None => host.pad,
            },
        };
    }

    /// Lines that the console drives, where `mask` has a one.
    fn drive(&mut self, at: u64, value: u8, mask: u8) {
        let next = (self.state & !mask) | (value & mask);
        let changed = next ^ self.state;
        match self.device {
            Device::Pad { six } => self.pads[0].drive(at, value, mask, six),
            Device::WayPlay { six } => {
                self.pads[usize::from(self.state & 3)].drive(at, value, mask, six);
                return;
            }
            Device::MasterTap => {
                if changed & TH != 0 && next & TH == 0 {
                    self.step = (self.step + 1) & 3;
                }
            }
            Device::TeamPlayer { .. } => {
                if next & TH != 0 {
                    self.step = 0;
                } else if changed & (TH | TR) != 0 {
                    self.step = self.step.wrapping_add(1);
                }
            }
            Device::Mouse => {
                if changed & TR != 0 {
                    if (1..9).contains(&self.step) {
                        self.step += 1;
                    }
                    // Some games need to see that it isn't ready at once.
                    self.wait = 2;
                }
                if changed & TH != 0 {
                    self.step = u8::from(next & TH == 0);
                }
            }
            Device::Xe1ap => {
                if changed & TH != 0 && next & TH == 0 {
                    self.step = 0;
                    self.wait = XE_DELAY;
                }
            }
            Device::GraphicBoard => {
                if changed & TR != 0 {
                    self.step = 0;
                } else if changed & TH != 0 {
                    self.step = self.step.wrapping_add(1);
                }
            }
            _ => {
                match &mut self.shared {
                    Shared::Accessory(accessory) => accessory.drive(value, mask),
                    Shared::Gun(gun) => gun.drive(value, mask),
                    Shared::None => (),
                }
                return;
            }
        }
        self.state = next;
    }

    /// `beam` is where the screen is being drawn, if a light sensor could
    /// tell the console.
    fn read(&mut self, at: u64, beam: Option<[i32; 2]>) -> Lines {
        let level = match self.device {
            Device::Pad { .. } => self.pads[0].read(at, self.held[0]),
            Device::TwoButton | Device::MasterTap => {
                0x7f & !(self.held[usize::from(self.step)] as u8 & 0x3f)
            }
            Device::WayPlay { .. } if self.port == 1 => 0x7f,
            // How games find the adapter.
            Device::WayPlay { .. } if self.state & 4 != 0 => 0x7c,
            Device::WayPlay { .. } => {
                let player = usize::from(self.state);
                self.pads[player].read(at, self.held[player])
            }
            Device::TeamPlayer { six } => (self.state & TR) >> 1 | self.team_nibble(six),
            Device::Mouse => {
                let ready = if self.wait == 0 {
                    self.state
                } else {
                    self.wait -= 1;
                    !self.state
                };
                (ready & TR) >> 1 | self.mouse_nibble()
            }
            Device::Xe1ap => self.read_xe(),
            Device::GraphicBoard if self.state & TR != 0 => TH | TR,
            Device::GraphicBoard => {
                let [x, y, _] = self.at.map(|at| at as u8);
                let nibble = match self.step & 7 {
                    0 => !self.held[0] as u8,
                    3 => x >> 4,
                    4 => x,
                    5 => y >> 4,
                    6 => y,
                    _ => 15,
                };
                (self.state & !0x1f) | (nibble & 15)
            }
            _ => match &mut self.shared {
                Shared::Accessory(accessory) => return accessory.read(beam),
                Shared::Gun(gun) => gun.read(&self.aims),
                Shared::None => 0x7f,
            },
        };
        Lines { level, latch: None }
    }

    /// The adapter's greeting, the pads' types, then two or three nibbles of
    /// buttons from each pad.
    fn team_nibble(&self, six: bool) -> u8 {
        match self.step {
            0 => 3,
            1 => 15,
            2 | 3 => 0,
            4..8 => u8::from(six),
            _ => {
                let each = if six { 3 } else { 2 };
                let n = usize::from(self.step - 8);
                // GX goes back to the first pad's directions.
                let (player, part) = if n < 4 * each {
                    (n / each, n % each)
                } else {
                    (0, 0)
                };
                !(self.held[player] >> (4 * part)) as u8 & 15
            }
        }
    }

    fn mouse_nibble(&self) -> u8 {
        let [x, y, _] = self.at;
        let nibble = match self.step {
            0 => 0,
            1 => 11,
            2 | 3 => 15,
            4 => i32::from(x < 0) | i32::from(y < 0) << 1,
            5 => i32::from(self.held[0] >> 4),
            6 => x >> 4,
            7 => x,
            8 => y >> 4,
            _ => y,
        };
        nibble as u8 & 15
    }

    fn read_xe(&mut self) -> u8 {
        let held = self.held[0];
        let [x, y, throttle] = self.at;
        let nibble = match self.step {
            0 => i32::from(!held >> 10),
            // Either button of a pair answers for both.
            1 => i32::from(!(held >> 4 | held >> 6 & 12)),
            2 => x >> 4,
            3 => y >> 4,
            5 => throttle >> 4,
            6 => x,
            7 => y,
            9 => throttle,
            4 | 8 => 0,
            XE_IDLE => i32::from(!held >> 6),
            _ => 15,
        };
        let mut level = nibble as u8 & 15 | (self.step & 1) << 4;
        if self.wait > 0 {
            level |= if self.wait > 1 { TR } else { 0 };
            self.wait -= 1;
        } else if self.step < XE_IDLE {
            self.step += 1;
            self.wait = XE_DELAY;
        }
        level
    }

    fn phase(&self) -> [u8; 3] {
        match &self.shared {
            Shared::None => [self.state, self.step, self.wait],
            Shared::Accessory(accessory) => {
                let [state, step] = accessory.phase;
                [state, step, 0]
            }
            Shared::Gun(gun) => [gun.lines, 0, 0],
        }
    }

    /// The part of `pads` that a port's bytes hold.
    fn packed_pads(&self, port: usize) -> std::ops::Range<usize> {
        match self.device {
            Device::Pad { .. } => 0..1,
            Device::WayPlay { .. } => 2 * port..2 * port + 2,
            _ => 0..0,
        }
    }

    fn encode(&self, port: usize, now: u64, bytes: &mut [u8]) {
        bytes.fill(0);
        bytes[0] = self.device.code();
        let mut rest = &mut bytes[1..];
        let packed = self.packed_pads(port);
        if packed.len() != 1 {
            rest[..3].copy_from_slice(&self.phase());
            rest = &mut rest[3..];
        }
        for (pad, bytes) in self.pads[packed].iter().zip(rest.as_chunks_mut().0) {
            *bytes = pad.pack(now);
        }
    }

    /// Take the guest-visible part from a snapshot of the same device.
    fn decode(&mut self, port: usize, now: u64, bytes: &[u8]) -> Option<()> {
        if bytes[0] != self.device.code() {
            return None;
        }
        let mut rest = &bytes[1..];
        let packed = self.packed_pads(port);
        if packed.len() != 1 {
            let [state, step, wait] = [rest[0], rest[1], rest[2]];
            rest = &rest[3..];
            let last = match self.device {
                Device::WayPlay { .. } => [7, 0, 0],
                Device::TwoButton | Device::Nothing => [0xff, 0, 0],
                Device::MasterTap => [0xff, 3, 0],
                Device::Mouse => [0xff, 9, 2],
                Device::Xe1ap => [0xff, XE_IDLE, XE_DELAY],
                _ => [0xff, 0xff, 0],
            };
            if state > last[0] || step > last[1] || wait > last[2] {
                return None;
            }
            match &mut self.shared {
                Shared::None => [self.state, self.step, self.wait] = [state, step, wait],
                Shared::Accessory(accessory) => {
                    if !accessory.accepts([state, step]) {
                        return None;
                    }
                    accessory.phase = [state, step];
                }
                Shared::Gun(gun) => gun.lines = state,
            }
        }
        for (pad, bytes) in self.pads[packed].iter_mut().zip(rest.as_chunks().0) {
            *pad = Pad::unpack(bytes, now)?;
        }
        Some(())
    }
}

/// The XE-1AP's buttons in the order that it sends them, from bit 4: D, C,
/// B', A', B, A, Select, Start, E2 and E1.
fn xe_buttons(host: &Host) -> u16 {
    let pad = |bit: u16| host.pad >> bit & 1;
    let [left, right] = host.triggers.map(u16::from);
    left << 4
        | pad(10) << 5
        | right << 8
        | pad(8) << 9
        | pad(11) << 10
        | pad(7) << 11
        | pad(4) << 12
        | pad(6) << 13
}

/// Both ports, where a pad of the console's own is `None`.
#[derive(Clone)]
pub(crate) struct Plugs {
    region: Region,
    /// Whether pads need a plug, as on consoles that have simpler ones.
    foreign_pads: bool,
    /// From the beam to the counter that a Light Phaser latches.
    pub phaser: u8,
    chosen: [Option<Device>; 2],
    plugs: [Option<Box<Plug>>; 2],
}

impl Plugs {
    /// What a port takes in a snapshot of a console with foreign pads.
    pub const SMALL: usize = 8;

    pub fn new(region: Region, foreign_pads: bool) -> Self {
        Self {
            region,
            foreign_pads,
            phaser: 20,
            chosen: [None; 2],
            plugs: [None, None],
        }
    }

    pub fn any(&self) -> bool {
        self.plugs.iter().any(Option::is_some)
    }

    pub fn has(&self, port: usize) -> bool {
        self.plugs[port].is_some()
    }

    /// The first player of the second port, and of anything after it.
    pub fn players(&self) -> [u32; 2] {
        let count = |port: usize| {
            self.plugs[port]
                .as_ref()
                .map_or(1, |plug| plug.device.players(port))
        };
        [count(0), count(0) + count(1)]
    }

    /// Plug in what a player asks for, or the default. `gun` makes one that
    /// suits the game. Return which of the console's own pads each port
    /// should have, or `None` for the default.
    pub fn choose(
        &mut self,
        port: usize,
        device: Option<Device>,
        gun: impl Fn(Device) -> Option<Gun>,
    ) -> [Option<bool>; 2] {
        self.chosen[port] = device.filter(|&device| self.fits(port, device));
        let adapter = |device: &Device| matches!(device, Device::WayPlay { .. });
        let both = self.chosen.into_iter().flatten().find(adapter);
        [0, 1].map(|port| {
            let device = both.or(self.chosen[port]);
            let next = device.filter(|&device| !self.built_in(device));
            if self.plugs[port].as_ref().map(|plug| plug.device) != next {
                self.plugs[port] =
                    next.map(|device| Box::new(Plug::new(device, port, self.shared(device, &gun))));
            }
            match device {
                Some(Device::Pad { six }) => Some(six),
                _ => None,
            }
        })
    }

    /// Master System games know nothing of some Genesis devices.
    fn fits(&self, port: usize, device: Device) -> bool {
        match device {
            Device::WayPlay { .. } => !self.foreign_pads,
            Device::Menacer | Device::Justifier => port == 1 && !self.foreign_pads,
            _ => true,
        }
    }

    fn built_in(&self, device: Device) -> bool {
        match device {
            Device::Pad { .. } => !self.foreign_pads,
            Device::TwoButton => self.foreign_pads,
            _ => false,
        }
    }

    fn shared(&self, device: Device, gun: impl Fn(Device) -> Option<Gun>) -> Shared {
        let kind = match device {
            Device::Phaser => Controller::Phaser(self.phaser),
            Device::Paddle => Controller::Paddle,
            Device::SportsPad => Controller::SportsPad,
            _ => return gun(device).map_or(Shared::None, Shared::Gun),
        };
        Shared::Accessory(Accessory::new(kind, self.region))
    }

    /// Whether the port has what the game came with.
    pub fn keeps_default(&self, port: usize) -> bool {
        self.chosen[port].is_none()
    }

    pub fn update(&mut self, read: impl Fn(u32) -> Host) {
        let mut first = 0;
        for port in 0..2 {
            let Some(plug) = &mut self.plugs[port] else {
                first += 1;
                continue;
            };
            let players = plug.device.players(port);
            for player in 0..players {
                plug.hold(player as usize, &read(first + player));
            }
            first += players;
        }
    }

    /// Whether the first player's plug has Pause held down.
    pub fn pause(&self) -> bool {
        self.plugs[0]
            .as_ref()
            .is_some_and(|plug| plug.held[0] & 0x80 != 0)
    }

    /// The light sensor that a player chose for port 2, and where it points.
    pub fn gun(&self) -> Option<(Gun, [Aim; 2])> {
        let plug = self.plugs[1].as_ref()?;
        let gun = match plug.shared {
            Shared::Gun(gun) => gun,
            _ if plug.device == Device::Phaser => Gun::PLAIN,
            _ => return None,
        };
        Some((gun, plug.aims))
    }

    /// The plug with a port's state. The 4-Way Play keeps all in the first.
    fn holder(&self, port: usize) -> usize {
        match &self.plugs[port] {
            Some(plug) if matches!(plug.device, Device::WayPlay { .. }) => 0,
            _ => port,
        }
    }

    pub fn drive(&mut self, port: usize, at: u64, value: u8, mask: u8) {
        let Some(plug) = &mut self.plugs[port] else {
            return;
        };
        if port == 1 && matches!(plug.device, Device::WayPlay { .. }) {
            // Its second plug chooses the pad that the first one shows.
            let lines = value | !mask;
            if lines & 3 == 0
                && let Some(first) = &mut self.plugs[0]
            {
                first.state = lines >> 4 & 7;
            }
        } else {
            plug.drive(at, value, mask);
        }
    }

    pub fn read(&mut self, port: usize, at: u64, beam: Option<[i32; 2]>) -> Option<Lines> {
        self.plugs[port].as_mut().map(|plug| plug.read(at, beam))
    }

    /// Write a port to a snapshot taken `now`, unless it has a pad.
    pub fn encode(&self, port: usize, now: u64, bytes: &mut [u8]) -> bool {
        let Some(plug) = &self.plugs[self.holder(port)] else {
            return false;
        };
        plug.encode(port, now, bytes);
        true
    }

    /// Whether a snapshot of this port has the same device in a valid state.
    pub fn decode(&mut self, port: usize, now: u64, bytes: &[u8]) -> bool {
        let holder = self.holder(port);
        self.plugs[holder]
            .as_mut()
            .is_some_and(|plug| plug.decode(port, now, bytes).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u16 = 0x80;

    fn plugs(devices: [Option<Device>; 2]) -> Plugs {
        let mut plugs = Plugs::new(Region::America, false);
        for (port, device) in (0..).zip(devices) {
            plugs.choose(port, device, |device| Gun::chosen(device, None));
        }
        plugs
    }

    fn first(device: Device) -> Plugs {
        plugs([Some(device), None])
    }

    fn level(plugs: &mut Plugs, port: usize) -> u8 {
        plugs.read(port, 0, None).unwrap().level
    }

    /// Drive TH and TR, then read.
    fn send(plugs: &mut Plugs, lines: u8) -> u8 {
        plugs.drive(0, 0, lines, TH | TR);
        level(plugs, 0)
    }

    fn holding(pad: u16) -> Host {
        Host {
            pad,
            ..Host::default()
        }
    }

    #[test]
    fn numbers_and_names_cover_the_same_devices() {
        assert_eq!(Device::numbered(0), Some(Device::Pad { six: false }));
        assert_eq!(Device::numbered(16), Some(Device::Nothing));
        assert_eq!(Device::numbered(17), None);
        assert_eq!(NAMES[8], "MD Mouse");
    }

    #[test]
    fn players_follow_the_ports_that_come_before() {
        let three = Device::TeamPlayer { six: false };
        let way = Device::WayPlay { six: false };
        for (devices, expected) in [
            ([None, None], [1, 2]),
            ([Some(three), None], [4, 5]),
            ([Some(three), Some(Device::MasterTap)], [4, 8]),
            ([Some(way), None], [4, 4]),
            ([None, Some(way)], [4, 4]),
            ([None, Some(Device::Justifier)], [1, 3]),
            ([Some(Device::Nothing), None], [1, 2]),
        ] {
            assert_eq!(plugs(devices).players(), expected, "{devices:?}");
        }
    }

    #[test]
    fn a_team_player_greets_then_sends_each_pad() {
        for (six, expected) in [
            (
                false,
                &[15, 0, 0, 0, 0, 0, 0, 14, 15, 13, 15, 11, 15, 7, 7][..],
            ),
            (
                true,
                &[15, 0, 0, 1, 1, 1, 1, 14, 15, 15, 13, 15, 15, 11, 15],
            ),
        ] {
            let mut plugs = first(Device::TeamPlayer { six });
            plugs.update(|player| holding(1 << player | if player == 3 { START } else { 0 }));
            assert_eq!(send(&mut plugs, TH | TR), 0x13);
            for (i, nibble) in expected.iter().enumerate() {
                let lines = if i & 1 == 0 { TR } else { 0 };
                // The adapter answers on TL with the level of TR.
                assert_eq!(send(&mut plugs, lines), lines >> 1 | nibble, "{six} {i}");
            }
            assert_eq!(send(&mut plugs, TH | TR), 0x13);
        }
    }

    #[test]
    fn a_4_way_play_shows_the_pad_that_port_2_chooses() {
        let mut plugs = plugs([None, Some(Device::WayPlay { six: false })]);
        plugs.update(|player| holding(1 << player));
        for player in 0..4 {
            plugs.drive(1, 0, player << 4 | 0xc, 0x7f);
            assert_eq!(level(&mut plugs, 0), 0x7f & !(1 << player));
            assert_eq!(level(&mut plugs, 1), 0x7f);
        }
        // Up and down must both be low to choose.
        plugs.drive(1, 0, 0x0d, 0x7f);
        assert_eq!(level(&mut plugs, 0), 0x77);
        plugs.drive(1, 0, 0x4c, 0x7f);
        assert_eq!(level(&mut plugs, 0), 0x7c);
        // Taking it off either port takes it off both.
        assert_eq!(plugs.choose(1, None, |_| None), [None; 2]);
        assert!(!plugs.any());
    }

    #[test]
    fn a_master_tap_moves_on_when_th_falls() {
        let mut plugs = first(Device::MasterTap);
        plugs.update(|player| holding(1 << player));
        for player in [0, 1, 2, 3, 0] {
            assert_eq!(send(&mut plugs, TH), 0x7f & !(1 << player));
            assert_eq!(send(&mut plugs, 0), 0x7f & !(1 << ((player + 1) & 3)));
        }
    }

    #[test]
    fn a_mouse_hesitates_and_then_sends_its_movement() {
        let mut plugs = first(Device::Mouse);
        plugs.update(|_| Host {
            mouse: [-0x12, 300],
            clicks: 0b0101,
            ..Host::default()
        });
        assert_eq!(send(&mut plugs, TH | TR), 0x10);
        assert_eq!(send(&mut plugs, TR), 0x1b);
        // Left 0x12, and down as far as it goes: both are below zero.
        for (i, nibble) in [15, 15, 3, 5, 14, 14, 0, 1].into_iter().enumerate() {
            let ready = if i & 1 == 0 { 0 } else { 0x10 };
            let waiting = ready ^ 0x10 | nibble;
            assert_eq!(send(&mut plugs, ready << 1), waiting, "{i}");
            assert_eq!(level(&mut plugs, 0), waiting, "{i}");
            assert_eq!(level(&mut plugs, 0), ready | nibble, "{i}");
        }
    }

    #[test]
    fn an_xe_1ap_sends_its_buttons_and_sticks_unasked() {
        let mut plugs = first(Device::Xe1ap);
        plugs.update(|_| Host {
            pad: START,
            stick: [0x1200, -0x6e00],
            right_stick: [0, 0x4fff],
            triggers: [false, true],
            ..Host::default()
        });
        plugs.drive(0, 0, TH, TH);
        plugs.drive(0, 0, 0, TH);
        let mut sent = Vec::new();
        for _ in 0..12 {
            // TR falls when a nibble is ready.
            while level(&mut plugs, 0) & TR != 0 {}
            sent.push(level(&mut plugs, 0) & 0x1f);
        }
        // TL tells odd nibbles from even ones.
        assert!((0..).zip(&sent).all(|(i, s)| s >> 4 == i & 1), "{sent:x?}");
        let nibbles: Vec<_> = sent.iter().map(|s| s & 15).collect();
        // Start, B, then 0x92 across, 0x12 down and 0x30 of throttle.
        assert_eq!(nibbles, [13, 11, 9, 1, 0, 3, 2, 2, 0, 0, 15, 11]);
    }

    #[test]
    fn a_graphic_board_sends_the_pen_when_selected() {
        let mut plugs = first(Device::GraphicBoard);
        plugs.update(|_| Host {
            pointer: [0x7fff, -0x7fff],
            pen: true,
            ..Host::default()
        });
        assert_eq!(send(&mut plugs, TH | TR), 0x60);
        let sent = [0, TH, 0, TH, 0, TH, 0, TH].map(|lines| send(&mut plugs, lines) & 15);
        assert_eq!(sent, [11, 15, 15, 15, 15, 0, 0, 15]);
    }

    #[test]
    fn a_two_button_pad_ignores_the_console() {
        let mut plugs = first(Device::TwoButton);
        plugs.update(|_| holding(0x91));
        for lines in [TH | TR, 0, TH] {
            assert_eq!(send(&mut plugs, lines), 0x6e);
        }
        assert!(plugs.pause());
    }

    #[test]
    fn some_devices_only_fit_some_ports() {
        let gun = |device| Gun::chosen(device, None);
        let mut genesis = Plugs::new(Region::America, false);
        genesis.choose(0, Some(Device::Menacer), gun);
        assert!(!genesis.has(0) && genesis.keeps_default(0));
        assert_eq!(
            genesis.choose(0, Some(Device::Pad { six: true }), gun),
            [Some(true), None]
        );
        assert!(!genesis.has(0));

        let mut sms = Plugs::new(Region::America, true);
        for device in [Device::WayPlay { six: true }, Device::Justifier] {
            sms.choose(1, Some(device), gun);
            assert!(!sms.any() && sms.keeps_default(1), "{device:?}");
        }
        sms.choose(0, Some(Device::TwoButton), gun);
        assert!(!sms.any() && !sms.keeps_default(0));
        sms.choose(0, Some(Device::Pad { six: true }), gun);
        assert!(sms.has(0));
    }

    #[test]
    fn a_snapshot_continues_every_device_on_either_port() {
        for (device, name) in DEVICES {
            let made = || plugs([Some(device), Some(device)]);
            let mut plugs = made();
            for (i, lines) in [TH, 0, TR, 0, TH | TR, TR].into_iter().enumerate() {
                for port in [1, 0] {
                    plugs.drive(port, i as u64 * 9, lines, TH | TR);
                    plugs.read(port, i as u64 * 9, None);
                }
            }
            let mut restored = made();
            for port in 0..2 {
                let mut bytes = [0xa5; 18];
                assert_eq!(
                    plugs.encode(port, 50, &mut bytes),
                    plugs.has(port),
                    "{name}"
                );
                if !plugs.has(port) {
                    continue;
                }
                assert!(bytes[0] >= 2, "{name} looks like a pad");
                assert!(restored.decode(port, 50, &bytes), "{name}");
                bytes[0] ^= 1;
                assert!(!restored.decode(port, 50, &bytes), "{name}");
            }
            for port in 0..2 {
                let [mut old, mut new] = [[0; 18]; 2];
                plugs.encode(port, 50, &mut old);
                restored.encode(port, 50, &mut new);
                assert_eq!(old, new, "{name}");
            }
            for (port, at) in [(0, 60), (1, 61), (0, 400), (1, 401)] {
                let level = |plugs: &mut Plugs| plugs.read(port, at, None).map(|l| l.level);
                assert_eq!(level(&mut plugs), level(&mut restored), "{name}");
            }
        }
    }

    #[test]
    fn a_snapshot_with_a_step_that_never_happens_is_refused() {
        for (device, byte, bad) in [
            (Device::WayPlay { six: false }, 1, 8),
            (Device::TwoButton, 2, 1),
            (Device::Nothing, 2, 1),
            (Device::MasterTap, 2, 4),
            (Device::Mouse, 2, 10),
            (Device::Mouse, 3, 3),
            (Device::Xe1ap, 2, 12),
            (Device::Xe1ap, 3, 4),
        ] {
            let mut plugs = first(device);
            let mut bytes = [0; Plugs::SMALL];
            let mut wide = [0; 18];
            assert!(plugs.encode(0, 0, &mut wide));
            bytes.copy_from_slice(&wide[..Plugs::SMALL]);
            assert!(plugs.decode(0, 0, &wide));
            wide[byte] = bad;
            assert!(!plugs.decode(0, 0, &wide), "{device:?}");
        }
    }
}
