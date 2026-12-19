#!/usr/bin/env python3
"""Embed the Python helper, camera map and manual-focus script in one command."""
import json
from pathlib import Path
import sys


def build(source_path: Path, config_path: Path, output_path: Path) -> None:
    source = source_path.read_text()
    config = json.loads(config_path.read_text())
    marker = "DEFAULT_CONFIG = None  # Replaced with usb-cam.json by the Yocto build."
    if source.count(marker) != 1:
        raise ValueError("usb_cam.py: missing or duplicate configuration marker")
    source = source.replace(marker, "DEFAULT_CONFIG = " + repr(config))
    marker = "FOCUS_SCRIPT = None"
    if source.count(marker) != 1:
        raise ValueError("usb_cam.py: missing or duplicate focus script marker")
    script = source_path.with_name("chup_yocto.sh").read_text()
    source = source.replace(marker, "FOCUS_SCRIPT = " + repr(script))
    output_path.write_text(
        "#!/bin/sh\nexec python3 - \"$@\" <<'USB_CAM_EMBEDDED_PYTHON'\n"
        + source + "\nUSB_CAM_EMBEDDED_PYTHON\n"
    )


if __name__ == "__main__":
    if len(sys.argv) != 4:
        raise SystemExit("usage: build_bundle.py SOURCE CONFIG OUTPUT")
    build(*(Path(value) for value in sys.argv[1:]))
