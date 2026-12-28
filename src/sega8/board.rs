//! Cartridge boards other than Sega's and Codemasters' own, mostly Korean, from
//! Genesis Plus GX 51348f6 core/cart_hw/sms_cart.c.
//! Copyright (C) 1998-2007 Charles MacDonald, 2007-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
//!
//! Each has up to four page registers, which writes anywhere can reach.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Board {
    /// No pages, but a drawing tablet on the cartridge.
    Terebi,
    /// Sega's own on an image too small to need it.
    Sega,
    /// Sega's own without the page offset in its control register.
    SegaPlain,
    /// Conversions of MSX games, with registers at $0000-$0003.
    Msx8k,
    /// The same with the last page at the bottom.
    Nemesis,
    Msx16k,
    /// 8 KiB pages, which can hold bit-reversed data.
    Korea8k,
    Korea16k,
    /// Works like Sega's as well, including the RAM.
    Korea16kRam,
    /// Collections of games.
    Multi16k,
    Multi2x16k,
    Multi2x16kLow,
    Multi16k32k,
    Multi16k32kRam,
    Multi32k,
    Multi32k16k,
    Hicom,
    Multi8k,
    Multi4x8k,
    Zemina4x8k,
    Zemina16k32k,
    Hwasung,
}

use Board::*;

impl Board {
    /// Whether it can have RAM. A small Sega image also pages because of it.
    pub fn has_ram(self) -> bool {
        matches!(self, Sega | SegaPlain | Korea16kRam)
    }

    /// Whether this module decides what the board's addresses hold.
    pub fn special(self) -> bool {
        self != Terebi && !self.is_sega()
    }

    pub fn is_sega(self) -> bool {
        matches!(self, Sega | SegaPlain)
    }
}

/// The registers and what else decides which ROM appears where.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Paging {
    pub registers: [u8; 4],
    /// With `Korea16kRam`, a page has replaced the RAM at $8000 for reads.
    pub over_ram: bool,
}

/// What a kilobyte of the address space holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Block {
    /// A kilobyte of ROM, by number.
    Rom(usize),
    /// ROM whose data lines are reversed.
    Reversed(usize),
    /// 16 KiB of cartridge RAM, chosen by the control register.
    Ram,
    Open,
}

const LAST_8K: usize = 0x1f_e000 >> 10;
const LAST_16K: usize = 0x1f_c000 >> 10;
/// The MSX BIOS on a large collection.
const MSX: usize = 0x10_0000 >> 10;

impl Board {
    /// Kilobytes in each page.
    fn page(self) -> usize {
        match self {
            Msx8k | Nemesis | Korea8k | Multi8k | Multi4x8k | Zemina4x8k => 8,
            Multi32k | Multi32k16k | Hicom => 32,
            _ => 16,
        }
    }

    pub fn power_on(self) -> Paging {
        let registers = match self {
            Zemina16k32k => [0, 0, 1, 1],
            Zemina4x8k => [3, 2, 1, 0],
            Korea8k | Msx8k | Nemesis | Msx16k | Multi4x8k | Multi8k => [0; 4],
            _ => [0, 0, 1, 0],
        };
        Paging {
            registers,
            over_ram: true,
        }
    }

    /// What kilobyte `i` holds, below $C000.
    pub fn block(self, paging: Paging, rom_kilobytes: usize, i: usize) -> Block {
        let size = self.page();
        let pages = rom_kilobytes.div_ceil(size).max(1);
        let start = |data: u8| usize::from(data) % pages * size;
        let registers = paging.registers;
        let page = |register: usize| start(registers[register]);
        match size {
            8 => {
                let at = i & 7;
                let (register, protected) = match i >> 3 {
                    4 => (0, registers[0]),
                    5 => (1, registers[0]),
                    2 => (2, registers[2]),
                    3 => (3, registers[2]),
                    // The bottom isn't paged on most of these.
                    slot => {
                        return Block::Rom(match self {
                            Nemesis if slot == 0 => 0x0f * 8 + at,
                            Multi8k if slot == 1 => page(1) + at,
                            Zemina4x8k if registers[slot] & 0x80 != 0 => page(slot) + at,
                            Zemina4x8k => start(0x3c) + at,
                            _ => i,
                        });
                    }
                };
                if self == Korea8k && protected & 0x80 != 0 {
                    Block::Reversed(page(register) + at)
                } else {
                    Block::Rom(page(register) + at)
                }
            }
            32 if self == Multi32k16k => Block::Rom(collection(registers[1], page(0), i)),
            32 => Block::Rom(page(0) + if i < 32 { i } else { i & 15 }),
            _ => {
                let at = i & 15;
                let mirrored = match self {
                    Multi2x16k => Some(1),
                    Multi2x16kLow => Some(3),
                    _ => None,
                };
                match (i >> 4, mirrored) {
                    (2, Some(mode)) if registers[0] == mode => Block::Rom(page(2) + (at ^ 8)),
                    (2, Some(_)) => Block::Open,
                    (2, None)
                        if self == Korea16kRam && registers[0] & 8 != 0 && !paging.over_ram =>
                    {
                        Block::Ram
                    }
                    (slot, _) => Block::Rom(page(slot + 1) + at),
                }
            }
        }
    }

    /// Follow a write. Returns what reaches any RAM there.
    pub fn write(self, paging: &mut Paging, addr: u16, data: u8) -> Option<u8> {
        let r = &mut paging.registers;
        match (self, addr) {
            (Msx8k | Nemesis, 0..4) => r[usize::from(addr)] = data,
            (Msx16k, 0x8000..0xc000) | (Korea16k, 0xa000) => r[3] = data,
            (Korea8k, 0x4000) => r[2] = data,
            (Korea8k, 0x6000) => r[3] = data,
            (Korea8k, 0x8000) => r[0] = data,
            (Korea8k, 0xa000) => r[1] = data,
            (Korea8k, 0xfffe) => {
                [r[2], r[3]] = [data << 1, data << 1 | 1];
                return Some(data);
            }
            (Korea8k, 0xffff) => {
                [r[0], r[1]] = [data << 1, data << 1 | 1];
                return Some(data);
            }
            (Korea16kRam, 0x4000) => r[2] = data,
            (Korea16kRam, 0x8000) => {
                r[3] = data;
                paging.over_ram = true;
            }
            (Korea16kRam, 0xfffc..) => {
                r[usize::from(addr & 3)] = data;
                match addr & 3 {
                    0 => paging.over_ram = false,
                    3 => paging.over_ram = true,
                    _ => (),
                }
                return Some(data);
            }
            (Multi16k, 0x3ffe) => r[1] = data,
            (Multi16k, 0x7fff) => r[2] = data,
            (Multi16k, 0xbfff) => r[3] = (r[1] & 0x30).wrapping_add(data),
            (Multi2x16k, 0xfffe) => {
                r[0] = data >> 5 & 3;
                let kept = if r[0] & 2 != 0 {
                    let first = data & 0x1e;
                    [r[1], r[2]] = [first, first + 1];
                    first
                } else {
                    [r[1], r[2]] = [0, data & 0x1f];
                    data & 0x1f
                };
                return Some(kept);
            }
            (Multi2x16kLow, 0xbffc) => {
                r[0] = data >> 6;
                [r[1], r[2]] = match r[0] {
                    0 => [data & 0x3e, (data & 0x3e) + 1],
                    1 => [data & 0x3f; 2],
                    _ => [0x20, data & 0x3f],
                };
            }
            (Multi16k32k, _) => {
                match addr & 0xbfef {
                    0xbfe5 => {
                        r[0] = data << 1;
                        *r = [r[0], r[0], r[0] | 1, r[0] | 1];
                    }
                    0xbfee => r[2] = r[0].wrapping_add(data & inner(r[0])),
                    0xbfef => r[3] = r[0].wrapping_add(data & inner(r[0])),
                    _ => (),
                }
                return Some(data);
            }
            (Multi16k32kRam, _) => {
                match addr {
                    0xfff0 => {
                        r[0] = data << 1;
                        *r = [r[0], r[0], r[0] | 1, r[0]];
                    }
                    0xfffe => r[2] = r[0].wrapping_add(data & 15),
                    0xffff => r[3] = r[0].wrapping_add(data & 15),
                    _ => (),
                }
                return Some(data);
            }
            (Multi32k, 0x2000) => r[0] = data,
            (Hicom, 0xffff) => {
                r[0] = data;
                return Some(data);
            }
            // Register 1 holds the mode, one bit of it here and three there.
            (Multi32k16k, 0xfff3) => {
                r[1] = r[1] & 0x0e | data & 1;
                r[0] = r[0] & 0x20 | (data & 0x3e) >> 1;
                return Some(r[0]);
            }
            (Multi32k16k, 0xfffc) => {
                r[1] = (data & 0xe0) >> 4 | r[1] & 1;
                r[0] = (data & 0x10) << 1 | r[0] & 0x1f;
                return Some(r[0]);
            }
            (Multi8k, _) => {
                match addr >> 8 {
                    0 => r[0] = data,
                    1 => r[2] = data,
                    2 => r[1] = data,
                    3 => r[3] = data,
                    _ => (),
                }
                return Some(data);
            }
            (Multi4x8k, 0x2000) => *r = [0x1d, 0x1c, 0x1f, 0x1e].map(|flip| data ^ flip),
            (Zemina4x8k, 0x8000) => {
                let data = if r[3] == 0xff { data ^ 0x22 } else { data };
                *r = [3, 2, 1, 0].map(|flip| data ^ flip);
            }
            (Zemina16k32k, 0) => {
                let first = (!data & 0xf0) >> 3;
                [r[2], r[3]] = if first == 0 {
                    [1, 1]
                } else {
                    [first, first + 1]
                };
            }
            (Hwasung, 0x2000) => [r[2], r[3]] = if data & 1 != 0 { [3, 4] } else { [1, 2] },
            _ => return Some(data),
        }
        None
    }
}

/// How far a game in a collection can page from its first page.
fn inner(base: u8) -> u8 {
    if base >= 0x20 { 0x1f } else { 0x0f }
}

/// A 2 MiB collection holds games made for several boards and for the MSX.
/// `page` is the chosen 32 KiB of ROM.
fn collection(mode: u8, page: usize, i: usize) -> usize {
    let (at, slot, last) = (i & 15, i >> 4, LAST_8K + (i & 7));
    let [low, high] = [page + at, page + 16 + at];
    let bottom = MSX + at;
    match (mode & 15, slot) {
        (0..4, 2) | (4 | 5, 2) | (12.., _) => last,
        (0, _) | (2 | 3, 0) => low,
        (1, _) | (2 | 3, _) => high,
        (_, 0) => bottom,
        (6 | 7, 1) => LAST_16K + at,
        (4 | 8 | 10, 1) | (6 | 11, 2) => low,
        (8, _) => page + (at ^ 8),
        (9, 2) => page + 16 + (at ^ 8),
        _ => high,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first kilobyte of each 8 KiB below $C000, after some writes.
    fn layout(board: Board, kilobytes: usize, writes: &[(u16, u8)]) -> [Block; 6] {
        let mut paging = board.power_on();
        for &(addr, data) in writes {
            board.write(&mut paging, addr, data);
        }
        std::array::from_fn(|slot| board.block(paging, kilobytes, slot * 8))
    }

    fn rom(pages: [usize; 6]) -> [Block; 6] {
        pages.map(|page| Rom(page * 8))
    }
    use Block::{Open, Ram, Reversed, Rom};

    #[test]
    fn msx_conversions_page_four_windows_of_eight_kilobytes() {
        let writes = [(0, 5), (1, 6), (2, 7), (3, 8 + 64)];
        assert_eq!(layout(Msx8k, 512, &writes), rom([0, 1, 7, 8, 5, 6]));
        assert_eq!(layout(Nemesis, 128, &writes)[0], Rom(15 * 8));
    }

    #[test]
    fn korean_pages_can_be_bit_reversed() {
        let at = layout(Korea8k, 512, &[(0x4000, 0x83), (0xffff, 2)]);
        assert_eq!(at[2..], [Reversed(24), Reversed(0), Rom(32), Rom(40)]);
    }

    #[test]
    fn a_korean_page_replaces_ram_until_the_control_register_is_written() {
        assert_eq!(layout(Korea16kRam, 512, &[(0xfffc, 8)])[4..], [Ram; 2]);
        let paged = [(0xfffc, 8), (0x8000, 3)];
        assert_eq!(layout(Korea16kRam, 512, &paged)[4..], [Rom(48), Rom(56)]);
        let restored = [(0xfffc, 8), (0x8000, 3), (0xfffc, 8)];
        assert_eq!(layout(Korea16kRam, 512, &restored)[4..], [Ram; 2]);
    }

    #[test]
    fn a_collection_can_mirror_swapped_halves_or_leave_the_top_open() {
        let mirrored = layout(Multi2x16k, 512, &[(0xfffe, 0x20 | 3)]);
        assert_eq!(mirrored, rom([0, 1, 6, 7, 7, 6]));
        let pair = layout(Multi2x16k, 512, &[(0xfffe, 0x40 | 5)]);
        assert_eq!(pair[..4], rom([8, 9, 10, 11, 0, 0])[..4]);
        assert_eq!(pair[4..], [Open; 2]);
    }

    #[test]
    fn a_large_collection_keeps_the_msx_bios_at_the_bottom() {
        // Mode 10 maps both halves of the chosen 32 KiB above it.
        let writes = [(0xfff3, 6 << 1), (0xfffc, 5 << 5)];
        let bios = MSX / 8;
        assert_eq!(
            layout(Multi32k16k, 2048, &writes),
            rom([bios, bios + 1, 24, 25, 26, 27])
        );
    }

    #[test]
    fn boards_choose_what_reaches_ram() {
        let mut paging = Multi2x16k.power_on();
        assert_eq!(Multi2x16k.write(&mut paging, 0xfffe, 0xff), Some(0x1e));
        assert_eq!(Hicom.write(&mut paging, 0xffff, 0x12), Some(0x12));
        assert_eq!(Hwasung.write(&mut paging, 0x2000, 1), None);
    }
}
