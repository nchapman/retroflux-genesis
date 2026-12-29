//! Backup RAM inside the unit and in its cartridge, from GX cd_cart.c and
//! libretro.c. See the parent module for its license.
use super::Io;

pub(super) const INTERNAL: usize = 0x2000;
/// The largest backup cartridge, 4 Mbit.
const EXTERNAL: usize = 0x80000;
pub(super) const SAVE_BYTES: usize = INTERNAL + EXTERNAL;
/// The size is 8 KiB shifted left by this.
const SIZE_CODE: u8 = 6;

/// What the BIOS writes to the end of a memory it has formatted, with four
/// copies of the number of free blocks.
fn directory(size: usize) -> [u8; 64] {
    let mut end = [0; 64];
    end[..11].fill(b'_');
    end[15] = 0x40;
    let blocks = (size / 64 - 3) as u16;
    for count in end[16..24].as_chunks_mut::<2>().0 {
        *count = blocks.to_be_bytes();
    }
    end[32..].copy_from_slice(b"SEGA_CD_ROM\0\x01\0\0\0RAM_CARTRIDGE___");
    end
}

/// Leave the unit's memory and any cartridge empty but ready for games to use, since many games
/// send the player to the BIOS to format them otherwise.
pub(crate) fn format_save(save: &mut [u8]) {
    let (internal, external) = save.split_at_mut(INTERNAL);
    for memory in [internal, external] {
        if memory.is_empty() {
            continue;
        }
        memory.fill(0);
        let size = memory.len();
        memory[size - 64..].copy_from_slice(&directory(size));
    }
}

impl Io {
    pub(super) fn store_save(&mut self, at: usize, value: u8) {
        self.save[at] = value;
        self.unsaved = true;
    }

    /// The backup RAM, if it may have changed since the last call.
    pub fn take_unsaved(&mut self) -> Option<&[u8]> {
        std::mem::take(&mut self.unsaved).then_some(&self.save[..])
    }

    /// Only the low byte lane is connected.
    pub(super) fn cartridge_read(&self, a: u32) -> u8 {
        if a & 1 == 0 {
            return 0xff;
        }
        match a & 0x700000 {
            0x400000 | 0x500000 => SIZE_CODE,
            0x600000 => self.save[INTERNAL + (a as usize >> 1) % EXTERNAL],
            _ => u8::from(self.gate.unprotected),
        }
    }

    pub(super) fn cartridge_write(&mut self, a: u32, value: u8) {
        if a & 1 == 0 {
            return;
        }
        match a & 0x700000 {
            0x600000 if self.gate.unprotected => {
                self.store_save(INTERNAL + (a as usize >> 1) % EXTERNAL, value);
            }
            0x700000 => self.gate.unprotected = value & 1 != 0,
            _ => (),
        }
    }
}
