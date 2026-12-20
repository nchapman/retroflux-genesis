# SPDX-License-Identifier: GPL-2.0-only
# Adapted from retroflux-snes 0bbe1f6 (Nick Chapman); see LICENSE-profile-tools.
"""Public synthetic checks for the native capture driver."""
import json
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import profile_run as driver


def selection():
    return {'project': 'retroflux-genesis', 'cases': [{
        'id': 'probe', 'suite': 'genesis', 'content_id': 'a' * 64,
        'recording_checksum': 'b' * 64, 'frames': 5, 'content': '/private/input',
    }]}


def row(**extra):
    return dict(name='genesis/probe', first=4, content_id='a' * 64,
                recording_checksum='b' * 64, digest='c' * 64, **extra)


class DriverTests(unittest.TestCase):
    def setUp(self):
        self.args = SimpleNamespace(first=4, frames=None, case='probe', suite='genesis',
                                    base='main', trials=2, sample=False, timing_only=True,
                                    timeout=60)

    def test_oversized_child_output_is_not_parsed(self):
        self.args.timeout = 10
        with patch.object(driver, 'MAX_CAPTURE', 64), self.assertRaisesRegex(ValueError, 'too large'):
            with tempfile.TemporaryDirectory() as tmp:
                child = Path(tmp) / "noisy"
                child.write_text("#!/bin/sh\nprintf '%01024d' 1\n")
                child.chmod(0o700)
                driver.run_pass(child, 'time', selection(), self.args)

    def test_selection_rejects_truncated_windows(self):
        with patch.object(subprocess, 'check_output', return_value=driver.compact(selection())):
            self.assertEqual(driver.workload(self.args), selection())
            self.args.frames = 3
            with self.assertRaisesRegex(ValueError, 'outside'):
                driver.workload(self.args)

    def test_pair_order_and_private_input_boundary(self):
        observed = []

        def command(cmd, **kwargs):
            if cmd[0] == 'git':
                return 'a' * 40 if cmd[1] == 'rev-parse' else ''
            if cmd[0] == 'rustc':
                return 'rustc test'
            self.assertEqual(json.loads(kwargs['input']), selection())
            observed.append(cmd[0])
            return driver.compact(row(ns=[len(observed), 2]))

        def build(cmd, **kwargs):
            if cmd[0] == 'tar':
                (cmd[-1] / 'examples').mkdir()
            if 'stdout' in kwargs:
                kwargs['stdout'].write(command(cmd, **kwargs))
            return subprocess.CompletedProcess(cmd, 0)

        with tempfile.TemporaryDirectory() as tmp, patch.object(
                subprocess, 'check_output', side_effect=command), patch.object(subprocess, 'run', side_effect=build):
            candidate, base = driver.capture(self.args, selection(), Path(tmp))
        self.assertEqual([p.parents[2].name for p in observed], ['base-target', 'time', 'time', 'base-target'])
        self.assertEqual(candidate['cases'][0]['trials'], [[2, 2], [3, 2]])
        self.assertEqual(base['cases'][0]['trials'], [[1, 2], [4, 2]])
        self.assertEqual(candidate['pair_id'], base['pair_id'])
        self.assertNotIn(b'/private/input', driver.compact(candidate))

    def test_suite_requests_aggregated_counters_before_transport(self):
        self.args.base = self.args.case = None
        self.args.timing_only = False
        self.args.trials = 1
        modes = []

        def command(cmd, **kwargs):
            if cmd[0] in ('git', 'rustc'):
                return 'test'
            mode = cmd[cmd.index('--mode') + 1]
            modes.append(mode)
            return driver.compact(row(ns=[1, 2]) if mode == 'time' else
                                  row(counters={'cpu.instructions': [9, 4]}))

        def execute(cmd, **kwargs):
            if 'stdout' in kwargs:
                kwargs['stdout'].write(command(cmd, **kwargs))
            return subprocess.CompletedProcess(cmd, 0)

        with tempfile.TemporaryDirectory() as tmp, patch.object(
                subprocess, 'check_output', side_effect=command), patch.object(subprocess, 'run', side_effect=execute):
            candidate, _ = driver.capture(self.args, selection(), Path(tmp))
        self.assertEqual(modes, ['time', 'summary'])
        self.assertEqual(candidate['cases'][0]['counters'], {'cpu.instructions': [9, 4]})

    def test_incomplete_timing_and_mismatched_instrumentation_block(self):
        report = {'cases': []}
        for bad in [row(ns=[1]), dict(row(ns=[1, 2]), first=1)]:
            with self.assertRaises(ValueError):
                driver.append_pass({'cases': []}, selection(), [bad], self.args, 'time')
        driver.append_pass(report, selection(), [row(ns=[1, 2])], self.args, 'time')
        for bad in [row(counters={}), row(counters={'cycles': [0]}),
                    dict(row(counters={'cycles': [1, 2]}), digest='d' * 64)]:
            with self.assertRaises(ValueError):
                driver.append_pass(report, selection(), [bad], self.args, 'instrument')

    def test_pack_only_when_needed_and_keep_noisy_counters_dense(self):
        counts = {'idle': [0] * 30, 'noisy': [0, 1] * 15, 'phase': [7] * 10 + [2] * 20}
        capture = dict(schema='retroflux.profile.v1', cases=[dict(counters=counts)])
        self.assertEqual(json.loads(driver.encode_capture(capture)), capture)
        with patch.object(driver, 'MAX_CAPTURE', len(driver.compact(capture)) - 1):
            packed = json.loads(driver.encode_capture(capture))
        self.assertEqual(packed['schema'], 'retroflux.profile.v2')
        self.assertEqual(packed['cases'][0]['counters'],
                         {'idle': {'runs': [30, 0]}, 'noisy': [0, 1] * 15, 'phase': {'runs': [10, 7, 20, 2]}})
        with patch.object(driver, 'MAX_CAPTURE', 179), self.assertRaisesRegex(ValueError, 'counter cells'):
            driver.encode_capture(capture)
        with patch.object(driver, 'MAX_CAPTURE', 180), self.assertRaisesRegex(ValueError, '32 MiB'):
            driver.encode_capture(dict(capture, revision='r' * 180))

    def test_idle_buckets_survive_capture(self):
        counters = {'dist.video.rows.active': [2, 3], 'dist.video.rows.blank': [0, 0]}
        report = {'cases': []}
        driver.append_pass(report, selection(), [row(ns=[1, 2])], self.args, 'time')
        driver.append_pass(report, selection(), [row(counters=counters)], self.args, 'instrument')
        self.assertEqual(report['cases'][0]['counters'], counters)
