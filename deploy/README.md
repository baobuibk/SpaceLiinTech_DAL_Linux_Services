# Deploy DAL OBC v1.1.0 từ eMMC rỗng

Điều khiển FPGA từ flight console hoặc RS-422: [hướng dẫn LEV](LEV_ICD.md).

Mỗi lần chạy `make install`, trình cài ghi đè `/home/bee/fpga/calibration.json` bằng bảng bù pha 128 kênh của FM1 từ `FM1_20261208.zip`, kể cả khi đã chỉnh offset trên board. Trong DALTUI, vào **OBC → LEV → Read offset** để đọc bảng và chọn **Phase correction → Use calibration** để áp dụng khi tạo bẫy.

Quy trình dành cho board có **SD đã boot được Linux DAL** và **eMMC rỗng**. Dùng Linux trên SD để nạp eMMC. Sau đó cài gói deploy hai lần, **eMMC trước, SD sau**. Kết quả cuối khi gắn cả hai thiết bị là `storage=SD ready boot=eMMC`.

**Nếu board đã có Linux trên eMMC, bỏ qua phần ghi WIC.** Nếu đã cài thành công ở cả hai phiên và hiện thấy `storage=SD ready boot=SD`, chuyển thẳng đến bước 5. Chạy các lệnh trên board bằng `root`; các khối ghi “máy build” chạy trên máy chứa project. Sau mỗi bước, đối chiếu kết quả trước khi tiếp tục.

## Board chỉ có thẻ SD

Dùng phần này khi board DAL v1.1.0 chỉ có thẻ SD đã boot được Linux DAL. Thẻ cần có vùng khởi động của image DAL, phân vùng Linux và phân vùng dữ liệu ext4 do firstboot tạo. Trình cài LEV cần Python có numpy và pyserial.

**Trên PC, chép gói sang board**

```sh
cd /home/buildmachine/Linux_DAL/service/releases &&
    sha256sum -c DAL-emmc-sd-deploy.tar.gz.sha256 &&
    scp DAL-emmc-sd-deploy.tar.gz DAL-emmc-sd-deploy.tar.gz.sha256 root@192.168.6.7:/home/root/
```

**Trên board, đăng nhập root và cài vào phiên SD**

```sh
cd /home/root &&
    test "$(findmnt -n -o SOURCE --mountpoint /)" = /dev/mmcblk1p2 &&
    test "$(cat /sys/class/block/mmcblk1/device/type)" = SD &&
    test "$(blkid -s TYPE -o value /dev/mmcblk1p3)" = ext4 &&
    test -f /etc/firstboot.done &&
    sha256sum -c DAL-emmc-sd-deploy.tar.gz.sha256 &&
    dst=$(mktemp -d /home/root/dal-install.XXXXXX) &&
    tar -xzf DAL-emmc-sd-deploy.tar.gz -C "$dst" &&
    cd "$dst/deploy" && make install && make status
```

**Kiểm tra ngay sau khi cài và kiểm tra lại sau khi reboot**

```sh
findmnt -n -o SOURCE --mountpoint /
findmnt -n -o SOURCE,FSTYPE,OPTIONS --mountpoint /home/bee/data/sdcard
systemctl is-active dal_obc_fsw.service dal-lev.service
dal_flight_console sys_info
```

Root là /dev/mmcblk1p2. Dữ liệu nằm trên /dev/mmcblk1p3, kiểu ext4, có quyền ghi rw. Hai dịch vụ đều báo active. Khi SD đủ chỗ, sys_info hiển thị storage=SD ready boot=SD.

Đến đây đã hoàn tất cho board chỉ có SD. Bỏ qua các bước nạp eMMC, SAM-BA và DALTRY. Khi SD hết chỗ, hệ thống này không có thiết bị dự phòng để ghi tiếp.

## 1. Nạp eMMC rỗng và boot thử riêng từ eMMC

**Trên board đang boot từ SD**, xác định thiết bị đích và nơi chứa file WIC:

```sh
findmnt -n -o SOURCE --mountpoint /
lsblk -o NAME,SIZE,FSTYPE,MOUNTPOINT
ls -l /dev/mmcblk0boot0
findmnt -n -o SOURCE --mountpoint /home/bee/data
df -h /home/bee/data
```

**Mong đợi:** `/` là `/dev/mmcblk1p2`, có `/dev/mmcblk0boot0`, eMMC `mmcblk0` chưa có phân vùng dữ liệu cần giữ. Với image SD ban đầu, `/home/bee/data` phải là `/dev/mmcblk1p3` và có ít nhất 1,5 GiB trống. Nếu SD đã dùng cấu hình mount mới, dùng `/home/bee/data/sdcard` thay cho `/home/bee/data` trong toàn bộ thao tác chuyển và ghi WIC ở bước này; xác nhận nguồn mount vẫn là `/dev/mmcblk1p3`.

**Trên máy build**, chép image eMMC **đã giải nén** sang p3 của SD. Thay `IP_BOARD` bằng địa chỉ thật:

```sh
cd /home/buildmachine/Linux_DAL/output/dalobcv110
IMG=dalobcv110-sama7g5ek-emmc-build0012-20261204_063024.wic
sha256sum "$IMG" && scp "$IMG" root@IP_BOARD:/home/bee/data/
```

Nếu chỉ có file `.wic.xz`, chạy `xz -dk "$IMG.xz"` trên máy build trước khi chạy lệnh trên. **Trên board**, kiểm tra file nhận được:

```sh
IMG=/home/bee/data/dalobcv110-sama7g5ek-emmc-build0012-20261204_063024.wic
sha256sum "$IMG"
```

**Mong đợi:** chuỗi SHA-256 giống hệt kết quả trên máy build. Chỉ thực hiện khối sau khi đã đối chiếu. **Lệnh `dd` ghi đè bảng phân vùng và dữ liệu của eMMC.** Các điều kiện bên dưới dành riêng cho eMMC rỗng; nếu một điều kiện sai, dừng và kiểm tra lại `lsblk`.

```sh
test "$(findmnt -n -o SOURCE --mountpoint /)" = /dev/mmcblk1p2 &&
    test "$(findmnt -n -o SOURCE --target "$IMG")" = /dev/mmcblk1p3 &&
    test -b /dev/mmcblk0boot0 &&
    test "$(lsblk -nr -o TYPE /dev/mmcblk0)" = disk &&
    test -z "$(lsblk -nr -o MOUNTPOINT /dev/mmcblk0)" &&
    dd if="$IMG" of=/dev/mmcblk0 bs=4M conv=fsync &&
    cmp -n "$(stat -c %s "$IMG")" "$IMG" /dev/mmcblk0 &&
    echo "WIC eMMC OK"
```

**Mong đợi:** dòng cuối là `WIC eMMC OK`. Image đã chứa bootstrap, U-Boot, kernel kèm device tree và rootfs. Trên board chạy `poweroff`, chờ tắt hẳn, tháo SD, rồi bật lại. Nếu ROM chưa chọn eMMC, dùng SAM-BA theo [mục Chọn thiết bị boot](storage/README.md#chọn-thiết-bị-boot). Cấu hình ROM bằng emulation mất khi cắt nguồn; dùng reset để thử ngay sau khi cấu hình.

Đăng nhập lại và chờ firstboot hoàn tất:

```sh
findmnt -n -o SOURCE --mountpoint /
lsblk -o NAME,SIZE,FSTYPE,MOUNTPOINT
test -f /etc/firstboot.done && echo "Firstboot OK"
```

**Mong đợi:** `/` là `/dev/mmcblk0p2`; firstboot đã tạo `mmcblk0p3` kiểu ext4 và mount tại `/home/bee/data`; xuất hiện `Firstboot OK`. Đến đây đã boot thành công từ eMMC.

## 2. Cài deploy cho phiên eMMC

Giữ Linux chạy từ eMMC, cắm lại SD rồi chạy `lsblk -o NAME,FSTYPE,MOUNTPOINT`. **Mong đợi:** `mmcblk0p2` vẫn giữ `/`, đồng thời thấy `mmcblk1p3` kiểu ext4.

**Trên máy build**, chép gói và checksum vào `/home/root/` của rootfs đang chạy:

```sh
cd /home/buildmachine/Linux_DAL/service/releases &&
    sha256sum -c DAL-emmc-sd-deploy.tar.gz.sha256 &&
    scp DAL-emmc-sd-deploy.tar.gz DAL-emmc-sd-deploy.tar.gz.sha256 root@IP_BOARD:/home/root/
```

**Trên board**, kiểm tra rootfs và cài từ thư mục mới để tránh dùng nhầm bộ cài cũ ở `~/deploy`:

```sh
cd /home/root &&
    test "$(findmnt -n -o SOURCE --mountpoint /)" = /dev/mmcblk0p2 &&
    test -f /etc/firstboot.done &&
    sha256sum -c DAL-emmc-sd-deploy.tar.gz.sha256 &&
    NEW_DIR=$(mktemp -d /home/root/dal-install.XXXXXX) &&
    tar -xzf DAL-emmc-sd-deploy.tar.gz -C "$NEW_DIR" &&
    cd "$NEW_DIR/deploy" &&
    test -x storage/setup.sh &&
    grep -n '/usr/lib/dal-storage/setup.sh' Makefile &&
    make install &&
    make status
```

**Mong đợi:** checksum báo `OK`, `grep` in dòng gọi `setup.sh`, console báo `Flight console ready`. Bộ cài tự chuyển mount, bật FSW và cập nhật `uboot.env` trên p1 của eMMC. Kiểm tra thêm trạng thái thật:

```sh
findmnt -n -o SOURCE,FSTYPE,OPTIONS --mountpoint /home/bee/data/emmc
findmnt -n -o SOURCE,FSTYPE,OPTIONS --mountpoint /home/bee/data/sdcard
dal_flight_console sys_info
```

**Mong đợi:** lần lượt `/dev/mmcblk0p3 ext4 rw,...`, `/dev/mmcblk1p3 ext4 rw,...` và `storage=SD ready boot=eMMC` nếu SD đủ chỗ.

## 3. Đặt DALTRY để boot sang SD

Giữ SD trong khe. Trên **phiên eMMC**, tạo dấu `DALTRY` một byte trên **p1 của eMMC**. Khối lệnh kiểm tra có `DALREADY` và đọc lại `DALTRY` trước khi reboot:

```sh
test "$(findmnt -n -o SOURCE --mountpoint /)" = /dev/mmcblk0p2 &&
    mkdir -p /mnt/dal-emmc-boot &&
    mount -t vfat /dev/mmcblk0p1 /mnt/dal-emmc-boot &&
    test -s /mnt/dal-emmc-boot/DALREADY &&
    printf '1' > /mnt/dal-emmc-boot/DALTRY &&
    sync &&
    test "$(cat /mnt/dal-emmc-boot/DALTRY)" = 1 &&
    umount /mnt/dal-emmc-boot &&
    reboot
```

Đăng nhập lại và chạy:

```sh
findmnt -n -o SOURCE --mountpoint /
```

**Mong đợi:** `/dev/mmcblk1p2`. SD đang chứa rootfs hoạt động; giữ thẻ trong khe. Dấu `DALTRY` nằm trên eMMC cho đến bước 5.

## 4. Cài deploy cho phiên SD và xác nhận thành công

**Trên máy build**, chạy lại khối `sha256sum` và `scp` ở bước 2. Lần này `/home/root/` thuộc SD nên cần chép gói lại, kể cả khi thấy thư mục `~/deploy` có sẵn.

**Trên board đang chạy từ SD:**

```sh
cd /home/root &&
    test "$(findmnt -n -o SOURCE --mountpoint /)" = /dev/mmcblk1p2 &&
    test -f /etc/firstboot.done &&
    sha256sum -c DAL-emmc-sd-deploy.tar.gz.sha256 &&
    NEW_DIR=$(mktemp -d /home/root/dal-install.XXXXXX) &&
    tar -xzf DAL-emmc-sd-deploy.tar.gz -C "$NEW_DIR" &&
    cd "$NEW_DIR/deploy" &&
    test -x storage/setup.sh &&
    grep -n '/usr/lib/dal-storage/setup.sh' Makefile &&
    make install &&
    make status
```

**Mong đợi:** `Flight console ready`. Xác nhận đủ bốn dòng trước khi xóa `DALTRY`:

```sh
findmnt -n -o SOURCE --mountpoint /
findmnt -n -o SOURCE,FSTYPE,OPTIONS --mountpoint /home/bee/data/sdcard
findmnt -n -o SOURCE,FSTYPE,OPTIONS --mountpoint /home/bee/data/emmc
dal_flight_console sys_info
```

| Kiểm tra | Kết quả mong đợi ở phiên SD |
| --- | --- |
| Rootfs | `/dev/mmcblk1p2` |
| Mount dữ liệu SD | `/dev/mmcblk1p3 ext4 rw,...` |
| Mount dữ liệu eMMC | `/dev/mmcblk0p3 ext4 rw,...` |
| Dòng storage của FSW | `storage=SD ready boot=SD` khi SD đủ chỗ |

Nếu `sys_info` thiếu dòng `storage=` và p3 vẫn mount ở `/home/bee/data`, kiểm tra lại thư mục vừa giải nén và kết quả `make install`. Giữ nguyên `DALTRY` cho tới khi lượt SD đạt các kiểm tra trên.

## 5. Xóa DALTRY để quay lại ưu tiên eMMC

Từ **phiên SD**, giữ cả hai thiết bị trong board. Trên p1 của eMMC, giữ `DALREADY` và xóa riêng `DALTRY`:

```sh
test "$(findmnt -n -o SOURCE --mountpoint /)" = /dev/mmcblk1p2 &&
    mkdir -p /mnt/dal-emmc-boot &&
    mount -t vfat /dev/mmcblk0p1 /mnt/dal-emmc-boot &&
    test -s /mnt/dal-emmc-boot/DALREADY &&
    test -s /mnt/dal-emmc-boot/DALTRY &&
    rm /mnt/dal-emmc-boot/DALTRY &&
    sync &&
    test ! -e /mnt/dal-emmc-boot/DALTRY &&
    umount /mnt/dal-emmc-boot &&
    reboot
```

**Kiểm tra cuối** sau khi đăng nhập lại:

```sh
findmnt -n -o SOURCE --mountpoint /
findmnt -n -o SOURCE,FSTYPE,OPTIONS --mountpoint /home/bee/data/emmc
findmnt -n -o SOURCE,FSTYPE,OPTIONS --mountpoint /home/bee/data/sdcard
dal_flight_console sys_info
```

**Thành công khi** rootfs là `/dev/mmcblk0p2`; cả `mmcblk0p3` và `mmcblk1p3` mount đúng vị trí với `rw`; FSW báo **`storage=SD ready boot=eMMC`**. Trong SYSTEM của `daltui`, dòng HK folder hiển thị `/home/bee/data`. Khi HK đang thu mẫu, chạy `ls -ltL /home/bee/data/HK*.csv` hai lần cách nhau một chu kỳ ghi để kiểm tra file CSV tăng kích thước hoặc đổi thời gian sửa.

Mở file mới trực tiếp trong /home/bee/data. Để xem file thực nằm trên SD hay eMMC, chạy ls -l /home/bee/data/HK*.csv. Mũi tên trỏ đến thiết bị chứa file. HK ghi sang eMMC có chữ E trước dấu gạch dưới của ngày.

Ảnh USB, MIPI và dữ liệu LWL từ EXP cũng ưu tiên SD. FSW kiểm tra dung lượng cho từng thao tác nên ảnh lớn có thể chuyển sang eMMC sớm hơn HK. Xem [chi tiết lưu trữ và kiểm tra khi SD thiếu chỗ](storage/README.md#dữ-liệu-và-giao-diện).

## Native RS-422 integration

Install the matching DALTUI and FSW together. Native RTC uses a zero-byte read and a four-byte Unix epoch write. LEV timed moves use a 32-byte configuration followed by an eight-byte control. Archive and legacy science formats remain available by operator agreement, including USB 7z, AVI, IR BIN, MIPI RAW/PNG and housekeeping/self-test CSV. The page 35 product-format exceptions do not change frame CRC, file CRC32, package timeout or chunk size.
