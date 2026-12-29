"""Compare the core with Genesis Plus GX on random use of the controller ports.

Each program drives both ports at random, sometimes as games do for one kind
of device, and shows what it reads. Lab plugs the same two devices into both
cores and plays random buttons and sticks for four players. The same seed
always makes the same programs.

    mise run fuzz:controllers -- --count 400 --seed 7

Needs the trusted cores in retroflux.local.toml and a current build:export.
Lab doesn't record a mouse or a light gun: mice keep still and guns point at
the middle of the screen. What GX does by accident is left out. It keeps one
state for two mice, graphic boards or Light Phasers. It reads past its table
when a transfer from a Team Player doesn't end, and takes the kind of its pads
on port 2 from the wrong players unless port 1 also has four. After an empty
first port, it takes the second player's controls and kind of pad from
player 1.
"""

import struct
import sys

import fuzz_8bit
import fuzz_boards
import lab_recording
from fuzz_8bit import CONSOLES, FRAMES
from fuzz_boards import read8, read16, word, write8, write16

# Names with their libretro device numbers in GX and in this core.
DEVICES = {
    "pad-3": (257, 257),
    "pad-6": (513, 513),
    "pad-2": (769, 769),
    "way-play-3": (1025, 1025),
    "way-play-6": (1281, 1281),
    "team-player-3": (1537, 1537),
    "team-player-6": (1793, 1793),
    "master-tap": (2049, 2049),
    "mouse": (2, 2305),
    "xe-1ap": (773, 2561),
    "menacer": (516, 2817),
    "justifiers": (772, 3073),
    "phaser": (260, 3329),
    "paddle": (261, 3585),
    "sports-pad": (517, 3841),
    "graphic-board": (262, 4097),
    "nothing": (0, 4353),
}
PADS = ("pad-3", "pad-6", "pad-2")
SHARED = ("mouse", "graphic-board", "phaser")
FOURS = ("team-player-3", "team-player-6", "master-tap")
WAY_PLAYS = ("way-play-3", "way-play-6")
GUNS = ("menacer", "justifiers")


class Ports:
    """The devices and their players, for programs of either console."""

    def plug(self, number, names):
        first = [name for name in names if name not in GUNS]
        second = [name for name in names if name not in WAY_PLAYS]
        one = first[number % len(first)]
        if one == "nothing":
            second = [name for name in second if name not in PADS]
        elif one in SHARED:
            second.remove(one)
        if one not in FOURS:
            second.remove("team-player-6")
        two = one if one in WAY_PLAYS else self.random.choice(second)
        self.devices = one, two

    def controllers(self, core):
        return {i + 1: DEVICES[name][core] for i, name in enumerate(self.devices)}

    def player(self):
        axis = lambda: self.random.choice([-0x8000, 0x7FFF, 0, self.below(0x10000) - 0x8000])
        buttons = self.below(0x10000) & self.random.choice([0, 0xFFFF, self.below(0x10000)])
        return lab_recording.player(buttons, [axis() for _ in range(4)])

    def inputs(self, path):
        frames = []
        for _ in range(FRAMES):
            players = [self.player() for _ in range(4)]
            if self.devices[0] == "nothing":
                players = [lab_recording.player()] * 4
            frames.append(b"".join(players))
        sides = [self.controllers(core) for core in (0, 1)]
        made = path.with_suffix(".rfr")
        made.write_bytes(lab_recording.recording(self.rom, frames, *sides))
        return ["--replay-input", str(made)]


class Genesis(Ports, fuzz_boards.Program):
    def __init__(self, seed, number):
        import random

        self.random = random.Random(f"{seed}/{number}")
        self.kind, self.pages, self.fields, self.sums = "plain", 8, {}, None
        self.steps = 0
        self.plug(number // 2, list(DEVICES))
        self.name = f"{number:05}-{'-'.join(self.devices)}"
        self.rom = self.build()

    def port(self):
        return self.below(2)

    def pause(self):
        """MOVE.W #n,D0; DBRA D0: up to a few lines, or most of a frame."""
        count = self.random.choice([1, 20, 60, 60, 200, 1000, 8000])
        return b"\x30\x3c" + word(self.below(count)) + b"\x51\xc8\xff\xfe"

    def step(self):
        self.steps += 1
        return self.finish() if self.steps > 6 else self.random_step()

    def random_step(self):
        some = self.below
        port = self.port()
        data, control = 0xA10003 + port * 2, 0xA10009 + port * 2
        lines = self.random.choice([0, 0x20, 0x40, 0x60, some(256)])
        directions = self.random.choice([0x40, 0x60, 0x60, 0x60, 0x7F, 0, some(256)])
        choices = [
            (6, lambda: write8(data, lines)),
            (4, lambda: read8(data)),
            (3, lambda: self.transfer(data, control)),
            (2, lambda: write8(control, directions)),
            (1, lambda: read8(control)),
            (1, lambda: read16(data - 1)),
            (1, lambda: read16(0xC00008)),
            (1, lambda: write16(0xA10002 + some(6) * 2, some(0x10000))),
            (2, self.pause),
        ]
        weights, steps = zip(*choices)
        return self.random.choices(steps, weights)[0]()

    def transfer(self, data, control):
        """Toggle one line, or two in turn, and read after each change."""
        code = write8(control, 0x60)
        lines = self.random.choice([0x20, 0x60])
        flip = self.random.choice([0x20, 0x40, 0x60])
        if self.chance(4):
            # Choose a 4-Way Play pad, or ask whether there is one.
            code += write8(0xA1000B, 0x7F) + write8(0xA10005, self.below(8) << 4 | 0xC)
        code += write8(data, 0x60) + (self.pause() if self.chance(3) else b"")
        for _ in range(4 + self.below(12)):
            code += write8(data, lines) + read8(data) * (1 + self.below(3))
            lines ^= flip
        return code + self.finish()

    def finish(self):
        self.steps = 0
        return b"".join(
            write8(at, value)
            for port in (0, 2)
            for at, value in ((0xA10003 + port, 0x60), (0xA10009 + port, 0x60))
        )

    def body(self):
        # Show a white picture and let light latch the counters. GX does the
        # next step too early if this also enables a waiting interrupt.
        code = b""
        for value in (0x8006, 0x8144, 0x8C81, 0x8F02, 0x8700, 0x8B00 | self.chance(2) << 3):
            code += write16(0xC00004, value)
        code += b"\x23\xfc\xc0\x00\x00\x00" + struct.pack(">I", 0xC00004)
        return code + write16(0xC00000, 0xEEE) + super().body()


class Sms(Ports, fuzz_8bit.Program):
    NAMES = [name for name in DEVICES if name not in (*WAY_PLAYS, *GUNS)]
    # Handheld consoles have no ports.
    CONSOLES = [i for i, console in enumerate(CONSOLES) if console[1] != "game gear"]

    def __init__(self, seed, number):
        count, half = len(CONSOLES), number // 2
        console = self.CONSOLES[half % len(self.CONSOLES)]
        super().__init__(seed, number * count + console)
        self.plug(half, self.NAMES)
        self.name = f"{number:05}-{self.candidate}-{'-'.join(self.devices)}"

    def step(self):
        if self.chance(2):
            return super().step()
        some, get, put = self.below, fuzz_8bit.get, fuzz_8bit.put
        read = lambda: get(0xDC + some(2))
        lines = lambda: put(0x3F, self.random.choice([0xFF, 0xDD, 0xFD, 0xF5, 0xD5, some(256)]))
        return self.random.choice([
            read,
            lines,
            lambda: get(0x7F),
            lambda: b"".join(lines() + read() for _ in range(4)),
        ])()


def make(seed, number):
    return (Sms if number & 1 else Genesis)(seed, number)


if __name__ == "__main__":
    sys.exit(fuzz_8bit.main(make, __doc__))
