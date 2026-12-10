# ICD v1.2 command availability

DALTUI live mode, the flight console and the RS-422 dispatcher use the same native flight command addresses. The simulator can still demonstrate local UI workflows. The EXP firmware can still use its own internal driver commands. See the [PDF command table and implementation status](icd1.2.md#tmtc-summary).

## PDF commands awaiting implementation

The LEV commands are implemented in the [LEV service](LEV_ICD.md). The entries below still await implementation.

| TYPE/ADDR (hex) | Command | Missing function |
| --- | --- | --- |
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
| Heater profiles | 02/03, 02/04 | Unimplemented |
| Point-based IR temperature control | `thm_cfg`, `thm_ctl`, `thm_stat` | IR profile configuration, control and status |
| Fluidics, Delivery and Collect | `fld_cfg`, `fld_ctl`, `fld_stat`, `exp_cfg`, `exp_ctl`, `exp_stat` | Pump type, detect and ticket result, frequency, voltage, on/off, valve readback, Delivery settings and step execution, Collect configuration, start, stop and status. Detection and initialization are distinct operations |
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
| Fluidics, profiles and telemetry | Explicit pump initialization, targeted heater/IR profile configuration GET, raw OBC housekeeping snapshot (including OBC BME gas), detailed heater diagnostics and IR camera feedback telemetry |

## Retired addresses

FSW rejects 01/07, 01/1C–1E, 01/30–32, 01/36–38, 02/0A–10, 02/12, 04/02 and FF/00–01. `help` displays console instructions locally and `raw` passes a frame through the same dispatcher.

### EXP Collect via fluidic commands (01/16–18)

Collect uses the ICD v1.2 RS-422 envelope, addresses and TC/TM lengths.
Collect field values are a DAL extension. The existing fluidic and Delivery
payloads are unchanged. FSW forwards Collect to EXP's RGOSH state machine,
which owns the actuators and the Delivery/Collect interlock.

| Command | TC payload | TM payload |
| --- | --- | --- |
| `fld_ctl` 01/17 | 8 B: `09 01 op token[4] 00`. Op 1 starts, op 2 stops. | 4 B uptime ACK. The command was queued, not necessarily executed. |
| `fld_cfg` 01/16 | 32 B: `09 01 00 token[4] 00` + 24 zero bytes. Queues a fresh phase read. | 32 zero bytes. |
| `fld_cfg` 01/16 | 32 B: `09 01 03 token[4] offset` + 24 zero bytes. Reads the result. | 32 B: state, total detail bytes, echoed offset, then up to 29 UTF-8 bytes with zero padding. |
| `fld_cfg` 01/16 | 32 B: `09 01 04 token[4] 00` + 24 zero bytes. Queues read configuration. | 32 zero bytes. Poll op 3. |
| `fld_cfg` 01/16 | 32 B: `09 01 05 token[4] 00` then configuration at b8–18 and zero padding. Queues apply configuration. | 32 zero bytes. Poll op 3 for confirmed settings. |
| `fld_stat` 01/18 | Empty. Reads the normal fluidic status after phase readback. | Existing 16 B valve, pump and flow record, unchanged. |

Configuration b8–11 are first valve, second valve, P3 U15 output, P5 U15
output (all 1–4). Valve outputs must differ, and pump outputs must differ.
b12–13 and b14 are legacy frequency and amplitude fields. DALTUI sends
zero for both to use Pump U15 panel settings (one frequency and per-channel
amplitude). b15–18 are duration in seconds (U32 LE, 0–86400). Zero
means manual stop only. The EXP timer starts at COLLECTING. Config results
use `LINK config=<valve1> <valve2> <p3> <p5> <Hz> <Vpp> <seconds>`.
Applying changes requires EXP STANDBY with Delivery idle. Settings are RAM-only
and do not actuate hardware. F2 stays fixed. New firmware must expose
`collect_config_get` and `collect_config_set`.

Tokens are nonzero U32 little-endian and unique among outstanding requests.
FSW retains token mappings for the most recent 32 Collect submissions.
Result records use the shared CSP result cache and can expire sooner. Poll
with offset zero first. State 1 is queued and 2 is running, both with total and offset zero.
State 3 is done and 4 is failed. Fetch remaining detail at offsets 29, 58,
and so on, up to the returned total (maximum 127). Phase detail includes the
link, firmware phase and error.

FSW tries CSP/RGOSH on CAN first, then KISS over RS-485 if no valid status
arrives and the backup is enabled. For Start/Stop, FSW probes with the read-only
status command before sending the control on the selected link. It never
replays a control with a missing or ambiguous response. Read status before
deciding whether to retry. UART0 is not a Collect fallback. Transport settings
are the existing `DAL_EXP_CSP_*` settings.

DALTUI's **EXP → Collect** panel requires RS-422 mode and handles result polling
and phase readback automatically.
