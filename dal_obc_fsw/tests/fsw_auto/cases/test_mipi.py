"""Native MIPI camera commands: physical RS-422 framing with isolated fake camera helpers."""
import pathlib
import struct
import tempfile
import time
import unittest
from fsw_auto.fixtures import Fsw


class MipiJobs(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='dal-mipi-')
        root = pathlib.Path(self.temp.name)
        leds = root / 'leds'
        for name in ('pow_mipicam_1', 'pow_mipicam_2', 'en_i2c_mipicam_1',
                     'en_i2c_mipicam_2', 'sel_mipicam_on2_off1'):
            (leds / name).mkdir(parents=True)
            (leds / name / 'brightness').write_text('0')
        for name in ('sensor', 'lane'):
            (root / name).write_text('0')
        self.capture = root / 'capture.sh'
        self.capture.write_text('#!/bin/sh\necho "[IMAGE] TEST capture entered"\nsleep 1\npython3 - "$1" <<\'PY\'\n'
                                'import sys\nwith open(sys.argv[1], "wb") as f: f.truncate(5120*3840*2)\nPY\n')
        converter = root / 'converter.py'
        converter.write_text('#!/usr/bin/env python3\nimport pathlib, sys\n'
                             'p = pathlib.Path(sys.argv[-1]).with_suffix("")\n'
                             'pathlib.Path(str(p)+"_high.png").write_bytes(bytes([137,80,78,71,13,10,26,10])+b"fake")\n')
        converter.chmod(0o755)
        env = {'DAL_GUI_LED_ROOT': str(leds), 'DAL_GUI_MIPI_SENSOR': str(root/'sensor'),
               'DAL_GUI_MIPI_LANE': str(root/'lane'), 'DAL_GUI_MIPI_LOCK': str(root/'lock'),
               'DAL_GUI_MIPI_DATA_DIR': str(root/'images'), 'DAL_GUI_MIPI_CAPTURE': str(self.capture),
               'DAL_GUI_MIPI_PNG': str(converter)}
        self.fsw = Fsw(extra_env=env).start()
        self.link = self.fsw.link

    def tearDown(self):
        self.fsw.stop()
        self.temp.cleanup()

    def status(self):
        payload = self.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)
        states, summary, ir = struct.unpack('<HHH', payload)
        self.assertEqual((states, ir), (0, 0))
        return summary

    def wait_done(self, identity, expected):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            word = self.status()
            self.assertEqual(word & ~0x30, identity)
            if (word >> 4) & 3 != 1:
                self.assertEqual((word >> 4) & 3, expected)
                return
            time.sleep(.05)
        self.fail('MIPI job never finished')

    def test_capture_and_route(self):
        def request(op, sensor, request_id):
            payload = struct.pack('<BBBBI', 2, 2, sensor, 1, request_id)
            if op == 2:
                return self.link.txrx(1, 0x10, payload + bytes(24))
            return self.link.txrx(1, 0x11, payload)

        self.assertEqual(self.status(), 0)
        start = time.monotonic()
        request(3, 0, 1025).expect_ack(1, 0x11, 4)
        self.assertLess(time.monotonic()-start, .9)
        request(3, 0, 1025).expect_ack(1, 0x11, 4)
        request(2, 1, 1025).expect_err(1)
        request(2, 1, 1026).expect_err(1)
        self.wait_done(0x400 | 0x80 | 0x40, 2)
        saved, = (pathlib.Path(self.temp.name) / 'images').glob('M10_*.png')
        self.assertRegex(saved.name, r'^M10_\d{10}\.png$')
        self.assertEqual(saved.stat().st_size, 12)
        self.assertEqual(saved.with_suffix('.raw').stat().st_size, 5120*3840*2)
        request(3, 0, 1025).expect_ack(1, 0x11, 4)
        self.assertEqual((self.status() >> 4) & 3, 2)
        self.assertIn("OK uvc_cfg", self.fsw.console.run("uvc_cfg", "mipi", "2", "1", "route", "1026"))
        self.wait_done(0x800 | 0x80 | 0x100, 2)
        self.assertIn("mipi state=done board=2 sensor=1 operation=route tag=2", self.fsw.console.run("uvc_stat"))

        # A USB capture updates only its own nibbles and known bit.
        self.link.txrx(1, 0x11, struct.pack('<BBBBI', 1, 2, 0, 1, 55)).expect_ack(1, 0x11, 4)
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline:
            payload = self.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)
            states, summary, ir = struct.unpack('<HHH', payload)
            self.assertEqual(summary, 0x800 | 0x80 | 0x100 | 0x20)
            if (states >> 4) == 3:
                self.assertEqual(ir, 0)
                break
            time.sleep(.05)
        else:
            self.fail('USB JPEG never saved')

    def test_failures_and_invalid_requests(self):
        for board, op, sensor, reserved, req in ((0,3,0,0,1), (1,2,4,0,1), (1,3,1,1,1), (1,3,0,0,0)):
            payload = struct.pack('<BBBBI', board, op, sensor, reserved, req)
            self.link.txrx(1, 0x11, payload).expect_err(1)
        self.capture.write_text('#!/bin/sh\nexit 1\n')
        self.link.txrx(1, 0x11, struct.pack('<BBBBI', 2,2,0,1,42)).expect_ack(1, 0x11, 4)
        self.wait_done((42 << 10) | 0xc0, 3)
