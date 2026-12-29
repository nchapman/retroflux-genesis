"""Compare the core with Genesis Plus GX on random Genesis cartridge boards.

Each program poses as a cartridge with special hardware. From work RAM, it
reads and writes the cartridge's memory and registers at random, then shows
what it read as tiles. Lab compares the pictures. The same seed always makes
the same programs.

    mise run fuzz:boards -- --count 400 --seed 7

Needs the trusted cores in retroflux.local.toml and a current build:export.
What GX does by accident is left out. Pages that switch while RAM covers them
stay RAM. Flash sectors with data in them swap their bytes when another takes
their place in the save, as does RAM after a game unlocks its ROM. And Sega's
latch upsets boards that have flash, or nothing, where it shows RAM.
"""

import re
import struct
import sys

import fuzz_8bit
from fuzz_8bit import ROOT

PAGE = 0x10000
NAMES = b"\x00\xa1\x30\xfd\x00\xa1\x30\xff"
LOG, LOG_BYTES = 0xFF8000, 0x1000

CATALOG = re.findall(
    r"\((0x\w+), (0x\w+), (\w+)", (ROOT / "src/mapper/catalog.rs").read_text()
)
HEADERS = [
    # Name, pages, then what the header says and where.
    ("plain", 0x10, {}),
    ("plain", 0x20, {}),
    ("plain", 0x30, {}),
    ("large", 0x50, {}),
    ("larger", 0x80, {}),
    ("largest", 0xA0, {}),
    ("ssf", 0x40, {0x100: b"SEGA SSF        "}),
    ("ssf-8m", 0x80, {0x100: b"SEGA SSF        "}),
    ("fighter", 0x50, {0x120: b"SUPER STREET FIGHTER2"}),
    ("fighter-4m", 0x40, {0x120: b"SUPER STREET FIGHTER2"}),
    ("asteborg", 0x80, {0x150: b"DEMONS OF ASTEBORG"}),
    ("serial", 0x80, {0x180: b"GM T-574023-00"}),
    ("sf-001", 0x40, {0x180: b"SF 00-001-00"}),
    ("sf-002", 0x40, {0x180: b"SF 00-002-00"}),
    ("sf-004", 0x20, {0x180: b"SF 00-004-00"}),
    ("escape", 0x40, {0x180: b"GM 00000000-42"}),
    ("coloco", 0x80, {0x150: b"COLOCODX"}),
    ("flash", 0x20, {0x1B0: b"FL\x00\x00\x00\x1e\x00\x00\x00\x1f\xff\xff"}),
    ("flash-high", 0x20, {0x1B0: b"FL\x00\x00\x00\x3f\x00\x00\x00\x3f\xff\xff"}),
    ("canon", 0x40, {0x200150: b"CANON"}),
    ("ram", 0x30, {0x1B0: b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x3f\xff"}),
    ("ram-high", 0x10, {0x1B0: b"RA\xf8\x20\x00\x90\x00\x01\x00\x90\x3f\xff"}),
    ("ram-reversed", 0x10, {0x1B0: b"RA\xf8\x20\x00\x30\x00\x00\x00\x20\x00\x00"}),
    ("ram-wide", 0x10, {0x1B0: b"RA\xf8\x20\x00\x20\x00\x00\x00\x3f\xff\xff"}),
    ("sonic-3", 0x20, {
        0x150: b"SONIC THE HEDGEHOG 3",
        0x1B0: b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x03\xff",
    }),
    ("sonic-2", 0x10, {0x150: b"SONIC THE             HEDGEHOG 2"}),
]
SUMS = {
    "mario": (0, 0xF894),
    "beggar": (0x8104, 0xAEAA),
    "mars": (0xCDF5, 0x603A),
    "earth": (0x6BD5, 0x1FEA),
}


def word(value):
    return struct.pack(">H", value & 0xFFFF)


def absolute(code, address):
    return word(code) + struct.pack(">I", address)


def write16(address, value):
    return word(0x33FC) + word(value) + struct.pack(">I", address)


def write8(address, value):
    return word(0x13FC) + word(value & 0xFF) + struct.pack(">I", address)


def read16(address):
    return absolute(0x3CF9, address)  # MOVE.W address,(A6)+


def read8(address):
    return absolute(0x1039, address) + b"\x1c\xc0\x1c\xc0"  # the byte twice


class Program(fuzz_8bit.Program):
    extension = "md"
    FLASH = {
        "escape": (0x3F,),
        "coloco": (0x7E, 0x7F),
        "flash": (0x1E, 0x1F),
        "flash-high": (0x3F,),
        "mars": (0x3F,),
        "earth": (0x3F,),
    }

    def __init__(self, seed, number):
        import random

        self.random = random.Random(f"{seed}/{number}")
        boards = len(CATALOG) + len(HEADERS) + len(SUMS)
        pick = number % boards
        self.fields, self.sums = {}, None
        if pick < len(CATALOG):
            header, total, self.kind = CATALOG[pick]
            self.sums = int(header, 16), int(total, 16)
            self.pages = {"Realtec": 8, "Radica": 0x40}.get(self.kind, 0x20)
        elif pick < len(CATALOG) + len(HEADERS):
            self.kind, self.pages, self.fields = HEADERS[pick - len(CATALOG)]
        else:
            self.kind = list(SUMS)[pick - len(CATALOG) - len(HEADERS)]
            self.sums = SUMS[self.kind]
            self.pages = 0x40 if self.kind in ("mars", "earth") else 0x10
            if self.pages == 0x40:
                self.fields = {
                    0x180: b"GM 00000000-00",
                    0x1B0: b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x03\xff",
                }
        self.name = f"{number:05}-{self.kind}"
        # GX shows RAM at power-on beyond small cartridges.
        self.latch = self.pages <= 0x20 and self.kind not in ("sonic-2", "sonic-3")
        self.rom = self.build()

    def offset(self):
        some = self.below
        near = self.random.choice([0, 0x100, 0x200, 0x8000, 0xD00, 0xE00, 0xF00, 0xFFE0])
        return near + some(16)

    def address(self):
        """Somewhere that some board answers."""
        some = self.below
        registers = [
            0x400000 + some(16),
            0x401000,
            0x400046,
            0x480000 + some(8) * PAGE,
            0x500008,
            0x500208,
            0x600000 + some(8),
            0x600000 + some(8) * PAGE + some(16),
            0x200040 + some(18),
            0x202000 + some(4),
            0x3F0000 + some(4),
        ]
        pages = max(0x80, self.pages)
        anywhere = some(pages) * PAGE + self.offset()
        slot = some(0x40) * PAGE + self.offset()
        rom = some(self.pages) * PAGE + self.offset()
        return self.random.choice([self.random.choice(registers), anywhere, slot, slot, rom])

    def switch(self):
        """A write of $a130xx."""
        some = self.below
        if self.kind in (*self.FLASH, "mario", "ram-reversed"):
            return b""
        if self.latch or self.chance(2):
            value = some(4)
            self.latch = bool(value & 1)
            return write8(0xA130F1, value)
        if self.chance(3):
            # Choosing the first page hides what GX repeats above a small ROM.
            page = 1 + some(0x1F) if self.kind == "plain" else some(0x30)
            return self.write(0xA13000 + page * 2, some(16))
        if self.kind == "plain":
            return b""
        return self.write(0xA130F2 + some(7) * 2, some(24))

    def write(self, address, value):
        if self.chance(2):
            return write16(address & ~1, value)
        return write8(address | 1, value)

    def step(self):
        some = self.below
        value = self.random.choice([0, 1, 2, 3, 7, 0x20, 0x40, 0x80, 0xC0, 0xFF, some(0x10000)])
        a = self.address()
        # GX overwrites itself when a Realtec cartridge reads its header.
        while (self.kind, a >> 16) in (("Writable", 0x20), ("Realtec", 0)):
            a = self.address()
        reads = [read16(a & ~1), read8(a), read16(a & ~1), read16((1 + some(0x3F)) * PAGE)]
        choices = [
            *(lambda code=code: code for code in reads),
            lambda: read16(0xA13000 + some(0x40) * 2),
            lambda: self.write(a, value),
            lambda: write8(a, value),
            self.switch,
            self.special,
        ]
        return self.random.choice(choices)()

    def special(self):
        """What only one kind of board understands."""
        some = self.below
        first = some(2)
        if self.kind in ("Realtec",):
            return write16(0x400000 + some(3) * 0x2000, some(4))
        if self.kind in ("Golden",):
            return write16(0x89000, self.random.choice([0, 0x40, 0xA0, 0x11, some(256)]))
        if self.kind == "Scrambler":
            return write16(0x700000, some(65)) if first else write8(0x600001 + some(3) * 2, some(256))
        if self.kind == "Latches":
            return write16(0x600000, some(20)) if first else write16(0x400000 + some(4) * 4, some(256))
        if self.kind == "Adder":
            return write16(0x400000 + some(8) * 2, some(2)) + read16(0x400002)
        if self.kind == "serial":
            return self.serial() if first else write8(0xA13003 + some(3) * 2, some(16))
        if self.kind.startswith("sf-"):
            place = self.random.choice([0xD00, 0xE00, 0xE00, 0xF00])
            # Rarely lock the switch: bit 5 on one board, no bit 7 on another.
            value = some(16) << 4
            if self.chance(8) is False:
                value = value & ~0x20 if self.kind == "sf-001" else value | 0x80
            return write8(place, value)
        if self.kind == "mario":
            at = self.random.choice([0x600001, 0x600003, 0x610003, 0x640001, 0x640003, 0x670001])
            read = 0x660001 + some(8) * 2 if first else 0x670001 + some(2) * 2
            return write8(at, some(256)) + read8(read)
        if self.kind in self.FLASH:
            return self.flash()
        if self.kind == "canon":
            return write16(0xA13002, 0x3002) if self.chance(4) else b""
        return b""

    def flash(self):
        some = self.below
        at = self.random.choice(self.FLASH[self.kind]) * PAGE + some(8) * 2

        def unlock(command):
            return write16(0xAAA, 0xAA) + write16(0x554, 0x55) + write16(0xAAA, command)

        program = unlock(0xA0) + write16(at, some(0x100) * 0x101) + read16(at)
        erase = unlock(0x80) + write16(0xAAA, 0xAA) + write16(0x554, 0x55)
        leave = write16(0, 0xF0)
        return self.random.choice([
            program,
            program,
            erase + write16(at, 0x30) + read16(at),
            unlock(0x90) + read16(some(32) * 2) + leave,
            write16(0xAA, 0x98) + read16(0x20 + some(70) * 2) + leave,
            unlock(0x88) + read16(some(0x90) * 2) + unlock(0x90) + write16(0, 0),
        ])

    def serial(self):
        some = self.below
        address = self.random.choice([0x10, 0x7F, 0xC000]) + some(2)
        bits = self.random.choice([
            (6, 8), (6, 8), (4, 8), (0x500, 16), (0x100 | some(16), 16),
            (0x2000000 | address << 8 | some(256), 32),
            (0x3000000 | address << 8, 32), (0x3000000 | address << 8, 32),
        ])
        code = b""
        for i in reversed(range(bits[1])):
            data = bits[0] >> i & 1
            code += write8(0xA13009, 4 | data) + write8(0xA13009, 6 | data)
            code += read16(0xA1300A) if i < 8 else b""
        return code + write8(0xA13009, 0xC)

    def body(self):
        """The part that runs from work RAM."""
        code = b""
        while len(code) < 0x1800:
            code += self.step()
        # Show the log: registers, colors, tiles, the map, then the picture.
        code += b"\x4b\xf9" + struct.pack(">I", 0xC00004)  # LEA control,A5
        for register, value in enumerate(
            [4, 4, 0x30, 0x3C, 7, 0x6C, 0, 0, 0, 0, 0xFF, 0, 0, 0x37, 0, 2, 0, 0, 0]
        ):
            code += b"\x3a\xbc" + word(0x8000 | register << 8 | value)
        data = 0xC00000
        code += b"\x2a\xbc\xc0\x00\x00\x00"
        for i in range(16):
            code += write16(data, (i & 7) << 1 | (i & 8) << 4 | (i * 5 & 7) << 9)
        code += b"\x2a\xbc\x40\x00\x00\x00\x41\xf9" + struct.pack(">I", LOG)
        code += b"\x30\x3c" + word(LOG_BYTES // 2 - 1)
        code += absolute(0x33D8, data) + b"\x51\xc8\xff\xf8"
        code += b"\x2a\xbc\x40\x00\x00\x03\x72\x00\x30\x3c\x03\xff"
        code += absolute(0x33C1, data) + b"\x52\x41\x02\x41\x00\x7f\x51\xc8\xff\xf2"
        code += b"\x30\x15\x08\x00\x00\x03\x67\xf8"  # wait for vertical blank
        return code + b"\x3a\xbc\x81\x44\x60\xfe"

    def boot(self):
        body = self.body()
        start = b"\x46\xfc\x27\x00\x2c\x7c" + struct.pack(">I", LOG)
        copy = b"\x41\xfa\x00\x14\x43\xf9\x00\xff\x00\x00\x30\x3c"
        copy += word(len(body) // 2) + b"\x32\xd8\x51\xc8\xff\xfc"
        jump = b"\x4e\xf9\x00\xff\x00\x00"
        # The offset of the body from the LEA above.
        copy = b"\x41\xfa" + word(len(copy) - 2 + len(jump)) + copy[4:]
        return start + copy + jump + body

    def build(self):
        block = self.random.randbytes(PAGE)
        rom = bytearray()
        for page in range(self.pages):
            erased = page in self.FLASH.get(self.kind, ())
            table = b"\xff" * 256 if erased else bytes(i ^ page for i in range(256))
            rom += block.translate(table)
        header = bytearray(0x100)
        header[:0x10] = b"SEGA GENESIS    "
        header[0x20:0x80] = b" " * 0x60
        header[0x80:0x8E] = b"GM 12345678-00"
        header[0xF0:0xF3] = b"JUE"
        rom[0x100:0x200] = header
        for at, value in self.fields.items():
            rom[at : at + len(value)] = value
        # Boards are also known by their checksums. No known one claims this, so
        # a program can't pass for one by chance.
        rom[0x18E:0x190] = b"\x12\x34"
        code = self.boot()
        rom[0:8] = struct.pack(">II", 0xFFFF00, 0x400)
        if self.kind == "mario":
            rom[8:12] = b"\x60\x00\x01\xf6"
        assert len(code) < 0x1C00
        rom[0x400 : 0x400 + len(code)] = code
        # This core looks for page registers in the program.
        rom[0x3E0:0x3E8] = bytes(8) if self.kind == "plain" else NAMES
        if self.kind == "Realtec":
            rom[0x7E000:0x80000] = rom[:0x2000]
        if self.sums:
            header, total = self.sums
            rom[0x18E:0x190] = word(header)
            words = struct.unpack(f">{(len(rom) - 0x200) // 2}H", rom[0x200:])
            rom[0x3F0:0x3F2] = word(total - sum(words) + (rom[0x3F0] << 8 | rom[0x3F1]))
        return bytes(rom)

    def options(self):
        yield from ("--reference-option", "genesis_plus_gx_region_detect=ntsc-u")
        yield from ("--reference-option", "genesis_plus_gx_audio_filter=disabled")
        yield from ("--reference-option", "genesis_plus_gx_bios=disabled")
        yield from ("--candidate-option", "retroflux_genesis_region=usa")
        yield from ("--candidate-option", "retroflux_genesis_system=genesis")
        yield from ("--candidate-option", "retroflux_genesis_audio_filter=disabled")


if __name__ == "__main__":
    sys.exit(fuzz_8bit.main(Program, __doc__))
