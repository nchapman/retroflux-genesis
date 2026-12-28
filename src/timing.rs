//! Television timing, from Genesis Plus GX 51348f6 core/{system.h,loadrom.c,
//! genesis.c,vdp_ctrl.c} and core/cd_hw/scd.c.
//! Copyright (C) 1998-2003 Charles Mac Donald, 2007-2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
use crate::region::Region;

/// Master clocks in a scanline, on every console.
pub(crate) const LINE: u64 = 3420;
const NTSC_FRAME: u64 = 262 * LINE;
const PAL_FRAME: u64 = 313 * LINE;
pub(crate) const LONGEST_FRAME: u64 = PAL_FRAME;

/// A frame of the default timing.
#[cfg(test)]
pub(crate) const FRAME: u64 = NTSC_FRAME;

/// A console's crystal and the number of scanlines its video chip counts. Both
/// follow the region, but the lines can be switched on their own.
///
/// This is wiring rather than state, so snapshots leave it out and only load
/// into a machine that has the same. The divisions are by constants because
/// they are on busy paths.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Timing {
    pal_clock: bool,
    pal_lines: bool,
}

impl Timing {
    /// `fifty` picks the frame rate instead of the region.
    pub const fn new(region: Region, fifty: Option<bool>) -> Self {
        let pal_clock = region.version() & 0x40 != 0;
        Self {
            pal_clock,
            pal_lines: match fifty {
                Some(fifty) => fifty,
                None => pal_clock,
            },
        }
    }

    /// Bits that tell apart the snapshots of machines that differ in this.
    pub const fn tag(self) -> u8 {
        (self.pal_lines as u8) << 5 | (self.pal_clock as u8) << 6
    }

    pub const fn is_pal(self) -> bool {
        self.pal_lines
    }

    /// Master clocks in a second.
    pub const fn clock(self) -> u64 {
        if self.pal_clock {
            53_203_424
        } else {
            53_693_175
        }
    }

    pub const fn lines(self) -> u16 {
        if self.pal_lines { 313 } else { 262 }
    }

    /// Master clocks in a frame.
    pub const fn frame(self) -> u64 {
        if self.pal_lines {
            PAL_FRAME
        } else {
            NTSC_FRAME
        }
    }

    /// How far into its frame a time is.
    #[inline]
    pub const fn phase(self, at: u64) -> u64 {
        if self.pal_lines {
            at % PAL_FRAME
        } else {
            at % NTSC_FRAME
        }
    }

    /// Wrap a count of scanlines.
    #[inline]
    pub const fn line(self, count: u64) -> u16 {
        (if self.pal_lines {
            count % 313
        } else {
            count % 262
        }) as u16
    }

    /// The last line that the vertical counter reports before it jumps back,
    /// for a picture of that many rows.
    pub const fn last_count(self, rows: u16) -> u16 {
        match (rows, self.pal_lines) {
            (224, false) => 0xea,
            (224, true) => 0x102,
            (240, false) => 0x106,
            (240, true) => 0x10a,
            (_, false) => 0xda,
            (_, true) => 0xf2,
        }
    }

    /// The line that the vertical counter shows.
    pub const fn count(self, line: u16, rows: u16) -> u16 {
        if line > self.last_count(rows) {
            line.wrapping_sub(self.lines())
        } else {
            line
        }
    }

    /// When the main CPU starts: consoles without a boot ROM release /VRES in
    /// active line 159, or 132 with 313 lines (GX gen_reset). The 68000's
    /// clock is aligned first, even in consoles that only have a Z80.
    pub const fn power_on(self) -> u64 {
        let line = if self.pal_lines {
            313 - 192 + 132
        } else {
            262 - 192 + 159
        };
        (line * LINE + 1004) / 7 * 7
    }

    /// The Sega CD's 50 MHz cycles in a scanline.
    pub const fn cd_line(self) -> u64 {
        if self.pal_clock { 3214 } else { 3184 }
    }

    /// Convert master clocks to the Sega CD's.
    #[inline]
    pub const fn to_cd(self, main: u64) -> u64 {
        if self.pal_clock {
            main * 3214 / LINE
        } else {
            main * 3184 / LINE
        }
    }

    /// Convert the Sega CD's clocks to master clocks.
    #[inline]
    pub const fn main_time(self, cd: u64) -> u64 {
        if self.pal_clock {
            cd * LINE / 3214
        } else {
            cd * LINE / 3184
        }
    }

    /// The Sega CD's cycles in a frame.
    pub const fn cd_frame(self) -> u64 {
        self.lines() as u64 * self.cd_line()
    }

    pub fn frames_per_second(self) -> f64 {
        self.clock() as f64 / f64::from(self.lines()) / LINE as f64
    }

    /// Width of a pixel over its height on a television, for a picture drawn
    /// with this many master clocks to each pixel.
    pub fn pixel_aspect(self, divider: u32) -> f64 {
        // The rate at which a television samples square pixels.
        let square = if self.pal_lines {
            14_750_000.
        } else {
            135_000_000. / 11.
        };
        let dots = self.clock() as f64 / f64::from(divider);
        square / dots / 2.
    }
}

/// Where a console was sold, and its timing if someone switched it.
#[derive(Clone, Copy)]
pub(crate) struct Locale {
    pub region: Region,
    pub timing: Timing,
}

impl From<Region> for Locale {
    fn from(region: Region) -> Self {
        Self::new(region, None)
    }
}

impl Locale {
    pub const fn new(region: Region, fifty: Option<bool>) -> Self {
        Self {
            region,
            timing: Timing::new(region, fifty),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_region_sets_the_clock_and_the_switch_only_the_lines() {
        let parts = |region, fifty| {
            let timing = Timing::new(region, fifty);
            (timing.clock(), timing.lines())
        };
        assert_eq!(parts(Region::America, None), (53_693_175, 262));
        assert_eq!(parts(Region::Europe, None), (53_203_424, 313));
        assert_eq!(parts(Region::JapanPal, None), (53_203_424, 313));
        assert_eq!(parts(Region::Europe, Some(false)), (53_203_424, 262));
        assert_eq!(parts(Region::Japan, Some(true)), (53_693_175, 313));
    }

    #[test]
    fn every_combination_has_its_own_tag() {
        let mut tags: Vec<_> = [Region::America, Region::Europe]
            .into_iter()
            .flat_map(|r| [Some(false), Some(true)].map(|f| Timing::new(r, f).tag()))
            .collect();
        tags.sort_unstable();
        assert_eq!(tags, [0, 32, 64, 96]);
    }

    #[test]
    fn the_vertical_counter_jumps_so_that_it_ends_at_255() {
        for region in [Region::America, Region::Europe] {
            let timing = Timing::new(region, None);
            for rows in [192, 224, 240] {
                let last = timing.last_count(rows);
                assert_eq!(timing.count(last, rows), last);
                // An NTSC frame is too short for a jump with 240 rows, so
                // the picture rolls.
                if (rows, timing.is_pal()) != (240, false) {
                    assert_eq!(timing.count(timing.lines() - 1, rows) as u8, 255);
                }
            }
        }
    }

    #[test]
    fn the_sega_cd_keeps_its_own_clock() {
        for region in [Region::America, Region::Europe] {
            let timing = Timing::new(region, None);
            let exact = 50_000_000. * LINE as f64 / timing.clock() as f64;
            assert_eq!(timing.cd_line(), exact as u64);
            assert_eq!(timing.to_cd(timing.frame()), timing.cd_frame());
            assert_eq!(timing.main_time(timing.cd_frame()), timing.frame());
        }
    }
}
