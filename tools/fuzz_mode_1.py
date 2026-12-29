"""Compare the core with Genesis Plus GX on cartridges that use a Sega CD.

Each program starts from a random cartridge above a unit whose BIOS is random
data. From work RAM, it gives the sub CPU a program that answers it, uses the
unit's memory and registers and the cartridge's at random, then shows what it
read as tiles. Lab compares the pictures. The same seed always makes the same
programs.

    mise run fuzz:mode-1 -- --count 400 --seed 7

Needs the trusted cores in retroflux.local.toml and a current build:export.
Some things that GX gets wrong are left out. It repeats the cartridge rather
than the unit's RAM from $440000 and $640000, transfers from RAM that the sub
CPU has read whatever the main CPU is about to run, and byte reads of the
stopwatch only change once a frame.
"""

import struct
import sys

import fuzz_8bit
import fuzz_boards
from fuzz_boards import PAGE, read8, read16, word, write8, write16

RAM = b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x3f\xff"
CARTRIDGES = [
    ("plain", 0x08, {}),
    ("plain", 0x20, {}),
    ("plain", 0x40, {}),
    ("plain", 0x80, {}),
    ("ram", 0x20, {0x1B0: RAM}),
    ("ssf", 0x40, {0x100: b"SEGA SSF        "}),
    ("titled", 0x20, {0x120: b"FLUX"}),
    ("sf-001", 0x20, {0x180: b"GM SF-001"}),
]
UNIT = 0x400000
GATE = 0xA12000
# Copy the main CPU's words to the sub CPU's, count, and swap word RAM.
SUB = [
    0x31F8, 0x8010, 0x8020,  # MOVE.W $ff8010,$ff8020
    0x31F8, 0x8012, 0x8022,  # MOVE.W $ff8012,$ff8022
    0x5278, 0x8024,  # ADDQ.W #1,$ff8024
    0x3038, 0x8014,  # MOVE.W $ff8014,D0
    0x0200, 0x0007,  # ANDI.B #7,D0
    0x11C0, 0x8003,  # MOVE.B D0,$ff8003
    0x60E2,  # BRA
]


class Program(fuzz_boards.Program):
    def __init__(self, seed, number):
        import random

        self.random = random.Random(f"mode-1/{seed}/{number}")
        self.kind, self.pages, self.fields = CARTRIDGES[number % len(CARTRIDGES)]
        if self.kind != "titled":
            self.fields = self.fields | {0x190: b"JC"}
        self.sums = None
        self.latch = self.pages <= 0x20
        self.name = f"{number:05}-{self.kind}-{self.pages:02x}"
        # Whether the two CPUs swap word RAM, or the main one keeps it.
        self.swaps = self.chance(2)
        self.bios = self.random.randbytes(0x20000)
        self.rom = self.build()

    def body(self):
        # The sub CPU needs vectors before it starts.
        code = write16(GATE, 2)
        code += write16(GATE + 2, 2) if self.swaps else b""
        program = [0, 0x4000, 0, 0x200], SUB if self.swaps else [*SUB[:8], 0x60EE]
        for at, words in zip((0, 0x200), program):
            for i, value in enumerate(words):
                code += write16(UNIT + 0x20000 + at + i * 2, value)
        code += write16(GATE, 1)
        self.setup = code
        return super().body()

    def step(self):
        if self.setup:
            code, self.setup = self.setup, b""
            return code
        if self.chance(4):
            return super().step()
        return self.random.choice([self.memory, self.memory, self.register, self.register, self.dma])()

    def address(self):
        while True:
            a = super().address()
            repeated = a >= UNIT + 0x40000 and (a & 0x20000 or a & 0x200000)
            if not UNIT <= a < 0x800000 or not repeated or a & 0x3C0000 == 0x200000:
                return a

    def place(self):
        some = self.below
        window = self.random.choice([0, 0x20000, 0x200000, 0x200000, 0x220000])
        if window == 0 and self.chance(4):
            window = some(8) * 0x40000
        near = self.random.choice([0, 0x70, 0x300, 0x4000, 0x10000, 0x1FFE0])
        return UNIT + window + near + some(16)

    def memory(self):
        a = self.place()
        if a - UNIT in range(0x20000, 0x20400):
            a += 0x1000  # Leave the sub CPU's program alone.
        looks = [read16(a & ~1), read8(a)]
        if self.chance(2):
            return self.write(a, self.below(0x10000)) + self.random.choice(looks)
        return self.random.choice(looks)

    def register(self):
        some = self.below
        if self.chance(3):
            words = self.random.choice([0x10, 0x12, *([0x14] if self.swaps else []), 0x16, 0x1E, 0x0E, 0x06])
            return write16(GATE + words, some(0x10000)) + read16(GATE + 0x20 + some(4) * 2)
        if self.chance(4) and self.swaps:
            return write8(GATE + 3, some(256)) + read16(GATE + 2)
        if self.chance(6):
            return write8(GATE + 1, self.random.choice([0, 1, 1, 1, 2, 3])) + read16(GATE)
        if self.chance(6):
            return write8(GATE, 1)
        register = self.random.choice([i for i in range(0x40) if i >> 1 != 6])
        a = GATE + register + (some(4) * 0x40 if self.chance(4) else 0)
        words = [read16(GATE + 0xC), read16(a & ~1), read16(a & ~1)]
        return self.random.choice([*words, read8(a), read8(a)])

    def dma(self):
        """Copy from the unit or the cartridge to video RAM and read it back."""
        some = self.below
        source = some(0x40) * PAGE + self.offset() & ~1
        if self.chance(2):
            source = UNIT + self.offset() & ~1
            source += 0 if self.swaps else 0x200000 + some(4) * PAGE
        length = 2 + some(6)
        half = source >> 1
        control = 0xC00004
        code = b""
        for register, value in (
            (1, 0x14), (15, 2), (19, length), (20, 0),
            (21, half & 0xFF), (22, half >> 8 & 0xFF), (23, half >> 16 & 0x7F),
        ):
            code += write16(control, 0x8000 | register << 8 | value)
        code += write16(control, 0x4000) + write16(control, 0x0083)
        code += write16(control, 0) + write16(control, 3)
        return code + read16(0xC00000) * length

    def inputs(self, path):
        file = path.with_suffix(".bios.bin")
        file.write_bytes(self.bios)
        return ["--firmware", f"bios_CD_U.bin={file}", "--frames", str(fuzz_8bit.FRAMES)]


if __name__ == "__main__":
    sys.exit(fuzz_8bit.main(Program, __doc__))
