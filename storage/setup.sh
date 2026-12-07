#!/bin/sh
# Called on a running target after the deploy installer has stopped the writers.
set -eu
base=/home/bee/data
root=$(findmnt -n -o SOURCE --mountpoint /)
case "$root" in
    /dev/mmcblk0p2|/dev/mmcblk1p2) ;;
    *) echo "Unexpected root filesystem" >&2; exit 1 ;;
esac
for pair in '0 emmc MMC' '1 sdcard SD'; do
    set -- $pair
    disk=mmcblk$1
    [ ! -e "/sys/class/block/$disk" ] || [ "$(cat "/sys/class/block/$disk/device/type")" = "$3" ]
    if [ -b "/dev/${disk}p3" ]; then
        [ "$(blkid -s TYPE -o value "/dev/${disk}p3")" = ext4 ]
        current=$(findmnt -rn -S "/dev/${disk}p3" -o TARGET || true)
        case "$current" in ""|"$base"|"$base/$2") ;; *) echo "Unexpected mount: $current" >&2; exit 1;; esac
    fi
done
if mountpoint -q "$base"; then
    case "$(findmnt -n -o SOURCE --mountpoint "$base")" in
        /dev/mmcblk0p3|/dev/mmcblk1p3) umount "$base" ;;
        *) echo "Unexpected legacy mount at $base" >&2; exit 1 ;;
    esac
fi
mkdir -p "$base"
[ ! -L "$base" ]
chown root:root "$base"
chmod 0755 "$base"
for name in sdcard emmc; do
    path=$base/$name
    [ ! -L "$path" ]
    mkdir -p "$path"
    if mountpoint -q "$path"; then
        expected=/dev/mmcblk1p3
        [ "$name" != emmc ] || expected=/dev/mmcblk0p3
        [ "$(findmnt -n -o SOURCE --mountpoint "$path")" = "$expected" ] || {
            echo "Unexpected filesystem on $path" >&2; exit 1;
        }
    else
        [ -z "$(find "$path" -mindepth 1 -maxdepth 1 -print -quit)" ] || {
            echo "Move files out of unmounted $path before migrating" >&2; exit 1;
        }
        chattr +i "$path"
    fi
done
# The old image uses LABEL=data for both cards. Device units select the slot.
[ -e /etc/fstab.before-dal-storage ] || cp -p /etc/fstab /etc/fstab.before-dal-storage
fstab=$(mktemp /etc/fstab.dal.XXXXXX)
trap 'rm -f "$fstab"' EXIT
# Both WICs also share the partition label "root". fsck/growfs must follow
# the same p2 as the kernel, even if both media are present during boot.
awk -v root="$root" '
    $1 !~ /^#/ && $2 == "/home/bee/data" { next }
    $2 == "/" && ($1 == "/dev/disk/by-partlabel/root" || $1 == "PARTLABEL=root") { $1 = root }
    { print }
' /etc/fstab > "$fstab"
chmod 0644 "$fstab"
mv -f "$fstab" /etc/fstab
systemctl daemon-reload
udevadm control --reload-rules
for pair in '0 emmc' '1 sdcard'; do
    set -- $pair
    if [ -b "/dev/mmcblk${1}p3" ]; then systemctl start "home-bee-data-$2.mount"; fi
done
