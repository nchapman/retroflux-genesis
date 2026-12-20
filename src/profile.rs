//! Per-thread work counters. Drain after each SDK step, outside the timing build.
//! No instrumentation is part of the guest's state or the default export.

use std::cell::Cell;

// Generate both the fields and their capture labels. Keep only the applicable
// hardware's series, including idle buckets, so missing devices aren't zeros.
macro_rules! counters {
    ($($group:ident { $($key:ident: $label:literal),+ $(,)? })+) => {
        #[derive(Default)]
        pub(crate) struct Work {
            family: Cell<Family>,
            $($(pub(crate) $key: Cell<u64>,)+)+
        }

        impl Work {
            fn clear(&self) {
                self.family.set(Family::Fixture);
                READ_ROWS.with(|rows| rows.iter().for_each(|bits| bits.set(0)));
                $($(self.$key.set(0);)+)+
            }

            $(fn $group(&self, out: &mut Vec<(&'static str, u64)>) {
                $(out.push(($label, self.$key.get()));)+
            })+
        }
    };
}

counters! {
    fixture {
        forward: "dist.bar.direction.forward",
        reverse: "dist.bar.direction.reverse",
    }
    shared {
        z80: "z80.dispatch",
        halt: "z80.halt",
        interrupt: "z80.interrupt",
        video_sync: "vdp.advance",
        active: "dist.video.rows.active",
        blank: "dist.video.rows.blank",
        sprites: "video.sprite_rows",
        mapped: "video.mapped_pixels",
        data: "vdp.data_writes",
        control: "vdp.control_writes",
        psg: "psg.writes",
        edges: "psg.transitions",
    }
    md {
        main: "m68k.dispatch",
        stopped: "m68k.idle",
        irq: "m68k.interrupt",
        stall: "m68k.wait_ticks",
        short_read: "dist.bus.access.read8",
        long_read: "dist.bus.access.read16",
        short_write: "dist.bus.access.write8",
        long_write: "dist.bus.access.write16",
        external: "dma.external_words",
        internal: "dma.internal_steps",
        tiles: "video.tile_rows",
        reused: "video.row_reuse",
        changed: "video.vram_changes",
        fm: "fm.writes",
        batches: "fm.batches",
        samples: "fm.samples",
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Family {
    #[default]
    Fixture,
    Eight,
    Genesis,
}

pub(crate) fn select(family: Family) {
    WORK.with(|work| {
        if work.family.get() != family {
            work.clear();
            work.family.set(family);
        }
    });
}

// One bit per physical four-byte pattern row, independent of palette,
// interlace and orientation. Initially cold for each observed step.
thread_local! {
    static READ_ROWS: [Cell<u64>; 256] = const { [const { Cell::new(0) }; 256] };
    pub(crate) static WORK: Work = Work::default();
}

pub(crate) fn pattern_read(row: usize) {
    READ_ROWS.with(|rows| {
        let bits = &rows[row / 64];
        let bit = 1 << (row % 64);
        if bits.get() & bit != 0 {
            count!(reused);
        }
        bits.set(bits.get() | bit);
    });
}

pub(crate) fn pattern_changed(word: usize) {
    count!(changed);
    READ_ROWS.with(|rows| {
        let row = word / 2;
        let bits = &rows[row / 64];
        bits.set(bits.get() & !(1 << (row % 64)));
    });
}

pub(crate) fn bar_step(reverse: bool) {
    select(Family::Fixture);
    if reverse {
        count!(reverse);
    } else {
        count!(forward);
    }
}

/// Discard startup or pre-roll work before the first selected step.
pub fn reset() {
    WORK.with(Work::clear);
}

/// Return counts for the current thread since the previous drain or hardware
/// family change. Drain between sessions even if both use the same hardware.
pub fn take() -> Vec<(&'static str, u64)> {
    WORK.with(|work| {
        let mut values = Vec::new();
        if work.family.get() != Family::Fixture {
            work.shared(&mut values);
            if work.family.get() == Family::Genesis {
                work.md(&mut values);
            }
        } else {
            work.fixture(&mut values);
        }
        work.clear();
        values
    })
}
