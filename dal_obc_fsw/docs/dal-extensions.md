# ICD v1.2 command availability

DALTUI live mode, the flight console and the RS-422 dispatcher use the same native flight command addresses. The simulator can still demonstrate local UI workflows. The EXP firmware can still use its own internal driver commands. See the [PDF command table and implementation status](icd1.2.md#tmtc-summary).

## PDF commands awaiting implementation

Of the 42 named commands in PDF Table 8, 32 have FSW handlers. The ten entries below return `ERR 03` for requests with the lengths defined in the PDF. The seven functional entries and three reserved entries are listed separately so reserved addresses are not assigned to unrelated operations.

| TYPE/ADDR (hex) | Command | Missing function |
| --- | --- | --- |
| 01/20 | lev_calib | Read or set LEV calibration |
| 01/21 | lev_cfg | Read or set LEV configuration |
| 01/22 | lev_ctl | Control LEV |
| 01/23 | lev_stat | Read LEV status |
| 02/05 | mon_cfg | Read or set monitoring configuration |
| 02/06 | mon_en | Read or set monitoring enable |
| 04/01 | tm_cfg | Read or set payload telemetry configuration |
| 02/07 | rsv_op1 | Reserved operation 1 |
| 02/08 | rsv_op2 | Reserved operation 2 |
| 02/09 | rsv_op3 | Reserved operation 3 |

**Partial telemetry:** `04/00 tm_get` has a handler and returns 57 bytes. Its MLX full-frame average temperature field still reports unavailable. See the [communication checklist](icd-v1p2-communication-checklist.md#all-42-native-commands).

## Available through native commands

| DALTUI operation | Flight command | Data or constraint |
| --- | --- | --- |
| OBC, PDU and EXP connectivity | `sys_info` | Board presence and version |
| Board administration | [sys_rtc_cfg](icd1.2.md#cmd-01-01-payload) | DAL 8-byte TC for RTC, OBC reboot, EXP reset, PDU reset and PDU bootloader |
| OBC board and NTC temperatures | `sen_stat temperature` | Validity mask and centidegrees |
| EXP BME and IMU | `sen_cfg`, `sen_stat` | Empty configuration GET, selected sensor SET |
| Flow sensors | `sen_stat flow` | Flow and temperature of both channels, separate validity bits |
| Power and power telemetry | `pwr_en`, `pwr_adj_cfg`, `pwr_stat` | Switched rails, PDU setpoint and available measurements |
| UVC capture | `uvc_cfg`, `uvc_ctl`, `uvc_stat` | Four-camera aggregate job status at 01/12; collect saved images with data transfer |
| EXP IR cameras | `uvc_cfg ir`, `uvc_ctl ir`, `uvc_stat` | Configure either camera, initialize it, switch its I²C buffer, capture and follow its image through EXP and OBC storage |
| OBC MIPI | `uvc_cfg mipi`, `uvc_ctl mipi`, `uvc_stat` | Select board/sensor, apply route, capture RAW and PNG, follow job state. Use SCI1 file transfer to collect images |
| Thermal outputs | `thm_cfg`, `thm_ctl`, `thm_stat` | Heater limits and independent IR duty, max duty (0–100%), PWM and ON time (0–5000 ms). ON uses the EXP preset, OFF stops output, and status reports applied logical duty |
| Heater profiles | `thp_cfg`, `thp_en` | Set each profile and read individual runtime states. Empty configuration GET returns heater 0 |
| Point-based IR temperature control | `thp_cfg ir set`, `thp_en ir` | One-pixel profile per camera/LED pair, target, cutoff, PI gains and duty ceiling up to 25%. Set and confirm the profile before Start. Stop and compact phase/reason status are available independently |
| Fluidics, Dosing and PC experiment | `fld_cfg`, `fld_ctl`, `fld_stat`, `exp_cfg`, `exp_ctl`, `exp_stat` | Pump type, detect and ticket result, frequency, voltage, on/off, valve mask, Dosing settings and step execution, PC configuration and experiment state. Detection and initialization are distinct operations |
| Motors | `rba_cfg`, `rba_ctl`, `rba_stat` | Both motors' speed limit, drive duty and PWM frequency, drive commands and compact status. DALTUI retains its prerequisites for motion and initialization |
| Payload telemetry and files | `tm_get`, `dat_lst/sel/get/des/del/mrk` | Native payload telemetry and stored files. Reading an existing file does not trigger capture |

## Functions without an equivalent in the implemented public payloads

These operations lack a mapping through the current FSW console and RS-422 payloads. For example, the EXP local CLI already provides `camera_buffer_enable`, `camera_buffer_disable` and `camera_scan`. Manual IR LED settings, ON/OFF and output status are available through [01/13](icd1.2.md#cmd-01-13-payload), [01/14](icd1.2.md#cmd-01-14-payload) and [01/15](icd1.2.md#cmd-01-15-payload).

| Subsystem | Unavailable operation or data |
| --- | --- |
| OBC administration | Shell, serial console handoff, editing flight ports and restarting the service. Use system administration on the OBC |
| OBC MIPI | Full job ID, detailed progress, ISP configuration and output-path lookup by request ID |
| UVC | Targeted configuration GET for cameras 2–4, per-request result, full pathname and byte count in the status response |
| PDU | Clear latched fault, change heartbeat settings/timing |
| EXP maintenance | Execute an arbitrary UART/CSP command, inspect a raw CSP table, submit a generic job or query its result |
| IR cameras | Scan its branch or program its I²C address, standalone temperature monitor start, stop and interval, detailed temperatures and coordinates, standalone point sampling, image ticket and PSRAM-download progress. The PI controller has its own native start/stop |
| Burn wire | Per-wire settings, burn request/arm/fire/abort, current history and result. MOTOR rail power is available separately |
| Flow diagnostics | Enable/disable, initialize, force a fresh measurement, select medium, read product ID, flags, age, sequence and error counters |
| Motor and rail diagnostics | DRV identity scan, operating mode, limit mapping/polarity, rail owner and refusal details, ownership-confirmed emergency power-off. Controls that require this information cannot verify their prerequisites remotely |
| Fluidics, profiles and telemetry | Explicit pump initialization, complete paged PC/fluidic JSON, targeted heater/IR profile configuration GET, raw OBC housekeeping snapshot (including OBC BME gas), detailed heater diagnostics and IR camera feedback telemetry |

## Retired addresses

FSW rejects 01/07, 01/1C–1E, 01/30–32, 01/36–38, 02/0A–10, 02/12, 04/02 and FF/00–01. `help` displays console instructions locally and `raw` passes a frame through the same dispatcher.
