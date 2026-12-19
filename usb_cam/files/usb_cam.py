#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Select a DAL USB camera and capture encrypted MJPEG photos and video."""
import argparse
from contextlib import contextmanager
from functools import lru_cache
import fcntl
import json
import os
from pathlib import Path
import re
import signal
import shutil
import subprocess
import sys
import tempfile
import time
import struct

LEDS = Path("/sys/class/leds")
USB = Path("/sys/bus/usb/devices")
VIDEO = Path("/sys/class/video4linux")
DEFAULT_CONFIG = None  # Replaced with usb-cam.json by the Yocto build.
FOCUS_SCRIPT = None
DEFAULT_FOCUS = 280
AF_BIT = 1 << 7
FOCUS_BIT = 1 << 8
DEFAULT_SIZE = (1920, 1080)  # Also supports older camera maps without default_resolution.
ARCHIVER = "/home/root/tools/bin/7zzs"
ARCHIVE_KEY = Path("/etc/dal/usb-camera.pass")
RAM_DIR = "/dev/shm"
PROFILE_DIR = Path(os.environ.get("DAL_UVC_PROFILE_DIR", "/var/lib/dal/uvc"))
UVC_FIELDS = ((0, 4, 8), (1, 8, 2), (2, 10, 2), (3, 12, 4),
              (4, 16, 1), (5, 17, 4), (6, 21, 2), (7, 23, 1),
              (8, 24, 2), (9, 26, 1), (10, 27, 2), (11, 29, 2),
              (12, 31, 1))  # OBC CAMERA_LED duty, not a V4L2 control
# MJPG modes listed for the DAL Arducam in ref/USB_CAM_CFG/usbcam_list-format.txt.
MJPG_FPS = {
    (3264, 2448): 15, (2592, 1944): 15, (1920, 1080): 30, (1600, 1200): 30,
    (1280, 720): 30, (800, 600): 30, (640, 480): 30,
}
HD_USB_1080P = (1920, 1080)
# Profile bit, byte format, offset, name, minimum and maximum from usbcam_info.txt.
CONTROL_RANGES = (
    (5, "<I", 17, "exposure_time", 1, 5000),
    (6, "<H", 21, "gain", 0, 100),
    (8, "<H", 24, "focus", 1, 1023),
    (10, "<H", 27, "white_balance_temp", 2800, 6500),
    (11, "<h", 29, "brightness", -64, 64),
)

UVC_MASK = (1 << len(UVC_FIELDS)) - 1


def camera_rates(route):
    usb = USB / route
    if ((usb / "idVendor").read_text().strip().lower() == "05a3"
            and (usb / "idProduct").read_text().strip().lower() == "4689"):
        return {**MJPG_FPS, HD_USB_1080P: 60}
    return MJPG_FPS


def uvc_decode(blob):
    if len(blob) != 32 or blob[0] not in range(1, 5) or blob[1] != 1:
        raise ValueError("invalid UVC configuration header")
    mask = int.from_bytes(blob[2:4], "little")
    if mask & ~UVC_MASK:
        raise ValueError("unknown UVC field mask")
    if blob[31] > 100 or (blob[31] and not mask & (1 << 12)):
        raise ValueError("invalid CAMERA_LED duty")
    width, height = struct.unpack_from("<HH", blob, 8)
    fps_num, fps_den = struct.unpack_from("<HH", blob, 12)
    if mask & 1 and blob[4:8] != b"MJPG":
        raise ValueError("only MJPG capture is supported")
    if (mask & 2 and not width) or (mask & 4 and not height):
        raise ValueError("width and height must be positive")
    if mask & 8 and (not fps_num or not fps_den):
        raise ValueError("frame rate numerator and denominator must be positive")
    if mask & (1 << 4) and blob[16] not in (0, 1):
        raise ValueError("invalid exposure mode")
    if mask & (1 << 7) and blob[23] not in (0, 1):
        raise ValueError("invalid autofocus mode")
    if mask & (1 << 9) and blob[26] not in (0, 1):
        raise ValueError("invalid white balance mode")
    if (mask & (1 << 4) and mask & (1 << 5) and not blob[16]) or (
            mask & (1 << 7) and mask & (1 << 8) and blob[23]) or (
            mask & (1 << 9) and mask & (1 << 10) and blob[26]):
        raise ValueError("manual control conflicts with automatic mode")
    return mask


def validate_controls(blob, mask):
    for bit, fmt, offset, name, minimum, maximum in CONTROL_RANGES:
        if mask & (1 << bit):
            value, = struct.unpack_from(fmt, blob, offset)
            if not minimum <= value <= maximum:
                raise ValueError(f"{name} must be between {minimum} and {maximum}")


def mode_profile(blob, width=DEFAULT_SIZE[0], height=DEFAULT_SIZE[1], *, rates=MJPG_FPS):
    """Fill any unspecified image-mode fields and validate the effective MJPG tuple."""
    normalized = bytearray(blob)
    mask = uvc_decode(blob)
    if mask & 2:
        width, = struct.unpack_from("<H", blob, 8)
    if mask & 4:
        height, = struct.unpack_from("<H", blob, 10)
    rate = rates.get((width, height))
    if rate is None:
        raise ValueError(f"Unsupported MJPG size {width}x{height}")
    num, den = struct.unpack_from("<HH", blob, 12)
    if mask & 8 and num != rate * den:
        raise ValueError(f"MJPG {width}x{height} requires {rate} fps")
    struct.pack_into("<H4sHHHH", normalized, 2, mask | 15, b"MJPG", width, height, rate, 1)
    return normalized


def read_fps(device):
    output = run("v4l2-ctl", "-d", device, "--get-parm")
    match = re.search(r"Frames per second\s*:[^\n]*?\((\d+)/(\d+)\)", output)
    if not match:
        raise RuntimeError("Cannot read back the camera frame rate")
    num, den = map(int, match.groups())
    if not (0 < num <= 65535 and 0 < den <= 65535):
        raise RuntimeError(f"Invalid reported frame rate {num}/{den}")
    return num, den


def uvc_profile(camera, rates=MJPG_FPS):
    path = PROFILE_DIR / f"camera{camera}.bin"
    if not path.exists():
        return None
    blob = path.read_bytes()
    mask = uvc_decode(blob)
    if blob[0] != camera:
        raise ValueError("camera profile ID mismatch")
    # Profiles belong to a mux port. A prior release or camera may have saved
    # the other 1080p rate. Re-select it from the attached device on load.
    width, height, num, den = struct.unpack_from("<HHHH", blob, 8)
    if (mask & 14 == 14 and (width, height) == HD_USB_1080P
            and num in (30 * den, 60 * den)):
        blob = bytearray(blob)
        struct.pack_into("<HH", blob, 12, rates[HD_USB_1080P], 1)
        blob = bytes(blob)
    return blob


def uvc_save(blob):
    PROFILE_DIR.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = PROFILE_DIR / f"camera{blob[0]}.bin"
    fd, name = tempfile.mkstemp(prefix=".uvc-", dir=PROFILE_DIR)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(blob)
        os.replace(name, path)
    finally:
        if os.path.exists(name):
            os.unlink(name)


def uvc_merge(old, new):
    if old is None:
        return new
    merged = bytearray(old)
    old_mask = uvc_decode(old)
    new_mask = uvc_decode(new)
    for bit, offset, size in UVC_FIELDS:
        if new_mask & (1 << bit):
            merged[offset:offset + size] = new[offset:offset + size]
    mask = old_mask | new_mask
    if new_mask & 6 and not new_mask & 8:
        mask &= ~8
    if new_mask & (1 << 4) and not new[16]:
        mask &= ~(1 << 5)
    if new_mask & (1 << 7) and new[23]:
        mask &= ~(1 << 8)
    if new_mask & (1 << 9) and new[26]:
        mask &= ~(1 << 10)
    merged[2:4] = mask.to_bytes(2, "little")
    uvc_decode(merged)
    return bytes(merged)


@lru_cache(maxsize=1)
def camera_control_names(device):
    # v4l2-ctl names changed between kernel versions. The V4L2 IDs are stable.
    listing = run("v4l2-ctl", "-d", device, "--list-ctrls-menus")
    names = {int(ctrl_id, 16): name for name, ctrl_id in
             re.findall(r"^\s*(\w+)\s+(0x[0-9a-fA-F]+)\s+\(", listing, re.M)}
    exposure = re.search(r"0x009a0901[^\n]*\n((?:[ \t]+\d+:[^\n]*(?:\n|$))*)", listing)
    # UVC fixed-aperture cameras commonly offer Aperture Priority (3) for AE.
    auto = 3 if exposure and re.search(r"^\s*3:", exposure[1], re.M) else 0
    return names, auto


def manual_profile(device, blob):
    """Use the saved manual position, including on ports with a legacy AF profile."""
    mask = uvc_decode(blob)
    result = bytearray(blob)
    names, _ = camera_control_names(device)
    result[23] = 0
    if 0x009a090c in names:
        mask |= AF_BIT
    else:
        mask &= ~AF_BIT
    if 0x009a090a in names and not mask & FOCUS_BIT:
        struct.pack_into("<H", result, 24, DEFAULT_FOCUS)
        mask |= FOCUS_BIT
    if mask & FOCUS_BIT and 0x009a090a not in names:
        raise RuntimeError("Camera lacks the configured focus_absolute control")
    struct.pack_into("<H", result, 2, mask)
    return result


def manual_control_names(device, mask):
    if not mask & 0xb0:
        return {}, 0
    names, auto = camera_control_names(device)
    ids = {4: 0x009a0901, 5: 0x009a0902, 7: 0x009a090c}
    resolved = {}
    for bit, ctrl_id in ids.items():
        if mask & (1 << bit):
            if ctrl_id not in names:
                raise RuntimeError(f"camera lacks V4L2 control 0x{ctrl_id:08x}")
            resolved[bit] = names[ctrl_id]
    return resolved, auto


def uvc_apply(device, blob, default_size=DEFAULT_SIZE, *, rates=MJPG_FPS):
    """Apply only selected fields; v4l2-ctl fails on unsupported controls."""
    mask = uvc_decode(blob)
    if mask & AF_BIT and blob[23]:
        raise ValueError("Autofocus is disabled; select a manual focus position")
    validate_controls(blob, mask)
    if mask & 15:
        blob = mode_profile(blob, *default_size, rates=rates)
        width, height, num, den = struct.unpack_from("<HHHH", blob, 8)
        configure_format(device, width, height)
        run("v4l2-ctl", "-d", device, f"--set-parm={num / den:g}")
    names, auto = manual_control_names(device, mask)
    controls = ((4, names.get(4), 1 if blob[16] else auto, None),
                (5, names.get(5), int.from_bytes(blob[17:21], "little"), 4),
                (6, "gain", int.from_bytes(blob[21:23], "little"), None),
                (7, names.get(7), blob[23], None),
                (8, "focus_absolute", int.from_bytes(blob[24:26], "little"), 7),
                (9, "white_balance_automatic", blob[26], None),
                (10, "white_balance_temperature", int.from_bytes(blob[27:29], "little"), 9),
                (11, "brightness", int.from_bytes(blob[29:31], "little", signed=True), None))
    for bit, name, value, auto_bit in controls:
        if mask & (1 << bit):
            if auto_bit is not None and mask & (1 << auto_bit):
                if (bit == 5 and not blob[16]) or (bit == 8 and blob[23]) or (bit == 10 and blob[26]):
                    raise ValueError(f"{name} conflicts with automatic mode")
            run("v4l2-ctl", "-d", device, f"--set-ctrl={name}={value}")
    return blob


def uvc_readback(device, camera, requested, *, single_frame=False):
    """Return a verified profile. Unsupported fields cause the request to fail."""
    blob = bytearray(requested)
    mask = uvc_decode(blob)
    if mask & 7:
        fmt = run("v4l2-ctl", "-d", device, "--get-fmt-video")
        dims = re.search(r"Width/Height\s*:\s*(\d+)\s*/\s*(\d+)", fmt)
        if not dims or "'MJPG'" not in fmt:
            raise RuntimeError("camera did not accept MJPG format")
        actual = tuple(map(int, dims.groups()))
        if actual != struct.unpack_from("<HH", requested, 8):
            raise RuntimeError(f"Camera returned unexpected dimensions {actual}")
        struct.pack_into("<HH", blob, 8, *actual)
    if mask & 8:
        num, den = read_fps(device)
        expected_num, expected_den = struct.unpack_from("<HH", requested, 12)
        if num * expected_den != expected_num * den:
            message = f"Requested {expected_num}/{expected_den} fps, camera reports {num}/{den}"
            if not single_frame:
                raise RuntimeError(message)
            print(f"usb_cam: {message}; continuing single-frame capture", file=sys.stderr)
        struct.pack_into("<HH", blob, 12, num, den)
    names = {4: "exposure_auto", 5: "exposure_absolute", 6: "gain",
             7: "focus_auto", 8: "focus_absolute", 9: "white_balance_automatic",
             10: "white_balance_temperature", 11: "brightness"}
    resolved, _ = manual_control_names(device, mask)
    names.update(resolved)
    offsets = {4: (16, 1), 5: (17, 4), 6: (21, 2), 7: (23, 1),
               8: (24, 2), 9: (26, 1), 10: (27, 2), 11: (29, 2)}
    for bit, name in names.items():
        if not mask & (1 << bit):
            continue
        output = run("v4l2-ctl", "-d", device, f"--get-ctrl={name}")
        match = re.search(r":\s*(-?\d+)", output)
        if not match:
            raise RuntimeError(f"cannot read {name}")
        value = int(match.group(1))
        if bit == 7 and value != 0:
            raise RuntimeError("Camera did not disable autofocus")
        if bit == 4:
            value = 1 if value == 1 else 0
        offset, size = offsets[bit]
        blob[offset:offset + size] = value.to_bytes(size, "little", signed=bit == 11)
    blob[0] = camera
    return bytes(blob)


def run(*args, timeout=15):
    return subprocess.run(args, check=True, text=True, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, timeout=timeout).stdout


def positive(value):
    value = int(value)
    if value < 1:
        raise argparse.ArgumentTypeError("must be greater than zero")
    return value


def selection(config, camera):
    mapping = config.get("cameras", {}).get(str(camera))
    if (not isinstance(mapping, list) or len(mapping) != 2
            or any(type(bit) is not int or bit not in (0, 1) for bit in mapping)):
        raise ValueError(f"Camera {camera}: configure [SEL0, SEL1] from schematic first")
    route = config.get("usb_path", "")
    if not isinstance(route, str) or not re.fullmatch(r"\d+-\d+(?:\.\d+)*", route):
        raise ValueError("usb_path must be a USB topology path, for example 1-3")
    return mapping, route


def led(name, value):
    (LEDS / name / "brightness").write_text(str(value) + "\n")


def require_switch_enabled():
    # SOM_USB_SW_nOE is active low. Check the selected path is enabled.
    if (LEDS / "en_switch_usb" / "brightness").read_text().strip() != "0":
        raise RuntimeError("USB switch OE is not active (en_switch_usb must be 0)")


def wait_for(probe, timeout, message):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = probe()
        if result:
            return result
        time.sleep(0.2)
    raise RuntimeError(message)


def find_camera(route):
    """Use the selected USB parent and UVC image index, excluding metadata nodes."""
    matches = []
    for entry in VIDEO.glob("video*"):
        try:
            device = (entry / "device").resolve(strict=True)
            if (device / "driver").resolve().name != "uvcvideo":
                continue
            if (entry / "index").read_text().strip() != "0":
                continue
            if any(p.name == route and (p / "idVendor").exists()
                   for p in device.parents):
                matches.append("/dev/" + entry.name)
        except (FileNotFoundError, OSError):
            continue
    if len(matches) > 1:
        raise RuntimeError(f"Multiple UVC image nodes at {route}: {matches}")
    return matches[0] if matches else None


def mjpg_format(width, height):
    return f"--set-fmt-video=width={width},height={height},pixelformat=MJPG"


def configure_format(device, width, height):
    run("v4l2-ctl", "-d", device, mjpg_format(width, height))
    actual = run("v4l2-ctl", "-d", device, "--get-fmt-video")
    dimensions = re.search(r"Width/Height\s*:\s*(\d+)\s*/\s*(\d+)", actual)
    if ("'MJPG'" not in actual or not dimensions
            or tuple(map(int, dimensions.groups())) != (width, height)):
        raise RuntimeError("Camera did not accept the requested MJPG size:\n" + actual)


def jpeg_segments(data):
    """Yield marker, marker start and payload bounds up to the start of scan."""
    offset = 2
    while data.startswith(b"\xff\xd8") and data[offset:offset + 1] == b"\xff":
        start = offset
        while data[offset:offset + 1] == b"\xff":
            offset += 1
        if offset + 3 > len(data):
            break
        marker = data[offset]
        length, = struct.unpack_from(">H", data, offset + 1)
        end = offset + 1 + length
        if length < 2 or end > len(data):
            break
        yield marker, start, offset + 3, end
        if marker == 0xda:
            return
        offset = end


def jpeg_size(data):
    size = None
    for marker, _, payload, end in jpeg_segments(data):
        if marker in (0xc0, 0xc1, 0xc2) and end - payload >= 6:  # MJPG frame header
            height, width = struct.unpack_from(">HH", data, payload + 1)
            size = width, height
        if marker == 0xda:  # Start of scan, followed by compressed image data
            if size and data.find(b"\xff\xd9", end) >= 0:
                return size
            break
    raise RuntimeError("Capture did not produce a complete MJPG JPEG frame")


def capture_metadata(requested, readback, stream_start_utc):
    """Describe the settings applied for this shot and the pre-stream UVC readback."""
    def controls(blob):
        mask = int.from_bytes(blob[2:4], "little")
        num, den = struct.unpack_from("<HH", blob, 12)
        return {
            "fps": f"{num}/{den}",
            "exposure_mode": ("manual" if blob[16] else "auto") if mask & (1 << 4) else None,
            "exposure_100us": struct.unpack_from("<I", blob, 17)[0] if mask & (1 << 5) else None,
            "gain": struct.unpack_from("<H", blob, 21)[0] if mask & (1 << 6) else None,
            "autofocus": bool(blob[23]) if mask & (1 << 7) else None,
            "focus": struct.unpack_from("<H", blob, 24)[0] if mask & (1 << 8) else None,
        }

    width, height = struct.unpack_from("<HH", requested, 8)
    return {
        "camera": f"CAM{requested[0]}", "stream_start_utc": stream_start_utc,
        "width": width, "height": height,
        "requested": controls(requested), "pre_stream_readback": controls(readback),
        "led_pwm_requested_pct": requested[31] if requested[3] & 0x10 else None,
    }


def exif_description(tiff, metadata):
    # Append a new IFD0. Existing camera tags, sub-IFDs and thumbnail data keep
    # their offsets relative to the original TIFF header (including MakerNotes).
    if not tiff:
        tiff = b"II\x2a\0\x08\0\0\0\0\0\0\0\0\0"
    order = {b"II": "<", b"MM": ">"}.get(tiff[:2])
    if not order or len(tiff) < 8:
        raise ValueError("Invalid camera EXIF header")
    magic, root = struct.unpack_from(order + "HI", tiff, 2)
    if magic != 42 or root < 8 or root + 2 > len(tiff):
        raise ValueError("Invalid camera EXIF directory")
    count, = struct.unpack_from(order + "H", tiff, root)
    limit = root + 2 + count * 12
    if limit + 4 > len(tiff):
        raise ValueError("Truncated camera EXIF directory")
    entries = {}
    for pos in range(root + 2, limit, 12):
        tag, kind, length = struct.unpack_from(order + "HHI", tiff, pos)
        if tag == 0x010e and kind == 2:
            start = pos + 8 if length <= 4 else struct.unpack_from(order + "I", tiff, pos + 8)[0]
            if start + length > len(tiff):
                raise ValueError("Truncated camera EXIF description")
            description = tiff[start:start + length].rstrip(b"\0").decode("ascii", "replace")
            metadata = {**metadata, "camera_description": description}
        entries[tag] = tiff[pos:pos + 12]

    value = json.dumps(metadata, separators=(",", ":")).encode("ascii") + b"\0"
    out = bytearray(tiff)
    if len(out) % 2:
        out.append(0)
    entries[0x010e] = struct.pack(order + "HHII", 0x010e, 2, len(value), len(out))
    out.extend(value)
    if len(out) % 2:
        out.append(0)
    struct.pack_into(order + "I", out, 4, len(out))
    out.extend(struct.pack(order + "H", len(entries)))
    for tag in sorted(entries):
        out.extend(entries[tag])
    out.extend(tiff[limit:limit + 4])
    return b"Exif\0\0" + out


def tag_jpeg(data, metadata):
    start = end = 2
    tiff = None
    for marker, offset, payload, limit in jpeg_segments(data):
        if marker == 0xe0 and offset == end:
            start = end = limit  # Keep a leading JFIF/AVI1 segment first.
        elif marker == 0xe1 and data.startswith(b"Exif\0\0", payload, limit):
            start, end = offset, limit
            tiff = data[payload + 6:limit]
            break
    try:
        segment = exif_description(tiff, metadata)
        if len(segment) + 2 > 65535:
            raise ValueError("EXIF exceeds the JPEG segment limit")
        marker = b"\xff\xe1"
    except ValueError as exc:
        # Preserve oversized or malformed camera EXIF and the valid photograph.
        print(f"usb_cam: {exc}; storing capture metadata in JPEG Comment", file=sys.stderr)
        segment = json.dumps(metadata, separators=(",", ":")).encode("ascii")
        marker = b"\xff\xfe"
        start = end
    return data[:start] + marker + struct.pack(">H", len(segment) + 2) + segment + data[end:]


def photo_paths(output):
    # Flight publishes the encrypted photo with the same .jpg name as its member.
    if output.suffix.lower() == ".jpg":
        return output.name, output
    if output.suffix.lower() == ".7z":
        return output.with_suffix(".jpg").name, output
    return output.name, output.with_suffix(".7z")


def publish_archive(media, output, *, pass_fds=(), timeout=60):
    # Send the password via stdin, outside the process argument list.
    password = ARCHIVE_KEY.read_bytes().rstrip(b"\r\n")
    if not password or b"\n" in password or b"\r" in password:
        raise ValueError("Invalid USB camera archive password file")
    with tempfile.TemporaryDirectory(prefix=".usb-archive-", dir=output.parent) as work:
        archive = Path(work).resolve() / "capture.7z"
        subprocess.run([ARCHIVER, "a", "-t7z", "-mx=0", "-mhe=on", "-spd", "-p",
                        str(archive), "--", "./" + media.name], cwd=media.parent, pass_fds=pass_fds,
                       input=(password + b"\n") * 2, check=True,
                       stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, timeout=timeout)
        result = subprocess.run([ARCHIVER, "t", str(archive)], input=password + b"\n",
                                check=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
        if pass_fds:
            # Refuse an archiver that stored the alias itself as a symlink.
            length = re.search(rb"^Size:\s+([0-9]+)\s*$", result.stdout, re.MULTILINE)
            if not length or int(length[1]) != media.stat().st_size:
                raise RuntimeError("Encrypted archive does not contain the complete AVI")
        with archive.open("rb") as stream:
            os.fsync(stream.fileno())
        os.link(archive, output)


def focused_frame(device, target, width, height, fps, focus, timeout):
    script = FOCUS_SCRIPT or Path(__file__).with_name("chup_yocto.sh").read_text()
    env = dict(os.environ, WIDTH=str(width), HEIGHT=str(height), TMPDIR=str(target.parent))
    args = ["bash", "-c", script, "chup_yocto.sh", device, str(focus), str(target), str(fps)]
    # The script owns a streaming process and a FIFO reader. Bound the whole group.
    with subprocess.Popen(args, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                          start_new_session=True) as proc:
        try:
            _, errors = proc.communicate(timeout=timeout)
        except BaseException as exc:
            os.killpg(proc.pid, signal.SIGKILL)
            proc.communicate()
            if isinstance(exc, subprocess.TimeoutExpired):
                raise RuntimeError(f"chup_yocto.sh timed out after {timeout}s") from exc
            raise
        if proc.returncode:
            raise RuntimeError(f"chup_yocto.sh failed: {errors.decode(errors='replace').strip()}")


def capture(device, output, width, height, timeout, profile=None, *, rates=MJPG_FPS, route=None):
    effective = mode_profile(profile or bytes([1, 1]) + bytes(30), width, height, rates=rates)
    member, archive = photo_paths(output)
    with tempfile.TemporaryDirectory(prefix="dal-usb-camera-", dir=RAM_DIR) as work:
        temporary = Path(work) / member
        temporary.touch(mode=0o600, exist_ok=False)
        width, height, fps, _ = struct.unpack_from("<HHHH", effective, 8)
        # Only 05a3:4689 selects 1080p60 in camera_rates(). Its first MJPG
        # buffer can contain a duplicated header; keep the next frame instead.
        skip = ["--stream-skip=1"] if (width, height) == HD_USB_1080P and fps == 60 else []
        for attempt in range(2):
            requested = manual_profile(device, effective)
            mask = uvc_decode(requested)
            validate_controls(requested, mask)
            before = requested.copy()
            if mask & FOCUS_BIT:
                # The script sets and verifies focus only after streaming starts.
                struct.pack_into("<H", before, 2, mask & ~FOCUS_BIT)
            uvc_apply(device, before, rates=rates)
            readback = uvc_readback(device, before[0], before, single_frame=True)
            started = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
            temporary.write_bytes(b"")
            try:
                if mask & FOCUS_BIT:
                    focus, = struct.unpack_from("<H", requested, 24)
                    focused_frame(device, temporary, width, height, fps, focus, timeout)
                else:
                    run("v4l2-ctl", "-d", device, mjpg_format(width, height), f"--set-parm={fps}",
                        "--stream-mmap", *skip, "--stream-count=1", f"--stream-to={temporary}", timeout=timeout)
                data = temporary.read_bytes()
                actual = jpeg_size(data)
                break
            except (RuntimeError, subprocess.SubprocessError) as exc:
                if attempt or route is None:
                    raise
                print(f"usb_cam: USB {route} frame failed on {device}: {exc}; retrying once", file=sys.stderr)
                camera_control_names.cache_clear()
                device = wait_for(lambda: find_camera(route), min(timeout, 3),
                                  f"USB camera on {route} unavailable after failed frame")
        if actual != (width, height):
            raise RuntimeError(f"JPEG is {actual[0]}x{actual[1]}, expected {width}x{height}")
        metadata = capture_metadata(requested, readback, started)
        if mask & FOCUS_BIT:
            metadata["in_stream_readback"] = {"focus": focus, "autofocus": False if mask & AF_BIT else None}
        temporary.write_bytes(tag_jpeg(data, metadata))
        publish_archive(temporary, archive)
    return archive


def video_paths(output):
    if output.suffix.lower() in (".jpg", ".7z"):
        stem = output.stem
        if re.fullmatch(r"USB[0-3]_[0-9]{10}V", stem):
            stem = stem[:-1]
        return stem + ".avi", output
    return output.with_suffix(".avi").name, output.with_suffix(".jpg")


def record_video(device, output, width, height, fps, seconds, control_fd):
    recorder = os.environ.get("DAL_USB_VIDEO_TOOL", "/home/root/tools/bin/usb_video")
    member, archive = video_paths(output)
    if archive.exists():
        raise FileExistsError(archive)
    # avimux seeks back to finish its index. Keep that working file on the
    # selected volume, unnamed, so process termination leaves no public AVI.
    with tempfile.TemporaryFile(dir=archive.parent) as video:
        fd = video.fileno()
        path = f"/proc/self/fd/{fd}"
        subprocess.run([recorder, device, path, str(width), str(height), str(fps), str(seconds),
                        str(control_fd if control_fd is not None else -1)],
                       pass_fds=(fd,) if control_fd is None else (fd, control_fd),
                       check=True, timeout=seconds + 25)
        header = video.read(12)
        if header[:4] != b"RIFF" or header[8:12] != b"AVI ":
            raise RuntimeError("Recorder did not finalize an AVI")
        size = os.fstat(fd).st_size
        if shutil.disk_usage(archive.parent).free < size + 101 * 1024**2:
            raise RuntimeError("Insufficient space for encrypted video and storage reserve")
        # The deployed 7zzs follows this private alias. Only the filename is
        # staged in tmpfs, regardless of clip size.
        with tempfile.TemporaryDirectory(prefix="dal-video-", dir=RAM_DIR) as work:
            alias = Path(work) / member
            alias.symlink_to(path)
            publish_archive(alias, archive, pass_fds=(fd,), timeout=60 + size // (1024**2))
    return archive


@contextmanager
def camera_session(lock, camera, self_test):
    def acquire():
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return True
        except BlockingIOError:
            return False

    if self_test:
        wait_for(acquire, 60, "USB camera lock still busy after 60 s")
    elif not acquire():
        raise RuntimeError("Another usb_cam process is running")

    if not self_test:
        yield
        return
    power = f"usb_{camera}_pwr_en"
    pins = ("sel_usb_sw0", "sel_usb_sw1", power, "en_switch_usb")
    previous = [(name, (LEDS / name / "brightness").read_text().strip()) for name in pins]
    if any(value not in ("0", "1") for _, value in previous):
        raise RuntimeError("Invalid USB switch or power state")
    try:
        yield
    finally:
        if any((LEDS / name / "brightness").read_text().strip() != value for name, value in previous):
            led("en_switch_usb", 1)
            for name, value in previous:
                led(name, value)


def select_camera(camera, sel0, sel1, route, timeout):
    pins = {"sel_usb_sw0": sel0, "sel_usb_sw1": sel1,
            f"usb_{camera}_pwr_en": 1, "en_switch_usb": 0}
    if all((LEDS / pin / "brightness").read_text().strip() == str(value)
           for pin, value in pins.items()):
        device = find_camera(route)
        if device:
            return device

    # Break before make, and wait for the old device to disappear.
    led("en_switch_usb", 1)
    wait_for(lambda: not (USB / route).exists(), timeout,
             f"USB {route} did not disconnect; check switch wiring/configuration")
    led("sel_usb_sw0", sel0)
    led("sel_usb_sw1", sel1)
    led(f"usb_{camera}_pwr_en", 1)
    time.sleep(0.5)
    led("en_switch_usb", 0)
    require_switch_enabled()
    device = wait_for(lambda: find_camera(route), timeout,
                      f"No UVC camera on {route}; check lsusb/dmesg and switch map")
    require_switch_enabled()
    return device


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("camera", type=int, choices=range(1, 5))
    parser.add_argument("--record", type=int, choices=range(1, 61), metavar="SECONDS",
                        help="record MJPEG AVI for 1 to 60 seconds")
    parser.add_argument("--control-fd", type=int, help=argparse.SUPPRESS)
    parser.add_argument("--self-test", action="store_true", help="wait for camera access and restore routing and power after capture")
    parser.add_argument("--uvc-get", action="store_true", help="return verified effective 32-byte configuration as hex")
    parser.add_argument("--uvc-set", metavar="HEX", help="apply and save a 32-byte configuration")
    parser.add_argument("-o", "--output", type=Path)
    parser.add_argument("--width", type=positive)
    parser.add_argument("--height", type=positive)
    parser.add_argument("--timeout", type=positive, default=15)
    parser.add_argument("--list-formats", action="store_true",
                        help="select/power the camera and list supported formats")
    local_config = Path(__file__).resolve().with_name("usb-cam.json")
    parser.add_argument("--config", type=Path,
                        help="optional JSON override of the bundled camera map")
    args = parser.parse_args()
    if args.record and (args.list_formats or args.uvc_set or args.uvc_get or args.self_test):
        parser.error("--record requires a dedicated capture session")
    if args.control_fd is not None and (not args.record or args.control_fd < 3):
        parser.error("invalid recording control descriptor")
    if args.uvc_set:
        try:
            requested = bytes.fromhex(args.uvc_set)
        except ValueError as exc:
            raise ValueError("UVC configuration must be hex") from exc
        requested_mask = uvc_decode(requested)
        if requested_mask & AF_BIT and requested[23]:
            raise ValueError("Autofocus is disabled; select a manual focus position")
        validate_controls(requested, requested_mask)
        if requested[0] != args.camera:
            raise ValueError("UVC camera ID mismatch")
    else:
        requested = None
    config = (json.loads(args.config.read_text()) if args.config
              else DEFAULT_CONFIG if DEFAULT_CONFIG is not None
              else json.loads(local_config.read_text()))
    (sel0, sel1), route = selection(config, args.camera)
    default_size = config.get("default_resolution", DEFAULT_SIZE)
    if (not isinstance(default_size, (tuple, list)) or len(default_size) != 2
            or any(type(v) is not int for v in default_size) or tuple(default_size) not in MJPG_FPS):
        raise ValueError("default_resolution must be a supported MJPG [width, height]")
    if os.geteuid() != 0:
        raise RuntimeError("Run as root")
    if not shutil.which("v4l2-ctl"):
        raise RuntimeError("v4l2-ctl is required")
    output = args.output or Path(
        f"camera{args.camera}-{time.strftime('%Y%m%d-%H%M%S')}.{'avi' if args.record else 'jpg'}")
    if not args.list_formats:
        archive = (video_paths if args.record else photo_paths)(output)[1]
        if output.exists() or archive.exists():
            raise ValueError(f"Output already exists: {output}")
        if not output.parent.is_dir():
            raise ValueError(f"Output directory does not exist: {output.parent}")
    for name in (f"usb_{args.camera}_pwr_en", "en_switch_usb",
                 "sel_usb_sw0", "sel_usb_sw1"):
        if not os.access(LEDS / name / "brightness", os.W_OK):
            raise RuntimeError(f"Missing or unwritable LED control: {name}")
    os.environ["LC_ALL"] = "C"
    with open("/run/usb-cam.lock", "a") as lock, camera_session(lock, args.camera, args.self_test):
        run("modprobe", "uvcvideo")
        device = select_camera(args.camera, sel0, sel1, route, args.timeout)
        if args.list_formats and not (args.uvc_set or args.uvc_get):
            print(f"Camera {args.camera}: SEL0={sel0}, SEL1={sel1}, {device}", flush=True)
            print(run("v4l2-ctl", "-d", device, "--list-formats-ext"))
            return
        rates = camera_rates(route)
        saved = uvc_profile(args.camera, rates) or bytes([args.camera, 1]) + bytes(30)
        if args.uvc_set:
            combined = uvc_merge(manual_profile(device, saved), requested)
            combined = uvc_apply(device, combined, default_size, rates=rates)
            verified = uvc_readback(device, args.camera, combined)
            if uvc_decode(combined) & FOCUS_BIT and verified[23:26] != combined[23:26]:
                raise RuntimeError("Camera did not accept the manual focus position")
            mask_requested = int.from_bytes(requested[2:4], "little")
            for bit, offset in ((4, 16), (7, 23)):
                if mask_requested & (1 << bit) and verified[offset] != requested[offset]:
                    raise RuntimeError("Camera did not accept the requested manual/auto mode")
            uvc_save(verified)
            print(verified.hex())
        elif args.uvc_get:
            effective = mode_profile(manual_profile(device, saved), *default_size, rates=rates)
            uvc_apply(device, effective, rates=rates)
            print(uvc_readback(device, args.camera, effective).hex())
        elif args.record:
            effective = mode_profile(manual_profile(device, saved), args.width or default_size[0],
                                     args.height or default_size[1], rates=rates)
            uvc_apply(device, effective, rates=rates)
            verified = uvc_readback(device, args.camera, effective)
            width, height, num, den = struct.unpack_from("<HHHH", verified, 8)
            archive = record_video(device, output, width, height, num // den, args.record, args.control_fd)
            print(f"Saved {archive} ({archive.stat().st_size} bytes)")
        else:
            print(f"Camera {args.camera}: SEL0={sel0}, SEL1={sel1}, {device}", flush=True)
            output = capture(device, output, args.width or default_size[0], args.height or default_size[1],
                    args.timeout, saved, rates=rates, route=route)
            print(f"Saved {output} ({output.stat().st_size} bytes)")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
        print(f"usb_cam: {exc}", file=sys.stderr)
        if isinstance(exc, subprocess.CalledProcessError) and exc.stderr:
            print(exc.stderr.strip(), file=sys.stderr)
        sys.exit(1)
    except KeyboardInterrupt:
        print("usb_cam: interrupted", file=sys.stderr)
        sys.exit(130)
