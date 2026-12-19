"""Exercise the packaged capture script against a streaming V4L2 stand-in."""
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from test_metadata import description
from test_usb_cam import SOURCE, cam


FAKE_V4L = r"""#!/bin/sh
set -eu
cd "$FAKE_CAM"
echo "$@" >> calls
shift 2
case "$*" in
    *--stream-to=-*)
        test -n "$WIDTH" && test -n "$HEIGHT"
        while :; do cat stream; done ;;
    --get-fmt-video) echo "Width/Height : 1920/1080"; echo "Pixel Format : 'MJPG'" ;;
    --get-parm) echo "Frames per second: 30.000 (30/1)" ;;
    --list-ctrls-menus|-L)
        echo "focus_automatic_continuous 0x009a090c (bool) : value=0"
        echo "focus_absolute 0x009a090a (int) : min=1 max=1023 step=1 value=280" ;;
    "-c focus_automatic_continuous=0"|--set-ctrl=focus_automatic_continuous=0) echo 0 > af ;;
    "-C focus_automatic_continuous"|--get-ctrl=focus_automatic_continuous)
        echo "focus_automatic_continuous: $(cat af)" ;;
    "-c focus_absolute="*) echo "${2#*=}" > position ;;
    "-C focus_absolute")
        if test -f mismatch && test -f checked; then echo "focus_absolute: 42"
        else echo "focus_absolute: $(cat position)"; fi
        touch checked ;;
    --set-fmt-video=*|--set-parm=*) ;;
    *) echo "unexpected $*" >&2; exit 3 ;;
esac
"""


class FocusTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = root = Path(temp.name)
        tool = root / "v4l2-ctl"
        tool.write_text(FAKE_V4L)
        tool.chmod(0o755)
        # Split the first SOI marker across reads.
        jpeg = (b"\xff\xd8\xff\xc0\x00\x0b\x08\x04\x38\x07\x80\x01\x01\x11\x00"
                b"\xff\xda\x00\x08\x01\x01\x00\x00\x3f\x00\x1f\xff\xd9")
        (root / "stream").write_bytes(bytes(131071) + jpeg + bytes(8192))
        env = patch.dict(os.environ, PATH=str(root) + os.pathsep + os.environ["PATH"],
                         FAKE_CAM=str(root), WARMUP="0", DELAY="0")
        env.start()
        self.addCleanup(env.stop)
        cam.camera_control_names.cache_clear()
        self.addCleanup(cam.camera_control_names.cache_clear)
        settings = patch.multiple(cam, RAM_DIR=temp.name, PROFILE_DIR=root,
                                  ARCHIVER=shutil.which("7zz") or shutil.which("7z") or shutil.which("7za"),
                                  ARCHIVE_KEY=SOURCE.with_name("usb-camera.pass"))
        settings.start()
        self.addCleanup(settings.stop)

    def test_default_all_ports_and_legacy_auto(self):
        for camera in range(1, 5):
            for mask in (0, cam.AF_BIT):
                saved = bytearray(32)
                saved[:3] = bytes([camera, 1, mask])
                saved[23] = int(bool(mask))
                struct.pack_into("<H", saved, 24, 999)  # stale, mask does not select it
                effective = cam.manual_profile("video", saved)
                self.assertEqual(cam.uvc_decode(effective), cam.AF_BIT | cam.FOCUS_BIT)
                self.assertEqual(struct.unpack_from("<BH", effective, 23), (0, 280))
                self.assertEqual(saved[23], int(bool(mask)))

    def test_auto_request_rejected(self):
        profile = bytearray(32)
        profile[:3] = bytes([1, 1, cam.AF_BIT])
        profile[23] = 1
        with patch.object(cam.sys, "argv", ["usb_cam", "1", "--uvc-set", profile.hex()]):
            with self.assertRaisesRegex(ValueError, "Autofocus is disabled"):
                cam.main()
        self.assertFalse((self.root / "calls").exists())

    def test_streaming_capture_uses_saved_or_default_position(self):
        for camera, position in ((1, 280), (4, 751)):
            profile = bytearray(32)
            profile[:2] = bytes((camera, 1))
            if camera == 4:
                struct.pack_into("<H", profile, 2, cam.FOCUS_BIT)
                struct.pack_into("<H", profile, 24, position)
                cam.uvc_save(profile)
                profile = cam.uvc_profile(camera)
            out = self.root / f"photo{camera}.jpg"
            (self.root / "calls").write_text("")
            cam.capture("/dev/video7", out, 1920, 1080, 8, profile)
            calls = (self.root / "calls").read_text()
            self.assertEqual(calls.count("--stream-mmap=4"), 1)
            self.assertIn("--set-parm=30 --stream-mmap=4 --stream-count=0 --stream-to=-", calls)
            self.assertLess(calls.index("--stream-mmap"), calls.index("-c focus_automatic_continuous=0"))
            self.assertLess(calls.index("-c focus_automatic_continuous=0"), calls.index(f"-c focus_absolute={position}"))
            self.assertEqual(calls.count("-C focus_absolute"), 2)
            self.assertNotIn("focus_automatic_continuous=1", calls)
            data = subprocess.check_output([cam.ARCHIVER, "x", "-so", "-pslt_dal", str(out), "--", out.name])
            self.assertEqual(cam.jpeg_size(data), (1920, 1080))
            metadata = description(data[6:4 + int.from_bytes(data[4:6], "big")])
            self.assertEqual(metadata["requested"]["focus"], position)
            self.assertIsNone(metadata["pre_stream_readback"]["focus"])
            self.assertEqual(metadata["in_stream_readback"], {"autofocus": False, "focus": position})

    def test_post_capture_readback_mismatch_publishes_nothing(self):
        out = self.root / "bad.jpg"
        (self.root / "mismatch").touch()
        with self.assertRaisesRegex(RuntimeError, "focus_absolute=280"):
            cam.capture("/dev/video7", out, 1920, 1080, 8)
        self.assertFalse(out.exists())
        self.assertFalse(list(self.root.glob("dal-usb-camera-*")))
