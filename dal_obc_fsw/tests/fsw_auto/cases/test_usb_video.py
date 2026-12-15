"""USB recording jobs share the capture mux and report progress without blocking control."""
import json
import struct
import time
import unittest

from fsw_auto.fixtures import Fsw


class UsbVideo(unittest.TestCase):
    def test_record_status_stop_and_catalog(self):
        fsw = Fsw()
        profile = bytearray(32)
        profile[0:4] = bytes([3, 1, 0, 0x10])
        profile[31] = 40
        (fsw.tmp / "camera3.bin").write_bytes(profile)
        pwm = fsw.tmp / "pwm"
        pwm.mkdir()
        for name, value in (("period", "1000000"), ("duty_cycle", "0"), ("enable", "0")):
            (pwm / name).write_text(value)
        fsw.extra_env.update(DAL_UVC_PROFILE_DIR=str(fsw.tmp), DAL_GUI_CAMERA_LED_PWM=str(pwm))
        helper = fsw.tmp / "recorder"
        helper.write_text(
            "#!/usr/bin/env python3\n"
            "import os, sys, socket, time, pathlib\n"
            "assert sys.argv[1] == '3' and sys.argv[4:7] == ['--record','60','--control-fd']\n"
            "s = socket.socket(fileno=int(sys.argv[7]))\n"
            "s.sendall(b'R')\n"
            "s.settimeout(4)\n"
            "assert s.recv(1) == b'S'\n"
            "pwm = pathlib.Path(os.environ['DAL_GUI_CAMERA_LED_PWM']) / 'duty_cycle'\n"
            "assert int(pwm.read_text()) > 0\n"
            "s.sendall(b'F')\n"
            "deadline = time.monotonic() + 2\n"
            "while int(pwm.read_text()) and time.monotonic() < deadline: time.sleep(.01)\n"
            "assert int(pwm.read_text()) == 0\n"
            "with open(sys.argv[3], 'xb') as f: f.write(b'archive fixture')\n"
        )
        helper.chmod(0o755)
        fsw.extra_env["DAL_USB_CAM_TOOL"] = str(helper)
        with fsw:
            def phase():
                return fsw.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)[1] & 15

            def wait_phase(expected):
                deadline = time.monotonic() + 3
                while time.monotonic() < deadline:
                    if phase() == expected:
                        return
                    time.sleep(.02)
                self.fail(f"USB camera 3 did not reach phase {expected}")

            record = bytes([1, 3, 60, 2]) + struct.pack("<I", 52)
            self.assertFalse(json.loads(fsw.console.run("--json", "uvc_ctl", "usb", "3", "record", "61", "52"))["ok"])
            fsw.link.txrx(1, 0x11, record).expect_ack(1, 0x11, 4)
            wait_phase(7)
            for args in [("uvc_ctl", "usb", "4", "capture", "53"),
                         ("uvc_ctl", "usb", "3", "stop", "999"), ("uvc_cfg", "get")]:
                self.assertFalse(json.loads(fsw.console.run("--json", *args))["ok"])
            self.assertEqual(phase(), 7)
            self.assertTrue(json.loads(fsw.console.run("--json", "uvc_ctl", "usb", "3", "stop", "52"))["ok"])
            wait_phase(9)
            saved, = fsw.data_dir.glob("USB2_*V.jpg")
            self.assertEqual(saved.read_bytes(), b"archive fixture")
            self.assertIn("video_saved", fsw.console.run("uvc_stat"))
            fsw.link.txrx(3, 0, b"\xff").expect_ack(3, 0, 12)
            meta = fsw.link.txrx(3, 1, struct.pack("<BIH", 1, 0, 4096)).expect_ack(3, 1, 41)
            self.assertEqual(meta[9:29], saved.name.encode())  # Uses all 20 bytes of STR(20).
            data = fsw.link.txrx(3, 2, bytes(4)).expect_ack(3, 2, len(b"archive fixture"))
            self.assertEqual(data, saved.read_bytes())
