//! How later units differ, from GX scd.c, cdc.c and loadrom.c. See the parent
//! module for its license.

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Model {
    Standard,
    Wondermega,
    /// The second Wondermega, or the X'Eye.
    Xeye,
    /// The CDX, or Multi-Mega.
    Cdx,
}

impl Model {
    /// The unit that a BIOS was made for.
    pub fn of(bios: &[u8]) -> Self {
        match bios.get(0x120..0x130) {
            Some(b"WONDER-MEGA BOOT") => Self::Wondermega,
            Some(b"WONDERMEGA2 BOOT") => Self::Xeye,
            Some(b"CDX BOOT ROM    ") => Self::Cdx,
            _ => Self::Standard,
        }
    }

    /// The highest register number in the data decoder.
    pub const fn registers(self) -> u8 {
        match self {
            Self::Standard | Self::Wondermega => 0x0f,
            Self::Xeye | Self::Cdx => 0x1f,
        }
    }

    /// The volume, up to $400, that a write to the fader's register sets.
    pub fn volume(self, value: u16) -> Option<u16> {
        let scale = |level: u8| (1024 * u32::from(level) / 127) as u16;
        let [high, _] = value.to_be_bytes();
        match self {
            Self::Standard | Self::Cdx => Some(value >> 4),
            Self::Wondermega => Some(scale(high & 0x7f)),
            // This one takes attenuation, lowest bit first, and other commands.
            Self::Xeye => (high & 1 == 0).then(|| scale(127 - (high.reverse_bits() & 0x7f))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(name: &[u8]) -> Model {
        let mut bios = vec![b' '; 0x200];
        bios[0x120..0x120 + name.len()].copy_from_slice(name);
        Model::of(&bios)
    }

    #[test]
    fn the_bios_tells_units_apart() {
        assert_eq!(unit(b"MEGA-CD BOOT ROM"), Model::Standard);
        assert_eq!(unit(b"WONDER-MEGA BOOT"), Model::Wondermega);
        assert_eq!(unit(b"WONDERMEGA2 BOOT"), Model::Xeye);
        assert_eq!(unit(b"CDX BOOT ROM"), Model::Cdx);
    }

    #[test]
    fn each_fader_reaches_silence_and_full_volume() {
        assert_eq!(Model::Standard.volume(0x4000), Some(0x400));
        assert_eq!(Model::Cdx.volume(0), Some(0));
        assert_eq!(Model::Wondermega.volume(0x7fff), Some(0x400));
        assert_eq!(Model::Wondermega.volume(0x80ff), Some(0));
        assert_eq!(Model::Xeye.volume(0x00ff), Some(0x400));
        assert_eq!(Model::Xeye.volume(0xfe00), Some(0));
        assert_eq!(Model::Xeye.volume(0x8000), Some(1015));
        assert_eq!(Model::Xeye.volume(0x0100), None);
    }
}
