"""Compare the core with Genesis Plus GX on random programs in lock-on devices.

Each program poses as the ROM of a Game Genie, an Action Replay or Sonic &
Knuckles, with a random cartridge attached. From work RAM, it uses the device
and the cartridge at random, then shows what it read as tiles. Lab compares
the pictures. The same seed always makes the same programs.

    mise run fuzz:lock-on -- --count 400 --seed 7

Needs the trusted cores in retroflux.local.toml and a current build:export.
Codes at odd addresses, and past the end of a ROM, are left out: they aren't
possible with the real device, and GX writes them somewhere by accident.
"""

import struct
import sys

import fuzz_8bit
import fuzz_boards
from fuzz_boards import PAGE, read8, read16, word, write8, write16

# This core's option, GX's, then the size of the ROM and its two file names.
DEVICES = {
    "genie": ("game-genie", "game genie", 0x8000, "ggenie.bin", "ggenie.bin"),
    "replay": ("action-replay", "action replay (pro)", 0x8000, "areplay_32k.bin", "areplay.bin"),
    "pro": ("action-replay", "action replay (pro)", 0x10000, "areplay_64k.bin", "areplay.bin"),
    "pro-2": ("action-replay", "action replay (pro)", 0x10000, "areplay_64k.bin", "areplay.bin"),
    "knuckles": ("sonic-and-knuckles", "sonic & knuckles", 0x200000, "sk.bin", "sk.bin"),
}
CARTRIDGES = [
    ("plain", 0x08, {}),
    ("plain", 0x10, {}),
    ("plain", 0x20, {}),
    ("plain", 0x40, {}),
    ("ram", 0x20, {0x1B0: b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x3f\xff"}),
    ("sonic-3", 0x20, {
        0x150: b"SONIC THE HEDGEHOG 3",
        0x1B0: b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x03\xff",
    }),
    ("sonic-2", 0x10, {0x150: b"SONIC THE             HEDGEHOG 2"}),
    ("ssf", 0x40, {0x100: b"SEGA SSF        "}),
    ("three-megabytes", 0x30, {}),
]


class Program(fuzz_boards.Program):
    def __init__(self, seed, number):
        import random

        self.random = random.Random(f"lock-on/{seed}/{number}")
        self.device = list(DEVICES)[number % len(DEVICES)]
        self.kind, self.pages, self.fields = self.random.choice(CARTRIDGES)
        self.sums = None
        self.latch = self.pages <= 0x20 and self.kind not in ("sonic-2", "sonic-3")
        self.name = f"{number:05}-{self.device}-{self.kind}"
        self.rom = self.build()
        self.attached = self.build_device()

    def place(self):
        """Somewhere in the cartridge's half of the address space."""
        return self.below(0x40) * PAGE + self.offset()

    def look(self):
        a = self.random.choice([self.offset(), self.offset(), self.place()])
        return self.random.choice([read16(a & ~1), read8(a)])

    def step(self):
        if self.chance(3):
            return self.switch()
        if self.chance(2):
            return self.look()
        return getattr(self, self.device.split("-")[0])()

    def switch(self):
        if self.kind == "ssf":
            return b"" if self.latch else self.write(0xA130F2 + self.below(7) * 2, self.below(8))
        value = self.below(4)
        self.latch = bool(value & 1)
        return write8(0xA130F1, value)

    def genie(self):
        some = self.below
        code = 2 + 3 * some(6)
        mirror = some(0x400) * 0x40
        if self.chance(3):
            # Mostly leave the lock, which ends the setup.
            mode = some(4) << 9 | some(0x40) | (0x100 if self.chance(12) else 0)
            return write16(mirror, mode) + self.look()
        if self.chance(6):
            return self.write(mirror + 2, some(0x10000)) + read16(2)
        if self.chance(4):
            return write8(mirror + code * 2 + 4 + some(2), some(256))
        a = some(self.pages) * PAGE + self.offset() & ~1
        # Two codes often share an address.
        a = 0x8000 if self.chance(4) else a
        high = some(4) << 14 | a >> 16
        setup = write16(mirror + code * 2, high) + write16(mirror + code * 2 + 2, a)
        return setup + write16(mirror + code * 2 + 4, some(0x10000)) + read16(a)

    def replay(self):
        some = self.below
        register = 0x10000 + some(16) * 2
        value = 0xFFFF if self.chance(12) else some(0xFFFF)
        return self.random.choice([write16, write8])(register, value) + self.look()

    def pro(self):
        some = self.below
        page, start = (0x42, 0x10006) if self.device == "pro" else (0x60, 0x100078)
        a = page * PAGE + some(0x40)
        if self.chance(12):
            start += some(4) * 0x100 if page == 0x60 else 0
            return write16(start, 0xFFFF) + self.look()
        if self.chance(5):
            return write8(start + 1, 0xFF) + write16(start, some(0xFFFF)) + self.look()
        write = self.random.choice([write16(a & ~1, some(0x10000)), write8(a, some(256))])
        return write + read16(a & ~1) + read8(a)

    def knuckles(self):
        a = (0x20 + self.below(0x20)) * PAGE + self.offset()
        return self.random.choice([read16(a & ~1), read8(a), self.write(a, self.below(0x10000))])

    def build_device(self):
        size = DEVICES[self.device][2]
        rom = bytearray(self.random.randbytes(min(size, PAGE)) * max(1, size // PAGE))
        for page in range(size // PAGE):
            rom[page * PAGE] = page
        rom[0x100:0x200] = b" " * 0x100
        rom[0x100:0x110] = b"SEGA GENESIS    "
        rom[0x3C0:0x400] = bytes(0x40)
        stack = 0xFFFF00
        name = {
            "replay": b"ACTION REPLAY   ",
            "pro": b"ACTION REPLAY 2 ",
            "knuckles": b"SONIC & KNUCKLES",
        }.get(self.device)
        if name:
            rom[0x120:0x130] = name
        if self.device == "pro":
            stack = 0x42FF00
        if self.device == "pro-2":
            stack = 0x60FF00
            rom[0x3C6:0x3D6] = b"ACTION REPLAY II"
        rom[0:8] = struct.pack(">II", stack, 0x400)
        code = self.boot()
        assert len(code) < 0x1C00
        rom[0x400 : 0x400 + len(code)] = code
        return bytes(rom)

    def options(self):
        yield from super().options()
        yield from ("--candidate-option", f"retroflux_genesis_lock_on={DEVICES[self.device][0]}")
        yield from ("--reference-option", f"genesis_plus_gx_lock_on={DEVICES[self.device][1]}")

    def inputs(self, path):
        files = {name: self.attached for name in DEVICES[self.device][3:]}
        if self.device == "knuckles":
            chip = self.random.randbytes(PAGE)
            files["sk2chip.bin"] = b"".join(bytes(b ^ i for b in chip) for i in range(4))
        arguments = []
        for name, data in files.items():
            file = path.with_suffix(f".{name}")
            file.write_bytes(data)
            arguments += ["--firmware", f"{name}={file}"]
        return arguments + ["--frames", str(fuzz_8bit.FRAMES)]


if __name__ == "__main__":
    sys.exit(fuzz_8bit.main(Program, __doc__))
