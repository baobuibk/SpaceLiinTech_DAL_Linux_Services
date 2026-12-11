"""Check EXIF/TIFF layout independently of the capture writer."""
import json
import struct
import unittest

from test_usb_cam import cam


def description(app1):
    tiff = app1[6:]
    order = {b"II": "<", b"MM": ">"}[tiff[:2]]
    ifd, = struct.unpack_from(order + "I", tiff, 4)
    count, = struct.unpack_from(order + "H", tiff, ifd)
    for i in range(count):
        tag, kind, length, offset = struct.unpack_from(order + "HHII", tiff, ifd + 2 + 12 * i)
        if tag == 0x010e and kind == 2:
            return json.loads(tiff[offset:offset + length - 1])
    raise AssertionError("No EXIF ImageDescription")


class MetadataTests(unittest.TestCase):
    def test_requested_and_returned_controls_with_missing_and_zero_fields(self):
        req = bytearray(cam.mode_profile(bytes((3, 1)) + bytes(30)))
        missing = cam.capture_metadata(req, req, "2026-12-11T12:34:56Z")
        self.assertIsNone(missing["led_pwm_requested_pct"])
        for key in ("exposure_mode", "exposure_100us", "autofocus", "focus", "gain"):
            self.assertIsNone(missing["pre_stream_readback"][key])
        struct.pack_into("<H", req, 2, 0x11bf)
        req[16] = 1
        struct.pack_into("<I", req, 17, 157)
        struct.pack_into("<H", req, 24, 500)
        observed = req.copy()
        struct.pack_into("<H", observed, 24, 330)
        details = cam.capture_metadata(req, observed, "2026-12-11T12:34:56Z")
        data = cam.tag_jpeg(b"\xff\xd8\xff\xe0\x00\x07AVI1\0\xff\xd9", details)
        self.assertEqual(data[2:11], b"\xff\xe0\x00\x07AVI1\0")
        result = description(data[15:-2])
        self.assertEqual(result["camera"], "CAM3")
        self.assertEqual(result["requested"]["focus"], 500)
        self.assertEqual(result["pre_stream_readback"]["focus"], 330)
        self.assertEqual(result["pre_stream_readback"]["exposure_100us"], 157)
        self.assertIs(result["pre_stream_readback"]["autofocus"], False)
        self.assertEqual(result["led_pwm_requested_pct"], 0)

    def test_existing_camera_ifd_and_other_jpeg_segments_survive(self):
        tiff = b"MM" + struct.pack(">HIH", 42, 8, 2)
        tiff += struct.pack(">HHI4s", 0x010e, 2, 4, b"old\0")
        tiff += struct.pack(">HHIHHI", 0x0112, 3, 1, 6, 0, 0)
        old = b"Exif\0\0" + tiff
        original = b"\xff\xd8\xff\xe1" + struct.pack(">H", len(old) + 2) + old + b"\xff\xd9"
        tagged = cam.tag_jpeg(original, {"camera": "CAM1"})
        merged = tagged[6:-2]
        self.assertEqual(description(merged), {"camera": "CAM1", "camera_description": "old"})
        new_tiff = merged[6:]
        root, = struct.unpack_from(">I", new_tiff, 4)
        self.assertEqual(new_tiff[root + 14:root + 26], tiff[22:34])
        self.assertEqual(tagged.count(b"Exif\0\0"), 1)

    def test_unusable_camera_exif_preserved_with_readable_comment(self):
        old = b"\xff\xd8\xff\xe1\x00\x0bExif\0\0bad"
        tagged = cam.tag_jpeg(old + b"\xff\xd9", {"camera": "CAM1"})
        self.assertTrue(tagged.startswith(old + b"\xff\xfe"))
        self.assertEqual(json.loads(tagged[len(old) + 4:-2]), {"camera": "CAM1"})
