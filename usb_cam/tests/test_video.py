"""Video publication and the graceful-stop descriptor on the usb_cam CLI path."""
import socket
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from test_usb_cam import cam


class VideoTests(unittest.TestCase):
    def test_publish_only_finalized_avi_and_preserve_existing_file(self):
        control, peer = socket.socketpair()
        with tempfile.TemporaryDirectory() as folder, control, peer:
            output = Path(folder) / "clip.avi"

            def record(argv, **options):
                self.assertEqual(argv[3:7], ["1920", "1080", "60", "10"])
                self.assertEqual(options["pass_fds"], (control.fileno(),))
                self.assertEqual(argv[-1], str(control.fileno()))
                Path(argv[2]).write_bytes(b"RIFF\x04\x00\x00\x00AVI ")

            with patch.object(cam.subprocess, "run", side_effect=record):
                cam.record_video("video", output, 1920, 1080, 60, 10, control.fileno())
                previous = output.read_bytes()
                with self.assertRaises(FileExistsError):
                    cam.record_video("video", output, 1920, 1080, 60, 10, control.fileno())
                self.assertEqual(output.read_bytes(), previous)
            for error in (subprocess.TimeoutExpired("recorder", 35), subprocess.CalledProcessError(1, "recorder")):
                with patch.object(cam.subprocess, "run", side_effect=error), self.assertRaises(type(error)):
                    cam.record_video("video", Path(folder) / "broken.avi", 1920, 1080, 60, 10, None)
            self.assertEqual(list(Path(folder).iterdir()), [output])
