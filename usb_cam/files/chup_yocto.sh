#!/usr/bin/env bash
# Yocto / Raspberry Pi OS, Bash 5+, BusyBox utilities, v4l-utils
# Single-shot adaptation of linux_DAL_ref/usb_cam/chup_yocto.sh.
# usb_cam holds the mux lock and supplies the device, focus, private JPEG path and fps.
set -eu
export LC_ALL=C
dev=${1:?device} f=${2:?focus} path=${3:?output} fps=${4:?fps}
w=${WIDTH:-1920} h=${HEIGHT:-1080}
die() { echo "Lỗi: $*" >&2; exit 1; }
for cmd in v4l2-ctl dd od awk head tail wc timeout mkfifo mktemp rm rmdir; do
    command -v "$cmd" >/dev/null || die "Thiếu $cmd"
done
[[ $w =~ ^[1-9][0-9]*$ && $h =~ ^[1-9][0-9]*$ ]] || die 'Kiểm tra WIDTH và HEIGHT'
micros() {
    [[ $1 =~ ^([0-9]{1,4})([.]([0-9]{1,6}))?$ ]] || die 'Thời gian phải tính bằng giây, ví dụ 1.5'
    local frac=${BASH_REMATCH[3]:-}000000
    echo $((10#${BASH_REMATCH[1]}*1000000+10#${frac:0:6}))
}
warm=$(micros "${WARMUP:-1}")
delay=$(micros "${DELAY:-1.5}")
[[ -n ${EPOCHREALTIME:-} ]] || die 'Cần Bash 5 trở lên'
base=${TMPDIR:-/dev/shm}
[[ -d $base && -w $base ]] || die 'Thiếu thư mục RAM cho ảnh tạm'
tmp=$(mktemp -d "$base/chup.XXXXXX")
pid=
cleanup() {
    if [[ -n $pid ]]; then
        kill "$pid" 2>/dev/null || :
        wait "$pid" 2>/dev/null || :
    fi
    rm -f "$tmp/pipe" "$tmp/data" "$tmp/chunk" "$tmp/log"
    rmdir "$tmp" || :
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP
printf '\377\330\377' > "$tmp/data"
od -v -b "$tmp/data" | awk '$2=="377" && $3=="330" && $4=="377" { ok=1 } END {exit !ok}' || die 'Cần od -v -b và awk'
head -c 1 "$tmp/data" >/dev/null && tail -c 2 "$tmp/data" >/dev/null || die 'Cần head và tail hỗ trợ -c'
ctl() { v4l2-ctl -d "$dev" "$@"; }
check() {
    local value
    value=$(ctl -C "$1") || die "Không đọc được $1"
    [[ $value =~ :[[:space:]]*([0-9]+) ]] && [[ ${BASH_REMATCH[1]} == "$2" ]] ||
        die "Yêu cầu $1=$2, đọc lại $value"
}
# A single reader fd stays open across all dd invocations.
mkfifo "$tmp/pipe"
v4l2-ctl -d "$dev" --set-fmt-video="width=$w,height=$h,pixelformat=MJPG" \
    --set-parm="$fps" --stream-mmap=4 --stream-count=0 --stream-to=- >"$tmp/pipe" &
pid=$!
exec 3<"$tmp/pipe"
block() {
    timeout 10 dd bs=4096 count=32 <&3 2>"$tmp/log" || die 'Không đọc được stream trong 10 giây'
    kill -0 "$pid" 2>/dev/null || die 'Tiến trình streaming đã dừng'
}
# od -b prints octal bytes. Carry the previous byte over every chunk boundary.
frame() {
    local until_us=$((${EPOCHREALTIME/./}+$1)) last=0 start=-1 total=0 state end
    while (( ${EPOCHREALTIME/./} < until_us )); do block >/dev/null; done
    : > "$tmp/data"
    while (( total < 8388608 )); do
        block > "$tmp/chunk"
        [[ -s $tmp/chunk ]] || die 'Stream rỗng'
        dd if="$tmp/chunk" bs=4096 >> "$tmp/data" 2>"$tmp/log" || die 'Không đủ bộ nhớ tạm'
        state=$(od -v -b "$tmp/chunk" | awk -v p="$last" -v s="$start" -v n="$total" '
            !e { for (i=2; i<=NF; i++) {
                b=$i+0
                if (p==377 && b==330 && s<0) s=n-1
                if (p==377 && b==331 && s>=0) {e=n+1; break}
                p=b
                n++
            }}
            END {print p,s,n,e+0}') || die 'Lỗi phân tích MJPEG'
        read -r last start total end <<<"$state"
        (( total > 0 )) || die 'Không đọc được dữ liệu od'
        if (( end > 0 )); then
            begin=$start
            length=$((end-start))
            return
        fi
    done
    die 'Không thấy JPEG hoàn chỉnh trong 8 MiB'
}
echo "Mở $dev, yêu cầu MJPG ${w}x$h"
frame "$warm"
fmt=$(ctl --get-fmt-video)
echo "$fmt"
[[ $fmt == *"'MJPG'"* ]] || die 'Camera không trả về MJPG'
list=$(ctl -L)
af=
while read -r name rest; do
    case $name in focus_auto|focus_automatic_continuous) af=$name;; esac
done <<<"$list"
if [[ -n $af ]]; then
    ctl -c "$af=0"
    check "$af" 0
    list=$(ctl -L)
fi
row=
while read -r name rest; do
    if [[ $name == focus_absolute ]]; then row=$rest; fi
done <<<"$list"
echo "$row"
[[ $row != *inactive* && $row =~ min=([0-9]+).*max=([0-9]+).*step=([0-9]+) ]] || die 'Focus không khả dụng'
lo=${BASH_REMATCH[1]} hi=${BASH_REMATCH[2]} step=${BASH_REMATCH[3]}
[[ $f =~ ^[1-9][0-9]{0,8}$ ]] && (( f>=lo && f<=hi && step>0 && (f-lo)%step==0 )) ||
    die "Focus $f ngoài dải $lo..$hi hoặc sai bước $step"
ctl -c "focus_absolute=$f"
check focus_absolute "$f"
frame "$delay"
if [[ -n $af ]]; then check "$af" 0; fi
check focus_absolute "$f"
head -c "$((begin+length))" "$tmp/data" > "$tmp/chunk"
tail -c "$length" "$tmp/chunk" > "$path"
[[ $(wc -c < "$path") -eq $length ]] || die 'Sai kích thước ảnh'
