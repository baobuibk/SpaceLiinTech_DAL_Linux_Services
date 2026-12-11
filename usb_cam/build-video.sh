#!/bin/bash
set -eo pipefail
source "${SDK_ROOT:-/home/buildmachine/oecore-obcv110}/environment-setup-cortexa7hf-neon-vfpv4-mchp-linux-gnueabi"
$CC $CFLAGS -std=c11 -Wall -Wextra files/usb_video.c -o "$1" $LDFLAGS $(pkg-config --cflags --libs gstreamer-1.0)
