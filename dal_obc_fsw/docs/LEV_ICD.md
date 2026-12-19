# Điều khiển FPGA LEV từ FSW trên SAMA7

Trạm mặt đất gửi lệnh BEE-DAL qua RS-422 như các lệnh OBC khác. FSW chuyển yêu cầu LEV tới `dal-lev.service` qua socket cục bộ. Chỉ dịch vụ này mở UART FPGA `/dev/ttyS5` (230400, 8N1). Self-test bỏ hẳn mục FPGA. Dòng PAC-U6 đo nguồn 5 V FPGA vẫn là phép đo của cảm biến nguồn OBC.

## Cài trên board đang chạy Linux DAL

Trên PC, chạy từ thư mục dự án:

```sh
cd /home/buildmachine/Linux_DAL/service/releases
sha256sum -c DAL-emmc-sd-deploy.tar.gz.sha256 &&
    scp DAL-emmc-sd-deploy.tar.gz DAL-emmc-sd-deploy.tar.gz.sha256 root@192.168.6.7:/home/root/
```

Trên board, kết thúc phiên phát web đang chạy bằng Stop / all off. Đóng các công cụ UART hoặc webserver chạy tay. Kiểm tra gói Python của image hoặc dùng môi trường Python đã cài cùng webserver:

```sh
if test -x /home/root/deploy/.venv/bin/python; then
    /home/root/deploy/.venv/bin/python -c 'import numpy, serial'
else
    python3 -c 'import numpy, serial'
fi
```

Lệnh thành công sẽ trở về dấu nhắc. Nếu thiếu thư viện, dùng các gói Yocto tương ứng của image (`python3-numpy`, `python3-pyserial`) hoặc chỉ định đường dẫn Python đã có hai thư viện bằng `LEV_PYTHON=/đường/dẫn/python` trong `/etc/default/dal-lev`. Kiểm tra import bằng đúng trình thông dịch đó trước khi cài.

```sh
cd /home/root &&
    sha256sum -c DAL-emmc-sd-deploy.tar.gz.sha256 &&
    dst=$(mktemp -d /home/root/lev-install.XXXXXX) &&
    tar -xzf DAL-emmc-sd-deploy.tar.gz -C "$dst" &&
    cd "$dst/deploy" && make install
systemctl is-active dal_obc_fsw.service dal-lev.service
dal_flight_console lev_stat
```

Hai dịch vụ cần báo `active`. Với FPGA đã cấp nguồn, nạp đúng firmware DAL1 và tất cả kênh tắt, sau lần đọc đầu sẽ thấy `IDLE online=1 valid=1` và `channels=0`. Nếu đang có kênh phát ngoài phiên FSW, kiểm tra với người vận hành rồi dùng `lev_ctl stop_off` để đưa về IDLE. Nếu board boot được cả eMMC và SD, cài cùng gói trong từng phiên Linux. Dùng hướng dẫn chuyển DALTRY của gói deploy. Firmware FPGA hỗ trợ GET_ID và GET_PHASES là điều kiện để xác nhận đầu ra; bật M1 cần revision 3 trở lên.

Nếu có `obc-web.service`, gói cài giữ web ở chế độ mô phỏng với thiết bị riêng của systemd. Dùng ICD hoặc flight console để điều khiển FPGA thật. Lệnh ICD không đóng cắt nguồn array. GET_ID, đọc pha và xác nhận commit đều đi qua tiến trình LEV. Dịch vụ đọc trạng thái nền khoảng mỗi giây khi rảnh; đọc `lev_stat` chỉ lấy bản ghi trong RAM.

## Điều khiển trên DALTUI Windows x64

1. Giải nén bản DALTUI mới, mở PowerShell trong thư mục chứa `daltui.exe`, chạy `.\daltui.exe --rs422 COM3 --baud 921600`. Thay COM3 bằng cổng của bộ chuyển USB–RS422 trên PC.
2. Vào **OBC**, nhấn phím **.** đến trang **LEV**. Dùng ↑/↓ chọn dòng, Enter để thao tác. Trong ô **LEV settings**, dòng **Power FPGA** hiển thị trạng thái nguồn 5V_FPGA. Nếu thấy **[?]**, nhấn Enter để đọc trạng thái. Khi thấy **[OFF]**, nhấn Enter để bật nguồn. Khi thấy **[ON]**, nhấn Enter sẽ tắt nguồn. Sau khi bật, chờ FPGA khởi động rồi chọn **Read status**. Với board đã cấp nguồn và đầu ra đang tắt, mong đợi **IDLE**, **Online 1**, **Valid 1**, **Channels 0**.
3. Ô **Static trap** đặt gốc tọa độ ở giữa hai mảng. Nhập trực tiếp mm (tối đa một chữ số thập phân). Trang thí nghiệm dùng khoảng cách mảng 60 mm. Chọn chế độ bù pha ở **LEV settings**, nhấn → sang **Static trap**, nhập (0, 0, 0), chọn **Start trap**. Đọc trạng thái đến khi thấy **ACTIVE, Valid 1, Channels 128**. Bẫy giữ liên tục ở điểm này.
4. Nhấn → sang ô **Move trap**, nhập tọa độ đích, ví dụ (0, 0, 19) mm, chọn **Start move**. SAMA7 dùng vị trí đã xác nhận làm điểm đầu, giữ nguyên hình học và bảng bù. Khi di chuyển thấy **PLAYING**, khi giữ ở đích thấy **ACTIVE**. Có thể gửi điểm Collect sau đó. **Trap position (from Static trap)** hiển thị tọa độ trong ô Static trap, chỉ đọc. Khi di chuyển tiếp, điểm đầu thực tế là vị trí đang giữ trên OBC. **Points per segment** (2–500, mặc định 401) tính cả điểm đầu và điểm đích. **Time between frames (ms)** (10–5000, mặc định 40) đặt khoảng cách thời gian giữa hai frame. SAMA7 tính trước quỹ đạo nội suy smooth như web, giữ bẫy trong lúc tính, phát các frame còn lại và xác nhận ở đích. Với mặc định, thời gian danh định sau khi tính là 400 × 40 ms = 16 s. **Stop all outputs** kết thúc phát. Giữ giọt thực tế cần xác nhận bằng quan sát.
5. Ô **Status** hiển thị phản hồi của FPGA. Trong **LEV settings → Calibration**, **Read offset** đọc bảng từ OBC vào bản nháp. Nếu OBC báo **NULL**, bản nháp hiện tại được giữ lại. **Edit offset** mở 128 ô (A-L1…64 và B-L1…64). Bản nháp mới bắt đầu với giá trị 0. Dùng phím mũi tên chọn kênh và nhập 0…31; Tab chọn **Save**, **Clear** hoặc **Cancel**, Enter xác nhận. **Clear** đưa toàn bộ 128 ô trong cửa sổ về 0. Giá trị 0 hiển thị trắng, giá trị 1…31 hiển thị xanh lá. Esc hủy. **Save** lưu bản nháp trên DALTUI. Khi đầu ra đã dừng, chọn **Config offset** và xác nhận để ghi cả bảng xuống OBC. Các lệnh console cho preset và thử từng kênh được mô tả bên dưới.

**Read status** lấy một mẫu tại thời điểm nhấn. Sau mỗi thao tác, đọc lại để xác nhận kết quả. Dòng **Last status** cho biết mẫu trên màn hình đã cũ bao lâu. DALTUI gửi ICD qua RS-422 đến FSW trên SAMA7. Dịch vụ `dal-lev` thực hiện giao tiếp với FPGA trên `/dev/ttyS5`.

## Gửi trực tiếp từ PC qua RS-422

Trong thư mục `service/dal_obc_fsw/tool/pc_client` của dự án, chạy `python bee_dal_repl.py COM3` trên Windows. Chọn cổng COM của bộ chuyển USB–RS422 trên PC. Nếu thiếu pyserial, chạy `python -m pip install -r requirements.txt` trong cùng môi trường Python. Tại dấu nhắc `bee-dal>`, dùng nguyên các lệnh bên dưới và bỏ tiền tố `dal_flight_console`, ví dụ `lev_stat`. Trên Linux có thể dùng tên cổng như `/dev/ttyUSB0`. Đây là cổng của trạm mặt đất; FSW tự quản lý UART bên trong nối đến FPGA.

## Thử phát một mẫu tĩnh rồi dừng

Ví dụ chọn mảng cách nhau 60 mm, điểm giữa (0, 30, 0) mm, mẫu focus, giữ 5 giây, config ID 42. Ví dụ này dùng pha chưa bù. Chạy khi board đã sẵn sàng phát:

```sh
dal_flight_console lev_cfg set 0101000000002c0100000000881300002a000000000000000000000000000000
dal_flight_console lev_cfg get
dal_flight_console lev_ctl apply_static 42
dal_flight_console lev_stat
```

SET và GET trả cùng 32 byte. Sau ACK có thể thấy APPLYING rồi ACTIVE, `valid=1 channels=128 config=42`. Nếu gửi lại APPLY trong cùng lần phát, thời gian giữ vẫn tính từ lần đầu. Sau 5 giây hoặc sau khi dừng bằng lệnh dưới đây, chờ `IDLE valid=1 channels=0` (các trường có thể cách nhau). Giữ 0 ms nghĩa là phát đến khi có lệnh dừng.

```sh
dal_flight_console lev_ctl stop_off
dal_flight_console lev_stat
```

## Bốn lệnh ICD

Các số nhiều byte dùng little-endian. TYPE luôn là 0x01. Offset trong các bảng tính từ byte đầu **payload**. Khung, CRC và mã lỗi dùng chung giao thức native BEE-DAL. GET gửi payload rỗng. Console chấp nhận `lev_cfg set HEX` và `lev_calib set HEX`, mỗi byte là hai chữ số hex liên tiếp.

### 0x20 · lev_calib

GET 0 B, SET 130 B, phản hồi 130 B. Byte 0 = 1 (phiên bản), byte 1 = 0 (thứ tự A rồi B), byte 2…65 là A-LS1…64 và byte 66…129 là B-LS1…64. Mỗi giá trị bù thuộc 0…31. Dịch vụ lưu bảng hợp lệ vào `/home/bee/fpga/calibration.json` theo định dạng dùng chung với web. Khi bảng bù thay đổi, gửi lại cấu hình trước lần chạy tiếp theo. Pha phát bằng (pha tính + giá trị bù) modulo 32; mã 32 giữ phần tử tắt. Mỗi lần chạy `make install`, trình cài ghi đè bảng đang dùng bằng bảng FM1 từ `FM1_20261208.zip`. **Read offset** trên RS-422 gửi TC rỗng và trả bảng đang lưu, hoặc 130 byte bằng 0 khi chưa có bảng. Bảng hợp lệ luôn có byte phiên bản bằng 1, kể cả khi cả 128 giá trị bù bằng 0.

Để nạp từ file hiệu chuẩn đã đo (đổi đường dẫn đầu vào cho đúng):

```sh
cal=$(python3 - /home/bee/fpga/measured.json <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    p = json.load(f)
v = p['correction_steps']
assert p['order'] == 'A_LS1-LS64_B_LS1-LS64' and len(v) == 128
assert all(type(x) is int and 0 <= x < 32 for x in v)
print((bytes([1,0])+bytes(v)).hex())
PY
) && dal_flight_console lev_calib set "$cal"
dal_flight_console lev_calib get
```

### 0x21 · lev_cfg

GET 0 B, SET 32 B, phản hồi 32 B. SET chuẩn bị cấu hình trong RAM. Sau khi khởi động lại dịch vụ, gửi lại SET. Cấu hình tĩnh lẫn quỹ đạo được phép chuẩn bị khi đầu ra dừng. Chỉ phát khi có `lev_ctl`.

| Offset | Kiểu | Ý nghĩa |
|---|---|---|
| 0 | U8 | Phiên bản 1 |
| 1 | U8 | 1 focus tĩnh, 2 trap tĩnh, 3 quỹ đạo focus, 4 quỹ đạo trap |
| 2 | U8 | 0 dùng pha cơ sở, 1 dùng bảng bù đang lưu |
| 3 | U8 | Hình học opposed: 0 khoảng cách mặt phát 60 mm, 1 khoảng cách 150 mm. Cả hai dùng pitch 10,5 mm và flip_z |
| 4, 6, 8 | 3 × I16 | x, y, z theo đơn vị 0,1 mm. Với mẫu tĩnh, y nằm giữa hai mặt phát. Với quỹ đạo, gửi cả ba bằng 0 |
| 10 | U16 | ID preset quỹ đạo; mẫu tĩnh gửi 0 |
| 12 | U32 | Thời gian giữ mẫu tĩnh (ms); quỹ đạo gửi 0 |
| 16 | U32 | Config ID khác 0 do trạm cấp. Dùng ID mới nếu nội dung đổi |
| 20…31 | 12 B | Gửi 0 |

### 0x22 · lev_ctl

TC 8 B gồm `opcode:u8, channel:u8, value:u8, reserved:u8, argument:u32`. Trường không dùng gửi 0. ACK trả **uptime OBC (U32, giây)** khi đã nhận việc. Dùng `lev_stat` kiểm tra kết quả phần cứng.

| Opcode | Lệnh console sau `lev_ctl` | Trường dùng và điều kiện |
|---|---|---|
| 1 | `apply_static ID` | argument = config ID của mẫu tĩnh |
| 2 | `hold_start ID` | argument = config ID của quỹ đạo. Tính trước toàn bộ frame trên SAMA7, gửi frame 0, đọc lại rồi giữ tại điểm đầu |
| 3 | `play ID` | Chạy từ frame 1. Cần HOLDING, cùng ID và frame hiện tại bằng 0 |
| 4 / 5 | `step_next ID` / `step_back ID` | Trong HOLDING, đi một frame và xác nhận. Kiểm tra `frame` trước khi gửi lại một bước |
| 6 | `stop_off` | Ưu tiên dừng, hủy lịch giữ/phát, gửi 128 mã 32 và xác nhận. Có thể gửi khi FAULT |
| 7 | `drive_one CH PHASE MS` | channel 0…63 = A-LS1…64, 64…127 = B-LS1…64. value 0…31 là pha thô để đo, argument là thời gian khác 0 (ms) |
| 8 | `ref_set 0` / `ref_set 1` | value điều khiển tín hiệu M1 cho oscilloscope. Gọi lúc IDLE/READY trước khi thử một kênh |

Dạng cơ bản của hai opcode mở rộng dùng TC 8 byte và ACK uptime. Dạng payload là `<BB3h` gồm opcode, flags, X, Y, Z có dấu theo đơn vị 0,1 mm tính từ tâm hai mảng. `lev_ctl trap_at FLAGS X Y Z` (opcode 9) dùng bit 0 của flags cho bù pha, bit 1 chọn khoảng cách 150 mm (0 = 60 mm). `lev_ctl move_to X Y Z` (opcode 10) gửi flags bằng 0 và kế thừa thiết lập của bẫy đã xác nhận. Ví dụ `lev_ctl move_to 0 0 190` tương ứng 19 mm trên UI. Console cục bộ hỗ trợ cú pháp `lev_ctl move_to X Y Z POINTS MS`. Trên RS-422, DALTUI gửi cấu hình 32 byte rồi kích hoạt bằng TC 8 byte như mô tả trong [hợp đồng native](native-v12.md). Move 8 byte giữ cách chạy cũ. Điểm mới được giữ vô thời hạn. Đọc `lev_cfg get` sau ACTIVE trả cấu hình mẫu tĩnh với tọa độ theo gốc cũ trên mặt A.

### 0x23 · lev_stat

GET 0 B, phản hồi 16 B. Xem `dal_flight_console --json lev_stat` nếu cần cả payload hex.

| Offset | Kiểu | Ý nghĩa |
|---|---|---|
| 0 | U8 | 0 IDLE, 1 READY, 2 APPLYING, 3 ACTIVE, 4 HOLDING, 5 PLAYING, 6 STOPPING, 7 FAULT |
| 1 | U8 | Bit 0 online, bit 1 readback hợp lệ, bit 2 cấu hình dùng hiệu chuẩn, bit 3 M1 bật |
| 2 | U8 | 0 bình thường, 1 lỗi giao tiếp/chưa có phản hồi, 2 lỗi xác nhận hoặc trạng thái FPGA khác dự kiến |
| 3 | U8 | Số kênh đang bật theo lần đọc. 255 là chưa biết; chỉ dùng khi bit 1 hợp lệ |
| 4 | U16 | Chỉ số frame tính từ 0; 65535 khi không có. Trong PLAYING là frame vừa gửi |
| 6 | U16 | Tuổi lần đọc gần nhất (ms), bão hòa ở 65535, cũng dùng 65535 nếu chưa có mẫu |
| 8 | U32 | Bộ đếm commit do FPGA báo ở lần đọc gần nhất |
| 12 | U32 | Config ID hiện tại; 0 khi chưa cấu hình |

Chạy mẫu tĩnh và bước tay xác nhận từng lần ghi. Khi PLAY, dịch vụ kiểm frame đầu, phát các frame theo lịch, rồi đối chiếu số commit và mẫu cuối. Trong lúc phát, `valid=0` cho biết chưa xác nhận frame hiện tại. Sau lỗi đường truyền, kiểm tra nguồn/cáp rồi gửi `stop_off` và chờ xác nhận. Khi lỗi xảy ra trong lúc điều khiển, dịch vụ thử đưa đầu ra về OFF khi kết nối cho phép. Xem `journalctl -u dal-lev.service -n 40` để biết lỗi chi tiết. ERR 00 là sai payload hoặc tham số; ERR 01 là dịch vụ/dữ liệu chưa sẵn sàng, sai config ID, đang bận hoặc thao tác chưa phù hợp với trạng thái. Readback chỉ xác nhận mã trong FPGA; việc giữ giọt cần quan sát riêng.

## Chạy thử quỹ đạo

Trên board, tạo preset ví dụ ID 1 tại `/home/bee/fpga/lev-presets/1.json`. Dùng ID khác nếu số 1 đã được dành cho thí nghiệm thật. Nội dung file:

```json
{"waypoints_mm":[[0,30,0],[0,31,0]],"steps_per_segment":11,"interval_ms":100,"easing":"smooth","mode":"once","cycles":1,"end":"off"}
```

Chấp nhận 2…16 điểm, tối đa 500 frame hình học, chu kỳ frame 10…5000 ms. Chọn `linear` hoặc `smooth`, `once` hoặc `pingpong`, và kết thúc bằng `hold` hoặc `off`. Các điểm dùng mm. Ví dụ dưới dùng quỹ đạo trap đã hiệu chuẩn và config ID 43:

```sh
dal_flight_console lev_cfg set 010401000000000000000100000000002b000000000000000000000000000000
dal_flight_console lev_ctl hold_start 43
dal_flight_console lev_stat
```

Chờ `HOLDING frame=0 valid=1`. Khi sẵn sàng, có thể thử từng bước rồi quay về 0 để chạy:

```sh
dal_flight_console lev_ctl step_next 43
dal_flight_console lev_stat
dal_flight_console lev_ctl step_back 43
dal_flight_console lev_stat
dal_flight_console lev_ctl play 43
dal_flight_console lev_stat
```

Chờ HOLDING và đúng frame sau mỗi bước tay trước khi gửi lệnh tiếp theo. Với preset trên, khi kết thúc cần thấy IDLE và 0 kênh bật. Có thể dùng `lev_ctl stop_off` ngay trong khi PLAYING hoặc khi đang giữ frame đầu.
