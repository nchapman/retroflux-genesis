//! Mode 4's extended raster belongs to the next frame. Only GG crops it.
mod support;

use native_retroflux_genesis::Core;
use retroflux_sdk::Content;

#[test]
fn restore_across_genesis_width_changes_waits_for_presentation() {
    let mut rom = vec![0; 0x8000];
    rom[4..8].copy_from_slice(&0x200u32.to_be_bytes());
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    rom[0x200..0x212].copy_from_slice(&[
        0x33, 0xfc, 0x81, 0x44, 0, 0xc0, 0, 4, 0x33, 0xfc, 0x8c, 0x81, 0, 0xc0, 0, 4, 0x60, 0xfe,
    ]);
    let mut host = support::host::<Core>(Content::Bytes(&rom)).unwrap();
    let cold = host.capture_state().unwrap();
    host.run_frames(3).unwrap();
    assert_eq!(host.video.last_frame().unwrap().width, 320);
    host.restore_state(&cold).unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(host.video.last_frame().unwrap().width, 256);
}

#[test]
fn later_models_extend_the_raster_and_the_lcd_stays_cropped() {
    // GX vdp_sms_ctrl_w enables extended modes only after the original SMS.
    // Read the vertical counter into work RAM continuously through frame end.
    for (mode, last) in [(0x10, 223), (0x08, 239u8)] {
        for (region, system, size, counter) in [
            (0x4c, "sms", (256, 192), 191),
            (0x4c, "auto", (256, u32::from(last) + 1), last),
            (0x6c, "auto", (160, 144), last),
        ] {
            let mut rom = vec![0; 0x8000];
            rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
            rom[0x7fff] = region;
            let program = [
                0x3e, 6, 0xd3, 0xbf, 0x3e, 0x80, 0xd3, 0xbf, 0x3e, mode, 0xd3, 0xbf, 0x3e, 0x81,
                0xd3, 0xbf, 0xdb, 0x7e, 0x32, 1, 0xc0, 0x18, 0xf9,
            ];
            rom[..program.len()].copy_from_slice(&program);
            let choices = [("retroflux_genesis_system", system)];
            let mut host = support::host_with::<Core>(Content::Bytes(&rom), &choices).unwrap();
            host.run_frames(1).unwrap();
            let state = host.capture_state().unwrap();
            for _ in 0..2 {
                host.run_frames(2).unwrap();
                let frame = host.video.last_frame().unwrap();
                assert_eq!((frame.width, frame.height), size);
                assert_eq!(host.session().system_ram()[1], counter);
                host.restore_state(&state).unwrap();
            }
        }
    }
}
