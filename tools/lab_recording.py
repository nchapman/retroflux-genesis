"""Write input recordings for Lab, with four players' buttons and sticks."""

import struct

FRAME = 40  # each player's buttons, then the axes of two sticks
IV = (
    0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A,
    0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19,
)
ORDER = (2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8)
MIXES = (
    (0, 4, 8, 12), (1, 5, 9, 13), (2, 6, 10, 14), (3, 7, 11, 15),
    (0, 5, 10, 15), (1, 6, 11, 12), (2, 7, 8, 13), (3, 4, 9, 14),
)
START, END, PARENT, ROOT = 1, 2, 4, 8


def compress(chain, block, counter, length, flags):
    words = struct.unpack("<16I", block.ljust(64, b"\0"))
    v = [*chain, *IV[:4], counter, 0, length, flags]
    for _ in range(7):
        for i, (a, b, c, d) in enumerate(MIXES):
            for word, down, right in ((words[2 * i], 16, 12), (words[2 * i + 1], 8, 7)):
                v[a] = (v[a] + v[b] + word) & 0xFFFFFFFF
                x = v[d] ^ v[a]
                v[d] = (x >> down | x << (32 - down)) & 0xFFFFFFFF
                v[c] = (v[c] + v[d]) & 0xFFFFFFFF
                x = v[b] ^ v[c]
                v[b] = (x >> right | x << (32 - right)) & 0xFFFFFFFF
        words = [words[i] for i in ORDER]
    return [v[i] ^ v[i + 8] for i in range(8)]


def blake3(data):
    """The hash of a few hundred kilobytes at most."""

    def node(start, end, root):
        if end - start == 1:
            chunk, chain = data[start * 1024 : end * 1024], IV
            blocks = [chunk[i : i + 64] for i in range(0, len(chunk), 64)] or [b""]
            for i, block in enumerate(blocks):
                last = i + 1 == len(blocks)
                flags = START * (i == 0) | last * (END | root)
                chain = compress(chain, block, start, len(block), flags)
            return chain
        half = 1 << (end - start - 1).bit_length() - 1
        pair = node(start, start + half, 0) + node(start + half, end, 0)
        return compress(IV, struct.pack("<16I", *pair), 0, 64, PARENT | root)

    chunks = max(1, (len(data) + 1023) // 1024)
    return struct.pack("<8I", *node(0, chunks, ROOT))


def layout(devices):
    """The controllers of one core, as {player: device number}."""
    mask = sum(1 << player - 1 for player in devices)
    ids = [devices[player] for player in sorted(devices)]
    return struct.pack(f"<B{len(ids)}I", mask, *ids)


def player(buttons=0, sticks=(0, 0, 0, 0)):
    return struct.pack("<H4h", buttons, *sticks)


def recording(rom, frames, reference, candidate):
    """Input for a cartridge played with these controllers."""
    raw = b"".join(frames)
    assert raw and len(raw) % FRAME == 0 and len(raw) <= 4096 * FRAME
    content = blake3(b"\1" + rom)
    controllers = layout(reference) + layout(candidate)
    # A Zstandard frame with its size and stored blocks.
    packed = b"\x28\xb5\x2f\xfd\xa0" + struct.pack("<I", len(raw))
    for at in range(0, len(raw), 0x10000):
        part = raw[at : at + 0x10000]
        last = at + len(part) == len(raw)
        packed += (len(part) << 3 | last).to_bytes(3, "little") + part
    checksum = blake3(b"RFXINPT\3" + content + controllers + raw)
    return b"".join([
        b"RFXRECD\3", content, b"\1", controllers,
        struct.pack("<I", len(packed)), packed,
        struct.pack("<Q", len(raw) // FRAME), checksum,
    ])
