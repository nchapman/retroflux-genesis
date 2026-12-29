//! What each player holds, read from the host and put on the guest's lines.
use crate::{gun::Aim, pico::Tablet};
use retroflux_sdk::{Button, Control, Device, FrameContext, InputDescriptor, Joypad};

/// One player's controls for a frame, for devices that use more than a pad.
#[derive(Clone, Copy, Default)]
pub struct Host {
    /// Joypad buttons, in the order of `BUTTONS`.
    pub pad: u16,
    /// The buttons below the shoulders.
    pub triggers: [bool; 2],
    /// Signed analog stick axes.
    pub stick: [i16; 2],
    pub right_stick: [i16; 2],
    pub aim: Aim,
    /// Pointer axes, and whether it or the left mouse button is down.
    pub pointer: [i16; 2],
    pub pen: bool,
    /// How far the mouse moved, then its left, right, wheel-down and middle
    /// buttons from bit 0 upwards.
    pub mouse: [i16; 2],
    pub clicks: u8,
}

// Bit order follows the guest pad lines. Labels are static across loads.
pub const BUTTONS: [(Button, &str); 12] = {
    use Button::*;
    [
        (Up, "Up"),
        (Down, "Down"),
        (Left, "Left"),
        (Right, "Right"),
        (B, "B / 1"),
        (A, "C / 2"),
        (Y, "A"),
        (Start, "Start / Pause"),
        (R, "Z"),
        (X, "Y"),
        (L, "X"),
        (Select, "Mode"),
    ]
};

/// Two adapters for four players each.
const PORTS: usize = 8;

/// The frontend only offers a choice of controllers if every description is
/// of a joypad's button. The host still reports the rest.
pub const DESCRIPTORS: [InputDescriptor; PORTS * BUTTONS.len()] = {
    let mut labels = [InputDescriptor {
        port: 0,
        control: Button::Up.control(),
        description: "",
    }; PORTS * BUTTONS.len()];
    let mut i = 0;
    while i < labels.len() {
        let (button, description) = BUTTONS[i % BUTTONS.len()];
        labels[i] = InputDescriptor {
            port: (i / BUTTONS.len()) as u32,
            control: button.control(),
            description,
        };
        i += 1;
    }
    labels
};

// libretro light gun controls: aux A, trigger, aux B and Start in the order
// `Aim::buttons` packs them, then the axes and the off-screen flag.
const GUN_BUTTONS: [u32; 4] = [3, 2, 4, 6];
const GUN_X: u32 = 13;
const GUN_Y: u32 = 14;
const GUN_OFF_SCREEN: u32 = 15;

const MOUSE_LEFT: u32 = 2;
const MOUSE_RIGHT: u32 = 3;
const WHEEL_UP: u32 = 4;
const WHEEL_DOWN: u32 = 5;
const MOUSE_MIDDLE: u32 = 6;
const POINTER_PRESSED: u32 = 2;

pub fn pad(frame: &FrameContext<'_>, player: u32) -> u16 {
    buttons(frame.joypad(player))
}

fn buttons(pad: Joypad) -> u16 {
    BUTTONS
        .into_iter()
        .enumerate()
        .fold(0, |bits, (i, (b, _))| {
            bits | (u16::from(pad.pressed(b)) << i)
        })
}

fn read(frame: &FrameContext<'_>, player: u32, device: Device, id: u32) -> i16 {
    let index = 0;
    frame.input(player, Control { device, index, id })
}

fn stick(frame: &FrameContext<'_>, player: u32, index: u32) -> [i16; 2] {
    let device = Device::Analog;
    [0, 1].map(|id| frame.input(player, Control { device, index, id }))
}

pub fn aim(frame: &FrameContext<'_>, player: u32) -> Aim {
    let read = |id| read(frame, player, Device::LightGun, id);
    Aim {
        at: (read(GUN_OFF_SCREEN) == 0).then(|| [read(GUN_X), read(GUN_Y)]),
        buttons: GUN_BUTTONS
            .into_iter()
            .enumerate()
            .fold(0, |bits, (i, id)| bits | (u8::from(read(id) != 0) << i)),
    }
}

impl Host {
    pub fn read(frame: &FrameContext<'_>, player: u32) -> Self {
        let pad = frame.joypad(player);
        let mouse = |id| read(frame, player, Device::Mouse, id);
        let pointer = |id| read(frame, player, Device::Pointer, id);
        Self {
            pad: buttons(pad),
            triggers: [Button::L2, Button::R2].map(|b| pad.pressed(b)),
            stick: stick(frame, player, 0),
            right_stick: stick(frame, player, 1),
            aim: aim(frame, player),
            pointer: [0, 1].map(pointer),
            pen: pointer(POINTER_PRESSED) != 0 || mouse(MOUSE_LEFT) != 0,
            mouse: [0, 1].map(mouse),
            clicks: [MOUSE_LEFT, MOUSE_RIGHT, WHEEL_DOWN, MOUSE_MIDDLE]
                .into_iter()
                .enumerate()
                .fold(0, |bits, (i, id)| bits | (u8::from(mouse(id) != 0) << i)),
        }
    }
}

/// The Pico pen follows the host's pointer. A pad can also press its buttons
/// and turn the pages.
pub fn tablet(frame: &FrameContext<'_>) -> Tablet {
    let pad = pad(frame, 0);
    let mouse = |id| read(frame, 0, Device::Mouse, id) != 0;
    let pointer = |id| read(frame, 0, Device::Pointer, id);
    let pressed = |button: u32| pad >> button & 1 != 0;
    Tablet {
        at: [0, 1].map(pointer),
        buttons: Tablet::buttons(
            pad as u8,
            mouse(MOUSE_RIGHT) || pressed(5),
            pointer(POINTER_PRESSED) != 0 || mouse(MOUSE_LEFT) || pressed(6),
        ),
        turn: [mouse(WHEEL_UP), mouse(WHEEL_DOWN)],
        hold: [pressed(10), pressed(8)],
    }
}
