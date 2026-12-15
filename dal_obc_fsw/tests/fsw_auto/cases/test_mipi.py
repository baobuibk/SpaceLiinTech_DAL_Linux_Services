"""Retired MIPI family in the native UVC commands."""
import json
import struct

from fsw_auto.fixtures import FswTestCase


class MipiRetired(FswTestCase):
    def test_mipi_requests_are_rejected_and_status_keeps_six_bytes(self):
        target = struct.pack('<BBBBI', 2, 2, 3, 1, 42)
        self.link.txrx(1, 0x10, target + bytes(24)).expect_err(1)
        self.link.txrx(1, 0x11, target).expect_err(1)
        status = self.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)
        self.assertEqual(int.from_bytes(status[2:4], 'little') & 0xfff0, 0)

    def test_console_lists_usb_and_ir_only(self):
        for cmd, verb in [('uvc_cfg', 'route'), ('uvc_ctl', 'capture')]:
            reply = self.fsw.console.run('--json', cmd, 'mipi', '2', '3', verb, '42')
            self.assertFalse(json.loads(reply)['ok'])
        status = self.fsw.console.run('uvc_stat')
        for camera in ('camera1', 'camera4', 'ir0', 'ir1'):
            self.assertIn(camera, status)
        self.assertNotIn('mipi', status.lower())
