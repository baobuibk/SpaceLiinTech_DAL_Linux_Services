# Deploy DAL OBC v1.1.0 với eMMC và SD

## Chuẩn bị hai bản Linux

Dùng WIC DAL đúng theo thiết bị. Image `sama7g5ek-sd` dùng cho SD, image `sama7g5ek-emmc` dùng cho eMMC. Mỗi thiết bị cần p1 FAT có BOOT.BIN, U-Boot, uboot.env và sama7g5ek.itb, p2 ext4 chứa Linux và p3 ext4 chứa dữ liệu. Boot riêng từng image một lần để firstboot của DAL tạo p3. Khi chuẩn bị eMMC từ Linux trên SD, xác nhận / là mmcblk1p2, eMMC có mmcblk0boot0, rồi kiểm tra mọi phân vùng eMMC đã unmount trước khi ghi image. Flash WIC sẽ xóa dữ liệu của thiết bị đích.

Với eMMC rỗng, nạp WIC từ Linux trên SD, boot riêng eMMC và cài gói trên eMMC trước. Đặt DALTRY để boot SD, cài lại gói trên SD, rồi xóa DALTRY để quay về eMMC. Các lệnh và kết quả mong đợi cho cả hai lượt có trong **README.md ở cấp gốc của gói deploy**.

Installer dừng các writer, chuyển mount cũ sang mount theo đúng khe, cài FSW/UI, khởi động lại service và cập nhật uboot.env trên p1 của rootfs đang chạy. Chạy lại được. Gói deploy giữ nguyên nội dung p3 và nhãn hiện có. Entry root dùng chung PARTLABEL=root của WIC cũng được gắn với p2 đang boot để fsck/growfs dùng đúng thiết bị. Hai thiết bị có cùng nhãn data vẫn phân biệt được qua mmcblk0p3 (eMMC) và mmcblk1p3 (SD). Dữ liệu cũ xuất hiện ngay dưới thư mục của thiết bị tương ứng. Nếu umount báo busy, đóng phiên hoặc ứng dụng đang dùng mount rồi cài lại. `DESTDIR` chỉ stage file để kiểm tra gói; bước migration và boot-env cần chạy trên board.

## Chọn thiết bị boot

Theo mục Boot trong Deplot_1_1, kiểm tra thứ tự ROM trên cổng SAM-BA của board với cấu hình emulation. Thay biến SAMBA_PORT bằng cổng của board trong PowerShell.

```powershell
.\sam-ba.exe -p serial:$env:SAMBA_PORT -b sama7g54-ek -a bootconfig -c writecfg:bscr:EMULATION_ENABLED
.\sam-ba.exe -p serial:$env:SAMBA_PORT -b sama7g54-ek -a bootconfig -c resetemul
.\sam-ba.exe -p serial:$env:SAMBA_PORT -b sama7g54-ek -a bootconfig -c refreshcfg:emul
.\sam-ba.exe -p serial:$env:SAMBA_PORT -b sama7g54-ek -a bootconfig -c writecfg:bcp-emul:FLEXCOM3_USART_IOSET5,SDMMC0_IOSET1_CD,SDMMC1_IOSET1_CD
```

Emulation mất khi cắt nguồn. Nếu cần ROM luôn nạp bootloader từ eMMC trước cả sau cold boot, xác nhận pinmux, revision và thử cả hai đường boot trên board trước khi quyết định cấu hình OTP một lần. Installer chỉ cập nhật môi trường U-Boot. Khi ROM vào được U-Boot đã deploy trên một trong hai thiết bị, U-Boot thử Linux eMMC trước nếu thấy DALREADY trên eMMC p1.

U-Boot ghi DALTRY trên eMMC trước khi nạp FIT. Lỗi nạp FIT trả về U-Boot sẽ chuyển ngay sang SD. Kernel panic được cấu hình reset sau 10 giây. Nếu DALTRY còn từ lần trước, U-Boot chọn SD. Khi systemd khởi động được FSW trên eMMC, dal-boot-confirm.service xóa DALTRY. Một lần mất nguồn trong lúc boot cũng được xem như boot chưa xác nhận. Treo cứng cần watchdog phần cứng hoặc reset bên ngoài. Lỗi xảy ra trước khi vào được U-Boot phụ thuộc Boot ROM và bootstrap trên board.

Sau khi sửa eMMC, mount p1 của eMMC, kiểm tra rồi xóa riêng DALTRY để cho phép thử lại. Bản môi trường trước lần cài đầu lưu ở uboot.dal-original trên từng p1. Có thể phục hồi vào uboot.env trên đúng thiết bị.

## Dữ liệu và giao diện

Mở file mới trực tiếp trong `/home/bee/data`, gồm HK, ảnh USB/MIPI, ảnh và dữ liệu LWL/PC từ EXP, báo cáo và ảnh self-test. Trong SYSTEM của daltui, **HK folder** hiển thị thư mục chung và **HK writes** cho biết thiết bị đang được chọn.

FSW chọn phân vùng SD cho từng lần ghi nếu còn 100 MiB dự phòng cộng dung lượng cần cho thao tác. Khi SD vắng, chỉ đọc hoặc thiếu chỗ, FSW chọn eMMC nếu đủ chỗ. File thật nằm trên phân vùng đã chọn; tên trong thư mục chung là liên kết tương đối, không tạo bản sao. Chạy `ls -l /home/bee/data/HK*.csv` để xem vị trí thật, hoặc `ls -lL /home/bee/data/HK*.csv` để xem kích thước. HK cùng ngày có thêm chữ E khi ghi trên eMMC. Khi tên đã tồn tại, liên kết mới có thêm tiền tố thiết bị. Khi tháo thẻ, các liên kết đến thẻ chỉ đọc được sau khi gắn lại. Dùng lệnh xóa file của FSW để xóa cả dữ liệu và liên kết. File cũ ở các thư mục phân loại vẫn tải được qua FSW.

## Kiểm tra trên board

```sh
findmnt -n -o SOURCE /
findmnt --mountpoint /home/bee/data/sdcard
findmnt --mountpoint /home/bee/data/emmc
df -h /home/bee/data/sdcard /home/bee/data/emmc
dal_flight_console sys_info
cat /run/dal/dal_obc_fsw/obc_data.json
```

1. Cắm cả hai, reboot. Kiểm tra root = mmcblk0p2, giao diện báo SD ready và một mẫu HK mới xuất hiện trên SD.
2. Trên thẻ thử có ít hơn 100 MiB trống, kiểm tra giao diện báo eMMC (SD low space), mẫu HK mới xuất hiện trên eMMC, và dữ liệu cũ trên SD vẫn tải được. Giải phóng dung lượng kiểm tra mẫu mới quay về SD.
3. Boot từ eMMC, dừng thao tác chụp/thu thập, unmount SD rồi tháo và lắp lại. Kiểm tra udev mount lại đúng khe. Tuyệt đối giữ SD trong khe khi nó chứa rootfs đang chạy.
4. Dùng cặp thiết bị thử có thể khôi phục. Để kiểm tra nhánh boot chưa xác nhận, tạo file DALTRY một byte trên eMMC p1, sync, unmount rồi reboot. Phải vào mmcblk1p2. Sau đó xóa DALTRY trên eMMC đã kiểm tra và thử lại. Thử riêng mất FIT, mất thiết bị, reset giữa boot và cold boot trên board.
