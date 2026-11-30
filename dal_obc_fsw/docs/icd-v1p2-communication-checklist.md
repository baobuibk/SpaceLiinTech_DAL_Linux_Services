# ICD v1.2 communication checklist

The host RS-422 audit exercised all **42 native command addresses** on **2026-11-23**. All **10 focused test methods passed**. The [per-command results](#all-42-native-commands) break down as follows.

| Result | Commands | What the host test established |
| --- | ---: | --- |
| PASS envelope | 31 | Successful native response framing and rejection of incorrect request lengths. Hardware completion and individual GET/SET variants still need qualification. |
| PARTIAL | 1 | `04/00 tm_get` returns the expected 57-byte payload. The MLX average temperature field still reports unavailable. |
| MISSING | 10 | Valid-length requests return `ERR 03`. The test confirms the missing handler for each address. |

**2026-11-25 follow-up:** Three focused host tests passed. They checked valid-length requests for all ten missing addresses, the unavailable MLX average in `tm_get`, and IR LED field configuration and preset ON over console and RS-422 with packed status readback. See the [missing PDF commands](dal-extensions.md#pdf-commands-awaiting-implementation) and the [DALTUI operations still without a public mapping](dal-extensions.md#functions-without-an-equivalent-in-the-implemented-public-payloads).

The camera-family mapping has host coverage for USB capture, MIPI route/capture, IR configuration, initialization, capture and matching OBC file confirmation. Hardware qualification of the revised payloads is pending.

Two MIPI integration tests passed on the host with simulated camera hardware. They exercised asynchronous capture and route, console/RS-422 status agreement, saved RAW and PNG, duplicate requests, busy rejection and capture failure. Repeat with `make fsw-sim-test FSW_TEST_ARGS="-k MipiJobs"`.

Physical OBC/RS-422 qualification is pending. See [validation results](#validation-results) for the latest motor qualification and the archived audit. To repeat the focused check, run `make fsw-sim-test FSW_TEST_ARGS="-k icd_v12_audit"` from the flight software directory.

## Reference and audit boundaries

- Authoritative reference: [BEE-DAL_ICDr1p2_EE-TMTC.pdf](assets/icd/BEE-DAL_ICDr1p2_EE-TMTC.pdf).
  The bundled PDF and `service/ref/icd/BEE-DAL_ICDr1p2_EE-TMTC.pdf` have identical SHA-256:
  `16602c30a6bd8dc3be32e2586930bbac9f3c768dab88e52f2447a6cae6972a81`.
- Page references below use **printed page numbers**. The PDF viewer's physical
  page number is four less: printed page 12 is PDF page 8.
- Scope: current working-tree source and a rebuilt **host** FSW; native RS-422
  decoder/encoder, dispatcher, payload builders, console adapter, and file backend.
  This is not a verification of the binary currently installed on the OBC or PC.
- Source baseline: Git HEAD `a90d8e6dc01e8afee4782b9662d13b3c7eb4137b`, with existing
  uncommitted implementation changes. HEAD alone does not identify the audited
  binary; see the [evidence snapshot](assets/audits/icd12-2026-11-15/evidence.txt).
- PDF field offsets were checked against the source, independently of the
  existing MkDocs transcription. Selected original PDF tables were also rendered
  for visual verification. The raised `1` before configuration LENGTH values is
  a **footnote marker**, not a one-byte TC requirement: e.g. `sys_rtc_cfg` is `0/4`.
- Payload layouts left opaque by the PDF are DAL definitions. Their fixed byte
  counts can be checked against the PDF; their internal semantics cannot be
  certified from that PDF alone. See [payload contracts](icd-v1p2-payload-contracts.md).

Status legend:

| Status | Meaning |
| --- | --- |
| **PASS envelope** | Native TYPE/ADDR, accepted lengths and success/error envelope checked in source and simulation; not full hardware qualification. |
| **PARTIAL** | An implemented contract has a known limitation or missing data. |
| **MISSING** | No native implementation; valid requests receive `ERR 03`. |
| **CLARIFY** | The PDF does not settle the interpretation, or its tables disagree. |
| **HIL pending** | Requires actual OBC, RS-422 transceiver and relevant hardware. |

Scope is the external native RS-422 server, whether reached through its UART or
binary Unix socket. Text/JSON console requests call the same dispatcher but
bypass on-wire decoding and CRC. Internal OBC–EXP UART CLI/CSP traffic and
OBC–PDU Modbus traffic use their own protocols; they are backends of these ICD
commands, not copies of the external RS-422 frame.

## Transport and general frame

Reference: [printed pages 7–9](assets/icd/BEE-DAL_ICDr1p2_EE-TMTC.pdf#page=3).
Source: `lib/bee_dal_proto/include/bee_dal_proto.h`,
`lib/bee_dal_proto/src/bee_dal_proto.c`, `bee_dal_crc16.c`, `bee_dal_crc32.c`,
and `src/services/bee_dal_tmtc_service.c` (`open_serial`, `rx_thread`,
`send_tm`, `send_ack_uptime`, `rx_idle`).

| Check | PDF requirement / current observation | Result |
| --- | --- | --- |
| [x] UART settings | Default 921600 baud, 8 data bits, no parity, 1 stop bit; software/hardware flow control disabled. Source and PTY termios checked. | PASS configuration; physical baud/LSB transmission HIL pending |
| [x] Native envelope | `A5 TYPE ADDR LEN_LE16 PAYLOAD CRC_LE16`; TM echoes TYPE/ADDR on success; total length `N+7`. | PASS envelope |
| [x] Byte order | Explicit LE marshalling for U16/I16/U32, LENGTH, CRC and file fields. | PASS |
| [x] Empty payload | Wire CRC `FF FF`, including ping and empty error replies. | PASS |
| [x] CRC algorithms | CRC16 poly `1021`, init `FFFF`, no reflection/xorout; CRC32 reflected implementation of ISO-HDLC. Check vectors `123456789`: `29B1` / `CBF43926`. File CRC32 compared with Python zlib. | PASS algorithm |
| [ ] CRC coverage | FSW covers **payload only**. The PDF specifies parameters but does not explicitly name covered bytes for non-empty frames. Empty CRC alone does not resolve that ambiguity. | CLARIFY with ICD owner; do not describe payload-only coverage as an explicit PDF rule |
| [x] Generic TM ACK | LENGTH 4, U32 OBC uptime in seconds, CRC at wire offset 9, total 11 bytes. Native action ACKs contain uptime, not request/job IDs. | PASS envelope |
| [x] Errors | ACK `FF`; error codes `00/01/02/03` match the PDF enumeration. Current implementation uses empty error payloads. Wrong lengths checked across all 32 handlers. | PASS envelope; not every backend failure path injected |
| [ ] Generic LENGTH range | PDF allows `0..65535`. Decoder buffers only `0..32768`; an oversize header resets decoding without an error reply. | PARTIAL: general parser restriction |
| [ ] Oversize recovery | Bytes after a rejected header are scanned for a new `A5`; embedded bytes can be interpreted as a new command. Existing tests verify recovery, not safe consumption of an entire oversized frame. | Robustness follow-up |
| [ ] Package timeout | PDF says “Package timeout: 2000 ms”. FSW implements **inter-byte idle timeout**, ticked by receive waits; an entire frame can take more than 2 s if each gap is shorter. | CLARIFY: whole-frame versus inter-byte deadline |
| [x] CRC rejection / stream recovery | Bad-CRC frames discarded; subsequent valid frames recovered; concatenated frames and `A5` inside a payload handled. PDF does not explicitly require an error reply for bad CRC. | PASS observed behavior |
| [ ] KISS | Electrical/interface table lists Native and KISS, but supplies no KISS framing contract. Current native server has no KISS wrapping layer. | CLARIFY scope; native tests do not certify KISS |
| [ ] Response deadline / stalls | Dispatch is synchronous under `g_dispatch_lock`. `handle_uvc_cfg` uses blocking pipe reads and `waitpid` without a child deadline; a stalled helper can block other native/console dispatches. | Robustness gap; no universal 2 s response guarantee demonstrated |
| [ ] Physical interface | Pinout, differential polarity, termination, actual baud accuracy and recovery after interference/power switching. | HIL pending |

The 32768-byte parser limit does **not** invalidate the specified `dat_get`
maximum chunk size of 32768. All currently specified native TCs are much smaller
(largest: 130-byte `lev_calib`, itself unimplemented). It does prevent claiming
support for the full generic frame range in the PDF.

## All 42 native commands

Lengths below are **payload bytes**, excluding the 7-byte frame overhead.
`ACK4` means the generic uptime acknowledgement. `0/N` means empty GET or N-byte
SET; GET must not acquire an extra selector byte. Links are provided only for
implemented commands. PDF pages refer to detailed tables, not just the summary.

For each **PASS envelope** row, the new audit exercises at least one successful
native request and invalid lengths. It does not exercise every valid SET value,
hardware failure, or asynchronous completion branch. Runtime data quality and
opaque payload semantics remain subject to the findings elsewhere on this page.

| Address | Command | PDF TC | PDF success TM | Printed PDF pages | Result / implementation evidence |
| --- | --- | ---: | ---: | --- | --- |
| `00/00` | [ping](icd1.2.md#cmd-00-00) | 0 | ACK4 | 12 | PASS envelope; `handle_ping` |
| `01/00` | [sys_info](icd1.2.md#cmd-01-00) | 0/1 | 96 | 12 | PASS envelope; self-test `01` is identity/connectivity only, not a comprehensive hardware diagnostic |
| `01/01` | [sys_rtc_cfg](icd1.2.md#cmd-01-01) | 0/4 | 4 | 13 | PASS for PDF RTC requests. DAL also accepts the [8-byte object/action extension](icd1.2.md#cmd-01-01-payload). Reset dispatch tested with simulated OBC, EXP and PDU |
| `01/02` | [pwr_adj_cfg](icd1.2.md#cmd-01-02) | 0/8 | 8 | 13–14 | PASS envelope; `handle_pwr_adj_cfg`; DAL mV setpoint schema |
| `01/03` | [pwr_en](icd1.2.md#cmd-01-03) | 0/2 | 2 | 14 | PASS envelope; `handle_power_en`; DAL global rail mask/validity |
| `01/04` | [pwr_stat](icd1.2.md#cmd-01-04) | **1** | N ≤ **200** | 14–15 | PASS envelope; selectors 0–3; `power_stat_report`; current full report 184 bytes |
| `01/05` | [sen_cfg](icd1.2.md#cmd-01-05) | 0/8 | 8 | 15–16 | PASS envelope; `sensor_cfg_execute`; empty GET returns both BME and IMU configuration |
| `01/06` | [sen_stat](icd1.2.md#cmd-01-06) | **1** | N ≤ **200** | 16 | PASS envelope; selectors 0–4; `handle_sensor_stat_v12`; aggregate 58 bytes |
| `01/10` | [uvc_cfg](icd1.2.md#cmd-01-10) | 0/32 | 32 | 16–17 | PASS envelope; default GET camera 1; helper stall risk above |
| `01/11` | [uvc_ctl](icd1.2.md#cmd-01-11) | 8 | ACK4 | 17 | PASS envelope; queue accepted is not capture completion |
| `01/12` | [uvc_stat](icd1.2.md#cmd-01-12) | 0 | **6** | 17–18 | PASS envelope; USB states in bytes 0–1, MIPI in 2–3, IR0/IR1 in 4/5 |
| `01/13` | [thm_cfg](icd1.2.md#cmd-01-13) | 0/32 | 32 | 18 | PASS envelope; heater limits and per-channel IR duty, ceiling, PWM and ON time |
| `01/14` | [thm_ctl](icd1.2.md#cmd-01-14) | 8 | ACK4 | 18–19 | PASS envelope; manual heater control and IR preset ON/OFF |
| `01/15` | [thm_stat](icd1.2.md#cmd-01-15) | 0 | **8** | 19 | PASS envelope; 6 channel bytes + 2 reserved zero bytes; CRC at wire offset **13** |
| `01/16` | [fld_cfg](icd1.2.md#cmd-01-16) | 0/32 | 32 | 19–20 | PASS envelope; DAL paged JSON/config operations; native empty GET reads first page only |
| `01/17` | [fld_ctl](icd1.2.md#cmd-01-17) | 8 | ACK4 | 20 | PASS envelope; native ACK contains uptime even when EXP returns a pump ticket |
| `01/18` | [fld_stat](icd1.2.md#cmd-01-18) | 0 | 16 | 20–21 | PASS envelope; CSP cache or UART cached fallback |
| `01/19` | [rba_cfg](icd1.2.md#cmd-01-19-payload) | 0/32 | 32 | 21 | PASS envelope; GET both motors, SET all three field types, console parity, refusal and readback mismatch tested on host. |
| `01/1A` | [rba_ctl](icd1.2.md#cmd-01-1a) | 8 | ACK4 | 21 | PASS envelope; native ACK carries uptime |
| `01/1B` | [rba_stat](icd1.2.md#cmd-01-1b) | 0 | 16 | 22 | PASS envelope; `handle_rba_stat` |
| `01/20` | lev_calib | 0/130 | 130 | 22–23 | **MISSING**; `ERR 03` |
| `01/21` | lev_cfg | 0/32 | 32 | 23 | **MISSING**; `ERR 03` |
| `01/22` | lev_ctl | 8 | ACK4 | 23–24 | **MISSING**; `ERR 03` |
| `01/23` | lev_stat | 0 | 16 | 24 | **MISSING**; `ERR 03` |
| `02/00` | [exp_stat](icd1.2.md#cmd-02-00) | 0 | 1 | 24–25 | PASS envelope; bound to EXP PC status via `handle_pc_stat` |
| `02/01` | [exp_cfg](icd1.2.md#cmd-02-01) | 0/32 | 32 | 25 | PASS envelope; `handle_pc_cfg`; native empty GET, DAL first-page config response |
| `02/02` | [exp_ctl](icd1.2.md#cmd-02-02) | 8 | ACK4 | 25 | PASS envelope; DAL PC actions; backend acceptance parsed |
| `02/03` | [thp_cfg](icd1.2.md#cmd-02-03) | 0/32 | 32 | 26 | PASS envelope; default GET heater profile 0; DAL profile schema |
| `02/04` | [thp_en](icd1.2.md#cmd-02-04) | 0/1 | **1** | 26–27 | PASS detailed-table envelope; summary says ACK, see clarification below |
| `02/05` | mon_cfg | 0/32 | 32 | 27 | **MISSING**; `ERR 03` |
| `02/06` | mon_en | 0/1 | 1 | 27–28 | **MISSING**; detailed TM is 1 byte; summary says ACK |
| `02/07` | rsv_op1 | 32 | ACK4 | 28 | **MISSING**; `ERR 03`; reserved operation semantics undefined |
| `02/08` | rsv_op2 | 32 | 32 | 28–29 | **MISSING**; `ERR 03`; reserved operation semantics undefined |
| `02/09` | rsv_op3 | 0/32 | 32 | 29 | **MISSING**; `ERR 03`; reserved operation semantics undefined |
| `03/00` | [dat_lst](icd1.2.md#cmd-03-00) | **1** | 12 | 30 | PASS envelope; mandatory mark filter; three U32 counts |
| `03/01` | [dat_sel](icd1.2.md#cmd-03-01) | **7** | **41** | 30–31 | PASS envelope and defined field offsets; details below |
| `03/02` | [dat_get](icd1.2.md#cmd-03-02) | **4** | N | 31 | PASS envelope; raw chunk bytes, no DAL prefix |
| `03/03` | [dat_des](icd1.2.md#cmd-03-03) | 0 | ACK4 | 32 | PASS envelope; releases current selection |
| `03/04` | [dat_del](icd1.2.md#cmd-03-04) | **5** | 12 | 32 | PASS envelope; fixture deletion and returned counts checked |
| `03/05` | [dat_mrk](icd1.2.md#cmd-03-05) | **1** | ACK4 | 32–33 | PASS envelope for supported marks; `FF` restriction needs clarification |
| `04/00` | [tm_get](icd1.2.md#cmd-04-00) | 0 | **57** | 33–34 | **PARTIAL**: shape/offsets pass; MLX average always unavailable; details below |
| `04/01` | tm_cfg | 0/8 | 8 | 34 | **MISSING**; dispatcher explicitly returns `ERR 03` |

TYPE `05` (SFU) appears in the generic TYPE list but the PDF contains no detailed
SFU command frames. It is outside the 42-row count and is not implemented by the
native dispatcher. It must not be marked implemented merely because its TYPE is
declared in the protocol header.

## File-transfer field checks

Reference: [printed pages 30–33](assets/icd/BEE-DAL_ICDr1p2_EE-TMTC.pdf#page=26).
Source: `handle_dat_*` in `bee_dal_tmtc_service.c` and
`lib/bee_dal_files/src/bee_dal_files.c`.

| Check | Expected / observed |
| --- | --- |
| [x] `dat_lst` request | Exactly one U8 filter: `FF` all, `00` unmarked, other supported mark values match. No empty-TC alternative. |
| [x] `dat_lst` / `dat_del` TM | HK count U32 at wire 5, SCI1 U32 at 9, SCI2 U32 at 13; LENGTH 12, CRC at 17. |
| [x] `dat_sel` TC | Type U8 at 5; index U32 at 6; chunk size U16 at 10; CRC at 12; LENGTH 7. |
| [x] `dat_sel` TM | Type U8 at 5; index U32 at 6; chunk size **U32** at 10; name STR20 at 14; size U32 at 34; CRC32 U32 at 38; chunk count U32 at 42; CRC16 at 46; LENGTH 41; total 48. |
| [x] Chunk limits | Accept 1..32768; reject 0 and >32768; chunk count is ceiling(file size / chunk size). |
| [x] `dat_get` | Request index U32; response payload contains only the selected chunk; final chunk shortened; reconstructed bytes and independent CRC32 match. |
| [x] Selection lifecycle | A new list invalidates selection; get requires selection; deselect releases it. |
| [ ] Concurrent clients | Selection/list state is global, shared by UART, socket and local console; another client can invalidate or replace a download. PDF does not define sessions. Specify exclusive transfer ownership or add arbitration. |
| [ ] `dat_mrk FF` | Current DAL rejects `FF` as reserved, while PDF only says U8 MarkValue. `FF` is explicitly the all-files *list filter*, but the PDF does not explicitly prohibit storing mark `FF`. Resolve this additional restriction. |
| [ ] File mutation | Current transfers are not an immutable snapshot of file bytes. Qualify a transfer against files still being appended and verify final size/CRC. |

### File categories versus PDF data description

Reference: [printed page 35](assets/icd/BEE-DAL_ICDr1p2_EE-TMTC.pdf#page=31).
The current category mapping follows the requested DAL organization, but it is
broader than the PDF's file-format description.

| Type | PDF description | Current OBC paths below `DAL_DATA_DIR` | Result |
| --- | --- | --- | --- |
| `0` HK | Binary, 10 KB/file | `logs/hk/`; collectors write CSV | **Format difference**: CSV is not the described housekeeping binary encoding |
| `1` SCI1 | Image `.JPG`, 1–2 MB/file | `images/usb/`, `images/mipi/`, `images/exp/`; includes raw thermal `.bin` as well as images | **Format difference**: raw thermal BIN is not JPG |
| `2` SCI2 | Binary, 100 KB/file | `logs/lwl/`, `logs/pc/`; raw LWL BIN and PC log files | PARTIAL: raw binary supported; file scanner does not enforce binary encoding or the described size |

Default root is `/home/bee/data`. The scanner classifies regular files by folder,
not by file content or extension. The PDF does not specify these paths or a
housekeeping binary record layout. Its size descriptions are not implemented as
universal file-size limits; the text does not establish whether they are nominal
sizes or mandatory limits. File-transfer frame compatibility does not settle
file-content compatibility. See [file collection](obc-file-collection.md).

## `tm_get`: offsets match, data coverage is incomplete

Reference: [printed pages 33–34](assets/icd/BEE-DAL_ICDr1p2_EE-TMTC.pdf#page=29).
Source: `src/services/tm_payload.c` (`tm_get_encode`, `sensors`),
`tests/test_tm_payload.c` and the new audit.

| Wire offset | Payload offset | PDF field | Current source / finding |
| ---: | ---: | --- | --- |
| 5 | 0 | U32 epoch | Current OBC UTC epoch |
| 9 | 4 | I8 system status | **Always 1 (DAL partial)**; not dynamically derived from all subsystem states |
| 10 | 5 | U32 boot count | OBC HK snapshot |
| 14 | 9 | 3 × I16 board temperature | PDU, EXP, OBC cached samples |
| 20 | 15 | 4 × I16 NTC | Four **EXP** NTC channels; not four OBC NTC channels |
| 28 | 23 | I16 MLX average | **Always `0x8000` unavailable**; no published full-frame-average source connected here |
| 30 | 25 | I16 BME temperature | EXP BME cache |
| 32 | 27 | U16 BME pressure | EXP BME cache, DAL scaling 10 Pa |
| 34 | 29 | U16 BME humidity | EXP BME cache |
| 36 | 31 | 7 × I16 IMU | EXP temperature, accel XYZ, gyro XYZ |
| 50 | 45 | 2 × I16 SLF1 | EXP temperature, flow |
| 54 | 49 | 2 × I16 SLF2 | EXP temperature, flow |
| 58 | 53 | U16 RBA status | EXP CSP status table 12; unavailable without that cache |
| 60 | 55 | U16 TA status | EXP CSP status table 12; unavailable without that cache |
| 62 | — | CRC16 | LENGTH 57, total frame 64 bytes |

- [x] Field offsets, signedness, byte counts and little-endian encoding match the PDF.
- [x] Invalid sources do not become fabricated valid values: DAL uses I16 `8000`
  and U16 `FFFF` sentinels, documented in the current payload contract.
- [ ] Connect and qualify the MLX full-frame average; choose camera/aggregation
  semantics explicitly. A maximum or single-point temperature is not that average.
- [ ] Define system-status transitions; the current constant partial flag is incomplete.
- [ ] Confirm units, scaling, channel provenance and invalid-value codes with the
  ICD owner. The PDF does not fully define those semantics; DAL supplements them.
- [ ] Validate physical sensor readings and cache validity on the OBC. A 57-byte
  reply with sentinels is structurally correct but is not complete live telemetry.

## Clarifications and extensions

- [ ] **Summary versus detailed TM**: PDF summary labels `thp_en` and `mon_en`
  as ACK; detailed tables specify a one-byte response. Current `thp_en` follows
  the detailed table. `mon_en` is missing. Confirm precedence in the next ICD edit.
- [ ] **Opaque payloads**: the PDF leaves many 8/16/32/96/130-byte payloads as
  unnamed arrays. DAL schema/version bytes, masks, status codes and opcodes are
  supplementary definitions, not independent proof of PDF semantic compliance.
- [ ] **Native configuration reachability**: empty GETs correctly have no
  selectors. DAL defaults include UVC camera 1, heater profile/channel 0, and the
  first JSON configuration page. Other targets/pages are unavailable through these GET requests.
- [x] **Keep extensions separate**: `01/1C..1E`, `01/30`, `01/36..38`,
  `02/0A..0F`, `02/10`, `02/12`, `04/02` and debug `FF/00..01` are outside
  the PDF's native command register. Extension replies/tickets are not native ACKs.
  In particular `04/02 tm_obc_get` is not `04/00 tm_get`.
- [ ] **Client expectations**: qualify DALTUI/PC decoders against native replies,
  including generic ACK uptime, `pwr_stat` trailer, one-byte `thp_en`, and telemetry
  sentinels. This source audit does not certify every released client executable.

## Reproducible checks and evidence

New test: `tests/fsw_auto/cases/test_icd_v12_audit.py`. The 42-row command inventory
is transcribed from the PDF's detailed tables; it is not derived from the FSW
dispatcher or DALTUI protocol code. Devices use PTYs and scripted peers; file
operations stay inside the disposable fixture directory. No OBC deployment,
firmware flash, actual power switching or real clock adjustment was performed.

```sh
# From service/dal_obc_fsw
make check
FSW_DATA_DIR=/tmp/DAL_DATA_TEST_icd12_audit make fsw-sim-test \
  FSW_TEST_ARGS='-k icd_v12_audit --report /tmp/icd12-audit-tests.md'
FSW_DATA_DIR=/tmp/DAL_DATA_TEST_icd12_full make fsw-sim-test \
  FSW_TEST_ARGS='--report /tmp/icd12-full-suite.md --junit /tmp/icd12-full-suite.xml'
```

`FSW_DATA_DIR` names must start with `DAL_DATA_TEST`: the fixture empties them.
The new audit never sends a valid RTC SET or reboot key. Existing simulated RTC
SET coverage uses `DAL_OBC_RTC_SIMULATE=1`.

Validation results and remaining suite failures are recorded
[below](#validation-results). The checklist is a dated assessment;
passing tests that characterize an existing limitation does not close that limitation.

### Validation results

On 2026-11-23, both focused `rba_cfg` integration tests passed on the host, along with the 10-method ICD audit and `make check`. The full simulation run executed 235 methods and had 26 failing methods (61 failure records including subtests). Both new motor configuration methods passed in that run. Hardware validation is pending.

On 2026-11-15 the focused audit passed **10/10 test methods**. This includes positive native
success envelopes across all 31 existing handlers, wrong-length errors across
those handlers, valid-length errors for all 11 missing commands, independent file
CRC32/metadata/chunk reconstruction, serial settings, and explicit checks of the
known decoder/telemetry limitations. Missing-command and limitation tests are
**characterization tests**, not passed implementation requirements.

- [Focused test output](assets/audits/icd12-2026-11-15/focused-tests.txt).
- [Build/unit/integration check output](assets/audits/icd12-2026-11-15/make-check.txt).
- [Full simulation summary and failing methods](assets/audits/icd12-2026-11-15/full-suite.txt).
- [PDF, binary and inspected source fingerprints](assets/audits/icd12-2026-11-15/evidence.txt).

`make check` passed. The final full simulation run executed **252 methods**:
**228 passed, 24 failed**, with **59 assertion/subtest failure records**.
**The full simulation suite is not green**. The failing groups include cached status/readback
expectations (thermal, fluidic, PC and power), changed console-number parsing,
and EXP firmware oracle expectations (including a previous 25% IR duty ceiling).
Some assertions assume a fresh hardware transaction on every status read, while
the current code can return cached samples. These failures still need individual
resolution; they are not all automatically dismissed as obsolete tests.

The existing Markdown/JUnit report writer omits methods whose only failures are
subtest failures. Therefore its row count is not the unittest method count. The
linked compact summary extracts all unique failed methods from the full unittest
log, including those omitted by that reporter.

Documentation validation: `mkdocs build --strict -f mkdocs.yml` passed with the
audit page in navigation. All 31 implemented-command links were checked against
the ICD page's explicit anchors; the 11 missing command names remain unlinked.

## Closure checklist

1. [ ] Implement or explicitly remove from the contractual scope the 10 missing
   native commands. Reserved operations need a defined purpose before implementation.
2. [ ] Resolve generic parser capacity and handling of oversized frames, and agree
   on CRC coverage, timeout scope and KISS requirements.
3. [ ] Complete `tm_get` MLX average and system-status semantics; qualify all
   telemetry sources, units and invalid-value handling.
4. [ ] Resolve HK/SCI file encoding differences and `dat_mrk FF`; define selection
   ownership and behavior when files change during transfer.
5. [ ] Bound child/backend execution time so one request cannot indefinitely block
   all command transports.
6. [ ] Reconcile existing simulation expectations with the current native ICD
   contracts and cache behavior; investigate remaining failures individually.
7. [ ] Run HIL with the deployed OBC binary and Windows/Pi client: raw frame capture,
   every supported GET/SET, real device readback, asynchronous completion, offline
   sensors, PDU TRANS off, malformed frames, transfer contention and reconnects.
8. [ ] Record binary/source hashes and test evidence for the release being accepted;
   update this checklist only when each open item has supporting evidence.
