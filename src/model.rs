//! The 8-bit consoles, which share a CPU, sound chip and video chip family.
use retroflux_state::{Error, Kind, Reader, Result, State, Writer};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum Model {
    /// The original console, whose video chip has the older address masks.
    Sms,
    Gear,
    /// A Game Gear wired as a Master System by the cartridge.
    GearSms,
    Sg,
    /// SG-1000 II and its clones, with a later video chip and 2 KiB of RAM.
    SgTwo,
    /// SG-1000 II with the 8 KiB RAM adapter.
    SgExpanded,
    /// Master System II, with taller pictures.
    SmsTwo,
    /// The Master System's Japanese forerunner.
    MarkThree,
    /// A Genesis with the Power Base Converter.
    Converter,
}

impl Model {
    const ALL: [Self; 9] = [
        Self::Sms,
        Self::Gear,
        Self::GearSms,
        Self::Sg,
        Self::SgTwo,
        Self::SgExpanded,
        Self::SmsTwo,
        Self::MarkThree,
        Self::Converter,
    ];

    /// Only a Game Gear game uses the small picture, Start port and stereo.
    pub fn is_gear(self) -> bool {
        self == Self::Gear
    }

    /// The Game Gear's I/O and video chips, in either of its modes.
    pub fn handheld(self) -> bool {
        matches!(self, Self::Gear | Self::GearSms)
    }

    pub fn is_master(self) -> bool {
        matches!(self, Self::Sms | Self::SmsTwo)
    }

    /// The oldest video chip that draws Master System pictures.
    pub fn first_video(self) -> bool {
        matches!(self, Self::Sms | Self::MarkThree)
    }

    /// Whether an FM sound chip was sold for the console or in it.
    pub fn takes_fm(self) -> bool {
        self.is_master() || matches!(self, Self::MarkThree | Self::Converter)
    }

    /// Whether the picture can have 224 or 240 lines and shows them all.
    pub fn tall(self) -> bool {
        matches!(self, Self::SmsTwo | Self::GearSms)
    }

    pub fn is_sg(self) -> bool {
        matches!(self, Self::Sg | Self::SgTwo | Self::SgExpanded)
    }

    pub fn work_ram(self) -> usize {
        match self {
            Self::Sg => 0x400,
            Self::SgTwo => 0x800,
            _ => 0x2000,
        }
    }
}

impl State for Model {
    const SIZE: usize = 1;
    fn encode(&self, w: &mut Writer<'_>) -> Result<()> {
        w.write(&(*self as u8))
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let tag: u8 = r.read()?;
        Self::ALL
            .get(usize::from(tag))
            .copied()
            .ok_or_else(|| Error::new(r.position(), Kind::Invariant("unknown 8-bit console")))
    }
}
