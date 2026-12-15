"""UVC profile PWM is applied during capture through both command transports."""
import json
import pathlib
import struct
import time
import unittest

from fsw_auto.fixtures import Fsw


class UvcPwm(unittest.TestCase):
    def test_timestamp_collision_preserves_existing_archives(self):
        with Fsw() as fsw:
            folder = fsw.data_dir
            folder.mkdir(exist_ok=True)
            now = int(time.time())
            for t in range(now, now + 15):
                (folder / time.strftime("USB0_%m%d%H%M%S.jpg", time.gmtime(t))).write_bytes(b"original")
            fsw.link.txrx(1, 0x11, bytes([1, 1, 0, 1, 41, 0, 0, 0])).expect_ack(1, 0x11, 4)
            deadline = time.monotonic() + 4
            while time.monotonic() < deadline:
                status = fsw.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)
                if status[0] & 15 == 4:
                    break
                time.sleep(.05)
            else:
                self.fail("Expected capture failure when both UTC filenames exist")
            self.assertTrue(all(p.read_bytes() == b"original" for p in folder.glob("*.jpg")))

    def test_profile_pwm_lights_capture_then_turns_off(self):
        fsw = Fsw()
        profile = fsw.tmp / "profiles"
        profile.mkdir()
        pwm = fsw.tmp / "pwm3"
        pwm.mkdir()
        for name, value in (("period", "1000000"), ("duty_cycle", "0"), ("enable", "0")):
            (pwm / name).write_text(value)
        observed = fsw.tmp / "observed"
        tool = fsw.tmp / "uvc_tool"
        tool.write_text(
            "#!/usr/bin/env python3\n"
            "import os, pathlib, sys\n"
            "camera = int(sys.argv[1])\n"
            "root = pathlib.Path(os.environ['DAL_UVC_PROFILE_DIR'])\n"
            "path = root / f'camera{camera}.bin'\n"
            "if sys.argv[2] == '--uvc-set':\n"
            "    data = bytes.fromhex(sys.argv[3])\n"
            "    if root.joinpath('wrong_size').exists(): data = data[:8] + bytes(4) + data[12:]\n"
            "    path.write_bytes(data)\n"
            "    print(data.hex())\n"
            "elif sys.argv[2] == '--uvc-get':\n"
            "    print(path.read_bytes().hex() if path.exists() else (bytes([camera, 1]) + bytes(30)).hex())\n"
            "else:\n"
            "    pwm = pathlib.Path(os.environ['DAL_GUI_CAMERA_LED_PWM'])\n"
            "    pathlib.Path(os.environ['DAL_TEST_PWM_OBSERVED']).write_text(\n"
            "        pwm.joinpath('enable').read_text().strip() + ',' +\n"
            "        pwm.joinpath('duty_cycle').read_text().strip())\n"
            "    if root.joinpath('fail').exists(): sys.exit(2)\n"
            "    pathlib.Path(sys.argv[3]).write_bytes(b'\\xff\\xd8test\\xff\\xd9')\n"
        )
        tool.chmod(0o755)
        fsw.extra_env.update({"DAL_UVC_PROFILE_DIR": str(profile),
                              "DAL_GUI_CAMERA_LED_PWM": str(pwm),
                              "DAL_TEST_PWM_OBSERVED": str(observed),
                              "DAL_USB_CAM_TOOL": str(tool)})
        with fsw:
            mode = bytearray(32)
            mode[:8] = bytes((1, 4, 0, 1, 7, 0, 1, 0))
            struct.pack_into("<HH", mode, 8, 3264, 2448)
            setting = ("--json", "uvc_cfg", "usb", "4", "set", "format", "MJPG", "resolution", "3264x2448")
            result = json.loads(fsw.console.run(*setting))
            self.assertTrue(result["ok"], result)
            self.assertEqual(bytes.fromhex(result["payload_hex"]), mode)
            self.assertEqual(fsw.link.txrx(1, 0x10, bytes(mode)).expect_ack(1, 0x10, 32), mode)
            self.assertEqual((profile / "camera4.bin").read_bytes()[:12], bytes((4, 1, 7, 0)) + b"MJPG" + mode[8:12])
            rate = fsw.console.run("uvc_cfg", "usb", "4", "set", "fps", "60")
            self.assertIn("camera=4 mask=0x008 fps=60/1", rate)
            (profile / "wrong_size").touch()
            self.assertFalse(json.loads(fsw.console.run(*setting))["ok"])
            size_only = json.loads(fsw.console.run("--json", "uvc_cfg", "usb", "4", "set",
                                                   "resolution", "3264x2448"))
            self.assertFalse(size_only["ok"])
            (profile / "wrong_size").unlink()
            wire = bytearray(32)
            wire[:6] = bytes((1, 3, 0, 1, 0xb0, 1))
            wire[16] = 1
            wire[17:21] = (5000).to_bytes(4, "little")
            wire[24:26] = (1023).to_bytes(2, "little")
            manual = json.loads(fsw.console.run("--json", "uvc_cfg", "usb", "3", "set",
                                "exposure", "manual", "exposure_time", "5000",
                                "autofocus", "off", "focus", "1023"))
            self.assertTrue(manual["ok"], manual)
            self.assertEqual(bytes.fromhex(manual["payload_hex"]), wire)
            self.assertEqual(fsw.link.txrx(1, 0x10, bytes(wire)).expect_ack(1, 0x10, 32), wire)
            reply = json.loads(fsw.console.run("--json", "uvc_cfg", "2", "set", "led_pwm", "40"))
            self.assertTrue(reply["ok"], reply)
            self.assertEqual(bytes.fromhex(reply["payload_hex"])[31], 40)
            self.assertEqual((profile / "camera2.bin").read_bytes()[31], 40)
            started = int(time.time())
            request = bytes([1, 2, 0, 1, 42, 0, 0, 0])
            fsw.link.txrx(1, 0x11, request).expect_ack(1, 0x11, 4)
            deadline = time.monotonic() + 3
            while time.monotonic() < deadline:
                status = fsw.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)
                if (status[0] >> 4) in (3, 4):
                    break
                time.sleep(0.05)
            self.assertEqual((status[0] >> 4), 3, fsw.log_tail())
            self.assertEqual(observed.read_text(), "1,400000")
            self.assertEqual((pwm / "enable").read_text(), "0")
            images = list((fsw.data_dir).glob("USB1_*.jpg"))
            assert len(images) == 1
            assert images[0].name in {time.strftime("USB1_%m%d%H%M%S.jpg", time.gmtime(t))
                                      for t in range(started, int(time.time()) + 1)}
            (profile / "fail").touch()
            fsw.link.txrx(1, 0x11, bytes([1, 2, 0, 1, 43, 0, 0, 0])).expect_ack(1, 0x11, 4)
            deadline = time.monotonic() + 3
            while time.monotonic() < deadline:
                status = fsw.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)
                if (status[0] >> 4) == 4:
                    break
                time.sleep(0.05)
            self.assertEqual(status[0] >> 4, 4, fsw.log_tail())
            self.assertEqual(status[2:], bytes(4))
            self.assertEqual((pwm / "enable").read_text(), "0")
