# Genesis Plus GX Rust port

Behavior and timing are ported from [Genesis Plus GX 1.7.4, revision
51348f65738b0c75f4b8b4488fbc67645e3769af](https://github.com/ekeeke/Genesis-Plus-GX/tree/51348f65738b0c75f4b8b4488fbc67645e3769af).
These are modified implementations in Rust, not the upstream release.

See [the complete upstream license and notices](LICENSE-Genesis-Plus-GX.txt).
The default terms prohibit sale and commercial use and require complete
corresponding source for redistribution of modifications, including components
used to build binaries subject to the stated system exception. File-specific
terms also apply. The Retroflux SDK notice is separate.

- System, memory, cartridge and I/O: `core/{loadrom,system,genesis,mem68k,memz80,io_ctrl}.c`, `core/cart_hw/{sms_cart,md_cart,sram}.c`, `core/input_hw/{gamepad,graphic_board,lightgun,mouse,paddle,sportspad,teamplayer,terebi_oekaki,xe_1ap}.c`, and `libretro/libretro.c`. Copyright (C) 1998–2003 Charles Mac Donald; (C) 2007–2019, 2007–2025, 2007–2026 Eke-Eke (Genesis Plus GX).
- Genesis I²C EEPROM: `core/cart_hw/eeprom_i2c.c` (X24C01, X24C02 and 24C02–24C65 devices; Sega, EA, Acclaim and Codemasters board identifiers and wiring; header fallback), Copyright (C) 2007–2026 Eke-Eke (Genesis Plus GX).
- Genesis cartridge boards: the checksum table, copy protection and page switches in `core/cart_hw/md_cart.c`; flash memory in `core/cart_hw/flash_cfi.c`, Copyright (C) 2025–2026 Eke-Eke (Genesis Plus GX); SPI EEPROM in `core/cart_hw/eeprom_spi.c`, Copyright (C) 2012–2026 Eke-Eke (Genesis Plus GX).
- Lock-on devices: `core/cart_hw/ggenie.c` and `core/cart_hw/areplay.c`, based on documentation by Charles Mac Donald, and `core/cart_hw/md_cart.c`. Copyright (C) 2009–2026 Eke-Eke (Genesis Plus GX).
- Game Gear Microwire EEPROM: `core/cart_hw/eeprom_93c.c`, Copyright (C) 2011–2026 Eke-Eke (Genesis Plus GX). Board identifiers from `core/cart_hw/sms_cart.c` at the revision above.
- Sega Virtua Processor: `core/cart_hw/svp/{ssp16,svp}.c`, (c) Copyright 2008, Grazvydas "notaz" Ignotas, modified for Genesis Plus GX by Eke-Eke. Free for non-commercial use; commercial use requires separate licensing terms. The full notice is in [src/svp.rs](src/svp.rs).
- YM2413 FM sound: `core/sound/ym2413.c`, Copyright (C) 2002 Jarek Burczynski, modified for Genesis Plus GX by Eke-Eke. The full notice is in [src/ym2413.rs](src/ym2413.rs).
- Sega Pico tablet and pages: `core/mem68k.c` and `libretro/libretro.c`, Copyright (C) 2007–2026 Eke-Eke (Genesis Plus GX). The speech chip's registers and interrupt aren't in Genesis Plus GX. They follow the hardware as documented by MAME's `src/mame/sega/segapico.cpp` (David Haywood) and PicoDrive's `pico/pico` (notaz, irixxxx), without code from either.
- Sega CD: `core/cd_hw/{scd,cdc,cdd,gfx,pcm,cd_cart}.c`, `core/m68k/s68kcpu.c` and the CD parts of `core/mem68k.c`, Copyright (C) 2012–2026 Eke-Eke (Genesis Plus GX). The second 68000 shares the notices in [src/m68k.rs](src/m68k.rs). Disc changes follow `libretro/libretro.c`. CHD and CUE images are read with `retroflux-disc` (MIT), which uses `chd` (BSD-3-Clause). Ogg Vorbis audio is decoded with `lewton` (MIT or Apache-2.0), not the Tremor library that Genesis Plus GX has.
- Z80: `core/z80/z80.c`, Portable Z80 emulator, Copyright Juergen Buchmueller, modified for Genesis Plus GX by Eke-Eke. Free for non-commercial use with this credit. The full notice is in [src/z80.rs](src/z80.rs).
- 68000: `core/m68k`, from Musashi, Copyright 1998–2001 Karl Stenerud, modified for Genesis Plus GX by Eke-Eke. Free for non-commercial use; other terms must be negotiated with its author. The full notice is in [src/m68k/NOTICE](src/m68k/NOTICE).
- YM2612 FM sound: `core/sound/ym2612.c`, from MAME's `fm.c`, Copyright (C) 2001–2003 Jarek Burczynski and (C) 1998 Tatsuyuki Satoh, MultiArcadeMachineEmulator development, modified for Genesis Plus GX by Eke-Eke. See [src/ym2612.rs](src/ym2612.rs).
- Sound resampling: `core/sound/blip_buf.c`, Copyright (C) 2003–2009 Shay Green, modified for Genesis Plus GX by Eke-Eke. GNU Lesser General Public License 2.1 or later; see [src/sound/blip.rs](src/sound/blip.rs).
- Video: `core/vdp_ctrl.c` and `core/vdp_render.c`, Copyright (C) 1998–2003 Charles Mac Donald; (C) 2007–2026 Eke-Eke (Genesis Plus GX); (C) 2022 AlexKiri (enhanced vscroll mode rendering function).

Individual Rust modules list further upstream files, contributors, modifications and notices.
