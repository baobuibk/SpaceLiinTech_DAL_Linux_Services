"""Video capture, anonymous staging and archive publication through the helper."""
import socket
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from test_usb_cam import cam


class VideoTests(unittest.TestCase):
    def test_archive_after_finalization_and_preserve_existing_file(self):
        control, peer = socket.socketpair()
        with tempfile.TemporaryDirectory() as folder, control, peer:
            archive = Path(folder) / "USB1_1211163030V.jpg"
            avi = b"RIFF\x04\x00\x00\x00AVI fixture"

            def record(argv, **options):
                self.assertEqual(argv[3:7], ["1920", "1080", "60", "10"])
                self.assertIn(control.fileno(), options["pass_fds"])
                self.assertEqual(argv[-1], str(control.fileno()))
                self.assertEqual(Path(argv[2]).stat().st_nlink, 0)
                Path(argv[2]).write_bytes(avi)

            def publish(member, output, **options):
                self.assertEqual(list(archive.parent.iterdir()), [])
                self.assertEqual(member.name, "USB1_1211163030.avi")
                self.assertEqual(member.read_bytes(), avi)
                self.assertTrue(options["pass_fds"])
                output.write_bytes(b"tested archive")

            with patch.object(cam.subprocess, "run", side_effect=record), patch.object(
                    cam, "publish_archive", side_effect=publish) as publisher:
                self.assertEqual(cam.record_video("video", archive, 1920, 1080, 60, 10, control.fileno()), archive)
                with self.assertRaises(FileExistsError):
                    cam.record_video("video", archive, 1920, 1080, 60, 10, control.fileno())
                publisher.assert_called_once()
            self.assertEqual(cam.video_paths(Path(folder) / "clip.avi"), ("clip.avi", Path(folder) / "clip.jpg"))

    def test_no_published_products_on_record_or_archive_failure(self):
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / "clip.avi"
            for error in (subprocess.TimeoutExpired("recorder", 35), subprocess.CalledProcessError(1, "recorder")):
                with patch.object(cam.subprocess, "run", side_effect=error), self.assertRaises(type(error)):
                    cam.record_video("video", output, 1920, 1080, 60, 10, None)
            with patch.object(cam.subprocess, "run"), self.assertRaisesRegex(RuntimeError, "finalize"):
                cam.record_video("video", output, 1920, 1080, 60, 10, None)

            def record(argv, **options):
                Path(argv[2]).write_bytes(b"RIFF1234AVI fixture")

            with patch.object(cam.subprocess, "run", side_effect=record), patch.object(
                    cam, "publish_archive", side_effect=OSError("write failed")), self.assertRaises(OSError):
                cam.record_video("video", output, 1920, 1080, 60, 10, None)
            self.assertEqual(list(output.parent.iterdir()), [])
