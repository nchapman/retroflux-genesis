//! 8-bit boards that can't be told apart by their contents alone, from the game
//! list in Genesis Plus GX 51348f6 core/cart_hw/sms_cart.c.
//! Copyright (C) 1998-2007 Charles MacDonald, 2007-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
//!
//! These are properties of the hardware sold with an image: which console it
//! needs, RAM on its board and the controller in its box. Images are named by CRC-32.
use crate::{model::Model, region::Region, sega8::Board, timing::Timing};

/// A console, its cartridge board and what is plugged into it.
#[derive(Clone, Copy)]
pub(crate) struct Kit {
    pub model: Model,
    pub expansion: Option<Expansion>,
    /// A board other than those that the image itself identifies.
    pub board: Option<Board>,
    pub controller: Option<Controller>,
    /// Whether the game alternates left and right pictures for shutter glasses.
    pub glasses: bool,
    pub region: Region,
    pub timing: Timing,
    /// Whether the console has the FM sound chip.
    pub fm: bool,
}

impl From<Model> for Kit {
    fn from(model: Model) -> Self {
        Self {
            model,
            expansion: None,
            board: None,
            controller: None,
            glasses: false,
            region: Region::America,
            timing: Timing::default(),
            fm: false,
        }
    }
}

impl Kit {
    /// Look up what an image needs. `fixed` keeps the requested console, except
    /// that a Game Gear always follows its cartridge into Master System mode.
    /// So do a region and an FM chip.
    pub fn for_image(
        rom: &[u8],
        requested: Model,
        fixed: bool,
        region: Option<Region>,
        fifty: Option<bool>,
        fm: Option<bool>,
    ) -> Self {
        let crc = crc32fast::hash(rom);
        let listed = model(crc)
            .filter(|&found| !fixed || (requested, found) == (Model::Gear, Model::GearSms));
        let model = listed.unwrap_or(requested);
        let region = region.unwrap_or_else(|| {
            if model == Model::MarkThree || (fm != Some(false) && japanese_fm(crc)) {
                Region::Japan
            } else {
                self::region(crc).unwrap_or(if model.is_sg() {
                    Region::America
                } else {
                    Region::of_eight_bit(rom)
                })
            }
        });
        // The Japanese Master System had the chip built in.
        let fm = fm.unwrap_or_else(|| {
            (requested.is_master() && region == Region::Japan) || supports_fm(crc)
        });
        Self {
            model,
            region,
            timing: Timing::new(region, fifty),
            fm: fm && model.takes_fm(),
            expansion: expansion(crc),
            board: board(crc),
            controller: controller(crc),
            glasses: glasses(crc),
        }
    }
}

/// RAM on an SG-1000 cartridge or adapter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Expansion {
    /// 2 KiB at $8000.
    Small,
    /// 8 KiB at $8000.
    Large,
    /// 8 KiB at $2000, over the ROM.
    Low,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Controller {
    /// Light gun, with the distance from the beam to the latched counter.
    Phaser(u8),
    /// Sold only in Japan. The export console drives its nibble clock.
    Paddle,
    SportsPad,
}

fn model(crc: u32) -> Option<Model> {
    Some(match crc {
        // Made for the first model. Some need the address masks that the
        // second dropped.
        0x01d6_7c0b | 0x05ea_5353 | 0x0c6f_ac4e | 0x0ca9_5637 | 0x0cb7_e21f | 0x0e33_3b6e
        | 0x1164_5549 | 0x1569_48f9 | 0x1890_f407 | 0x1a39_0b93 | 0x1c95_1f8e | 0x205c_aae8
        | 0x21a2_1352 | 0x22cc_a9bb | 0x2328_3f37 | 0x276a_a542 | 0x29bc_7fad | 0x2bcd_b8fa
        | 0x2f2e_3bc9 | 0x301a_59aa | 0x3084_cf11 | 0x3159_17d4 | 0x31b8_040b | 0x3275_9751
        | 0x3cff_6e80 | 0x4077_efd9 | 0x41c9_48bf | 0x42fc_47ee | 0x43de_f05d | 0x4752_cae7
        | 0x4847_bc91 | 0x4865_1325 | 0x48d4_4a13 | 0x4b05_1022 | 0x4cc1_1df9 | 0x4e68_4ec0
        | 0x516e_d32e | 0x51bd_14be | 0x5359_762d | 0x5589_d8d2 | 0x56bd_2455 | 0x56dc_b2d4
        | 0x58d5_fc48 | 0x5b5f_9106 | 0x5cbf_e997 | 0x5dab_fdc3 | 0x5fc7_4d2a | 0x6586_bd1f
        | 0x6605_d36a | 0x679e_1676 | 0x6bd5_c2bf | 0x6c82_7520 | 0x6d30_9ac5 | 0x70e8_9681
        | 0x79ac_8e7f | 0x7abc_70e9 | 0x7e0e_f8cb | 0x8132_ab2c | 0x861b_6e79 | 0x8715_62b0
        | 0x8cbe_f0c1 | 0x8ecd_201c | 0x908e_7524 | 0x91a0_fc4e | 0x91e9_3385 | 0x955a_009e
        | 0x98e4_ae4a | 0x9a8b_28ec | 0x9afa_b511 | 0x9e9d_eb18 | 0xa04c_f71a | 0xa3ef_13cb
        | 0xa485_2757 | 0xa4ac_35d8 | 0xa513_76fe | 0xa55d_89f3 | 0xa6fa_42d0 | 0xa908_cff5
        | 0xaa7d_6f45 | 0xaab6_7ec3 | 0xabd4_8ad2 | 0xac60_09a7 | 0xae92_0e4b | 0xb1da_6a30
        | 0xb52d_60c8 | 0xb746_a6f5 | 0xb81f_6fa5 | 0xb8b1_41f9 | 0xb9fd_f6d9 | 0xbb54_b6b0
        | 0xbba2_fe98 | 0xbba7_4147 | 0xbd1c_c7df | 0xbea2_7d5c | 0xbf04_11ad | 0xc0ce_19b1
        | 0xc138_96d5 | 0xc547_eb1b | 0xc722_fb42 | 0xc9dd_4e5f | 0xd11d_32e4 | 0xd298_89ad
        | 0xd6f4_3dda | 0xd8c4_165b | 0xda5a_7013 | 0xde9f_8517 | 0xdfb0_b161 | 0xe030_e66c
        | 0xe167_a561 | 0xe1ff_f1bb | 0xe421_e466 | 0xe42e_4998 | 0xe79b_b689 | 0xe7f6_2e6d
        | 0xe821_5c2e | 0xe851_1b08 | 0xe8b8_2066 | 0xe8ea_842c | 0xf97e_9875 | 0xf9db_b533
        | 0xfbe5_cfbb | 0xfbf9_6c81 | 0xff61_4eb3 => Model::Sms,
        0x08bf_3de3 | 0x643b_6b76 => Model::MarkThree,
        0x0730_1f83 | 0x47fa_618d | 0x5390_4167 | 0x7f66_7485 | 0x919b_4b6e | 0xf60e_71ec => {
            Model::Converter
        }
        0x01a2_d595 | 0x01ea_b89d | 0x10db_bef4 | 0x1d93_246e | 0x311d_2863 | 0x3382_d73f
        | 0x354b_ee78 | 0x4413_6a72 | 0x45f0_58d6 | 0x4762_e022 | 0x55f9_29ce | 0x5620_1996
        | 0x5984_0fd6 | 0x5e4b_454e | 0x5e7b_18c8 | 0x63a7_f906 | 0x6630_e5fd | 0x6f8e_46cf
        | 0x6fe4_48a5 | 0x76c5_bdfb | 0x7bb8_1e3d | 0x7d59_283b | 0x7eae_d675 | 0x89ef_cc22
        | 0x96e1_6fe4 | 0x98cf_1254 | 0x98f6_4975 | 0x9942_b69b | 0x9c76_fb3a | 0x9fa7_27a0
        | 0xa2f9_c7af | 0xaa14_0c9c | 0xab67_c6bd | 0xac2e_a669 | 0xad9f_f469 | 0xb620_7f0d
        | 0xb948_752e | 0xc838_1def | 0xc888_222b | 0xcacd_f759 | 0xcafd_2d83 | 0xcc52_1975
        | 0xd026_3024 | 0xd282_ef71 | 0xda8e_95a9 | 0xe532_716f | 0xe5f7_89b9 | 0xf037_ec00
        | 0xf4f8_48c2 | 0xfb16_3003 | 0xfb48_1971 => Model::GearSms,
        0x16f2_40d3 | 0x1d1a_0ca3 | 0x2233_97a1 | 0x281d_2888 | 0x29e0_47cc | 0x2e71_66d5
        | 0x306d_5f78 | 0x4041_4556 | 0x5cbd_1163 | 0x77db_4704 | 0x7c55_057c | 0x7f7f_009d
        | 0xc550_b4f0 | 0xc5a6_7b95 | 0xce56_48c3 | 0xdf7c_bfa5 | 0xe081_6bb7 | 0xfc87_463c => {
            Model::SgTwo
        }
        0x2e36_6ccf | 0x69fc_1494 | 0xaaac_12cf | 0xd2ed_d329 | 0xffc4_ee3f => Model::SgExpanded,
        _ => return None,
    })
}

/// Brazilian games that only play FM music on a Japanese console.
fn japanese_fm(crc: u32) -> bool {
    matches!(crc, 0x22cc_a9bb | 0x679e_1676)
}

fn region(crc: u32) -> Option<Region> {
    Some(match crc {
        0x00e9_809f | 0x05ea_5353 | 0x0696_5ed9 | 0x0730_1f83 | 0x08bf_3de3 | 0x092f_29d6
        | 0x0a77_fa5e | 0x0cde_0938 | 0x1164_5549 | 0x1569_48f9 | 0x16f2_40d3 | 0x18fb_98a3
        | 0x1929_49d5 | 0x1b3e_032e | 0x1b89_56d1 | 0x1d1a_0ca3 | 0x21a2_1352 | 0x2233_97a1
        | 0x281d_2888 | 0x29bc_7fad | 0x29e0_47cc | 0x2bcd_b8fa | 0x2e36_6ccf | 0x2e71_66d5
        | 0x306d_5f78 | 0x3159_17d4 | 0x3275_9751 | 0x3382_d73f | 0x354b_ee78 | 0x380d_7400
        | 0x38b3_a72f | 0x3c33_9d9e | 0x4041_4556 | 0x4088_eeb4 | 0x41c9_48bf | 0x4342_db9d
        | 0x4413_6a72 | 0x4455_25e2 | 0x4762_e022 | 0x4847_bc91 | 0x48d4_4a13 | 0x4cc1_1df9
        | 0x4e20_2aa2 | 0x5390_4167 | 0x55f9_29ce | 0x56bd_2455 | 0x5b5f_9106 | 0x5cbd_1163
        | 0x5e4b_454e | 0x5e7b_18c8 | 0x63a7_f906 | 0x643b_6b76 | 0x6586_bd1f | 0x6605_d36a
        | 0x660b_f6ec | 0x6630_e5fd | 0x69fc_1494 | 0x6d30_9ac5 | 0x6ebf_e1c3 | 0x6f8e_46cf
        | 0x6fe4_48a5 | 0x70e8_9681 | 0x71de_ba5a | 0x76c5_bdfb | 0x77db_4704 | 0x77ef_e84a
        | 0x7abc_70e9 | 0x7bb8_1e3d | 0x7c55_057c | 0x7cd5_1467 | 0x7d59_283b | 0x7e0e_f8cb
        | 0x7eae_d675 | 0x7f66_7485 | 0x7f7f_009d | 0x8132_ab2c | 0x81a3_6a4f | 0x82c0_9b57
        | 0x8333_c86e | 0x83f0_eede | 0x8715_62b0 | 0x89b7_9e77 | 0x89ef_cc22 | 0x8d2d_695d
        | 0x9195_c34c | 0x919b_4b6e | 0x9292_22c4 | 0x955a_009e | 0x96e1_6fe4 | 0x97d0_3541
        | 0x98af_0236 | 0x98cf_1254 | 0x98f6_4975 | 0x9942_b69b | 0x9afa_b511 | 0x9c76_fb3a
        | 0x9e9d_eb18 | 0xa04c_f71a | 0xa052_58f5 | 0xa67f_2a5c | 0xa6fa_42d0 | 0xa841_c0b7
        | 0xaa7d_6f45 | 0xaaac_12cf | 0xab07_ecd4 | 0xab67_c6bd | 0xac2e_a669 | 0xad9f_f469
        | 0xaf4f_14bc | 0xb1da_6a30 | 0xb620_7f0d | 0xb948_752e | 0xb9fd_f6d9 | 0xba5d_2776
        | 0xba5e_c0e3 | 0xbd1c_c7df | 0xbea2_7d5c | 0xbf04_11ad | 0xc0ac_6956 | 0xc0ce_19b1
        | 0xc29b_b8cd | 0xc550_b4f0 | 0xc5a6_7b95 | 0xc722_fb42 | 0xc766_01e0 | 0xc9dd_4e5f
        | 0xcacd_f759 | 0xcafd_2d83 | 0xce56_48c3 | 0xd026_3024 | 0xd11d_32e4 | 0xd282_ef71
        | 0xd2ed_d329 | 0xd305_6492 | 0xd816_9fe2 | 0xd8c4_165b | 0xd9ef_7d69 | 0xdd4a_661b
        | 0xdf7c_bfa5 | 0xe081_6bb7 | 0xe1ff_f1bb | 0xe316_c06d | 0xe421_e466 | 0xe532_716f
        | 0xe6ad_4d4b | 0xe6c9_c046 | 0xe8b8_2066 | 0xeb77_90de | 0xedb1_3847 | 0xf4f8_48c2
        | 0xf60e_71ec | 0xf89a_f3cc | 0xf9db_b533 | 0xfb16_3003 | 0xfba9_4148 | 0xfc87_463c
        | 0xffc4_ee3f => Region::Japan,
        0x0047_b615 | 0x1575_581d | 0x1b10_a951 | 0x1cbb_7bf1 | 0x2982_2980 | 0x2d48_c1d3
        | 0x332a_847d | 0x45c5_0294 | 0x5b3b_922c | 0x7242_0f38 | 0x85cf_c9c9 | 0x8813_514b
        | 0x96b3_f29e | 0x9f95_1756 | 0xa109_a6fe | 0xa577_ce46 | 0xb966_4ae1 | 0xc0e2_5d62
        | 0xc9db_f936 | 0xca1d_3752 | 0xd6f2_bfca | 0xf42e_145c | 0xf817_6918 => Region::Europe,
        0x01a2_d595 | 0x01d6_7c0b | 0x01ea_b89d | 0x0c6f_ac4e | 0x0ca9_5637 | 0x0cb7_e21f
        | 0x0e33_3b6e | 0x10db_bef4 | 0x143a_b50b | 0x152f_0dcc | 0x1890_f407 | 0x1a39_0b93
        | 0x1c95_1f8e | 0x1d93_246e | 0x205c_aae8 | 0x22cc_a9bb | 0x2306_aaf4 | 0x2328_3f37
        | 0x23ba_c434 | 0x276a_a542 | 0x2da8_e943 | 0x2f2e_3bc9 | 0x301a_59aa | 0x3084_cf11
        | 0x311d_2863 | 0x31b8_040b | 0x36eb_cd6d | 0x3ace_6335 | 0x3cff_6e80 | 0x3d8d_0dd6
        | 0x4077_efd9 | 0x42fc_47ee | 0x43de_f05d | 0x45f0_58d6 | 0x4752_cae7 | 0x47fa_618d
        | 0x4865_1325 | 0x4b05_1022 | 0x4e68_4ec0 | 0x516e_d32e | 0x51bd_14be | 0x5359_762d
        | 0x5589_d8d2 | 0x5620_1996 | 0x56dc_b2d4 | 0x578a_8a38 | 0x58d5_fc48 | 0x5984_0fd6
        | 0x5cbf_e997 | 0x5dab_fdc3 | 0x5e53_c7f7 | 0x5fc7_4d2a | 0x679e_1676 | 0x6bd5_c2bf
        | 0x6c82_7520 | 0x6caa_625b | 0x7298_1057 | 0x79ac_8e7f | 0x861b_6e79 | 0x8cbe_f0c1
        | 0x8ecd_201c | 0x908e_7524 | 0x91a0_fc4e | 0x91e9_3385 | 0x98e4_ae4a | 0x9a8b_28ec
        | 0x9fa7_27a0 | 0xa2f9_c7af | 0xa3ef_13cb | 0xa485_2757 | 0xa4ac_35d8 | 0xa513_76fe
        | 0xa55d_89f3 | 0xa908_cff5 | 0xaa14_0c9c | 0xaab6_7ec3 | 0xabd4_8ad2 | 0xac60_09a7
        | 0xae92_0e4b | 0xb52d_60c8 | 0xb746_a6f5 | 0xb81f_6fa5 | 0xb8b1_41f9 | 0xbb38_cfd7
        | 0xbb54_b6b0 | 0xbba2_fe98 | 0xbba7_4147 | 0xc138_96d5 | 0xc175_6bee | 0xc21e_6cd0
        | 0xc547_eb1b | 0xc597_ba5d | 0xc838_1def | 0xc888_222b | 0xcc52_1975 | 0xd298_89ad
        | 0xd6f4_3dda | 0xd9a7_f170 | 0xda5a_7013 | 0xda8e_95a9 | 0xdbe8_895c | 0xde9f_8517
        | 0xdfb0_b161 | 0xe030_e66c | 0xe167_a561 | 0xe42e_4998 | 0xe5f7_89b9 | 0xe79b_b689
        | 0xe7f6_2e6d | 0xe821_5c2e | 0xe851_1b08 | 0xe8ea_842c | 0xea5c_3a6f | 0xf037_ec00
        | 0xf7c5_24f6 | 0xf97e_9875 | 0xfab6_f52f | 0xfb48_1971 | 0xfbe5_cfbb | 0xfbf9_6c81
        | 0xff61_4eb3 | 0xff67_359b => Region::America,
        _ => return None,
    })
}

fn supports_fm(crc: u32) -> bool {
    matches!(
        crc,
        0x01d6_7c0b
            | 0x05ea_5353
            | 0x0730_1f83
            | 0x0c6f_ac4e
            | 0x0e33_3b6e
            | 0x1164_5549
            | 0x1569_48f9
            | 0x1890_f407
            | 0x1a39_0b93
            | 0x1c95_1f8e
            | 0x21a2_1352
            | 0x22cc_a9bb
            | 0x29bc_7fad
            | 0x2bcd_b8fa
            | 0x2f2e_3bc9
            | 0x301a_59aa
            | 0x3084_cf11
            | 0x31b8_040b
            | 0x3275_9751
            | 0x3cff_6e80
            | 0x4077_efd9
            | 0x42fc_47ee
            | 0x4752_cae7
            | 0x47fa_618d
            | 0x4847_bc91
            | 0x4865_1325
            | 0x48d4_4a13
            | 0x4cc1_1df9
            | 0x4e68_4ec0
            | 0x516e_d32e
            | 0x51bd_14be
            | 0x5589_d8d2
            | 0x56bd_2455
            | 0x58d5_fc48
            | 0x5b5f_9106
            | 0x5cbf_e997
            | 0x5dab_fdc3
            | 0x6586_bd1f
            | 0x6605_d36a
            | 0x679e_1676
            | 0x6bd5_c2bf
            | 0x6c82_7520
            | 0x70e8_9681
            | 0x79ac_8e7f
            | 0x7abc_70e9
            | 0x7e0e_f8cb
            | 0x8132_ab2c
            | 0x8715_62b0
            | 0x8cbe_f0c1
            | 0x8ecd_201c
            | 0x908e_7524
            | 0x91a0_fc4e
            | 0x955a_009e
            | 0x98e4_ae4a
            | 0x9a8b_28ec
            | 0x9afa_b511
            | 0x9e9d_eb18
            | 0xa04c_f71a
            | 0xa3ef_13cb
            | 0xa485_2757
            | 0xa4ac_35d8
            | 0xa513_76fe
            | 0xa55d_89f3
            | 0xa6fa_42d0
            | 0xaa7d_6f45
            | 0xaab6_7ec3
            | 0xabd4_8ad2
            | 0xac60_09a7
            | 0xae92_0e4b
            | 0xb1da_6a30
            | 0xb52d_60c8
            | 0xb746_a6f5
            | 0xb81f_6fa5
            | 0xb8b1_41f9
            | 0xb9fd_f6d9
            | 0xbb54_b6b0
            | 0xbba2_fe98
            | 0xbba7_4147
            | 0xbea2_7d5c
            | 0xbf04_11ad
            | 0xc0ce_19b1
            | 0xc138_96d5
            | 0xc547_eb1b
            | 0xc722_fb42
            | 0xd11d_32e4
            | 0xd298_89ad
            | 0xd6f4_3dda
            | 0xd8c4_165b
            | 0xde9f_8517
            | 0xdfb0_b161
            | 0xe030_e66c
            | 0xe1ff_f1bb
            | 0xe421_e466
            | 0xe7f6_2e6d
            | 0xe851_1b08
            | 0xe8b8_2066
            | 0xf97e_9875
            | 0xf9db_b533
            | 0xfbf9_6c81
            | 0xff61_4eb3
    )
}

fn expansion(crc: u32) -> Option<Expansion> {
    Some(match crc {
        0x1d1a_0ca3 | 0xaf4f_14bc => Expansion::Small,
        0x092f_29d6 => Expansion::Large,
        0x16f2_40d3 | 0x2233_97a1 | 0x281d_2888 | 0x29e0_47cc | 0x2e71_66d5 | 0x306d_5f78
        | 0x4041_4556 | 0x5cbd_1163 | 0x7c55_057c | 0xc550_b4f0 | 0xce56_48c3 | 0xdf7c_bfa5
        | 0xe081_6bb7 | 0xfc87_463c => Expansion::Low,
        _ => return None,
    })
}

fn board(crc: u32) -> Option<Board> {
    use Board::*;
    Some(match crc {
        0xdd4a_661b => Terebi,
        0xff67_359b => Sega,
        0x23ba_c434 => SegaPlain,
        0x0696_5ed9 | 0x0a77_fa5e | 0x4455_25e2 | 0x77ef_e84a | 0x83f0_eede | 0x9195_c34c
        | 0xa052_58f5 | 0xf89a_f3cc => Msx8k,
        0xe316_c06d => Nemesis,
        0x5e7b_18c8 => Msx16k,
        0x1929_49d5 => Korea8k,
        0x18fb_98a3 | 0x89b7_9e77 | 0x9292_22c4 | 0x97d0_3541 => Korea16k,
        0x01a2_d595 | 0x76c5_bdfb | 0x9fa7_27a0 | 0xfb48_1971 => Korea16kRam,
        0xa67f_2a5c => Multi16k,
        0xedb1_3847 => Multi2x16k,
        0x4e20_2aa2 | 0xa841_c0b7 | 0xba5d_2776 => Multi2x16kLow,
        0x5390_4167 | 0x7f66_7485 | 0xc0ac_6956 | 0xf60e_71ec => Multi16k32k,
        0x919b_4b6e => Multi16k32kRam,
        0x4342_db9d => Multi32k,
        0x1b89_56d1 | 0xd9ef_7d69 => Multi32k16k,
        0x00e9_809f | 0x4088_eeb4 | 0x6ebf_e1c3 | 0x81a3_6a4f | 0x82c0_9b57 | 0x8333_c86e
        | 0x8d2d_695d | 0x98af_0236 | 0xfba9_4148 => Hicom,
        0x0cde_0938 | 0x38b3_a72f | 0x660b_f6ec | 0xab07_ecd4 | 0xc29b_b8cd | 0xd305_6492
        | 0xe6ad_4d4b | 0xeb77_90de => Multi8k,
        0x380d_7400 | 0xba5e_c0e3 | 0xc766_01e0 => Multi4x8k,
        0x3c33_9d9e | 0xd816_9fe2 | 0xe6c9_c046 => Zemina4x8k,
        0x7cd5_1467 => Zemina16k32k,
        0x1b3e_032e => Hwasung,
        _ => return None,
    })
}

fn controller(crc: u32) -> Option<Controller> {
    Some(match crc {
        0x5359_762d | 0x5fc7_4d2a => Controller::Phaser(16),
        0x0ca9_5637 | 0x205c_aae8 | 0x2328_3f37 | 0x43de_f05d | 0x4b05_1022 | 0x56dc_b2d4
        | 0x79ac_8e7f | 0x861b_6e79 | 0x91e9_3385 | 0xa908_cff5 | 0xda5a_7013 | 0xe167_a561
        | 0xe79b_b689 | 0xe821_5c2e | 0xe8ea_842c | 0xfbe5_cfbb => Controller::Phaser(20),
        0x29bc_7fad | 0x3159_17d4 | 0xa6fa_42d0 | 0xf9db_b533 => Controller::Paddle,
        0x0cb7_e21f | 0x41c9_48bf | 0xe42e_4998 => Controller::SportsPad,
        _ => return None,
    })
}

fn glasses(crc: u32) -> bool {
    matches!(
        crc,
        0x1569_48f9
            | 0x31b8_040b
            | 0x43de_f05d
            | 0x4e68_4ec0
            | 0x56dc_b2d4
            | 0x58d5_fc48
            | 0x6bd5_c2bf
            | 0x8715_62b0
            | 0x8ecd_201c
            | 0xa3ef_13cb
            | 0xabd4_8ad2
            | 0xbba7_4147
            | 0xd6f4_3dda
            | 0xe79b_b689
            | 0xfbe5_cfbb
            | 0xfbf9_6c81
    )
}
