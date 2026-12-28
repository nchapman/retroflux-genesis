//! Genesis cartridges with other hardware, from the game list in Genesis Plus GX
//! 51348f6 core/cart_hw/md_cart.c.
//! Copyright (C) 2007-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use super::Kind::{self, *};

/// The checksum in a cartridge's header, its actual one, and its hardware.
pub(super) const BOARDS: [(u16, u16, Kind); 71] = [
    // Funny World & Balloon Boy
    (0x0000, 0x06ab, Realtec),
    // Whac-a-Critter - Mallet Legend
    (0xffff, 0xf863, Realtec),
    // Earth Defense
    (0xffff, 0x44fb, Realtec),
    // Tom Clown
    (0x0000, 0xc0cd, Realtec),
    // 1800-in-1
    (0x3296, 0x2370, Menu),
    // Golden Mega 250-in-1
    (0xe43c, 0x886f, Golden),
    // RADICA
    (
        0x0000,
        0x2326,
        Radica {
            wide: false,
            resets: true,
        },
    ),
    // RADICA
    (
        0x24f4,
        0xfc84,
        Radica {
            wide: false,
            resets: false,
        },
    ),
    // RADICA
    (
        0xd951,
        0x78d0,
        Radica {
            wide: false,
            resets: false,
        },
    ),
    // RADICA
    (
        0x0000,
        0x1f25,
        Radica {
            wide: false,
            resets: false,
        },
    ),
    // RADICA
    (
        0x1add,
        0xa838,
        Radica {
            wide: false,
            resets: false,
        },
    ),
    // RADICA
    (
        0x104f,
        0x32e9,
        Radica {
            wide: false,
            resets: false,
        },
    ),
    // RADICA
    (
        0x0000,
        0x1f7f,
        Radica {
            wide: true,
            resets: false,
        },
    ),
    // Tenchi wo Kurau III: Sangokushi Gaiden - Chinese Fighter
    (0x9490, 0x8180, Latches { paged: true }),
    // Top Fighter
    (0x4eb9, 0x5d8b, Scrambler { registers: true }),
    // Soul Edge VS Samurai Spirits
    (0x00ff, 0x5d34, Scrambler { registers: true }),
    // Mulan
    (0x0404, 0x1b40, Scrambler { registers: true }),
    // Pocket Monsters II
    (0x47f9, 0x17e5, Scrambler { registers: true }),
    // Lion King 3
    (0x0000, 0x507c, Scrambler { registers: true }),
    // Super King Kong 99
    (0x0000, 0x7d6e, Scrambler { registers: true }),
    // Super Donkey Kong 99
    (0x0000, 0x16dc, Scrambler { registers: true }),
    // Gunfight 3-in-1
    (0x0000, 0x6ff8, Scrambler { registers: true }),
    // Pokemon Stadium
    (0x0000, 0x843c, Scrambler { registers: false }),
    // Tekken 3 Special
    (0x0000, 0xc2f0, Adder),
    // Lion King 2
    (0xffff, 0x1d9b, Latches { paged: false }),
    // Squirell King
    (0x0000, 0x8ec8, Latches { paged: false }),
    // Tiny Toon Adventures 3
    (0x2020, 0xed9c, Latches { paged: false }),
    // Barver Battle Saga - Tai Kong Zhan Shi
    (0x30b9, 0x1c2a, Latches { paged: false }),
    // Shui Hu Zhuan
    (0x6001, 0x0211, Latches { paged: false }),
    // Feng Shen Ying Jie Chuan
    (0xffff, 0x5d98, Latches { paged: false }),
    // Shui Hu: Feng Yun Zhuan
    (0x3332, 0x872b, Latches { paged: false }),
    // Chao Ji Da Fu Weng
    (0xa697, 0xa697, Fixed(&[])),
    // Aq Renkan Awa - A Q Lian Huan Pao
    (0x8104, 0x0517, Fixed(&[])),
    // Tun Shi Tian Di III
    (0x0000, 0x9c5e, Fixed(&[(0x400046, 0xab)])),
    // Chao Ji Mahjong Club
    (
        0x0000,
        0x2d5c,
        FixedHigh(&[(0x400000, 0x90), (0x400002, 0xd3)]),
    ),
    // Ma Jiang Qing Ren: Ji Ma Jiang Zhi
    (0x0000, 0x7037, Fixed(&[(0x400000, 0x90), (0x401000, 0xd3)])),
    // Du Shen Zhi Meng Huan Poker
    (0x0000, 0x3b95, Fixed(&[(0x400000, 0x90), (0x401000, 0xd3)])),
    // Feng Kuang Tao Hua Yuan
    (0x0000, 0x9dc4, Fixed(&[(0x400000, 0x90), (0x401000, 0xd3)])),
    // Zhan Qi - Chinese Battle Chess
    (0x0000, 0x4704, Fixed(&[(0x400000, 0x90), (0x401000, 0xd3)])),
    // Jiu Ji Ma Jiang II: Ye Yan Bian
    (0x0c44, 0xba81, FixedHigh(&[(0x400006, 0x00)])),
    // Shi Liu Zhang Ma Jiang - 16 Tiles Mahjong
    (
        0xfb40,
        0x4bed,
        FixedHigh(&[(0x400002, 0xaa), (0x400006, 0xf0)]),
    ),
    // Shi Liu Zhang Ma Jiang II - 16 Tiles Mahjong II
    (0xffff, 0x0903, FixedHigh(&[(0x400004, 0xc9)])),
    // Lei Dian Chuan Shuo II - Thunderbolt II
    (
        0x0000,
        0x1585,
        FixedHigh(&[
            (0x400000, 0x55),
            (0x400002, 0x0f),
            (0x400004, 0xaa),
            (0x400006, 0xf0),
        ]),
    ),
    // Chao Ji Poker
    (
        0xffff,
        0xd7b0,
        Fixed(&[
            (0x400000, 0x55),
            (0x400002, 0x0f),
            (0x400004, 0xaa),
            (0x400006, 0xf0),
        ]),
    ),
    // Super Bubble Bobble
    (0x0000, 0x16cd, Fixed(&[(0x400000, 0x55), (0x400002, 0x0f)])),
    // San Guo Yan Yi: Huo Shao Chi Bi - The Battle of Red Cliffs
    (
        0x0000,
        0xed61,
        Fixed(&[
            (0x400000, 0x55),
            (0x400002, 0x0f),
            (0x400004, 0xaa),
            (0x400006, 0xf0),
        ]),
    ),
    // Huan Le Tao Qi Shu - Smart Mouse
    (
        0x0000,
        0x1a28,
        Fixed(&[
            (0x400000, 0x55),
            (0x400002, 0x0f),
            (0x400004, 0xaa),
            (0x400006, 0xf0),
        ]),
    ),
    // Sichuan Style Mahjong
    (
        0x0000,
        0x71e1,
        Fixed(&[
            (0x400000, 0x55),
            (0x400002, 0x0f),
            (0x400004, 0xaa),
            (0x400006, 0xf0),
        ]),
    ),
    // Hei Tao 2 - Super Big 2
    (
        0x0000,
        0x5843,
        Fixed(&[
            (0x400000, 0x55),
            (0x400002, 0x0f),
            (0x400004, 0xaa),
            (0x400006, 0xf0),
        ]),
    ),
    // Mighty Morphin Power Rangers - The Fighting Edition
    (
        0x0000,
        0x2288,
        Fixed(&[
            (0x400000, 0x55),
            (0x400002, 0x0f),
            (0x400004, 0xc9),
            (0x400006, 0x18),
        ]),
    ),
    // Ling Huan Dao Shi - Super Magican
    (
        0x0080,
        0x3dba,
        Fixed(&[
            (0x400000, 0x55),
            (0x400002, 0x0f),
            (0x400004, 0xc9),
            (0x400006, 0x18),
        ]),
    ),
    // Ya-Se Chuanshuo
    (
        0xffff,
        0xd472,
        Fixed(&[
            (0x400000, 0x63),
            (0x400002, 0x98),
            (0x400004, 0xc9),
            (0x400006, 0x18),
        ]),
    ),
    // Meng Huan Shui Guo Pan - 777 Casino
    (
        0x0000,
        0xf8d9,
        Fixed(&[
            (0x400000, 0x63),
            (0x400002, 0x98),
            (0x400004, 0xc9),
            (0x400006, 0x18),
        ]),
    ),
    // Wu Kong Wai Zhuan
    (
        0x0000,
        0x19ff,
        Fixed(&[
            (0x400000, 0x63),
            (0x400002, 0x98),
            (0x400004, 0xc9),
            (0x400006, 0x18),
        ]),
    ),
    // Soul Blade
    (
        0x0000,
        0x0c5b,
        Fixed(&[
            (0x400000, 0x63),
            (0x400002, 0x98),
            (0x400004, 0xc9),
            (0x400006, 0xf0),
        ]),
    ),
    // Shi San Zhang Ma Jiang: Zhong Guo Mei Nv Pian
    (
        0xffff,
        0xd41d,
        Fixed(&[
            (0x400000, 0x63),
            (0x400002, 0x98),
            (0x400004, 0xc9),
            (0x400006, 0xf0),
        ]),
    ),
    // Rockman X3
    (
        0xffff,
        0x6fdd,
        Fixed(&[
            (0x400000, 0x63),
            (0x400002, 0x98),
            (0x400004, 0xc9),
            (0x400006, 0xf0),
        ]),
    ),
    // King of Fighter 98
    (0x0000, 0xd0a0, Halves(0xaa, 0xf0)),
    // Rock Heaven
    (0x6cca, 0x2395, Fixed(&[(0x500008, 0x50)])),
    // Rock World
    (0x3547, 0xa3da, Fixed(&[(0x500008, 0x50), (0x500208, 0xa0)])),
    // Rockman X3
    (
        0x0000,
        0x9d0e,
        Fixed(&[(0xa13000, 0x0c), (0x400004, 0xc9), (0x400006, 0xf0)]),
    ),
    // Dragon Ball Final Bout
    (0xc65a, 0xc65a, Fixed(&[(0xa13000, 0x00)])),
    // Yi Men Ying Lie: Yang Jia Jiang - Yang Warrior Family
    (0x0000, 0x96b0, Fixed(&[(0xa13000, 0x00)])),
    // Super Mario 2 1998
    (0xffff, 0x0474, Fixed(&[(0xa13000, 0x0a)])),
    // Super Mario World
    (0x2020, 0xb4eb, Fixed(&[(0xa13000, 0x1c)])),
    // King of Fighter 99
    (0x0000, 0x021e, Halver),
    // Pocket Monster
    (0xd6fc, 0x1eb1, Halver),
    // Pocket Monster
    (
        0xd6fc,
        0x6319,
        Fixed(&[(0xa13000, 0x14), (0xa13002, 0x01), (0xa1303e, 0x1f)]),
    ),
    // A Bug's Life
    (
        0x7f7f,
        0x2aad,
        Fixed(&[(0xa13000, 0x28), (0xa13002, 0x01), (0xa1303e, 0x1f)]),
    ),
    // Game no Kanzume Otokuyou
    (0x0000, 0xf9d1, Writable),
    // Top Shooter
    (0xffff, 0x3632, TopShooter),
];
