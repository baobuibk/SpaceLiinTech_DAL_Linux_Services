"""Native USB periodic captures share the existing capture/record worker."""
import json
import struct
import time
import unittest

from fsw_auto.fixtures import Fsw


def config(camera, seconds):
    return struct.pack("<4BI24x", 1, camera, 0, 2, seconds)


def control(camera, action, request):
    return struct.pack("<4BI", 1, camera, 0, action, request)


class UsbAutoCapture(unittest.TestCase):
    def test_wire_contract_and_disabled_start(self):
        with Fsw() as fsw:
            def status():
                return fsw.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)

            initial = status()
            self.assertEqual(initial[2] & 15, 0)
            fsw.link.txrx(1, 0x11, control(1, 4, 1)).expect_err(1)
            for request in (config(0, 123), config(1, 0), config(5, 1),
                            config(1, 1)[:-1] + b"\x01", config(1, 1)[:8]):
                fsw.link.txrx(1, 0x10, request).expect_err(0)
            for request in (control(1, 4, 0), control(0, 5, 1), bytes([1, 2, 1, 4]) + bytes(4)):
                fsw.link.txrx(1, 0x11, request).expect_err(0)
            for camera in range(1, 5):
                req = config(camera, 0xffffffff)
                self.assertEqual(fsw.link.txrx(1, 0x10, req).expect_ack(1, 0x10, 32), req)
                fsw.link.txrx(1, 0x11, control(camera, 4, camera)).expect_ack(1, 0x11, 4)
                expected = bytearray(initial)
                expected[2] |= (1 << camera) - 1
                self.assertEqual(status(), expected)
            fsw.link.txrx(1, 0x11, control(2, 5, 10)).expect_ack(1, 0x11, 4)
            self.assertEqual(status()[2] & 15, 13)
            self.assertFalse(list(fsw.data_dir.glob("USB*.jpg")))

    def test_busy_slots_first_deadline_and_disable_in_flight(self):
        fsw = Fsw()
        helper = fsw.tmp / "camera"
        started = fsw.tmp / "start"
        finish = fsw.tmp / "finish"
        helper.write_text(
            "#!/usr/bin/env python3\nimport pathlib, time, sys\n"
            f"started=pathlib.Path({str(started)!r}); finish=pathlib.Path({str(finish)!r})\n"
            "with started.open('a') as f: print(sys.argv[1], time.monotonic(), file=f)\n"
            "end=time.monotonic()+10\n"
            "while not finish.exists() and time.monotonic()<end: time.sleep(.02)\n"
            "pathlib.Path(sys.argv[3]).write_bytes(b'archive fixture')\n")
        helper.chmod(0o755)
        fsw.extra_env["DAL_USB_CAM_TOOL"] = str(helper)
        with fsw:
            def command(*args):
                reply = json.loads(fsw.console.run("--json", *args))
                self.assertTrue(reply["ok"], reply)
                return bytes.fromhex(reply["payload_hex"])

            def wait_for(predicate):
                end = time.monotonic() + 6
                while not predicate():
                    self.assertLess(time.monotonic(), end, fsw.log_tail())
                    time.sleep(.03)

            def starts():
                return started.read_text().splitlines() if started.exists() else []

            self.assertEqual(command("uvc_cfg", "usb", "2", "set", "auto_interval", "2"), config(2, 2))
            time.sleep(2.2)
            self.assertFalse(starts())
            enabled = time.monotonic()
            command("uvc_ctl", "usb", "2", "auto_enable", "10")
            # Retransmits arrive throughout the first interval. They must not rearm the timer.
            for _ in range(6):
                time.sleep(.4)
                command("uvc_ctl", "usb", "2", "auto_enable", "10")
            wait_for(lambda: starts())
            first = float(starts()[0].split()[1])
            self.assertGreaterEqual(first - enabled, 2)
            self.assertLess(first - enabled, 4.2)
            # The first job holds the shared worker across the next scheduled slot.
            time.sleep(2.1)
            self.assertEqual(len(starts()), 1)
            fsw.link.txrx(1, 0x11, control(3, 1, 99)).expect_err(1)
            command("uvc_ctl", "usb", "2", "auto_disable", "11")
            stat = fsw.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)
            self.assertEqual(stat[2] & 15, 0)
            self.assertEqual(stat[0] >> 4, 2)
            finish.touch()
            wait_for(lambda: list(fsw.data_dir.glob("USB1_*.jpg")))
            time.sleep(2.2)
            self.assertEqual(len(starts()), 1)
            stat = fsw.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)
            self.assertEqual(stat[0] >> 4, 3)
