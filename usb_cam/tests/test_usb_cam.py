import fcntl
import importlib.util
import json
import shutil
import struct
from pathlib import Path
import subprocess
import tempfile
import threading
import unittest
from unittest.mock import patch

SOURCE = Path(__file__).resolve().parents[1] / "files" / "usb_cam.py"
spec = importlib.util.spec_from_file_location("usb_cam", SOURCE)
cam = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cam)


class CameraTests(unittest.TestCase):
    def setUp(self):
        cam.camera_control_names.cache_clear()
        self.addCleanup(cam.camera_control_names.cache_clear)
        ram = tempfile.TemporaryDirectory()
        self.addCleanup(ram.cleanup)
        tool = shutil.which("7zz") or shutil.which("7z") or shutil.which("7za")
        config = patch.multiple(cam, RAM_DIR=ram.name, ARCHIVER=tool,
                                ARCHIVE_KEY=SOURCE.with_name("usb-camera.pass"))
        config.start()
        self.addCleanup(config.stop)

    def unpack(self, archive, member):
        return subprocess.check_output([cam.ARCHIVER, "x", "-so", "-pslt_dal",
                                        str(archive), "--", member])

    def test_self_test_waits_for_lock_and_restores_route_after_capture_error(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            original = {"sel_usb_sw0": "0", "sel_usb_sw1": "1",
                        "en_switch_usb": "0", "usb_1_pwr_en": "0"}
            for pin, value in original.items():
                (root / pin).mkdir()
                (root / pin / "brightness").write_text(value)
            with (root / "lock").open("a") as owner, (root / "lock").open("a") as client:
                fcntl.flock(owner, fcntl.LOCK_EX)
                release = threading.Timer(0.1, lambda: fcntl.flock(owner, fcntl.LOCK_UN))
                release.start()
                with patch.object(cam, "LEDS", root), self.assertRaisesRegex(RuntimeError, "capture failed"):
                    with cam.camera_session(client, 1, True):
                        with self.assertRaises(BlockingIOError):
                            fcntl.flock(owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        for pin in original:
                            cam.led(pin, 1)
                        raise RuntimeError("capture failed")
                release.join()
                for pin, value in original.items():
                    self.assertEqual((root / pin / "brightness").read_text().strip(), value)

    def test_keep_live_selected_camera_but_switch_for_other_camera(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name, value in {"sel_usb_sw0": "0", "sel_usb_sw1": "0", "en_switch_usb": "0",
                                "usb_1_pwr_en": "1", "usb_2_pwr_en": "1"}.items():
                (root / name).mkdir()
                (root / name / "brightness").write_text(value)
            with patch.object(cam, "LEDS", root), patch.object(cam, "USB", root), \
                    patch.object(cam, "find_camera", return_value="/dev/video2"), \
                    patch.object(cam, "led", wraps=cam.led) as led, patch.object(cam.time, "sleep"):
                self.assertEqual(cam.select_camera(1, 0, 0, "1-3", 1), "/dev/video2")
                led.assert_not_called()
                self.assertEqual(cam.select_camera(2, 1, 0, "1-3", 1), "/dev/video2")
                self.assertEqual(led.call_args_list[0].args, ("en_switch_usb", 1))
                self.assertEqual(led.call_args_list[-1].args, ("en_switch_usb", 0))

    def test_retry_frame_on_reenumerated_device_before_publishing_once(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "camera.7z"
            with patch.object(cam, "uvc_apply") as apply, patch.object(cam, "uvc_readback"), \
                    patch.object(cam, "run", return_value=""), patch.object(cam, "find_camera", return_value="/dev/video4"), \
                    patch.object(cam, "jpeg_size", side_effect=[RuntimeError("empty JPEG"), (1920, 1080)]), \
                    patch.object(cam, "capture_metadata"), patch.object(cam, "tag_jpeg", return_value=b"tagged"), \
                    patch.object(cam, "publish_archive", side_effect=OSError("SD read-only")) as publish:
                with self.assertRaisesRegex(OSError, "SD read-only"):
                    cam.capture("/dev/video2", output, 1920, 1080, 1, route="1-3")
                self.assertEqual([call.args[0] for call in apply.call_args_list], ["/dev/video2", "/dev/video4"])
                publish.assert_called_once()

    def test_manual_params_set_modes_before_absolute_values_and_read_back(self):
        listing = """auto_exposure 0x009a0901 (menu) : value=3
            1: Manual Mode
            3: Aperture Priority Mode
            exposure_time_absolute 0x009a0902 (int) : value=157
            focus_automatic_continuous 0x009a090c (bool) : value=1"""
        blob = bytearray(32)
        blob[:4] = bytes((3, 1, 0xb0, 1))
        blob[16] = 1
        blob[17:21] = (5000).to_bytes(4, 'little')
        blob[24:26] = (1023).to_bytes(2, 'little')
        writes = []
        def v4l2(*args):
            option = args[-1]
            if option == "--list-ctrls-menus":
                return listing
            if option.startswith("--set-ctrl="):
                writes.append(option.split("=", 1)[1])
                return ""
            name = option.split("=")[1]
            value = dict(pair.split("=") for pair in writes)[name]
            return f"{name}: {value}"
        cam.camera_control_names.cache_clear()
        self.addCleanup(cam.camera_control_names.cache_clear)
        with patch.object(cam, "run", v4l2):
            cam.uvc_apply("video", blob)
            self.assertEqual(cam.uvc_readback("video", 3, blob), blob)
            self.assertEqual(writes, ["auto_exposure=1", "exposure_time_absolute=5000",
                                     "focus_automatic_continuous=0", "focus_absolute=1023"])
            blob[2:4] = bytes((0x10, 0))
            blob[16] = 0
            cam.uvc_apply("video", blob)
            self.assertEqual(writes[-1], "auto_exposure=3")

    def test_camera_led_pwm_is_saved_with_profile_and_survives_readback(self):
        old = bytearray(32)
        old[0:2] = bytes((2, 1))
        old[2:4] = (1 << 12).to_bytes(2, "little")
        old[31] = 35
        update = bytearray(32)
        update[0:2] = bytes((2, 1))
        update[2:4] = (1 << 12).to_bytes(2, "little")
        update[31] = 70
        merged = cam.uvc_merge(bytes(old), bytes(update))
        self.assertEqual(merged[31], 70)
        self.assertEqual(cam.uvc_decode(merged), 1 << 12)
        with patch.object(cam, "run", side_effect=AssertionError("PWM is not V4L2")):
            cam.uvc_apply("/dev/video0", merged)
            self.assertEqual(cam.uvc_readback("/dev/video0", 2, merged), merged)
        update[31] = 101
        with self.assertRaisesRegex(ValueError, "CAMERA_LED"):
            cam.uvc_decode(update)

    def test_uvc_profile_merges_fields_and_clears_manual_exposure(self):
        old = bytearray(32)
        old[0:2] = bytes((2, 1))
        old[2:4] = ((1 << 4) | (1 << 5)).to_bytes(2, "little")
        old[16] = 1
        old[17:21] = (200).to_bytes(4, "little")
        new = bytearray(32)
        new[0:2] = bytes((2, 1))
        new[2:4] = (1 << 4).to_bytes(2, "little")
        merged = cam.uvc_merge(bytes(old), bytes(new))
        self.assertEqual(cam.uvc_decode(merged), 1 << 4)
        self.assertEqual(merged[16], 0)

    def test_switch_enable_is_active_low_and_checked(self):
        with tempfile.TemporaryDirectory() as directory:
            leds = Path(directory)
            brightness = leds / "en_switch_usb" / "brightness"
            brightness.parent.mkdir()
            brightness.write_text("1\n")
            with patch.object(cam, "LEDS", leds):
                with self.assertRaisesRegex(RuntimeError, "OE is not active"):
                    cam.require_switch_enabled()
                cam.led("en_switch_usb", 0)
                cam.require_switch_enabled()
                self.assertEqual(brightness.read_text(), "0\n")

    def test_project_builds_standalone_deploy_command(self):
        builder = SOURCE.parents[1] / "build_bundle.py"
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            (work / "usb_cam.py").write_text(SOURCE.read_text())
            script = SOURCE.with_name("chup_yocto.sh")
            shutil.copyfile(script, work / script.name)
            (work / "usb-cam.json").write_text(
                '{"usb_path":"1-3","cameras":{"1":[0,0],"2":null}}')

            bundled = work / "usb_cam"
            subprocess.run(["python3", str(builder), str(work / "usb_cam.py"),
                            str(work / "usb-cam.json"), str(bundled)], check=True)
            self.assertTrue(bundled.read_text().startswith("#!/bin/sh\n"))
            # No source/config files are present alongside the deployed executable.
            (work / "usb_cam.py").unlink()
            (work / script.name).unlink()
            self.assertIn(repr(script.read_text()), bundled.read_text())
            (work / "usb-cam.json").unlink()
            result = subprocess.run(["sh", str(bundled), "--help"],
                                    capture_output=True, text=True, cwd="/")
            self.assertEqual(result.returncode, 0, result.stderr)
            (work / "invalid.json").write_text(
                '{"usb_path":"1-3","cameras":{"2":[0,2]}}')
            result = subprocess.run(["sh", str(bundled), "2", "--config",
                                     str(work / "invalid.json")],
                                    capture_output=True, text=True, cwd="/")
            self.assertEqual(result.returncode, 1)
            self.assertIn("Camera 2: configure", result.stderr)
            self.assertNotIn("No such file", result.stderr)

    def test_camera_map_matches_switch_truth_table(self):
        config = json.loads((SOURCE.parent / "usb-cam.json").read_text())
        self.assertEqual(config["default_resolution"], [1920, 1080])
        for camera, bits in enumerate(((0, 0), (1, 0), (0, 1), (1, 1)), 1):
            with self.subTest(camera=camera):
                self.assertEqual(cam.selection(config, camera),
                                 (list(bits), "1-3"))

    def test_unconfigured_camera_refused(self):
        with self.assertRaisesRegex(ValueError, "configure"):
            cam.selection({"usb_path": "1-3", "cameras": {"2": None}}, 2)

    def test_invalid_switch_bit_refused(self):
        with self.assertRaises(ValueError):
            cam.selection({"usb_path": "1-3", "cameras": {"1": [0, 2]}}, 1)

    def test_find_image_excludes_metadata_and_other_usb_port(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            videos = root / "video4linux"
            videos.mkdir()
            driver = root / "uvcvideo"
            driver.mkdir()
            for node, route, index in (("video2", "1-3", 0),
                                       ("video3", "1-3", 1),
                                       ("video4", "1-2", 0)):
                usb = root / route
                usb.mkdir(exist_ok=True)
                (usb / "idVendor").write_text("05a3")
                interface = usb / (route + ":1.0")
                interface.mkdir(exist_ok=True)
                if not (interface / "driver").exists():
                    (interface / "driver").symlink_to(driver)
                entry = videos / node
                entry.mkdir()
                (entry / "device").symlink_to(interface)
                (entry / "index").write_text(str(index))
            with patch.object(cam, "VIDEO", videos):
                self.assertEqual(cam.find_camera("1-3"), "/dev/video2")

    def test_mjpg_rates_match_reference_and_size_only_switch_selects_rate(self):
        self.assertEqual(cam.MJPG_FPS, {
            (3264, 2448): 15, (2592, 1944): 15,
            (1600, 1200): 30, (1920, 1080): 30, (1280, 720): 30,
            (800, 600): 30, (640, 480): 30,
        })
        old = cam.mode_profile(bytes([1, 1]) + bytes(30))
        update = bytearray(32)
        update[:3] = bytes((1, 1, 6))
        struct.pack_into("<HH", update, 8, 3264, 2448)
        restored = cam.mode_profile(cam.uvc_merge(old, update))
        self.assertEqual(struct.unpack_from("<HHHH", restored, 8), (3264, 2448, 15, 1))
        update[2] |= 8
        struct.pack_into("<HH", update, 12, 30, 1)
        with patch.object(cam, "run", side_effect=AssertionError("invalid mode reached device")):
            with self.assertRaisesRegex(ValueError, "requires 15"):
                cam.uvc_apply("video", update)
        struct.pack_into("<HH", update, 8, 320, 240)  # advertised for YUYV only
        with self.assertRaisesRegex(ValueError, "Unsupported"):
            cam.mode_profile(update)

    def test_actual_rate_is_read_back_and_unconfirmed_rates_are_rejected(self):
        wanted = cam.mode_profile(bytes([1, 1]) + bytes(30))
        info = "Width/Height : 1920/1080\nPixel Format : 'MJPG'\nFrames per second: 30.000 (30/1)"
        for text in (info, info.replace("30.000 (30/1)", "30.000 (60/2)")):
            with patch.object(cam, "run", side_effect=[text, text]):
                result = cam.uvc_readback("video", 1, wanted)
                num, den = struct.unpack_from("<HH", result, 12)
                self.assertEqual(num, den*30)
        for text in ("Frames per second: 15.000 (15/1)", "unsupported"):
            with patch.object(cam, "run", side_effect=[info, text]):
                with self.assertRaises(RuntimeError):
                    cam.uvc_readback("video", 1, wanted)

    def test_hd_usb_1080p_reuses_legacy_profile_and_requests_60_on_both_handles(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            route = root / "1-3"
            route.mkdir()
            (route / "idVendor").write_text("05a3\n")
            (route / "idProduct").write_text("4689\n")
            legacy = cam.mode_profile(bytes((3, 1, 0, 16)) + bytes(27) + bytes((10,)))
            with patch.object(cam, "USB", root), patch.object(cam, "PROFILE_DIR", root):
                cam.uvc_save(legacy)
                rates = cam.camera_rates("1-3")
                saved = cam.uvc_profile(3, rates)
                self.assertEqual(saved[31], 10)
                self.assertEqual(struct.unpack_from("<HH", saved, 12), (60, 1))
                with self.assertRaisesRegex(ValueError, "requires 60"):
                    cam.uvc_apply("video", cam.uvc_merge(saved, legacy), rates=rates)
                with patch.object(cam, "configure_format"), patch.object(cam, "run") as run:
                    run.side_effect = ["", "", "Width/Height : 1920/1080\nPixel Format : 'MJPG'",
                                       "Frames per second: 60.000 (60/1)", ""]
                    # The mock streaming process leaves the temporary file empty.
                    with self.assertRaisesRegex(RuntimeError, "JPEG"):
                        cam.capture("video", root / "shot.jpg", 1920, 1080, 15, saved, rates=rates)
                    self.assertIn("--set-parm=60", run.call_args_list[1].args)
                    self.assertIn("--set-parm=60", run.call_args_list[-1].args)
                    self.assertIn("--stream-skip=1", run.call_args_list[-1].args)
                    self.assertIn("--stream-count=1", run.call_args_list[-1].args)
                cam.uvc_save(saved)
                (route / "idProduct").write_text("0001\n")
                self.assertEqual(cam.uvc_profile(3, cam.camera_rates("1-3")), legacy)

    def test_control_bounds_reject_before_hardware(self):
        for bit, fmt, offset, name, minimum, maximum in cam.CONTROL_RANGES:
            blob = bytearray(32)
            blob[:2] = bytes((2, 1))
            struct.pack_into("<H", blob, 2, 1 << bit)
            for value in (minimum, maximum):
                struct.pack_into(fmt, blob, offset, value)
                cam.validate_controls(blob, 1 << bit)
            for value in [maximum + 1] + ([minimum - 1] if minimum else []):
                struct.pack_into(fmt, blob, offset, value)
                with patch.object(cam, "run", side_effect=AssertionError("invalid control reached device")):
                    with self.assertRaisesRegex(ValueError, name):
                        cam.uvc_apply("video", blob)

    def test_format_substitution_refused(self):
        with patch.object(cam, "run", side_effect=[
                "", "Width/Height : 640/480\nPixel Format : 'YUYV'"]):
            with self.assertRaisesRegex(RuntimeError, "did not accept"):
                cam.configure_format("/dev/video2", 1920, 1080)

    def test_capture_output_and_failures(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "capture.jpg"

            def frame(width, height):
                sof = b"\xff\xc0\x00\x0b\x08" + struct.pack(">HH", height, width) + b"\x01\x01\x11\x00"
                return b"\xff\xd8" + sof + b"\xff\xda\x00\x08\x01\x01\x00\x00\x3f\x00\x1f\xff\xd9"

            expected = (1920, 1080)
            emitted = expected
            rates = cam.MJPG_FPS

            def stream(*args, **kwargs):
                if args[-1] == "--list-ctrls-menus":
                    return ""  # Fixed-focus camera.
                if args[-1].startswith("--set-parm="):
                    return ""
                if args[-1] == "--get-parm":
                    return "Frames per second: 60.000 (60/1)"
                if args[-1] == "--get-fmt-video":
                    return f"Width/Height : {expected[0]}/{expected[1]}\nPixel Format : 'MJPG'"
                path = next(x.split("=", 1)[1] for x in args
                            if x.startswith("--stream-to="))
                self.assertIn(cam.mjpg_format(*expected), args)
                self.assertIn(f"--set-parm={rates[expected]}", args)
                self.assertEqual("--stream-skip=1" in args, rates[expected] == 60)
                self.assertIn("--stream-count=1", args)
                Path(path).write_bytes(frame(*emitted))
                return ""

            with patch.object(cam, "configure_format"), patch.object(cam, "run", stream):
                profile = cam.mode_profile(bytes([1, 1]) + bytes(30))
                with self.assertRaisesRegex(RuntimeError, "camera reports 60/1"):
                    cam.uvc_readback("/dev/video2", 1, profile)
                cam.capture("/dev/video2", output, 1920, 1080, 1)
                archive = output
                self.assertFalse(output.with_suffix(".7z").exists())
                original_archive = archive.read_bytes()
                self.assertTrue(original_archive.startswith(b"7z\xbc\xaf\x27\x1c"))
                published = self.unpack(archive, output.name)
                wrong = subprocess.run([cam.ARCHIVER, "l", "-slt", "-pwrong", str(archive)],
                                       capture_output=True)
                self.assertNotEqual(wrong.returncode, 0)
                self.assertNotIn(b"Path = " + output.name.encode(), wrong.stdout.splitlines())
                end = 4 + int.from_bytes(published[4:6], "big")
                self.assertEqual(published[2:4], b"\xff\xe1")
                self.assertEqual(published[:2] + published[end:], frame(*expected))
                self.assertIn(b'"fps":"60/1"', published[6:end])
                with self.assertRaises(FileExistsError):
                    cam.capture("/dev/video2", output, 1920, 1080, 1)
                self.assertEqual(archive.read_bytes(), original_archive)
                rates = {**cam.MJPG_FPS, (1920, 1080): 60}
                fresh = root / "first-hd.jpg"
                cam.capture("video", fresh, *cam.DEFAULT_SIZE, 1, rates=rates)
                self.assertEqual(cam.jpeg_size(self.unpack(fresh, fresh.name)), expected)
                expected = (3264, 2448)
                updated = cam.mode_profile(bytes([2, 1]) + bytes(30), *expected)
                with self.assertRaisesRegex(RuntimeError, "JPEG is 1920x1080, expected 3264x2448"):
                    cam.capture("video", root / "wrong.jpg", 1920, 1080, 1, updated)
                self.assertFalse((root / "wrong.jpg").exists())
                emitted = expected
                cam.capture("video", root / "large.jpg", 1920, 1080, 1, updated)
                self.assertEqual(cam.jpeg_size(self.unpack(root / "large.jpg", "large.jpg")), expected)
            with patch.object(cam, "configure_format"), patch.object(
                    cam, "run", side_effect=subprocess.TimeoutExpired("v4l2-ctl", 1)):
                with self.assertRaises(subprocess.TimeoutExpired):
                    cam.capture("/dev/video2", root / "failed.jpg", 1920, 1080, 1)
            self.assertFalse((root / "failed.jpg").exists())
            self.assertEqual(list(root.glob(".usb-cam-*")), [])

    def test_archive_test_failure_publishes_nothing(self):
        with tempfile.TemporaryDirectory() as directory:
            archive = Path(directory) / "USB3_0109173319.7z"
            jpeg = Path(cam.RAM_DIR) / "USB3_0109173319.jpg"
            jpeg.write_bytes(b"sample")
            self.assertEqual(cam.photo_paths(archive), (jpeg.name, archive))
            def failed_verify(args, **kwargs):
                if args[1] == "a":
                    Path(args[args.index("--")-1]).write_bytes(b"incomplete")
                else:
                    raise subprocess.CalledProcessError(2, args)
            with patch.object(subprocess, "run", failed_verify), self.assertRaises(subprocess.CalledProcessError):
                cam.publish_archive(jpeg, archive)
            self.assertEqual(list(archive.parent.iterdir()), [])

    def test_empty_capture_not_published(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "empty.jpg"
            with patch.object(cam, "uvc_apply"), patch.object(cam, "uvc_readback"), patch.object(cam, "run", return_value=""):
                with self.assertRaisesRegex(RuntimeError, "JPEG"):
                    cam.capture("/dev/video2", output, 1920, 1080, 1)
            self.assertFalse(output.exists())
            self.assertEqual(list(Path(directory).iterdir()), [])


if __name__ == "__main__":
    unittest.main()
