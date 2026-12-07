#!/bin/sh
set -eu
root=$(findmnt -n -o SOURCE --mountpoint /)
case "$root" in
    /dev/mmcblk0p2) index=0 ;;
    /dev/mmcblk1p2) index=1 ;;
    *) echo "Unexpected root filesystem: $root" >&2; exit 1 ;;
esac
[ "$1" != confirm ] || [ "$index" = 0 ] || exit 0
dev=/dev/mmcblk${index}p1
[ "$(blkid -s TYPE -o value "$dev")" = vfat ]
dir=$(findmnt -rn -S "$dev" -o TARGET || true)
if [ -z "$dir" ]; then
    dir=$(mktemp -d /run/dal-boot.XXXXXX)
    if ! mount -t vfat "$dev" "$dir"; then rmdir "$dir"; exit 1; fi
    trap 'umount "$dir" && rmdir "$dir"' EXIT
fi
case "$1" in
    install) [ -s "$dir/BOOT.BIN" ] && [ -s "$dir/sama7g5ek.itb" ] || { echo "Incomplete DAL boot partition: $dev" >&2; exit 1; }
        python3 "$(dirname "$0")/boot_env.py" "$dir" "$index" ;;
    confirm) if [ -f "$dir/DALTRY" ]; then rm "$dir/DALTRY"; sync; fi ;;
    *) exit 2 ;;
esac
