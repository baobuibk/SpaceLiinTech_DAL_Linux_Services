# ICD v1.2 and console command mapping

**Current live interface.** See [command availability and gaps](dal-extensions.md) for native replacements and unsupported operations. Historical extension references on this page are retired.


See [icd1.2](icd1.2.md) for the source tables and complete frame layouts. This mapping page describes the implementation separately from the PDF transcription.

This page documents the native sensor, power-status, thermal-status and data-transfer commands used by FSW and DALTUI. See [available functions](dal-extensions.md) for subsystem coverage.

Source: [BEE-DAL ICD v1.2](assets/icd/BEE-DAL_ICDr1p2_EE-TMTC.pdf). See the [communication checklist](icd-v1p2-communication-checklist.md) for verified coverage and remaining work.

## Current v1.2 payload alignment

The [native command register and payload definitions](icd-v1p2-payload-contracts.md) define the implemented lengths, addresses and DAL field assignments. Native `pwr_adj_cfg`, `pwr_en`, `uvc_cfg`, `uvc_ctl`, `uvc_stat`, `fld_ctl`, `rba_ctl`, `exp_ctl`, `thp_cfg` and `thp_en` now follow the detailed PDF TC/TM envelopes. `sys_info` supports the self-test byte; `sen_stat` implements selectors 0–4. Native control ACKs contain uptime, not queue IDs.

MIPI board 1–2 and sensor 0–3 use `uvc_ctl mipi <board> <sensor> capture <id>` (automatic routing), `uvc_cfg mipi <board> <sensor> route <id>` and `uvc_stat` on console and RS-422. [Wire payloads](icd1.2.md#cmd-01-11-payload).

Targeted configuration GET, further JSON pages and detailed MIPI job results are unavailable through the native interface. Rebuild/update both applications together. Ten commands still have no hardware handler and remain clearly marked unavailable in the register; this migration does not fabricate their success responses.

## RTC and board reset

Use `sys_rtc_cfg rtc get` or `sys_rtc_cfg rtc set <epoch>` to read or set UTC. The reset commands are `sys_rtc_cfg obc reboot`, `sys_rtc_cfg exp reset`, and `sys_rtc_cfg pdu reset`. Select `sys_rtc_cfg pdu bootloader` to enter the PDU bootloader. These forms use the DAL 8-byte TC extension. The original empty GET and four-byte SET remain available. [Object/action payload and ACK](icd1.2.md#cmd-01-01-payload)

## Native motor configuration

`dal_flight_console rba_cfg get` reads maximum speed, drive duty and PWM frequency for both EXP motors. SET takes a motor index, a field name and an integer value. Examples:

```sh
dal_flight_console rba_cfg set 0 max_speed_sps 500
dal_flight_console rba_cfg set 1 drive_pct 35
dal_flight_console rba_cfg set 1 pwm_freq_hz 200
```

See the [01/19 SET and TM layouts](icd1.2.md#cmd-01-19-payload). In DALTUI, **EXP → Motors → Motor settings** already applies these parameters with the three individual Set buttons through the EXP CLI gateway.

## Native sensor command register

These commands address the **EXP BME688 and LSM6DSOX IMU**. They do not configure the Linux OBC BME sensor. The ICD specifies opaque payload arrays; the field assignments below are the implemented DAL interpretation, not fields defined by the PDF itself.

| Console command | TYPE/ADDR | TC payload | TM payload |
| --- | --- | --- | --- |
| `sen_cfg get` | `01/05` | Empty | 8-byte effective configuration of both sensors |
| `sen_cfg set bme <temp_os> <press_os> <hum_os> <filter>` | `01/05` | 8 bytes, selector 1 | Same 8-byte configuration readback |
| `sen_cfg set imu accel <odr> <scale>` | `01/05` | 8 bytes, selector 2, operation 0 | Same readback |
| `sen_cfg set imu gyro <odr> <scale>` | `01/05` | 8 bytes, selector 2, operation 1 | Same readback |
| `sen_cfg set imu freefall <threshold> <duration>` | `01/05` | 8 bytes, selector 2, operation 2 | Same readback |
| `sen_cfg set imu wakeup <threshold> <duration>` | `01/05` | 8 bytes, selector 2, operation 3 | Same readback |
| `sen_stat all` | `01/06` | One byte: `00` | 58 bytes, four status groups |
| `sen_stat temperature` | `01/06` | One byte: `01` | 24 bytes, temperature report |
| `sen_stat bme` | `01/06` | One byte: `02` | 8 bytes, BME report |
| `sen_stat imu` | `01/06` | One byte: `03` | 16 bytes, IMU report |
| `sen_stat flow` | `01/06` | One byte: `04` | 10 bytes, flow report |

Examples on the OBC:

```sh
dal_flight_console sen_cfg get
dal_flight_console sen_cfg set bme 2x 4x 1x 3
dal_flight_console sen_cfg set imu accel 208Hz 8g
dal_flight_console sen_cfg set imu gyro 104Hz 2000dps
dal_flight_console sen_cfg set imu freefall 3 20
dal_flight_console sen_cfg set imu wakeup 20 2
dal_flight_console sen_stat bme
dal_flight_console sen_stat imu
```

SET changes **one sensor only**, and an IMU SET changes one parameter pair. There is no `both` selector or combined mask. GET always returns both sensors in fixed positions, so it needs no selector. `sen_cfg get bme` and `sen_cfg get imu` are rejected.

### Values and codes

| Field | Console values | Wire code |
| --- | --- | --- |
| BME oversampling | `1x`, `2x`, `4x`, `8x`, `16x` | 1–5; code 0 / `skip` unsupported by current MCU |
| BME filter | `off`, `1`, `3`, `7`, `15`, `31`, `63`, `127` | 0–7 |
| IMU ODR | `off`, `12.5Hz`, `26Hz`, `52Hz`, `104Hz`, `208Hz`, `416Hz`, `833Hz` | 0–7 |
| Accel scale | `2g`, `16g`, `4g`, `8g` | 0–3 |
| Gyro scale | `125dps`, `250dps`, `500dps`, `1000dps`, `2000dps` | 0–4 |
| Free-fall threshold / duration | Integer / integer | 0–7 / 0–63 |
| Wake-up threshold / duration | Integer / integer | 0–63 / 0–3 |

Free-fall and wake-up durations are register units, not milliseconds. EXP must be initialized/enabled as required by its sensor service. The polling-only IMU firmware does not enable hardware interrupt event capture. BME gas heating remains disabled. Its stored-only heater temperature/duration are not included in this compact TM; SET preserves their current readback values. The native bridge converts oversampling/filter enum codes into the physical coefficients expected by the MCU CLI.

## sen_cfg (`01/05`) frames

All multibyte fields use little-endian order. Offsets in frame tables start at START. CRC-16 uses the existing FSW payload-only scope: polynomial `0x1021`, initial `0xFFFF`, no reflection or final XOR. This preserves the existing envelope and the v1.2 lengths.

### TC GET: no payload, seven bytes total

| Field | Type | Size | Frame offset | Value |
| --- | --- | ---: | ---: | --- |
| START | U8 | 1 | 0 | `A5` |
| TYPE | U8 | 1 | 1 | `01` |
| ADDR | U8 | 1 | 2 | `05` |
| LENGTH | U16 LE | 2 | 3 | 0 |
| CRC-16 | U16 LE | 2 | 5 | `FFFF` |

```text
A5 01 05 00 00 FF FF
```

### TC SET: eight-byte payload, 15 bytes total

| Field | Type | Size | Frame offset | Value |
| --- | --- | ---: | ---: | --- |
| START | U8 | 1 | 0 | `A5` |
| TYPE | U8 | 1 | 1 | `01` |
| ADDR | U8 | 1 | 2 | `05` |
| LENGTH | U16 LE | 2 | 3 | 8 |
| Configuration request | U8[8] | 8 | 5 | Layout below |
| CRC-16 | U16 LE | 2 | 13 | CRC of all eight request bytes |

| Payload byte | BME (`sensor_type=1`) | IMU (`sensor_type=2`) |
| ---: | --- | --- |
| 0 | 1 | 2 |
| 1 | 0 | Operation: 0 accel, 1 gyro, 2 free-fall, 3 wake-up |
| 2 | Temperature oversampling code | ODR code or threshold |
| 3 | Pressure oversampling code | Scale code or duration |
| 4 | Humidity oversampling code | 0 |
| 5 | Filter code | 0 |
| 6–7 | 0 | 0 |

Reserved bytes must be zero. Missing/extra payload bytes, a combined selector, unknown operation, or out-of-range codes return invalid-TC error `FF/00` before submitting an EXP request.

### TM: eight-byte effective configuration, 15 bytes total

| Field | Type | Size | Frame offset | Value |
| --- | --- | ---: | ---: | --- |
| START | U8 | 1 | 0 | `A5` |
| ACK/ERR | U8 | 1 | 1 | `01` |
| ADDR/ERRCODE | U8 | 1 | 2 | `05` |
| LENGTH | U16 LE | 2 | 3 | 8 |
| Effective configuration | U8[8] | 8 | 5 | Packed fields below |
| CRC-16 | U16 LE | 2 | 13 | CRC of all eight response bytes |

Bits are numbered 0 (least significant) to 7. Payload offsets are relative to frame byte 5.

| Payload byte | Bit assignment |
| ---: | --- |
| 0 | bits 0–2 BME temperature oversampling; 3–5 pressure oversampling; 6 BME config valid; 7 reserved |
| 1 | bits 0–2 BME humidity oversampling; 3–5 filter; 6–7 reserved |
| 2 | bits 0–2 accel ODR; 3–4 accel scale; 5–7 gyro ODR |
| 3 | bits 0–2 gyro scale; 3–7 reserved (IMU remains polling-only, mode/event zero) |
| 4 | bits 0–5 free-fall duration; 6–7 wake-up duration |
| 5 | bits 0–5 wake-up threshold; 6–7 reserved |
| 6 | bits 0–2 free-fall threshold; 3–4 reserved; 5 IMU config valid; 6–7 reserved |
| 7 | Reserved, zero |

GET reads `bme688_cfg_get` and `lsm6d_conf_get` through the existing EXP UART service. BME is valid only for `source=SENSOR_READBACK`; compiled defaults are not reported as applied. IMU uses the effective settings, `config_valid`, and the read-back wake/free-fall registers. If a sensor is unavailable, its fields are zero and its valid bit is clear; ignore those fields. GET can succeed with one or both valid bits clear. The two sensor reads are sequential, not an atomic hardware snapshot.

The earlier proposed free-fall/wake-up `configured` flags are **not transmitted**: the existing MCU CLI does not expose those software flags. Bits 3–4 of byte 6 are reserved rather than inferred. Desired settings, generation counters, register dumps, and detailed errors remain in the existing diagnostic commands.

SET submits one MCU request and polls its result, up to 20 attempts separated by 100 ms, stopping before starting another poll after three seconds. Each sensor UART transaction has a two-second response timeout (time waiting for shared UART ownership is additional). It returns a successful config TM only after `DONE`, valid readback, and a match of the requested fields. Rejection, failed/unfinished application, or a readback mismatch returns data error `FF/01`. A timeout does not cancel a queued MCU operation; read configuration again before retrying. An unrelated sensor can be unavailable without invalidating successful application to the selected sensor.

This response is **configuration data, not the generic uptime ACK package**. No EXP firmware change is required for this implementation; it consumes the existing CLI formats. Incompatible CLI output clears validity or fails SET verification instead of fabricating configuration.

## sen_stat (`01/06`) frames

All five report selectors are implemented. The [status payload layout](icd1.2.md#cmd-01-06-payload) lists the channels and units for each group.

| TC field | Type | Size | Frame offset | Value |
| --- | --- | ---: | ---: | --- |
| START | U8 | 1 | 0 | `A5` |
| TYPE | U8 | 1 | 1 | `01` |
| ADDR | U8 | 1 | 2 | `06` |
| LENGTH | U16 LE | 2 | 3 | 1 |
| Sensor report | U8 | 1 | 5 | 0 all, 1 temperature, 2 BME, 3 IMU, 4 flow |
| CRC-16 | U16 LE | 2 | 6 | CRC of selector |

TM has START `A5`, ACK `01`, ADDR `06`, LENGTH N, payload at frame byte 5, and CRC at `5+N`. BME uses N=8 (total 15 bytes); IMU uses N=16 (total 23 bytes). Both are below the ICD 200-byte cap. All payload fields are I16 LE, including the nonnegative validity mask.

| Payload offset | BME | IMU |
| ---: | --- | --- |
| 0 | Validity mask: bits 0–2 | Validity mask: bits 0–6 |
| 2 | Temperature, 0.01 °C | Temperature, 0.01 °C |
| 4 | Pressure, 10 Pa | Acceleration X, mg |
| 6 | Humidity, 0.01 %RH | Acceleration Y, mg |
| 8 | — | Acceleration Z, mg |
| 10 | — | Angular velocity X, °/s |
| 12 | — | Angular velocity Y, °/s |
| 14 | — | Angular velocity Z, °/s |

Validity bit i describes value i in order. Invalid/unavailable fields are `INT16_MIN` (-32768) with their bit clear; zero alone must not be interpreted as a valid measurement. BME and IMU samples come from the existing EXP housekeeping snapshot, not a new acquisition triggered by this command. Only valid samples within the existing freshness policy are marked valid. Values outside the representable range are invalidated; pressure and gyro conversion truncate toward zero. BME gas resistance is not part of this native report.

## pwr_stat (`01/04`) — native v1.2

Console: `pwr_stat all`, `pwr_stat monitor`, `pwr_stat enable`, or `pwr_stat error`. The selector applies to the complete OBC/EXP/PDU power report; it does not select a board. The old `pwr_stat <board> get [mask]` syntax and three-byte wire request are rejected. DALTUI and the Python PC client now use the native selector.

### TC: one-byte payload, eight-byte frame

| Field | Type | Size | Frame offset | Value |
| --- | --- | ---: | ---: | --- |
| START | U8 | 1 | 0 | `A5` |
| TYPE | U8 | 1 | 1 | `01` |
| ADDR | U8 | 1 | 2 | `04` |
| LENGTH | U16 LE | 2 | 3 | 1 |
| Power report type | U8 | 1 | 5 | 0 all, 1 monitor, 2 enable, 3 error |
| CRC-16 | U16 LE | 2 | 6 | CRC over the one selector byte |

Other lengths (including the old two/three-byte forms) and selectors above 3 return `FF/00`.

### TM: bounded aggregate report

The PDF leaves the U16 status-array contents undefined. The following word-aligned layout is the DAL implementation of that array; it is not additional field detail supplied by the PDF.

| Field | Type | Size | Frame offset | Value |
| --- | --- | ---: | ---: | --- |
| START | U8 | 1 | 0 | `A5` |
| ACK/ERR | U8 | 1 | 1 | `01` |
| ADDR/ERRCODE | U8 | 1 | 2 | `04` |
| LENGTH | U16 LE | 2 | 3 | N, at most 200 |
| Report payload | U16 words | N | 5 | Header, source records and PDU status trailer below |
| CRC-16 | U16 LE | 2 | 5+N | CRC over N payload bytes |

| Payload offset | Type | Meaning |
| ---: | --- | --- |
| 0 | U16 LE | `0x0200 \| report`: version 2 in high byte, report selector in low byte |
| 2 | U16 LE | Number of source records K |
| 4 | U16 LE | Availability-error summary; see below |
| 6 + 6×i | U16 LE | Source descriptor |
| 8 + 6×i | U16 LE | Voltage in mV; zero if invalid |
| 10 + 6×i | U16 LE bits interpreted as I16 | Current in mA; zero if invalid |

`N = 22 + 6×K` (6-byte header, K source records, 16-byte PDU status trailer). Source descriptor bits: 0–3 source index, 4–6 board (3 OBC, 4 EXP, 5 PDU), 7–11 validity/state flags, 12–15 reserved zero. Flags after shifting right seven bits:

| Flag | Meaning |
| --- | --- |
| `01` | Control state known |
| `02` | Control ON (meaningful only with `01`) |
| `04` | Voltage valid |
| `08` | Current valid |
| `10` | Fresh source data |

Voltages outside U16 range and currents outside I16 range have their validity bit cleared, rather than overflowing. Negative current is preserved. A zero reading without its valid bit is unavailable, not a measured zero. The compact report has no per-source age or epoch field; freshness follows the existing source-cache policy.

| Board | Source indices |
| --- | --- |
| OBC (3) | 0–7: 5V_SAMA7, 5V_FPGA, 3V3, 5V_AI, PMIC_3V3, PMIC_DDR_1V35, PMIC_CORE_1V15, PMIC_CPU_1V15; 8–15: AI power, FPGA power, USB1–4 power, MIPI1–2 power |
| EXP (4) | 0–3: 12V_MOTOR, 12V_EXP, 5V_EXP, 5V_SLN_HD; 4–6: EXP12V, SLN_HD, MOTOR enables |
| PDU (5) | 0 VOUT, 1 TRANS, 2 INPUT_12V, 3 INPUT_5V; only VOUT/TRANS have current and enable state |

| Selector | Records | TM payload length |
| --- | --- | --- |
| 0 all | All 27 sources | 184 bytes |
| 1 monitor | 16 voltage-monitor sources | 118 bytes |
| 2 enable | 13 controllable sources | 100 bytes |
| 3 error | Sources missing an expected voltage/current/control readback | 22–184 bytes |

The service enforces the 200-byte cap before sending. Records are ordered by board, then source index. EXP PAC1934 voltage/current validity comes from RPARAM table 2 sensor group 7: valid-mask bit 7, status 2, and combined snapshot/sample age no greater than 30000 ms. Groups 8 and 9 are flow sensors; their failures do not invalidate PAC1934 readings. DALTUI polls `all` once per round and distributes records to all three boards; after a control action it can request another aggregate read.

### Error-report limitation

The error summary applies to all sources, independent of which records were selected: bit 0 expected voltage unavailable, bit 1 expected current unavailable, bit 2 control state unknown. Bit 15 is always set to mean **hardware fault-latch information is unavailable in this API**; all other bits are reserved zero.

Thus `pwr_stat error` reports readback availability errors. An empty record list does **not** prove that hardware fault latches are clear. The existing source API does not expose those latches; this limitation is explicit instead of inventing a healthy status. No missing current is reported for voltage-only PDU inputs, and no missing voltage is reported for enable-only switches.

### PDU status trailer: binary telemetry on both console and RS-422

Validation: `make check`, 102 DALTUI unit tests, three dedicated power-aware PDU simulation cases and the native power/thermal framing cases pass. The full simulation suite remains non-green due to existing/legacy expectations; the changed VOUT-validity flag assertion was updated and passes in a focused rerun. Physical OBC/PDU and Windows adapter acceptance still needs verification on hardware.

At payload offset **T = 6 + 6×K**, every report contains the following 16 bytes. K counts source records only. Report `all` has N = 184 bytes, total frame 191 bytes, CRC16 at frame offset 189. The TC remains `A5 01 04 01 00 00 F0 E1`; the TM starts `A5 01 04 B8 00`. No legacy payload decoding is retained.

| Trailer offset | Type | Field |
| ---: | --- | --- |
| 0 | U16 LE | Validity mask |
| 2 | U16 LE | PDU status flags, copied from Modbus input register 20 |
| 4 | U8 | Mode: 0 NORMAL, 1 MANUAL, 2 WARNING, 3 ERROR |
| 5 | U8 | TPS state: 0 UNKNOWN, 1 UNPOWERED, 2 STARTING, 3 READY, 4 COMM_ERROR |
| 6 | I16 LE | Board temperature, 0.1°C; use only when valid |
| 8 | U32 LE | PDU sample age in ms; `FFFFFFFF` when unavailable |
| 12 | U16 LE | VOUT setpoint in mV; use only when valid |
| 14 | U16 LE | Reserved, zero |

Validity bits: bit 0 status flags; bit 1 mode; bit 2 temperature; bit 3 TRANS state (source record 1); bit 4 VOUT enable (source record 0); bit 5 setpoint; bit 6 input-register rail block. Rail measurements also have their individual source-record voltage/current validity bits. A successful read of the rail block does not make a `FFFF` sentinel a valid measurement.

PDU status flag bits: 0 heartbeat LED output; 1 TRANS output; 2 TRANS eFuse fault; 3 MCU eFuse fault; 4 TRANS fault latch; 5 MCU fault latch; 6 setpoint mismatch. DALTUI copies these bits rather than synthesizing a fault word from initial values.

FSW reads FC04 offset 19 count 12 and FC02 offset 10 count 1 independently. TRANS feedback takes precedence when available. A confirmed TRANS OFF skips TPS coil reads, sets UNPOWERED, and invalidates VOUT enable/setpoint without dropping temperature, mode or valid PAC readings. UNPOWERED is a normal state; an unknown VOUT enable in this state is not included as an expected-control failure in report `error`.

With TRANS ON, FSW reads VOUT using FC01 offset 0 count 1. Read success sets READY; failure during the first 2000 ms after observing TRANS ON sets STARTING, and later failure sets COMM_ERROR. An unknown TRANS state sets UNKNOWN and does not trigger a TPS read. The polling interval is approximately five seconds plus transaction time; STARTING may therefore be observed for one polling cycle. Neither a status read nor this state machine turns on any output.

Each partial snapshot carries its own validity. If neither input telemetry nor TRANS feedback is available, the trailer has a zero mask, UNKNOWN and age `FFFFFFFF`. Individual Modbus failures log function code, offset/count and a validated exception code where available. FSW uses one PDU cache copy for both source records and the trailer.

DALTUI receives temperature, mode, TPS state and sample age through `pwr_stat` in physical COM/UART mode as well as console mode. Invalid measurements show N/A rather than zero. PDU ONLINE is based on its status validity, independently of identity/version availability. Live boot/event fields remain N/A because this trailer does not provide them.

`pwr_adj_cfg` (`01/02`) keeps its existing 8-byte payload. Flags bit 5 (`0x20`) now identifies a valid VOUT-enable readback. Without it the enable state is unknown; flags bit 1 is not treated as confirmed OFF. The setpoint-valid bit is clear while TPS is not READY.

## Manual IR control (`01/14`)

Heater indices are 1–4 and IR LED indices are 1–2 in these console and RS-422 commands. **Set config** sends all four IR fields in one A2 transaction. On both links, Set Duty Max, Set Duty, Set PWM and Set On time use `thm_cfg ir <channel> set <max_duty|duty|pwm_hz|on_ms> <value>`. ON and OFF use `thm_ctl ir <channel> on|off`. Read status uses `thm_cfg get` for the applied configuration and `thm_stat` for live output. The EXP times the exposure independently of the client. Logical duty zero while enabled is the lowest drive setting. Use OFF to disable PWM. [Wire layout](icd1.2.md#cmd-01-13-payload).

## thm_stat (`01/15`) — native v1.2

Console remains `thm_stat` (or `thm_stat get`). TC remains empty:

```text
A5 01 15 00 00 FF FF
```

| TM field | Type | Size | Frame offset | Value |
| --- | --- | ---: | ---: | --- |
| START | U8 | 1 | 0 | `A5` |
| ACK/ERR | U8 | 1 | 1 | `01` |
| ADDR/ERRCODE | U8 | 1 | 2 | `15` |
| LENGTH | U16 LE | 2 | 3 | 8 |
| Thermal status | Four U16 LE words | 8 | 5 | Layout below |
| CRC-16 | U16 LE | 2 | 13 | CRC over all eight status bytes |

Total frame length is **15 bytes**. The PDF does not define the inner status fields. DAL retains the existing six packed channel bytes in the first three words; the fourth word is explicitly reserved zero:

| Payload byte | Meaning |
| ---: | --- |
| 0–3 | Heater 1–4 |
| 4–5 | IR LED 1–2 |
| 6–7 | IR temperature profile states ([bit layout](icd1.2.md#cmd-01-15-payload)) |

Each channel byte uses bit 7 for running and bits 0–6 for duty percent (0–100). An enabled IR LED can report logical duty 0. Heater running with zero duty and all duty values above 100 are rejected. FSW converts both the six-byte CSP source and the six-byte `THM_STAT6` UART fallback into this eight-byte external TM. Build 475 includes IR preset control and reports the enabled state independently of logical duty.

DALTUI requires exactly eight bytes and zero reserved bytes. A legacy six-byte response is rejected instead of decoded using the new contract. Update FSW and DALTUI together.

## tm_get (`04/00`) — native v1.2

`dal_flight_console tm_get` sends an empty TC: `A5 04 00 00 00 FF FF`. Nonempty requests return invalid-TC. The successful TM is `A5 04 00 39 00 P[57] CRC_LO CRC_HI`: **57 payload bytes, 64 total bytes, CRC16 at frame offset 62**. The field sequence and widths follow the [source ICD table](icd1.2.md#cmd-04-00-tm). No schema, validity header or extra payload fields are added.

| Payload offset | Type | Meaning / implemented units |
| ---: | --- | --- |
| 0 | U32 LE | Current OBC Linux epoch, seconds |
| 4 | I8 | System status: 0 complete, 1 partial telemetry |
| 5 | U32 LE | OBC boot count |
| 9 | I16[3] LE | Board temperatures, **PDU / EXP / OBC**, 0.01°C |
| 15 | I16[4] LE | **EXP** NTC0–3, 0.01°C |
| 23 | I16 LE | MLX full-frame average temperature, 0.01°C |
| 25 | I16 LE | **EXP** BME688 temperature, 0.01°C |
| 27 | U16 LE | EXP BME pressure, **10 Pa** |
| 29 | U16 LE | EXP BME relative humidity, **0.01%RH** |
| 31 | I16[7] LE | EXP IMU: temperature (0.01°C), ax/ay/az (mg), gx/gy/gz (°/s) |
| 45 | I16[2] LE | SLF1: temperature (0.01°C), flow (µL/min) |
| 49 | I16[2] LE | SLF2: temperature (0.01°C), flow (µL/min) |
| 53 | U16 LE | RBA status: motor 0 state in low byte, motor 1 state in high byte, from cached `rba_stat` bytes 4/5 |
| 55 | U16 LE | TA status: bits 0–3 heater 0–3 running; bits 4–5 IR 0–1 running; bits 6–15 zero |

The PDF does not specify these units, sentinels or status bit assignments. They are the DAL implementation mapping, documented here separately from the source tables. Motor state codes follow `rba_stat`; driver faults and full motor positions remain available through that command.

Invalid, missing, expired or out-of-range I16 measurements are `0x8000` (**−32768**); invalid U16 fields are `0xFFFF`. These codes are reserved and must be shown as unavailable. Signed negative temperatures, accelerations and flows are preserved. Pressure, gyro and flow narrowing truncate toward zero; values that still do not fit are invalidated rather than wrapped. No invalid field is silently presented as zero.

Validation: the dedicated C encoder test checks offsets, scaling, negative values, bounds and sentinels; three RS-422 telemetry cases check framing and cached EXP data; twelve framing cases pass.

The command reads existing caches through the same per-sensor validity/age checks as `sen_stat`; it performs no EXP UART transaction, sensor acquisition or camera capture. BME, IMU, flow and NTC measurements are from EXP, not the OBC BME. PDU temperature remains available with TRANS OFF when the PDU status read is valid. RBA and TA status use fresh CSP table-12 groups.

**MLX average limitation:** the current FSW cache does not publish a verified full-frame thermal-camera average. This field therefore returns `0x8000`; a camera maximum/point temperature is never substituted. System status is consequently partial (`1`) in the current build. Adding an actual cached full-frame average is separate acquisition work. Missing EXP/PDU fields do not prevent delivery of valid OBC data, but a missing OBC housekeeping snapshot still returns DATA error because its boot count is unavailable.

The console displays all 24 16-bit fields and labels sentinel values `unavailable`; the Python PC client uses the same 57-byte format. `tm_obc_get` (`04/02`) remains the separate 64-byte OBC housekeeping payload. DALTUI currently polls `tm_obc_get`, sensor/status commands and `pwr_stat`; it does not poll `tm_get`, so no DALTUI binary change is needed for this migration.


## Data Transfer v1.2 (TYPE = 0x03)

Implemented against table 3 and the detailed frames on printed pages 30–33 of [ICD v1.2](assets/icd/BEE-DAL_ICDr1p2_EE-TMTC.pdf). All multibyte values are little-endian. Both the console client and DALTUI physical RS-422 path use these layouts.

A TC is `A5 03 ADDR LENGTH_U16 PAYLOAD CRC16_U16`. A successful TM is `A5 03 ADDR LENGTH_U16 PAYLOAD CRC16_U16`. CRC-16/CCSDS covers the payload only; an empty payload has CRC `FFFF`. An error is `A5 FF ERRCODE 00 00 FF FF` (invalid TC `00`, data/operation failure `01`). No new fields are added to the ICD.

| Console / command | ADDR | Exact TC payload | Successful TM payload | TC / TM CRC offset |
| --- | --- | --- | --- | --- |
| `dat_lst <mark_filter>` | `00` | U8 filter (1 byte) | U32 HK count, U32 SCI1 count, U32 SCI2 count (12 bytes) | 6 / 17 |
| `dat_sel <type> <index> <chunk_size>` | `01` | U8 type, **U32 index**, U16 chunk size (**7 bytes**) | 41-byte metadata below | 12 / 46 |
| `dat_get <chunk_index>` | `02` | U32 chunk index (4 bytes) | N raw file bytes, up to selected chunk size | 9 / `5+N` |
| `dat_des` | `03` | Empty (0 bytes) | TM ACK package: U32 uptime in seconds (4 bytes) | 5 / 9 |
| `dat_del <type> <index>` | `04` | U8 type, U32 index (5 bytes) | U32 HK count, U32 SCI1 count, U32 SCI2 count (12 bytes) | 10 / 17 |
| `dat_mrk <mark>` | `05` | U8 mark (1 byte) | TM ACK package: U32 uptime in seconds (4 bytes) | 6 / 9 |

The generic ACK for `dat_des`/`dat_mrk` is `A5 03 ADDR 04 00 [uptime LE, 4 bytes] [CRC16 LE]`, 11 bytes total. Counts and metadata are command-specific TM replies, not generic ACK packages. Short and overlong TCs are rejected, including old five-byte `dat_sel` requests.

The operational category mapping is **0 = housekeeping only, 1 = images, 2 = LWL and PC logs**. Numeric IDs and frame layouts are unchanged. Console type aliases: `hk`/`housekeeping` → 0, `images`/`sci1` → 1, `logs`/`sci2` → 2 (`data` remains a legacy alias for 2). The `logs` alias now means SCI2; re-list after upgrading. Files remain in their original folders; `data/lev` and `data/other` are no longer scanned. The current storage layout is listed in the [ICD v1.2 reference](icd1.2.md#current-data-storage).

### Selection metadata (03/01)

| Field | Type | Payload offset | Frame offset |
| --- | --- | --- | --- |
| Data type | U8 | 0 | 5 |
| Data index | U32 | 1 | 6 |
| Selected chunk size | U32 | 5 | 10 |
| File basename | STR(20) | 9 | 14 |
| File size | U32 | 29 | 34 |
| File CRC32, ISO-HDLC | U32 | 33 | 38 |
| Chunk count | U32 | 37 | 42 |

Index is zero-based U32 (`0..4294967295`); the backend still limits each category to 65536 listed entries, so an in-range wire value can fail lookup. Chunk size is `1..32768`. Chunk count is `ceil(size/chunk_size)` without U32 addition overflow. **An empty file has zero chunks and CRC32 zero; do not send `dat_get` for it.** Filename metadata can be truncated to 20 bytes; it is not an OBC filesystem path.

`dat_lst` requires an explicit filter: `255` all, `0` unmarked, `1..254` exact mark. Mark values `0..254` are supported; `255` remains reserved by the DAL implementation for the all-files filter. Listing returns counts, not filenames. Select an index to inspect its metadata. Re-listing or deleting invalidates the selection and can change indices. Failed malformed select frames do not clear a valid selection.

The OBC reads existing files under `DAL_DATA_DIR` (default `/home/bee/data`):

| Type | Name | OBC folders |
| --- | --- | --- |
| 0 | HK / housekeeping | `logs/hk/` |
| 1 | SCI1 / images | `images/exp/`, `images/usb/`, `images/mipi/` |
| 2 | SCI2 / LWL and PC logs | `logs/lwl/`, `logs/pc/` |

See [file names and storage folders](flight-command-register.md#file-types-and-storage-folders-on-the-obc) for naming conventions. TYPE 03 transfers stored files; it does not capture a camera image or collect an EXP object into the OBC. EXP collection must finish before that image appears in the OBC listing. Active daily HK CSV files cannot be deleted. If file size changes between listing and selection, selection fails: re-list and select again. CRC32 detects content changes during download; retry using a stable file.

### OBC → Data transfer in DALTUI

The status panel shows listed filter/counts, selected type/index/name, size, chunk size/count, expected CRC32, bytes/chunks received, local CRC verification and destination path. Editable fields are drafts; edits do not transmit commands or alter selected metadata.

1. Set **Mark filter**, then **List files**.
2. Set **Data type**, **File index**, and **Chunk size**, then **Select file**. Check the actual metadata in Status.
3. Use **Download file** to read all remaining chunks, or **Read next chunk** to advance one chunk at a time. **Pause download** stops after any pending chunk; Download resumes that in-memory transfer.
4. Wait for **DONE: saved, CRC32 verified**. Optionally set **Mark value** and run **Mark selected**.
5. Run **Deselect file** to release the selection.
6. To delete an OBC file, select it again, check Status, then run **Delete selected file** and confirm `Y`. Deletion is optional and is never triggered automatically by download or marking.

Downloads are streamed to the filesystem of the **machine running DALTUI** (Pi when running on Pi). The default destination is `./downloads`, overridable with `DAL_TUI_DOWNLOAD_DIR`. A unique local filename includes type/index and the sanitized metadata name. Incomplete or failed downloads remain `.part`; successful files are published only after exact size, CRC32 and file-sync checks, without overwriting an existing file. Empty files are saved and verified without a `dat_get`. After a transfer error or reconnect, list/select again; there is no cross-session partial-file resume.

Use only one file-transfer client at a time: the ICD has no session identifier, and FSW selection is shared by console and RS-422. DALTUI serializes its own transfer actions but cannot isolate another client's `dat_lst`/`dat_sel`. Simulation shows the controls but performs no file transfer. This change needs updated OBC FSW and DALTUI/PC client together; it does not require EXP firmware changes.


## DALTUI operation

Open **EXP → Sensors**:

1. Select **Read both configs** to display the effective BME and IMU settings.
2. Edit the BME or IMU draft fields. Editing sends no TC and does not change the status panels.
3. Run **Set bme config**, **Set accel config**, **Set gyro config**, **Set freefall config**, or **Set wakeup config**. Only that sensor/parameter group is submitted.
4. Inspect the configuration status and command log. Draft values remain independent of readback; GET does not overwrite edits.
5. Use **Read BME status** or **Read IMU status** for measurements. Unavailable channels display `unavailable`.

Console-socket and physical RS-422 modes use the same native request layouts. Simulation performs no hardware I/O. The Sensors page follows IR Camera in the subtab sequence; advancing past Sensors returns to Overview.

## Native commands and DAL extensions

- Address `01/07` is retired and returns `FF/03`. An IMU SET payload sent to `01/06` returns `FF/00`.
- Native `pwr_stat` and `thm_stat` lengths are migrated as specified above. TYPE `03` data transfer and `tm_get` are also migrated.

## Validation and delivery

See the [dated communication audit](icd-v1p2-communication-checklist.md#validation-results) for test evidence, incomplete commands and hardware checks. A successful frame exchange does not establish physical completion. Update matching FSW and DALTUI together.

## Burn wire command mapping

Remote burn wire control is unavailable in the public command set. See [command availability and gaps](dal-extensions.md) for native replacements and unsupported operations.
