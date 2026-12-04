# Flight software command register

This page maps the **current `dal_obc_fsw` console commands** to their RS-422 binary frames. It reflects the command parser and dispatcher in `service/dal_obc_fsw`. The [ICD v1.2 specification](icd1.2.md) records the native protocol; this register records what the current software accepts and returns. Update this page when a flight command or wire payload changes.

See the [ICD v1.2 payload contracts](icd-v1p2-payload-contracts.md) for all native lengths and DAL extension assignments. Native ACKs contain uptime; job IDs are returned only by job extensions.

Native empty GETs also include `uvc_cfg get` (01/10, 32-byte default camera profile), `uvc_stat` (01/12, six-byte aggregate), `thp_cfg get` (02/03, heater 0 profile), `thp_en get` (02/04, one-byte heater 0 status), and `pwr_en get` (01/03, U16 global status). Native power writes use `pwr_en on|off <global_mask> [force]` with a two-byte payload.

Native configuration GET returns the first JSON page. The TC has no page selector.

## How to use this register

On the OBC, `dal_flight_console` sends one text command over the root-only Unix socket at `/run/dal/dal_obc_fsw/console.sock`:

```sh
dal_flight_console ping
dal_flight_console --json tm_obc_get
dal_flight_console dat_sel 0 0 1024
```

On RS-422, send a **binary TC frame**, not the command text. The UART is 921600 baud, 8N1. Integer fields are little-endian. The current decoder accepts up to 32768 payload bytes and has a 2000 ms inter-byte timeout.

| Byte offset | TC field | Size |
| ---: | --- | ---: |
| 0 | START = `0xA5` | 1 |
| 1 | TYPE | 1 |
| 2 | ADDRESS | 1 |
| 3 | LENGTH, little-endian | 2 |
| 5 | Payload | LENGTH |
| 5 + LENGTH | CRC-16, little-endian | 2 |

The current implementation calculates CRC-16 over **payload bytes only** (polynomial `0x1021`, initial value `0xFFFF`, no reflection or final XOR). Thus the `ping` TC is `A5 00 00 00 00 FF FF`. On a normal successful TM, byte 1 echoes TYPE and byte 2 echoes ADDRESS. On an error, byte 1 is `0xFF` and byte 2 is the error code: `0x00` invalid TC, `0x01` data error, `0x02` memory error, or `0x03` unknown error. The debug commands use a distinct successful TM byte `0xFE`.

**TC payload** and **TM payload** lengths below exclude the five-byte header and two-byte CRC. `U16` and `U32` fields use little-endian order. The console accepts decimal or `0x` hexadecimal numeric arguments.

For commands whose TM payload is listed as **4-byte uptime ACK**, the complete frame is documented in the [TM ACK package table](icd1.2.md#tm-ack-package): header at bytes 0–4, uptime U32 LE at bytes 5–8, CRC-16 at bytes 9–10, total 11 bytes. An empty ACK, a request-ID reply, and an uptime ACK are distinct layouts; use the command's TM payload column below.

## Native ICD v1.2 EXP sensors

| Console command | TYPE/ADDR | TC payload | TM payload |
| --- | --- | --- | --- |
| `sen_cfg get` | `01/05` | 0 bytes | 8 bytes: effective BME + IMU config |
| `sen_cfg set bme <temp_os> <press_os> <hum_os> <filter>` | `01/05` | 8 bytes, BME only | 8-byte verified readback |
| `sen_cfg set imu accel\|gyro <odr> <scale>` | `01/05` | 8 bytes, one IMU pair | 8-byte verified readback |
| `sen_cfg set imu freefall\|wakeup <threshold> <duration>` | `01/05` | 8 bytes, one IMU pair | 8-byte verified readback |
| `sen_stat all\|temperature\|bme\|imu\|flow` | `01/06` | 1-byte selector, 0–4 respectively | 58 / 24 / 8 / 16 / 10 bytes, validity mask and scaled I16 measurements per group |

[Full console and RS-422 definitions](icd-v1p2-console-mapping.md#native-sensor-command-register).

## Console ↔ RS-422 command register

| Console command | TC TYPE/ADDR | TC payload | Successful TM payload | Notes |
| --- | --- | --- | --- | --- |
| `ping` | `00/00` | 0 bytes | U32 uptime seconds (4 bytes) | Communication check. |
| `sys_info` | `01/00` | 0/1 bytes (01 start, 02 status) | 96-byte identity or peripheral test summary ([payload fields](icd1.2.md#cmd-01-00-payload)) | Uses background PDU Modbus and EXP RPARAM table 0/12 identity caches; OBC versions are local. |
| `sys_rtc_cfg` | `01/01` | 0 bytes | U32 current system epoch (4 bytes) | Reads the Linux system clock; does not modify it. |
| `sys_rtc_cfg <epoch\|now>` | `01/01` | U32 Unix epoch UTC (4 bytes) | U32 resulting system epoch (4 bytes) | Sets the system clock. `now` uses OBC time in `dal_flight_console`, but PC time in the RS-422 PC client. |
| `pwr_adj_cfg get` | `01/02` | 0 bytes | Four U16 LE fields (8 bytes): setpoint, measured voltage, measured current, flags | Reads the five-second PDU Modbus cache. [Field layout](icd1.2.md#cmd-01-02-payload). |
| `pwr_adj_cfg set <mV>` | `01/02` | U16 target mV + six zero reserved bytes (8 bytes), 800–20000 | Same eight-byte VOUT report | PDU powers TRANS if needed before setting the TPS55287. Matches ICD v1.2 eight-byte SET. |
| `pwr_en get` / `pwr_en on\|off <mask>` | `01/03` | Empty or global U16 | U16 rail states and board validity | Board and rail names in the console map to the global mask. |
| `pwr_stat all\|monitor\|enable\|error` | `01/04` | Report selector U8 (1 byte) | 6-byte header + 6 bytes/source + 16-byte PDU trailer, maximum 184 bytes | Aggregate OBC/EXP/PDU readbacks; [layout and error-report limitation](icd-v1p2-console-mapping.md#pwr_stat-0104-native-v12). |
| [`uvc_cfg`](icd1.2.md#cmd-01-10-payload) | `01/10` | Empty GET or 32-byte SET | 32 bytes | GET returns USB camera 1. SET configures USB or IR, or queues an explicit MIPI route. |
| [`uvc_ctl`](icd1.2.md#cmd-01-11-payload) | `01/11` | Family, device, sensor, action, U32 LE request ID | U32 uptime ACK | Capture on USB, MIPI or IR. MIPI capture selects the route automatically. IR also supports initialization and I²C buffer switching. |
| [`uvc_stat`](icd1.2.md#cmd-01-12-payload) | `01/12` | Empty | 6 bytes | USB camera states, latest MIPI job, IR0 and IR1 status. |
| [`thm_cfg get\|heater\|ir ...`](icd1.2.md#cmd-01-13-payload) | `01/13` | 0 bytes (get) or 32 bytes (set) | 32-byte manual heater and IR limits | Bridged to EXP `thm_cfg`; [payload layout](icd1.2.md#cmd-01-13-payload). |
| [`thm_ctl heater\|ir ...`](icd1.2.md#cmd-01-14-payload) | `01/14` | 8 bytes | 4-byte uptime ACK | Manual heater/IR control; [layout](icd1.2.md#cmd-01-14-payload). |
| [`thm_stat [get]`](icd-v1p2-console-mapping.md#thm_stat-0115-native-v12) | `01/15` | 0 bytes | 8 bytes (6 channels + 2 IR profile states) | Thermal status; CRC at byte 13, total frame 15 bytes. |
| [`fld_cfg ...`](icd1.2.md#cmd-01-16-payload) | `01/16` | 0 bytes (get) or 32 bytes | 32 bytes | Fluidic valve, flow, route, profile and pump-detect configuration; [pump detection](icd1.2.md#cmd-01-16-payload). |
| [`fld_ctl valve\|pump ...`](icd1.2.md#cmd-01-17-payload) | `01/17` | 8 bytes | U32 uptime ACK (4 bytes) | Manual valve and pump control. |
| [`fld_stat [get]`](icd1.2.md#cmd-01-18-payload) | `01/18` | 0 bytes | 16 bytes | Valve and pump actuator status. |
| [`rba_cfg get / set`](icd1.2.md#cmd-01-19-payload) | `01/19` | 0 / 32 bytes | 32 bytes | Read both motors or update one field of one motor. |
| [`rba_ctl init\|move\|goto\|jog\|home\|stop\|disable ...`](icd1.2.md#cmd-01-1a-payload) | `01/1A` | 8 bytes | U32 uptime ACK (4 bytes) | Manual motor control. |
| [`rba_stat [get]`](icd1.2.md#cmd-01-1b-payload) | `01/1B` | 0 bytes | 16 bytes | Two motors and four optical limits. |
| [`exp_stat [get]`](icd1.2.md#cmd-02-00-payload) | `02/00` | 0 bytes | U8 status | PC state and flags plus Dosing run summary. |
| [`exp_cfg get\|valve\|flow\|route\|profile\|resume\|datalog\|defaults ...`](icd1.2.md#cmd-02-01-payload) | `02/01` | 0 bytes (get) or 32 bytes | 32 bytes | Dosing configuration and status (object 1), PC configuration/status (object 2); for PC, sub-operations 8 and 9 (pump detect/result) are rejected with data error `01`. |
| [`exp_ctl activate\|deactivate\|test\|replace\|circulation\|ground\|standby\|stop\|reset_error`](icd1.2.md#cmd-02-02-payload) | `02/02` | 8 bytes (object, instance, operation, selector, four zero bytes) | U32 uptime ACK (4 bytes) | Dosing step/sequence/stop (1) or PC operations (2). |
| [`thp_cfg heater\|ir get\|set ...`](icd1.2.md#cmd-02-03-payload) | `02/03` | 32 bytes | 32 bytes | Heater PID profile 0–3 or IR profile 0–1, via EXP `thp_wire_cfg`. |
| [`thp_en heater <0-3>\|ir <0-1> start\|stop\|status\|resume`](icd1.2.md#cmd-02-04-payload) | `02/04` | 1 byte selector (index, kind bit 2, action bits 3–4) | U8 status: phase, fault, configured, running | Via EXP `thp_wire_ctl`; EXP refusals return data error `01`. |
| [`dat_lst <mark>`](icd1.2.md#cmd-03-00-payload) | `03/00` | Exactly 1 byte: U8 Mark filter | U32 HK count, U32 SCI1 count, U32 SCI2 count (12 bytes) | Mark is required: `0xFF` = all files, `0x00` = unmarked, `0x01`–`0xFE` = matching mark. Missing or extra payload bytes are rejected. The image count includes collected EXP thermal frames in `images/exp`. A new list invalidates the current selection. |
| [`dat_sel <type> <index> <chunk_size>`](icd-v1p2-console-mapping.md#selection-metadata-0301) | `03/01` | U8 type, U32 index, U16 chunk size (7 bytes) | File metadata (41 bytes) | Type 0 housekeeping, 1 images, 2 LWL/PC logs; index 0–4294967295; chunk size 1–32768. |
| [`dat_get <chunk>`](icd1.2.md#cmd-03-02-payload) | `03/02` | U32 zero-based chunk index (4 bytes) | Raw file chunk (up to selected size) | Requires a current `dat_sel`. |
| [`dat_des`](icd1.2.md#cmd-03-03-payload) | `03/03` | 0 bytes | U32 uptime (4 bytes) | Releases selected file. |
| [`dat_del <type> <index>`](icd1.2.md#cmd-03-04-payload) | `03/04` | U8 type, U32 index (5 bytes) | Three U32 file counts (12 bytes) | Active day's CSV files cannot be deleted. |
| [`dat_mrk <mark>` / `dat_mrk <mark>`](icd1.2.md#cmd-03-05-payload) | `03/05` | U8 mark (1 byte) | U32 uptime (4 bytes) | Requires selection; 0–254 accepted, `0xFF` reserved. PDF name: `dat_mrk`. |
| `tm_get` | `04/00` | 0 bytes | ICD v1.2 payload telemetry (57 bytes) | Requires valid OBC housekeeping. |

The ordinary rows use the same dispatcher whether the request came from the console or RS-422. `debug_handoff` and `shell` also use that dispatcher, but return `0xFE` instead of echoing `0xFF` as the successful ACK byte.

EXP gateway replies start with status U8 (0 completed, 1 UART or command error, 2 timeout, 3 UART not configured, 4 output too large), followed by U16 text length and that many UTF-8 bytes. A completed UART exchange can still contain an EXP CLI refusal in the text; inspect the text before treating an actuator request as successful. Compact EXP status comes from the FSW worker's CAN RPARAM table 12 cache when CSP is enabled. EXP firmware and hardware versions come from RPARAM table 0 at startup, after MCU reboot, or after `exp_csp_refresh 0`; no periodic UART `version` request is sent. Periodic `tlm_json system`, `sensors`, and `power` polling for the GUI cache requires `DAL_EXP_UART_POLL=1`.

`sys_rtc_cfg` with no argument reads the Linux system clock. The set form sets that
clock and attempts to set `/dev/rtc2`. Its ACK confirms the system-clock
operation; it does **not** confirm the hardware RTC write. Verify the hardware
time separately with `hwclock --show --utc -f /dev/rtc2` after setting it. The
[ICD mapping](icd1.2.md#cmd-01-01-payload) gives the exact RS-422
get/set frames and field offsets.

### File types and storage folders on the OBC

The current OBC groups files by their **storage folder**, not by their filename
extension. The three counts returned by `dat_lst` are in this order; the same
numeric type is passed to `dat_sel` and `dat_del`:

| Type | Current name | Meaning | Legacy ICD label |
| ---: | --- | --- | --- |
| `0` | **Housekeeping** | Housekeeping files only | HK |
| `1` | **Images** | USB, MIPI, and EXP IR camera images, including raw thermal `.bin` frames | SCI1 |
| `2` | **Logs** | LWL firmware logs and PC experiment logs | SCI2 |

Default storage root on the OBC: **`/home/bee/data`**.

| Type | Folder on OBC | Contents / example filenames |
| ---: | --- | --- |
| `0` HK | `/home/bee/data/logs/hk/` | Housekeeping CSV: `HK0_YYYYMMDD.csv` (OBC), `HK1_YYYYMMDD.csv` (EXP) |
| `2` SCI2 | `/home/bee/data/logs/lwl/` | LWL firmware diagnostic logs; collected EXP objects: `LWL_1203143522.bin` |
| `2` SCI2 | `/home/bee/data/logs/pc/` | PC experiment logs; collected EXP objects: `PC_1203143522.bin` |
| `1` Images | `/home/bee/data/images/usb/` | USB camera images, e.g. `USB0_MMDDHHMMSS.jpg` |
| `1` Images | `/home/bee/data/images/mipi/` | MIPI camera `.raw` frames and converted `.png` images, e.g. `M00_1203143522.raw` |
| `1` Images | `/home/bee/data/images/exp/` | EXP IR camera frames, e.g. `IR1_1203143522.bin` |
| `0` HK | `self_test/` | Self-test report, e.g. `ST_1203143522.csv` |
| `1` Images | `self_test/` | Matching USB sample, e.g. `ST_1203143522U1.jpg` (channels 1–4) |

Timestamps are UTC MMDDHHMMSS. Self-test JPEGs share the report timestamp. MIPI uses the capture start time for both RAW and PNG. EXP uses the OBC's first collection time. Each EXP output directory keeps a hidden SQLite index (`.exp_objects.sqlite`, table `objects`) mapping boot ID, object ID, encoding and source to filename across retries and restarts. MIPI and EXP append A–Z if the base name is taken. Self-test tries the next actual second if the report or any matching sample exists. Existing short filenames remain downloadable.

These are the directories scanned by the file-transfer backend. A directory may
not exist until a producer creates its first file. An EXP thermal `.bin` belongs
to **Images (type 1)**, while an EXP LWL/PC `.bin` belongs to **SCI2 logs (type 2)**.
`dat_lst` returns counts, not a list of filenames; use `dat_sel` to inspect each
file's metadata. Indexes start at zero within each type and combine all folders
of that type, sorted by relative path.

`DAL_DATA_DIR` overrides the file-transfer root; replace `/home/bee/data` above
with that configured root. The EXP object collector can separately use
`DAL_EXP_DATA_DIR` (falling back to `DAL_DATA_DIR`, then `/home/bee/data`). Keep
these roots aligned if collected EXP files must be visible through `dat_lst`.

DALTUI reads the complete ASCII basename from the 20-byte filename field of the native `dat_sel` reply. New OBC filenames occupy at most 19 bytes including the extension. The file category and naming convention identify the source folder under the data root. Legacy names that fill the field cannot be recovered through this interface.

### File metadata returned by `dat_sel`

These offsets are within the **41-byte TM payload**:

| Payload offset | Field | Encoding |
| ---: | --- | --- |
| 0 | Data type | U8 |
| 1 | Data index | U32 |
| 5 | Chunk size | U32 |
| 9 | File basename | 20 bytes, NUL-padded when shorter; no terminator when exactly 20 bytes |
| 29 | File size | U32 |
| 33 | File CRC-32 | U32 ISO-HDLC |
| 37 | Chunk count | U32 |

The v1.2 data-transfer layouts and DALTUI workflow are documented [here](icd-v1p2-console-mapping.md#data-transfer-v12-type-0x03). Empty files have zero chunks.

After `dat_sel`, request chunks `0` through `chunk_count − 1` with `dat_get`, concatenate their raw TM payloads, verify the whole-file CRC-32, then call `dat_des`. Selection state is shared by RS-422 and the local console, so avoid interleaving two file transfers. If the file changes during transfer, reselect and retry.

### Telemetry layouts

`tm_get` returns the [ICD v1.2 57-byte payload](icd-v1p2-console-mapping.md#tm_get-0400-native-v12), with PDU/EXP/OBC temperatures, EXP NTC/BME/IMU/SLF readings and cached RBA/TA status. The TM totals 64 bytes; CRC16 starts at offset 62. Missing I16 fields use `0x8000`, U16 fields use `0xFFFF`. MLX full-frame average is currently unavailable because no verified average is published by the cache.

Read OBC temperatures with `sen_stat temperature`. The full housekeeping snapshot is available on the OBC at `/run/dal/dal_obc_fsw/obc_data.json`.

## Console utilities

`help` lists the available commands. `raw` submits a frame through the public dispatcher. [Command availability and retired operations](dal-extensions.md)
