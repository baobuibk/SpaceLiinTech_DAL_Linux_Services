# DAL OBC flight software: commands and interfaces

`dal_obc_fsw` runs the OBC flight command dispatcher. It serves the binary
RS422 link and a local Unix socket in one process. Both interfaces use the
same command handlers and file selection state. The `dal_flight_console`
program is a client for the local socket; it is not a separate service.
The source protocol is transcribed in the [editable BEE-DAL ICD page](icd1.2.md);
this page describes what the current flight software implements.

## Interfaces and data flow

| Interface | Location | Format | Purpose |
| --- | --- | --- | --- |
| RS422 | `/dev/ttyS1`, 921600 baud, 8N1, no flow control | BEE-DAL binary ICD frames | Commands and telemetry from the external controller |
| Local console socket | `/run/dal/dal_obc_fsw/console.sock` | One newline-terminated text command per connection; reply text then connection closes | Commands from the OBC itself |
| Console client | `dal_flight_console` | Interactive text, one-shot text, or optional JSON | Human operation and local scripts |
| Housekeeping input | `/run/dal/dal_obc_fsw/obc_data.json` | Schema version 1 JSON snapshot | Latest OBC sensor values |
| DALTUI telemetry | Console or RS-422 | Native status reports | See [command availability](dal-extensions.md) |
| EXP UART0 CLI | Set `DAL_EXP_UART_PORT`; 250000 baud by default | Text commands and schema-2 `tlm_json` | EXP control and telemetry through flight software |
| File backend | `/home/bee/data/` | Daily CSV files and legacy HK logs | ICD file listing and chunk transfer |

The CSP worker caches EXP identity from RPARAM table 0 and compact actuator
status from table 12. The EXP data worker watches table 6 and uses the MCU
UART CLI's `data_ready_collect`, `data_read`, and `data_ready_done` commands
to archive objects. It verifies length and CRC-32 before acknowledging the
MCU. The default archive root is `/home/bee/data` (override with
`DAL_EXP_DATA_DIR`); thermal camera frames are saved in `images/exp`, PC logs
in `logs/pc`, and LWL data in `logs/lwl`. Use the same root for `DAL_DATA_DIR`
to make those files visible to `dat_*`.

With CSP disabled, the UART worker caches legacy compact status only. Periodic
EXP UART `tlm_json` GUI cache updates require `DAL_EXP_UART_POLL=1` in
`/etc/default/dal-obc-fsw`.. The native `sys_info` command uses the identity cache.

The local socket has mode `0600`, so the console requires root access by
default. `temp_service` and `bme_service` publish their measurements;
The flight software OBC collector reads those and PAC1934 into the OBC snapshot.
The flight software polls that snapshot once per second and keeps the most
recent valid result in memory. A snapshot older than 30 seconds is rejected.
The separate [`dal` CLI](dal-commands.md) reads the snapshot
directly and offers field-level JSON queries.

RS422 and the local console serialize calls through the same dispatcher.
File selection is shared between them: finish a `dat_sel`/`dat_get` sequence
before starting a file operation on the other interface.

## Use the local console

On the OBC:

```sh
dal_flight_console
```

At `flight>`, type `help` to display the command list. Up/Down browse the
last 32 commands; Left/Right move the cursor; Backspace and Delete edit the
line. `exit` and `quit` close the client. `json on` and `json off` change the
response format for subsequent interactive commands.

Run one command without entering the prompt:

```sh
dal_flight_console ping
dal_flight_console --json sys_info
dal_flight_console sen_stat flow
dal_flight_console sen_cfg get
dal_flight_console sen_cfg set bme 2x 4x 1x 3
dal_flight_console sen_cfg set imu accel 208Hz 8g
dal_flight_console sen_stat temperature
dal_flight_console sen_stat all
dal_flight_console uvc_cfg get
dal_flight_console uvc_cfg 2 set format MJPG resolution 1920x1080 fps 30
dal_flight_console uvc_ctl 2 capture 1042
dal_flight_console uvc_stat
```

Client options must precede the command. `--json` requests a JSON response;
`--socket PATH` selects another socket path; `--help` prints client usage.
All numeric command arguments accept decimal or `0x` hexadecimal.

The socket protocol is also available to a local application: connect to
the socket, send a command followed by `\n`, and read until EOF. Prefix the
command with `json ` to receive JSON. The server handles one request per
connection. Use `dal_flight_console` when possible so the client handles the
socket exchange and interactive input.

### Flight commands

The [flight command register](flight-command-register.md) maps every supported
console command to its RS-422 TYPE/ADDRESS, binary TC payload, and TM reply.
The [availability checklist](dal-extensions.md) lists operations without a public command.

Thermal (`thm_*`), fluidic (`fld_*`), RBA motor (`rba_*`),
PC experiment (`exp_*`) and thermal-profile (`thp_*`) commands are bridged to the EXP over
its UART CLI; the register lists each TYPE/ADDRESS.

File types are `0` = HK housekeeping (`logs/hk`), `1` = SCI1 images, and `2` = SCI2 LWL/PC logs (`logs/lwl`, `logs/pc`). File indexes are
zero-based and fit in a U16. `chunk_size` is 1–32768 bytes; `dat_get` uses a
zero-based U32 chunk index. `dat_mrk` accepts 0–254; `0xFF` is reserved.
`dat_lst` returns counts, so select files by type and index to obtain names.
The logs list includes `HK0_YYYYMMDD.csv`, `HK1_YYYYMMDD.csv`, LWL logs,
and PC experiment logs. See the [storage layout](icd1.2.md#current-data-storage).

### Native command details

`sen_cfg get` reads the combined BME and IMU configuration over `01/05`.
Each SET selects one sensor family. Use `sen_stat` at `01/06` to read a
temperature, BME, IMU, flow or combined report. See the
[native sensor command register](icd-v1p2-console-mapping.md#native-sensor-command-register).

`uvc_cfg get` sends an empty TC and reads the default camera configuration. SET selects a camera in the configuration record. See the [camera configuration layout](icd1.2.md#cmd-01-10-payload).

`uvc_ctl` applies the selected camera’s saved LED duty before capturing one JPEG, turns the LED off afterward, and `uvc_stat` reports completion. Images are
saved under `/home/bee/data/images/usb/USBn_MMDDHHMMSS.jpg` with camera `n=0..3` and UTC capture start time. If the filename already exists, the worker waits one second and tries once more. The [ICD layout](icd-v1p2-payload-contracts.md#camera-configuration-and-status)
defines their RS-422 frames and status codes.

`pwr_adj_cfg get` reads the PDU VOUT state, and `pwr_adj_cfg set <mV>` writes
800–20000 mV to the PDU. Both use ICD TYPE/ADDR `01/02` (`pwr_adj_cfg`).
The two-byte set payload and eight-byte reply are defined in the
[ICD mapping](icd1.2.md#cmd-01-02-payload). The PDU turns TRANS
on if necessary before accessing the TPS55287.

The unified `pwr_en` command accepts a board and readable output name: for
example, `pwr_en OBC AI_power off`, `pwr_en EXP MOTOR on`, and
`pwr_en PDU VOUT on`. `pwr_en get` reads the global rail states. A board-qualified GET returns the same global summary.
For a board-qualified SET, all selected outputs must request the same state.
All forms use `01/03`. GET is empty, SET carries a two-byte rail mask and flags,
and TM returns two bytes containing rail states and board validity. See the
[ICD power tables](icd-v1p2-payload-contracts.md#power-selection).
VOUT requires a configured setpoint; `pwr_en PDU TRANS off` also turns VOUT off.

Use `pwr_stat` with the one-byte report selector to request power telemetry. See the [power status layout](icd1.2.md#cmd-01-04-payload).

`sys_rtc_cfg` with no argument reads the Linux system epoch using a zero-length
TC payload and a four-byte U32 little-endian TM payload. `sys_rtc_cfg <epoch>`
sets the system clock and attempts to update `/dev/rtc2`. In the OBC local
console, `sys_rtc_cfg now` uses the OBC's current time; in the PC RS-422 client,
`sys_rtc_cfg now` uses the PC's current time. The [ICD mapping](icd1.2.md#cmd-01-01-payload)
lists every frame field and an example.

`sys_info` reads the cached PDU identity registers (holding 40100–40109) and
EXP RPARAM table 0/12 identity. Table 0 is read at startup and after an MCU reboot; no periodic UART `version` request is sent. The OBC
identity comes from flight software constants. A missing or stale EXP cache
reports that board offline. OBC remains online while flight software is running.

The 96-byte TM payload has a 12-byte header and three 28-byte records in
PDU, EXP, OBC order. Header byte 0 is schema version 1; byte 1 is board count
3; byte 2 is the online bit mask (bit 0 PDU, bit 1 EXP, bit 2 OBC); byte 3 is
reserved; bytes 4–7 are the little-endian Unix sample time; bytes 8–11 are
reserved. Each record holds board ID (1 PDU, 2 EXP, 3 OBC), online flag,
hardware major/minor/patch, firmware major/minor/patch, then a 20-byte
zero-padded ASCII build ID. An offline board uses `FF FF FF` for firmware and
an empty build ID. The PDU build code is eight hexadecimal digits; EXP uses
the build ID in RPARAM table 12. The OBC build ID is empty.

### Text and JSON replies

Text replies start with `OK` or `ERROR`, then show decoded information and
the exact payload as hexadecimal where applicable. For example:

```text
flight> sys_info
OK sys_info: PDU offline hardware=1.0.0
EXP online hardware=1.0.0 firmware=1.0.0 build=4dc7bbb-dirty
OBC online hardware=1.0.0 firmware=0.1.0
payload: 0103060040c87e67000000000100010000ffffff00000000000000000000000000000000000000000201010000010000346463376262622d64697274790000000000000003010100000001000000000000000000000000000000000000000000
```

`--json` returns one JSON object. This example shows the field names; uptime
and its payload change with the board:

```json
{"ok":true,"command":"ping","type":0,"address":0,"ack":0,"code":0,"length":4,"text":"uptime=123s","payload_hex":"7b000000"}
```

`ok` indicates whether the dispatcher acknowledged the command.

| JSON field | Meaning |
| --- | --- |
| `ok` | `false` for an ICD error reply; `true` for an ACK. |
| `command` | The submitted local command string. |
| `type`, `address` | Requested ICD TYPE and ADDR. |
| `ack`, `code` | Reply ACK/ERR and ADDR/ERRCODE bytes. For errors, `ack=255` and `code` is the ICD error code. |
| `length` | Reply payload length in bytes. |
| `text` | Human-readable interpretation of the reply. |
| `payload_hex` | Raw reply payload as lowercase hexadecimal. |

ICD error codes are `0x00` invalid TC, `0x01` data error, `0x02` memory
error, and `0x03` unknown operation. Malformed local command syntax has a
separate `{"ok":false,"error":"invalid command or arguments"}` response.

## RS422 binary ICD

The UART carries binary frames. Plain text typed into a serial terminal is
not a flight command. The PC test client lives at
`service/dal_obc_fsw/tool/pc_client/bee_dal_repl.py` and requires `pyserial`.

```sh
python3 service/dal_obc_fsw/tool/pc_client/bee_dal_repl.py /dev/ttyUSB0
```

TC and TM frames use these fields:

| Position | TC | TM |
| --- | --- | --- |
| 0 | Start byte `0xA5` | Start byte `0xA5` |
| 1 | TYPE | ACK/ERR: echoed TYPE or `0xFF` for error |
| 2 | ADDR | Echoed ADDR or error code |
| 3–4 | Payload LENGTH, U16 little-endian | Payload LENGTH, U16 little-endian |
| 5 onward | Payload | Payload |
| Final 2 bytes | CRC16, little-endian | CRC16, little-endian |

The CRC is CRC-16/CCITT with polynomial `0x1021` and initial value `0xFFFF`,
calculated over **payload bytes only**. A zero-length payload therefore has
CRC `0xFFFF`. The protocol payload limit is 32768 bytes. Invalid CRC frames
are discarded. The decoder resynchronizes after a 2000 ms inter-byte timeout
(checked in 200 ms ticks, so a stalled frame is dropped after 2.0–2.4 s).

Read OBC temperatures with `sen_stat temperature`. The complete OBC housekeeping snapshot is available locally in `/run/dal/dal_obc_fsw/obc_data.json`.

## File transfer sequence

For a local inspection of an HK file:

```text
flight> dat_lst 0xFF
flight> dat_sel 0 0 1024
flight> dat_get 0
flight> dat_get 1
flight> dat_des
```

The binary RS422 peer uses the same command sequence and parses `dat_sel` to
obtain file size, CRC32, and chunk count. It then requests every chunk and
checks the result against the advertised CRC32. Daily CSV files may still be
growing during transfer; retry if the size or CRC changes.

## Service checks

```sh
make -C /home/root/deploy status
dal_flight_console ping
dal_flight_console sen_stat temperature
cat /run/dal/dal_obc_fsw/obc_data.json
journalctl -u dal_obc_fsw.service -b --no-pager
```

Xem [hướng dẫn log flight software](flight-software-logs.md) để theo dõi log
trực tiếp, lọc lệnh/phản hồi và chỉnh chế độ debug của service trên board.

The flight software cannot make an invalid upstream PAC or NTC reading
valid. Check the snapshot flags and the sensor service logs when the
housekeeping validity mask has missing bits.

MIPI capture through the local `--gui-hw mipi-capture` path retains the 5120×3840 BG10 RAW frame and converts it to a full-resolution PNG in `/home/bee/data/images/mipi/`. Both files share a `M{board-1}{sensor}_MMDDHHMMSS` stem. The final `Saved` line reports the PNG path; set `DAL_GUI_MIPI_PNG` to override the `raw_png` executable in tests.
