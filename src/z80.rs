//! NMOS Z80, ported from Genesis Plus GX core/z80 at
//! 51348f65738b0c75f4b8b4488fbc67645e3769af. Changed: original Rust
//! checked instruction families, timed prefix and interrupt boundaries, per-instance
//! registers and state codec.
//! Credits: Juergen Buchmueller (Portable Z80), Eke-Eke (GX changes).

/*****************************************************************************
 *
 *   z80.c
 *   Portable Z80 emulator V3.9
 *
 *   Copyright Juergen Buchmueller, all rights reserved.
 *
 *   - This source code is released as freeware for non-commercial purposes.
 *   - You are free to use and redistribute this code in modified or
 *     unmodified form, provided you list me in the credits.
 *   - If you modify this source code, you must add a notice to each modified
 *     source file that it has been changed.  If you're a nice person, you
 *     will clearly mark each change too.  :)
 *   - If you wish to use this for commercial purposes, please contact me at
 *     pullmoll@t-online.de
 *   - The author of this copywritten work reserves the right to change the
 *     terms of its usage and license at any time, including retroactively
 *   - This entire notice must remain in the source code.
 *
 *   TODO:
 *    - If LD A,I or LD A,R is interrupted, P/V flag gets reset, even if IFF2
 *      was set before this instruction
 *    - Ideally, the tiny differences between Z80 types should be supported,
 *      currently known differences:
 *       - LD A,I/R P/V flag reset glitch is fixed on CMOS Z80
 *       - OUT (C),0 outputs 0 on NMOS Z80, $FF on CMOS Z80
 *       - SCF/CCF X/Y flags is ((flags | A) & 0x28) on SGS/SHARP/ZiLOG NMOS Z80,
 *         (flags & A & 0x28) on NEC NMOS Z80, other models unknown.
 *         However, people from the Speccy scene mention that SCF/CCF X/Y results
 *         are inconsistant and may be influenced by I and R registers.
 *      This Z80 emulator assumes a ZiLOG NMOS model.
 *
 *   Additional changes [Eke-Eke]:
 *    - Removed z80_burn function (unused)
 *    - Discarded multi-chip support (unused)
 *    - Fixed cycle counting for FD and DD prefixed instructions
 *    - Fixed behavior of chained FD and DD prefixes (R register should be only incremented by one
 *    - Implemented cycle-accurate INI/IND (needed by SMS emulation)
 *    - Fixed Z80 reset
 *    - Made SZHVC_add & SZHVC_sub tables statically allocated
 *    - Fixed compiler warning when BIG_SWITCH is defined
 *   Changes in 3.9:
 *    - Fixed cycle counts for LD IYL/IXL/IYH/IXH,n [Marshmellow]
 *    - Fixed X/Y flags in CCF/SCF/BIT, ZEXALL is happy now [hap]
 *    - Simplified DAA, renamed MEMPTR (3.8) to WZ, added TODO [hap]
 *    - Fixed IM2 interrupt cycles [eke]
 *   Changes in 3.8 [Miodrag Milanovic]:
 *   - Added MEMPTR register (according to informations provided
 *     by Vladimir Kladov
 *   - BIT n,(HL) now return valid values due to use of MEMPTR
 *   - Fixed BIT 6,(XY+o) undocumented instructions
 *   Changes in 3.7 [Aaron Giles]:
 *   - Changed NMI handling. NMIs are now latched in set_irq_state
 *     but are not taken there. Instead they are taken at the start of the
 *     execute loop.
 *   - Changed IRQ handling. IRQ state is set in set_irq_state but not taken
 *     except during the inner execute loop.
 *   - Removed x86 assembly hacks and obsolete timing loop catchers.
 *   Changes in 3.6:
 *   - Got rid of the code that would inexactly emulate a Z80, i.e. removed
 *     all the #if Z80_EXACT #else branches.
 *   - Removed leading underscores from local register name shortcuts as
 *     this violates the C99 standard.
 *   - Renamed the registers inside the Z80 context to lower case to avoid
 *     ambiguities (shortcuts would have had the same names as the fields
 *     of the structure).
 *   Changes in 3.5:
 *   - Implemented OTIR, INIR, etc. without look-up table for PF flag.
 *     [Ramsoft, Sean Young]
 *   Changes in 3.4:
 *   - Removed Z80-MSX specific code as it's not needed any more.
 *   - Implemented DAA without look-up table [Ramsoft, Sean Young]
 *   Changes in 3.3:
 *   - Fixed undocumented flags XF & YF in the non-asm versions of CP,
 *     and all the 16 bit arithmetic instructions. [Sean Young]
 *   Changes in 3.2:
 *   - Fixed undocumented flags XF & YF of RRCA, and CF and HF of
 *     INI/IND/OUTI/OUTD/INIR/INDR/OTIR/OTDR [Sean Young]
 *   Changes in 3.1:
 *   - removed the REPEAT_AT_ONCE execution of LDIR/CPIR etc. opcodes
 *     for readabilities sake and because the implementation was buggy
 *     (and I was not able to find the difference)
 *   Changes in 3.0:
 *   - 'finished' switch to dynamically overrideable cycle count tables
 *   Changes in 2.9:
 *   - added methods to access and override the cycle count tables
 *   - fixed handling and timing of multiple DD/FD prefixed opcodes
 *   Changes in 2.8:
 *   - OUTI/OUTD/OTIR/OTDR also pre-decrement the B register now.
 *     This was wrong because of a bug fix on the wrong side
 *     (astrocade sound driver).
 *   Changes in 2.7:
 *    - removed z80_vm specific code, it's not needed (and never was).
 *   Changes in 2.6:
 *    - BUSY_LOOP_HACKS needed to call change_pc() earlier, before
 *    checking the opcodes at the new address, because otherwise they
 *    might access the old (wrong or even NULL) banked memory region.
 *    Thanks to Sean Young for finding this nasty bug.
 *   Changes in 2.5:
 *    - Burning cycles always adjusts the ICount by a multiple of 4.
 *    - In REPEAT_AT_ONCE cases the R register wasn't incremented twice
 *    per repetition as it should have been. Those repeated opcodes
 *    could also underflow the ICount.
 *    - Simplified TIME_LOOP_HACKS for BC and added two more for DE + HL
 *    timing loops. I think those hacks weren't endian safe before too.
 *   Changes in 2.4:
 *    - z80_reset zaps the entire context, sets IX and IY to 0xffff(!) and
 *    sets the Z flag. With these changes the Tehkan World Cup driver
 *    _seems_ to work again.
 *   Changes in 2.3:
 *    - External termination of the execution loop calls z80_burn() and
 *    z80_vm_burn() to burn an amount of cycles (R adjustment)
 *    - Shortcuts which burn CPU cycles (BUSY_LOOP_HACKS and TIME_LOOP_HACKS)
 *    now also adjust the R register depending on the skipped opcodes.
 *   Changes in 2.2:
 *    - Fixed bugs in CPL, SCF and CCF instructions flag handling.
 *    - Changed variable EA and ARG16() function to UINT32; this
 *    produces slightly more efficient code.
 *    - The DD/FD XY CB opcodes where XY is 40-7F and Y is not 6/E
 *    are changed to calls to the X6/XE opcodes to reduce object size.
 *    They're hardly ever used so this should not yield a speed penalty.
 *   New in 2.0:
 *    - Optional more exact Z80 emulation (#define Z80_EXACT 1) according
 *    to a detailed description by Sean Young which can be found at:
 *      http://www.msxnet.org/tech/z80-documented.pdf
 *****************************************************************************/
/*
Unless otherwise explicitly stated, all code in Genesis Plus GX is released
under the following license:

Copyright (c) 1998-2003 Charles MacDonald
Copyright (c) 2007-2026 Eke-Eke
Some portions copyright Nicola Salmoria and the MAME team
All rights reserved.

Redistribution and use of this code or any derivative works are permitted
provided that the following conditions are met:

* Redistributions may not be sold, nor may they be used in a commercial
product or activity.

* Redistributions that are modified from the original source must include the
complete source code, including the source code for all components used by a
binary built from the modified sources. However, as a special exception, the
source code distributed need not include anything that is normally distributed
(in either source or binary form) with the major components (compiler, kernel,
and so on) of the operating system on which the executable runs, unless that
component itself accompanies the executable.

* Redistributions must reproduce the above copyright notice, this list of
conditions and the following disclaimer in the documentation and/or other
materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR CONTRIBUTORS BE
LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
POSSIBILITY OF SUCH DAMAGE.

*/

use retroflux_state::{self as state, State};

mod alu;
mod base;
mod extended;
#[cfg(test)]
mod tests;
mod toolkit;

const S: u8 = 0x80;
const Z: u8 = 0x40;
const XY: u8 = 0x28;
const H: u8 = 0x10;
const PV: u8 = 4;
const N: u8 = 2;
const C: u8 = 1;

/// Absolute master ticks at the completion of each transfer.
pub(crate) trait Bus {
    #[cfg(feature = "diagnostics")]
    fn trace_pc(&mut self, _pc: Option<u16>) {}
    // Some boards arbitrate data transfers after the full opcode cost,
    // rather than at the individual memory cycle. Does not include repeats.
    fn data_phase(&mut self, _at: u64) {}
    fn fetch(&mut self, at: u64, addr: u16) -> u8 {
        self.read(at, addr)
    }
    fn read(&mut self, at: u64, addr: u16) -> u8;
    fn write(&mut self, at: u64, addr: u16, value: u8);
    fn input(&mut self, at: u64, port: u16) -> u8;
    fn output(&mut self, at: u64, port: u16, value: u8);
    fn irq(&self) -> bool;
    /// The program read or set the refresh counter, which `waits_since` ignores.
    fn refresh_used(&mut self) {}
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Index {
    Hl,
    Ix,
    Iy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Z80 {
    pub(crate) ticks: u64,
    pc: u16,
    sp: u16,
    a: u8,
    f: u8,
    bc: u16,
    de: u16,
    hl: u16,
    ix: u16,
    iy: u16,
    wz: u16,
    shadow: [u16; 4], // AF', BC', DE', HL'
    i: u8,
    r: u8,
    im: u8,
    iff1: bool,
    iff2: bool,
    after_ei: bool,
    halted: bool,
    pending_nmi: bool,
}

impl Default for Z80 {
    fn default() -> Self {
        Self {
            ticks: 0,
            pc: 0,
            sp: 0,
            a: 0,
            f: Z,
            bc: 0,
            de: 0,
            hl: 0,
            ix: 0,
            iy: 0,
            wz: 0,
            shadow: [0; 4],
            i: 0,
            r: 0,
            im: 0,
            iff1: false,
            iff2: false,
            after_ei: false,
            halted: false,
            pending_nmi: false,
        }
    }
}

impl State for Z80 {
    const SIZE: usize = u64::SIZE + 13 * u16::SIZE + 3 * u8::SIZE + 5 * bool::SIZE;

    fn encode(&self, w: &mut state::Writer<'_>) -> state::Result<()> {
        w.write(&self.ticks)?;
        w.write(&[
            self.pc,
            self.sp,
            self.af(),
            self.bc,
            self.de,
            self.hl,
            self.ix,
            self.iy,
            self.wz,
        ])?;
        w.write(&self.shadow)?;
        w.write(&[self.i, self.r, self.im])?;
        w.write(&[
            self.iff1,
            self.iff2,
            self.after_ei,
            self.halted,
            self.pending_nmi,
        ])
    }

    fn decode(r: &mut state::Reader<'_>) -> state::Result<Self> {
        let ticks = r.read()?;
        let [pc, sp, af, bc, de, hl, ix, iy, wz]: [u16; 9] = r.read()?;
        let [a, f] = af.to_be_bytes();
        let shadow = r.read()?;
        let [i, r_reg, im] = r.read()?;
        if im > 2 {
            return Err(state::Error::new(
                r.position() - 1,
                state::Kind::Invalid {
                    field: "Z80 interrupt mode",
                    value: im,
                },
            ));
        }
        let [iff1, iff2, after_ei, halted, pending_nmi] = r.read()?;
        Ok(Self {
            ticks,
            pc,
            sp,
            a,
            f,
            bc,
            de,
            hl,
            ix,
            iy,
            wz,
            shadow,
            i,
            r: r_reg,
            im,
            iff1,
            iff2,
            after_ei,
            halted,
            pending_nmi,
        })
    }
}

impl Z80 {
    /// Reset leaves the register file and stack pointer intact.
    pub(crate) fn reset(&mut self) {
        self.pc = 0;
        self.wz = 0;
        self.i = 0;
        self.r = 0;
        self.im = 0;
        self.iff1 = false;
        self.iff2 = false;
        self.halted = false;
        self.after_ei = false;
        self.pending_nmi = false;
    }
    /// The board supplies the power-on stack for BIOS-less startup.
    pub(crate) fn set_stack(&mut self, sp: u16) {
        self.sp = sp;
    }

    /// What the Genesis leaves behind before it hands over to a Master System
    /// cartridge.
    pub(crate) fn hand_over(&mut self) {
        self.hl = 0xe001;
        self.sp = 0xdfff;
        self.r = 4;
    }

    pub(crate) fn nmi(&mut self) {
        self.pending_nmi = true;
    }

    /// One instruction, one block iteration, one HALT fetch, or interrupt entry.
    pub(crate) fn pc(&self) -> u16 {
        self.pc
    }

    /// Whether the instructions since `before` led back to the same state: HALT,
    /// or a loop that waits. A loop that uses the refresh counter is not one.
    #[inline]
    pub(crate) fn waits_since(&self, before: &Self) -> bool {
        self.pc == before.pc
            && self.ticks != before.ticks
            && *self
                == Self {
                    ticks: self.ticks,
                    r: self.r,
                    ..*before
                }
    }

    /// Repeat the instructions since `before`, which `waits_since` accepts. The
    /// caller must know that they had no side effects, and that nothing they
    /// can notice happens until then.
    pub(crate) fn repeat(&mut self, before: &Self, passes: u64) {
        self.ticks += passes * (self.ticks - before.ticks);
        let refreshes = self.r.wrapping_sub(before.r).wrapping_mul(passes as u8);
        self.r = (self.r & 0x80) | (self.r.wrapping_add(refreshes) & 0x7f);
    }

    /// Repeat a wait since `before` for as long as it fits before `end`.
    pub(crate) fn wait_in_place(&mut self, before: &Self, end: u64) {
        if self.ticks < end && self.waits_since(before) {
            self.repeat(before, (end - self.ticks) / (self.ticks - before.ticks));
        }
    }

    pub(crate) fn step(&mut self, bus: &mut impl Bus) {
        let special = self.pending_nmi | self.halted | self.after_ei || self.iff1 && bus.irq();
        if special && !self.step_out_of_line(bus) {
            return;
        }
        #[cfg(feature = "diagnostics")]
        bus.trace_pc(Some(self.pc));
        let start = self.pc;
        self.refresh();
        let op = self.fetch(bus);
        count!(z80);
        if matches!(op, 0xcb | 0xdd | 0xed | 0xfd) {
            self.prefixed(bus, op, start);
        } else {
            self.base(bus, op, Index::Hl);
        }
    }

    /// Take an interrupt or repeat a HALT, unless the step is an instruction
    /// after all.
    #[inline(never)]
    fn step_out_of_line(&mut self, bus: &mut impl Bus) -> bool {
        // Only this boundary samples IRQ. EI protects the entire next prefix
        // chain, but neither a subsequent block iteration nor an NMI.
        if self.pending_nmi || (self.iff1 && !self.after_ei && bus.irq()) {
            #[cfg(feature = "diagnostics")]
            bus.trace_pc(None);
            self.interrupt(bus);
            count!(interrupt);
            return false;
        }
        self.after_ei = false;
        if self.halted {
            // Keep PC at the return address while HALT refetches its own byte.
            let start = self.pc.wrapping_sub(1);
            #[cfg(feature = "diagnostics")]
            bus.trace_pc(Some(start));
            self.refresh();
            self.wait(4);
            count!(halt);
            bus.fetch(self.ticks, start);
            return false;
        }
        true
    }

    /// Kept apart from the rest, which can then take HL for granted.
    #[inline(never)]
    fn prefixed(&mut self, bus: &mut impl Bus, mut op: u8, start: u16) {
        let mut index = Index::Hl;
        loop {
            // Every prefix is a timed fetch. GX refreshes only once more for
            // a chain of DD/FD bytes, and the last one selects the index.
            let next = match op {
                0xdd => Index::Ix,
                0xfd => Index::Iy,
                0xed => {
                    self.refresh();
                    let code = self.fetch(bus);
                    return self.ed(bus, code);
                }
                0xcb if index != Index::Hl => {
                    // Both d and the final opcode are ordinary three-T reads.
                    let addr = self.displaced(bus, index);
                    let code = self.byte(bus);
                    self.wait(2);
                    return self.cb(bus, code, Some(addr));
                }
                0xcb => {
                    self.refresh();
                    let code = self.fetch(bus);
                    return self.cb(bus, code, None);
                }
                _ => return self.base(bus, op, index),
            };
            if index == Index::Hl {
                self.refresh();
            }
            index = next;
            // Yield after one complete pass through prefix-only memory.
            if self.pc == start {
                return;
            }
            op = self.fetch(bus);
        }
    }

    fn interrupt(&mut self, bus: &mut impl Bus) {
        self.halted = false;
        self.iff1 = false;
        self.pc = if std::mem::take(&mut self.pending_nmi) {
            // Preserve IFF2 for RETN, even when NMI interrupts an EI delay.
            self.wait(5);
            self.push(bus, self.pc);
            0x66
        } else {
            self.iff2 = false;
            self.wait(7);
            self.push(bus, self.pc);
            // Sega drives FF: RST 38 in IM0, low vector byte in IM2.
            // Read the vector *after* both stack writes, even on overlap.
            if self.im == 2 {
                self.read_word(bus, u16::from_be_bytes([self.i, 0xff]))
            } else {
                0x38
            }
        };
        self.wz = self.pc;
    }

    fn wait(&mut self, cycles: u64) {
        self.ticks = self.ticks.wrapping_add(cycles * 15);
    }

    fn refresh(&mut self) {
        self.r = (self.r & 0x80) | (self.r.wrapping_add(1) & 0x7f);
    }

    fn fetch(&mut self, bus: &mut impl Bus) -> u8 {
        self.wait(1);
        self.byte(bus)
    }

    fn byte(&mut self, bus: &mut impl Bus) -> u8 {
        let addr = self.pc;
        self.pc = self.pc.wrapping_add(1);
        self.wait(3);
        bus.fetch(self.ticks, addr)
    }

    fn word(&mut self, bus: &mut impl Bus) -> u16 {
        u16::from_le_bytes([self.byte(bus), self.byte(bus)])
    }

    fn read(&mut self, bus: &mut impl Bus, addr: u16) -> u8 {
        self.wait(3);
        bus.read(self.ticks, addr)
    }

    fn write(&mut self, bus: &mut impl Bus, addr: u16, value: u8) {
        self.wait(3);
        bus.write(self.ticks, addr, value);
    }

    fn read_word(&mut self, bus: &mut impl Bus, addr: u16) -> u16 {
        bus.data_phase(self.ticks.wrapping_add(6 * 15));
        u16::from_le_bytes([self.read(bus, addr), self.read(bus, addr.wrapping_add(1))])
    }

    fn write_word(&mut self, bus: &mut impl Bus, addr: u16, value: u16) {
        bus.data_phase(self.ticks.wrapping_add(6 * 15));
        let [lo, hi] = value.to_le_bytes();
        self.write(bus, addr, lo);
        self.write(bus, addr.wrapping_add(1), hi);
    }

    fn push(&mut self, bus: &mut impl Bus, value: u16) {
        let [hi, lo] = value.to_be_bytes();
        self.sp = self.sp.wrapping_sub(1);
        self.write(bus, self.sp, hi);
        self.sp = self.sp.wrapping_sub(1);
        self.write(bus, self.sp, lo);
    }

    fn pop(&mut self, bus: &mut impl Bus) -> u16 {
        let value = self.read_word(bus, self.sp);
        self.sp = self.sp.wrapping_add(2);
        value
    }

    fn displaced(&mut self, bus: &mut impl Bus, index: Index) -> u16 {
        let displacement = self.byte(bus) as i8;
        self.wz = self
            .index(index)
            .wrapping_add_signed(i16::from(displacement));
        self.wz
    }

    fn index(&self, index: Index) -> u16 {
        match index {
            Index::Hl => self.hl,
            Index::Ix => self.ix,
            Index::Iy => self.iy,
        }
    }

    fn pair_mut(&mut self, pair: u8, index: Index) -> &mut u16 {
        match pair {
            0 => &mut self.bc,
            1 => &mut self.de,
            2 => match index {
                Index::Hl => &mut self.hl,
                Index::Ix => &mut self.ix,
                Index::Iy => &mut self.iy,
            },
            3 => &mut self.sp,
            _ => unreachable!(),
        }
    }

    fn af(&self) -> u16 {
        u16::from_be_bytes([self.a, self.f])
    }
}
