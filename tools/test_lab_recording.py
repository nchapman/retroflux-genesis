import unittest

import lab_recording as lab


class LabRecording(unittest.TestCase):
    def test_hashes_match_published_vectors(self):
        # github.com/BLAKE3-team/BLAKE3 test_vectors.json
        for length, start in [
            (0, "af1349b9f5f9a1a6a0404dea36dcc949"),
            (1, "2d3adedff11b61f14c886e35afa03673"),
            (1024, "42214739f095a406f3fc83deb889744a"),
            (1025, "d00278ae47eb27b34faecf67b4fe263f"),
            (2049, "5f4d72f40d7a5f82b15ca2b2e44b1de3"),
        ]:
            data = bytes(i % 251 for i in range(length))
            self.assertEqual(lab.blake3(data).hex()[:32], start, length)

    def test_a_recording_names_its_controllers(self):
        frame = lab.player(1, (1, -1, 2, -2)) + lab.player() * 3
        made = lab.recording(b"rom", [frame] * 2, {1: 2}, {1: 2305, 2: 257})
        self.assertEqual(made[:8], b"RFXRECD\3")
        controllers = b"\x01\x02\0\0\0\x03\x01\x09\0\0\x01\x01\0\0"
        self.assertEqual(made[41 : 41 + len(controllers)], controllers)
        self.assertEqual(made[-40:-32], (2).to_bytes(8, "little"))


if __name__ == "__main__":
    unittest.main()
