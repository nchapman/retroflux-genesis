"""Compare the core with Genesis Plus GX on random 8-bit programs.

Each program sets up the video chip at random, then loops over random port,
memory and interrupt instructions while storing what it reads. Lab compares
the picture and sound of each. The same seed always makes the same programs.

    mise run fuzz:8bit -- --count 400 --seed 7

Needs the trusted cores in retroflux.local.toml and a current build:export.
Two things that this core does differently on purpose are left out: doubled
sprites, which GX draws oddly when the left edge cuts them off, and taller
pictures on the second Master System, whose size GX reports a frame late.

A few programs still differ; docs/quality.md says how many to expect. Any
difference makes this exit with an error.
"""

import argparse
import concurrent.futures
import os
import pathlib
import random
import re
import subprocess
import sys
import tempfile
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
FRAMES = 20

# File extension, then the name of the console in GX and in this core.
CONSOLES = [
    ("sms", "master system", "sms"),
    ("sms", "master system II", "sms-ii"),
    ("gg", "game gear", "gg"),
    ("sms", "game gear", "gg-sms"),
    ("sg", "sg-1000", "sg-1000"),
    ("sms", "mark-III", "mark-iii"),
    ("sms", "mega drive / genesis", "power-base"),
    ("sg", "sg-1000 II", "sg-1000-ii"),
]
REGIONS = {"ntsc-u": "usa", "ntsc-j": "japan", "pal": "europe"}

DATA, CONTROL, COUNTER = 0xBE, 0xBF, 0x7E
KEEP = bytes([0x77, 0x2C])  # LD (HL),A; INC L


def put(port, value):
    return bytes([0x3E, value, 0xD3, port])


def command(low, high):
    return put(CONTROL, low) + put(CONTROL, high)


def get(port):
    return bytes([0xDB, port]) + KEEP


class Program:
    def __init__(self, seed, number):
        self.random = random.Random(f"{seed}/{number}")
        self.extension, self.reference, self.candidate = CONSOLES[
            number % len(CONSOLES)
        ]
        self.name = f"{number:05}-{self.candidate}"
        self.sg = self.extension == "sg"
        self.gear = "game gear" in self.reference
        self.fm = self.chance(2)
        regions = ["ntsc-u", "ntsc-u", "ntsc-j"] + ["pal"] * (not self.gear)
        self.region = self.random.choice(regions)
        # The older video modes, which the converter lacks, and taller pictures.
        self.old = self.sg or (self.candidate != "power-base" and self.chance(5))
        self.tall = self.chance(7) and self.candidate != "sms-ii"
        self.paged = not self.sg and self.chance(2)
        self.rom = self.build()

    def below(self, end):
        return self.random.randrange(end)

    def chance(self, n):
        return self.below(n) == 0

    def value(self, register):
        if register == 0:
            mode = self.below(2) * 2 | (0 if self.old else 4)
            if self.sg:
                return mode
            locks = self.chance(4) << 6 | self.chance(4) << 7
            return mode | self.below(8) << 3 | locks
        if register == 1:
            mode = self.below(4) << 3 if self.old or self.tall else 0
            shown = 0 if self.chance(8) else 0x40
            return 0x80 | shown | self.below(2) << 5 | mode | self.below(2) << 1
        if register in range(2, 6) and self.chance(2):
            return 0xFF
        if register == 10:
            return self.random.choice([0, 1, 3, 7, 20, 255])
        return self.below(256)

    def set(self, register):
        return command(self.value(register), 0x80 | register)

    def step(self):
        """A few instructions for the main loop. HL is where results go."""
        some = self.below
        choices = [
            (3, lambda: get(CONTROL)),
            (2, lambda: get(COUNTER)),
            (1, lambda: get(self.random.choice([0, 1, 5, 0x7F, 0xC0, 0xDC, 0xDD, 0xF2]))),
            (1, lambda: put(0x7F, some(256))),  # sound
            (5, lambda: self.set(some(8 if self.sg else 11))),
            (1, lambda: command(some(256), 0x40 | some(64)) + self.send(2)),
            (1, lambda: bytes([0x06, 1 + some(255), 0x10, 0xFE])),  # LD B; DJNZ
            (1, lambda: b"\xfb\x76"),  # EI; HALT
            (1, lambda: bytes([0xDB, CONTROL, 0xE6, 0x80, 0x28, 0xFA])),  # wait for it
            (1, lambda: b"\x3a\x00\xc0\x47\x3a\x00\xc0\xb8\x28\xfa"),  # and the interrupt
            (1, lambda: self.random.choice([b"\xf3", b"\xfb", b"\xfb"])),  # DI, EI
            (1, lambda: bytes(some(9))),  # NOP
            (1, self.block),
            (1, lambda: b"\xed\x5f" + KEEP),  # LD A,R
            (1, lambda: command(some(256), 0x7F) + self.send(1)),  # sprite table
            (1, lambda: b"\xe5\x01\xbf\x03\xed\xb2\xe1"),  # INIR from the status
        ]
        if not self.sg:
            line = bytes([0xDB, COUNTER, 0xFE, some(200), 0x20, 0xFA])
            choices += [
                (1, lambda: command(some(64), 0xC0) + self.send(2)),  # palette
                (1, lambda: line),
                (1, lambda: put(0x3F, some(256))),
            ]
        if self.paged:
            read = bytes([0x3A, some(256), 0x40 + some(0x80)]) + KEEP
            page = bytes([0x3E, some(256), 0x32, 0xFD + some(3), 0xFF])
            choices.append((1, lambda: page + read))
        weights, steps = zip(*choices)
        return self.random.choices(steps, weights)[0]()

    def send(self, count):
        return bytes([0x7E, 0xD3, DATA, 0x2D]) * count

    def block(self):
        """OTIR, OUTI or OTDR to video memory."""
        source = [0x21, self.below(256), self.below(0x3F)]
        move = self.random.choice([0xB3, 0xA3, 0xBB])
        length = 1 + self.below(60)
        return bytes([0xE5, *source, 0x01, DATA, length, 0xED, move, 0xE1])

    def handler(self):
        """Count frames, and sometimes acknowledge and scroll."""
        code = b"\xf5\x3a\x00\xc0\x3c\x32\x00\xc0"
        code += b"" if self.chance(8) else bytes([0xDB, CONTROL])
        code += self.set(8) if not self.sg and self.chance(3) else b""
        code += self.set(7) if self.chance(3) else b""
        return code + b"\xf1\xfb\xed\x4d"

    def build(self):
        rom = bytearray(self.random.randbytes(0x20000 if self.paged else 0x8000))
        if not self.sg:
            rom[0x7FF0:0x8000] = b"TMR SEGA" + bytes(7) + b"\x4c"
        code = bytes([0xF3, 0x31, 0xF0, 0xC3 if self.sg else 0xDF, 0xED, 0x56])
        for register in range(8 if self.sg else 11):
            code += self.set(register)
        # Fill video memory from the cartridge, then the palette.
        code += command(0, 0x40) + b"\x21\x00\x10\x0e\xbe\x16\x40\x06\x00"
        code += b"\xed\xb3\x15\x20\xf9"
        if not self.sg:
            code += command(0, 0xC0) + b"\x21\x00\x30\x01\xbe\x40\xed\xb3"
        code += b"\x21\x00\xc1" + (b"\xfb" if self.below(6) else b"")
        loop = 0x200 + len(code)
        for _ in range(4 + self.below(45)):
            code += self.step()
        code += b"\xc3" + loop.to_bytes(2, "little")
        nmi = b"\xf5\x3a\x01\xc0\x3c\x32\x01\xc0\xf1\xed\x45"
        pieces = {0: b"\xc3\x00\x02", 0x38: self.handler(), 0x66: nmi, 0x200: code}
        for at, piece in pieces.items():
            rom[at : at + len(piece)] = piece
        return bytes(rom)

    def options(self):
        def pairs(side, prefix, values):
            for key, value in values.items():
                yield from (f"--{side}-option", f"{prefix}_{key}={value}")

        switch = "enabled" if self.fm else "disabled"
        yield from pairs(
            "reference",
            "genesis_plus_gx",
            {
                "system_hw": self.reference,
                "region_detect": self.region,
                "vdp_mode": "auto",
                "ym2413": switch,
                "ym2413_core": "mame",
                "bios": "disabled",
                "audio_filter": "disabled",
            },
        )
        yield from pairs(
            "candidate",
            "retroflux_genesis",
            {
                "system": self.candidate,
                "region": REGIONS[self.region],
                "sms_fm": switch,
                "audio_filter": "disabled",
            },
        )

    def inputs(self, path):
        """Lab's options for what the player does while `path` runs."""
        return ["--frames", str(FRAMES), "--press", "5-8:start", "--press", "7-9:b"]


def compare(program, folder, cores):
    path = folder / f"{program.name}.{program.extension}"
    path.write_bytes(program.rom)
    lab = ["sh", str(ROOT / "tools/lab.sh"), "diff"]
    for side, core in cores.items():
        lab += [f"--{side}", str(core)]
    lab += [*program.options(), *program.inputs(path), str(path)]
    run = subprocess.run(lab, capture_output=True, text=True, cwd=ROOT, timeout=120)
    text = run.stdout + run.stderr
    if run.returncode == 0:
        path.unlink()
        return None
    lines = [line.strip() for line in text.splitlines()]
    first = [line for line in lines if re.search("[Dd]iff|rror|vs ", line)]
    return " | ".join(first or lines)[:200]


def local_cores():
    with open(ROOT / "retroflux.local.toml", "rb") as file:
        paths = tomllib.load(file)["paths"]
    return {side: ROOT / paths[side] for side in ("reference", "candidate")}


def main(program=Program, about=__doc__):
    parser = argparse.ArgumentParser(description=about.splitlines()[0])
    parser.add_argument("--count", type=int, default=400)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2))
    parser.add_argument("--keep", type=pathlib.Path, help="folder for programs that differ")
    parser.add_argument("--reference", type=pathlib.Path)
    parser.add_argument("--candidate", type=pathlib.Path)
    args = parser.parse_args()
    cores = {"reference": args.reference, "candidate": args.candidate}
    if None in cores.values():
        cores = local_cores() | {side: core for side, core in cores.items() if core}

    with tempfile.TemporaryDirectory() as scratch:
        folder = args.keep or pathlib.Path(scratch)
        folder.mkdir(parents=True, exist_ok=True)

        def run(number):
            made = program(args.seed, number)
            return made.name, compare(made, folder, cores)

        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            results = pool.map(run, range(args.count))
            differing = [(name, result) for name, result in results if result is not None]
    for name, result in differing:
        print(f"{name}: {result}")
    print(f"{args.count - len(differing)} of {args.count} programs match")
    return 1 if differing else 0


if __name__ == "__main__":
    sys.exit(main())
