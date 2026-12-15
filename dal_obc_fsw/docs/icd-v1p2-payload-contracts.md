# ICD v1.2 payload contracts

The [revision 1.2 PDF](assets/icd/BEE-DAL_ICDr1p2_EE-TMTC.pdf) defines the native command addresses, payload lengths, primitive types, report selectors and ACK package. These are mandatory. Where it specifies only an opaque byte array, the DAL field assignments below complete that definition **inside the prescribed length**. They are project definitions, not additional fields printed in the PDF.

The [PDF transcription](icd1.2.md) remains the source reference. The older copied implementation sections in [console mapping](icd-v1p2-console-mapping.md) describe historical payloads; the contracts on this page supersede conflicting lengths and addresses there. Runtime device failures still return an error frame; an implemented handler does not guarantee attached hardware is online.

## Framing and acknowledgements

`A5 TYPE ADDR LENGTH_U16_LE PAYLOAD CRC16_U16_LE`; total size is `LENGTH + 7`. TM success echoes TC TYPE and ADDR. Error TM uses `FF ERRCODE 00 00 FF FF` after the `A5` start byte. DAL applies CRC-16/CCSDS to the payload only (initial `FFFF`, polynomial `1021`, no reflection, no final XOR); empty-payload CRC is `FFFF`. The PDF gives the CRC parameters but does not explicitly specify its byte coverage; payload-only coverage is the DAL definition.

Every native **TM ACK package** has exactly four payload bytes: `U32 LE system uptime in seconds`. A queue ticket, an empty reply, a capture result or a motor position is not this ACK. Acceptance acknowledges dispatch, not completion of a physical operation. Query the subsystem status or a documented DAL job extension for completion.

## Native command register

Lengths below are **payload bytes**, excluding the five-byte header and two-byte CRC. “Unavailable” means there is no hardware handler, not a different successful payload format.

| TYPE/ADDR | Command | TC bytes | Successful TM bytes | Definition / support |
| --- | --- | ---: | ---: | --- |
| 00/00 | ping | 0 | 4 | Uptime ACK |
| 01/00 | sys_info | 0 / 1 | 96 | [Identity and self-test](#identity-and-self-test) |
| 01/01 | sys_rtc_cfg | 0 / 4 | 4 | UTC Unix epoch U32. Legacy 8-byte aliases are console-only |
| 01/02 | pwr_adj_cfg | 0 / 8 | 8 | [Adjustable power](#adjustable-power) |
| 01/03 | pwr_en | 0 / 2 | 2 | [Power selection](#power-selection) |
| 01/04 | pwr_stat | 1 | N ≤ 200 | Selectors 0–3; [power records and PDU trailer](icd-v1p2-console-mapping.md#pwr_stat-0104-native-v12) |
| 01/05 | sen_cfg | 0 / 8 | 8 | [Both-sensor configuration](icd-v1p2-console-mapping.md#sen_cfg-0105-frames) |
| 01/06 | sen_stat | 1 | 8–58 | [All five report selectors](#sensor-reports) |
| 01/10 | uvc_cfg | 0 / 32 | 32 | [Camera configuration](#camera-configuration-and-status) |
| 01/11 | uvc_ctl | 8 | 4 | Camera capture request; uptime ACK |
| 01/12 | uvc_stat | 0 | 6 | [Aggregate camera status](#camera-configuration-and-status) |
| 01/13 | thm_cfg | 0 / 32 | 32 | [Thermal limit records](icd1.2.md#cmd-01-13-payload) |
| 01/14 | thm_ctl | 8 | 4 | [Manual thermal control](icd1.2.md#cmd-01-14-payload); uptime ACK |
| 01/15 | thm_stat | 0 | 8 | [Thermal status](icd-v1p2-console-mapping.md#thm_stat-0115-native-v12) |
| 01/16 | fld_cfg | 32 | 32 | [Fluidic configuration](#fluidic-and-experiment-configuration) |
| 01/17 | fld_ctl | 8 | 4 | [Valve/pump/flow request](icd1.2.md#cmd-01-17-payload); uptime ACK |
| 01/18 | fld_stat | 0 | 16 | [Fluidic status](icd1.2.md#cmd-01-18-payload) |
| 01/19 | rba_cfg | 0 / 32 | 32 | [Effective motor settings](icd1.2.md#cmd-01-19-payload) |
| 01/1A | rba_ctl | 8 | 4 | [Motor requests](#motor-control) |
| 01/1B | rba_stat | 0 | 16 | [Motor/limit status](icd1.2.md#cmd-01-1b-payload) |
| 01/20 | lev_calib | 0 / 1 / 130 | 130 | [LEV service](LEV_ICD.md) |
| 01/21 | lev_cfg | 0 / 32 | 32 | [LEV service](LEV_ICD.md) |
| 01/22 | lev_ctl | 8 / 12 | 4 | [LEV service](LEV_ICD.md) |
| 01/23 | lev_stat | 0 | 16 | [LEV service](LEV_ICD.md) |
| 02/00 | exp_stat | 0 | 1 | [Delivery state](icd1.2.md#cmd-02-00-payload) |
| 02/01 | exp_cfg | 32 | 32 | [Experiment configuration](#fluidic-and-experiment-configuration) |
| 02/02 | exp_ctl | 8 | 4 | [Experiment operation and DAL board restart](icd1.2.md#cmd-02-02-payload); uptime ACK |
| 02/03 | thp_cfg | 0 / 32 | 32 | [Thermal profiles](#thermal-profiles) |
| 02/04 | thp_en | 0 / 1 | 1 | [Thermal profile enable/status](#thermal-profiles); detailed PDF TM table takes precedence over summary “ACK” wording |
| 02/05 | mon_cfg | 0 / 32 | 32 | Unavailable — no OBC handler |
| 02/06 | mon_en | 0 / 1 | 1 | Unavailable — no OBC handler |
| 02/07 | rsv_op1 | 32 | 4 | Unavailable — reserved operation |
| 02/08 | rsv_op2 | 32 | 32 | Unavailable — reserved operation |
| 02/09 | rsv_op3 | 0 / 32 | 32 | Unavailable — reserved operation |
| 03/00 | dat_lst | 1 | 12 | [File transfer](icd-v1p2-console-mapping.md#data-transfer-v12-type-0x03) |
| 03/01 | dat_sel | 7 | 41 | Same; type U8, index U32, requested chunk U16 |
| 03/02 | dat_get | 4 | N | Same; chunk index U32 |
| 03/03 | dat_des | 0 | 4 | Release selected file; uptime ACK |
| 03/04 | dat_del | 5 | 12 | Type U8, index U32; three U32 counts |
| 03/05 | dat_mrk | 1 | 4 | Mark U8; uptime ACK |
| 04/00 | tm_get | 0 | 57 | [Fixed telemetry layout](icd-v1p2-console-mapping.md#tm_get-0400-native-v12) |
| 04/01 | tm_cfg | 0 / 8 | 8 | [HK0 and HK1 log intervals](native-v12.md), two little-endian U32 values in seconds |

The remaining unavailable commands return `ERR 03`; they do not return fabricated configuration, status or success ACKs. Hardware support for these commands is still a separate TODO.

## Identity and self-test

See the [identity and self-test layouts](icd1.2.md#cmd-01-00-payload).

## Adjustable power

GET has no payload. SET has exactly eight bytes:

| Payload offset | Type | Meaning |
| --- | --- | --- |
| 0 | U16 | VOUT target, mV, 800–20000 |
| 2 | U8[6] | Reserved; must be zero |

TM remains four U16 words: setpoint mV, measured voltage mV, measured current mA, flags. Flags: bit 0 TRANS on, 1 VOUT on, 2 setpoint valid, 3 measured voltage valid, 4 measured current valid, 5 VOUT state valid. Invalid values use `FFFF`; read flags before using a value. TPS measurements can be unavailable while TRANS is off. Console `pwr_adj_cfg get|set <mV>` uses this native 0/8-byte contract.

## Power selection

The PDF leaves the meaning of its U16 payload unspecified. DAL defines a masked write so changing one rail never implicitly changes all other rails.

TC SET is one U16: bits 0–12 select rails, bit 13 is the requested state (1 on, 0 off), bit 14 forces EXP off, bit 15 is reserved zero. At least one rail must be selected. Force is allowed only for an OFF request selecting exclusively EXP rails. A single request applies the same state to every selected rail. Mixed on/off changes require separate requests.

| Global bits | Rails, in ascending order |
| --- | --- |
| 0–7 | OBC AI, FPGA, USB1, USB2, USB3, USB4, MIPI1, MIPI2 |
| 8–10 | EXP 12V_EXP, SLN_HD, MOTOR |
| 11–12 | PDU VOUT, TRANS |

TC GET is empty. TM is one U16: bits 0–12 are readback ON states in the same order; bits 13, 14, 15 say whether the entire OBC, EXP, PDU board readback is valid. Do not interpret OFF from an invalid board as a verified measurement; use `pwr_stat` for detailed per-rail validity. Selected write failures return an error. Multi-board writes are not transactional: completed changes are not rolled back if another board fails. PDU and EXP retain their existing hardware interlocks.

Console: `pwr_en get`, `pwr_en on <global_mask>`, `pwr_en off <global_mask> [force]`. Example `pwr_en on 0x4` turns on OBC USB1. Board-qualified console commands use the same global mask and return the same two-byte status. All selected outputs must request the same state.

## Sensor reports

TC is one U8 selector, exactly as the PDF: 0 all, 1 temperature, 2 BME, 3 IMU, 4 flow. Each group is a U16 validity mask followed by fixed I16 channel values. Bit `i` validates value `i`. Invalid values are `-32768` (`0080` in wire byte order), never an invented zero. Values outside I16 range become invalid. There is no schema header or pagination in these native reports.

| Selector | TM bytes | Value order and units |
| --- | ---: | --- |
| 1 | 24 | OBC board, OBC NTC1–4, PDU board, EXP board, EXP NTC1–4; all 0.01 °C |
| 2 | 8 | EXP BME temperature 0.01 °C, pressure 10 Pa, humidity 0.01 %RH |
| 3 | 16 | EXP IMU temperature 0.01 °C, acceleration XYZ mg, gyro XYZ degrees/s |
| 4 | 10 | EXP SLF1 flow µL/min, SLF1 temperature 0.01 °C, SLF2 flow µL/min, SLF2 temperature 0.01 °C |
| 0 | 58 | Concatenate groups 1, 2, 3, 4, including each group's validity mask |

The values come from existing OBC/EXP/PDU snapshots. No new camera capture is triggered. Unavailable or expired cache channels have clear mask bits and invalid sentinels.

## Camera configuration and status

The [periodic JPEG schedule](native-v12.md#periodic-usb-jpeg-capture) assigns USB config action 2, control actions 4/5 and the low four bits of status byte 2.

All three camera families use the common order **family → camera/board → sensor → action**. The PDF lengths are 0/32 → 32 for configuration, 8 → uptime ACK for control, and 0 → 6 for status. The empty configuration GET reads USB 1. A single MIPI capture selects the route and captures. For IR, initialization and capture have separate completion states, and the collector confirms when the image reaches OBC storage. See [configuration fields](icd1.2.md#cmd-01-10-payload), [control examples](icd1.2.md#cmd-01-11-payload) and [status fields](icd1.2.md#cmd-01-12-payload).

## Fluidic and experiment configuration

`fld_cfg` (`01/16`) and `exp_cfg` (`02/01`) accept 32-byte requests. Read and write operations both carry a selector. Delivery uses object 1, instance 1. Collect uses fluidic device 9. See [fluidic records](icd1.2.md#cmd-01-16-payload) and [Delivery records](icd1.2.md#cmd-02-01-payload).

Native `fld_ctl` uses an eight-byte device/channel/operation/valve-mask/value request; successful response is always uptime ACK, including queued pump operations. Flow sensor requests use device 04 and channel 01/02. FSW checks the EXP sensor or flow owner ticket through DONE before returning the uptime ACK. `exp_ctl` retains an eight-byte object/instance/operation/selector/reserved request and also returns uptime ACK.

### SYSTEM automatic experiments

The OBC executes object 3 (Delivery Experiment) and object 4 (Collect Experiment).
Both use instance 1. EXP tab controls use their existing manual records.
Multi-byte fields below are little endian. These are DAL assignments in the native
`exp_cfg` and `exp_ctl` envelopes. The empty `exp_stat` query retains its manual Delivery summary.

| exp_cfg (02/01) offset | Plan SET contents (32 bytes) |
|---|---|
| 0–3 | Object, instance, operation 1, LEV phase correction (0 or 1) |
| 4–9, 10–15 | Start and end XYZ, each three signed I16 in 0.1 mm from the center of the 60 mm array |
| 16–17 | Motor 1 travel from HOME, U16 in steps, 0–680 (0 holds HOME). Derived from Delivery start Z or Collect end Z, 42.435 to 26.285 mm |
| 18–21 | Points per segment and frame interval in ms, both U16 |
| 22–25 | Collect Time in ms (1–86400000), or 0 for unlimited suction. Delivery requires 0 |
| 26–29 | Nonzero U32 plan token generated by the client |
| 30–31 | Zero |

SET echoes the complete plan. GET (op 2) reads the staged plan. STATUS (op 3) reads the
global job. For either read, zero bytes 3–31. In STATUS TM, b3 is idle/running/complete/
stopping/stopped/failed (0–5); b4 is the current or last phase (0 none, 1 preflight,
2 RBA outward, 3 static trap, 4 dispense, 5 home, 6 move trap, 7 start suction, 8 dwell,
9 park). b5 is the fault (0 none, 1 communication, 2 motor, 3 LEV, 4 fluid, 5 timeout,
6 stop unconfirmed). b6 signals a recorded Delivery endpoint, b7 the executing/last
object, b8–11 the run token, b12–15 elapsed ms, and b16–21 the recorded XYZ in 0.1 mm.

For `exp_ctl` (02/02), b0–3 are object, instance, Start=1 or Stop=2, zero.
b4–7 carry the same U32 token. The four-byte uptime ACK confirms acceptance.
Use STATUS for progress and final outcome. One job owns motion at a time.
A repeated Start for the current token returns the same acceptance without replaying
the sequence. Collect requires the last completed Delivery destination and its matching
active LEV configuration. The gateway stores the handoff in RAM. A stopped or failed
run requires operator recovery.

## Motor control

Native `rba_ctl` TC remains eight bytes: object U8 (0x01 individual motor, 0xA1 motor group, 0x02 individual burn wire, 0xA2 burn-wire group), one-based channel U8 (1/2 for M0/M1, 1 for the group), action U8, speed U8, value I32/U32. [Action definitions and hardware constraints](icd1.2.md#cmd-01-1a-payload) remain applicable to initialization, move, goto, jog, home, stop, disable and stop-hold. Group action 8 clears the shared DRV8910 faults and waits for DONE. Native success always returns uptime ACK. Use `rba_stat` for motor and burn-wire state. Individual wire actions 1/2 require channel 2 (EXP Burn wire 1). FSW rejects channel 1 with ERR 0x01 for individual wire configuration and control. The duration defaults to 30000 ms. In rba_cfg readback, bytes 20–25 are reserved and zero, and bytes 26–31 contain Burn wire 1. Group action 6 aborts both outputs.

## Thermal profiles

The FSW routes native 02/03 and 02/04 to the EXP thermal profile service. An empty GET selects heater 0. See the [native integration profile](native-v12.md).

## DAL extensions outside ICD command addresses

These diagnostic addresses have been retired. See [command availability and gaps](dal-extensions.md) for native replacements and unsupported operations.

## Native TC examples

These examples include the complete frame and payload-only CRC. Values are hexadecimal bytes.

| Request | Complete RS-422 TC |
| --- | --- |
| System identity GET | `A5 01 00 00 00 FF FF` |
| System connectivity self-test | `A5 01 00 01 00 01 D1 F1` |
| VOUT SET 12000 mV | `A5 01 02 08 00 E0 2E 00 00 00 00 00 00 79 1D` |
| Power GET | `A5 01 03 00 00 FF FF` |
| OBC USB1 ON | `A5 01 03 02 00 04 20 A9 F5` |
| Sensor report: all | `A5 01 06 01 00 00 F0 E1` |
| Camera configuration GET (camera 1) | `A5 01 10 00 00 FF FF` |
| Camera summary GET | `A5 01 12 00 00 FF FF` |
| Thermal profile GET (heater 0) | `A5 02 03 00 00 FF FF` |
| Thermal enable/status GET (heater 0) | `A5 02 04 00 00 FF FF` |


## OBC Linux reboot (01/37)

This address is retired. See [command availability and gaps](dal-extensions.md) for native replacements and unsupported operations.
