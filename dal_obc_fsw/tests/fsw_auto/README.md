# fsw_auto — automated tests for dal_obc_fsw

Plan and rationale: `docs/flight_sw_test_plan.md`. Implemented so far: **tier A (simulation)**.

```sh
cd dal_obc_fsw
make check                              # host tests including the CSP worker
make fsw-sim-test                       # full RS-422 and console simulation
make fsw-sim-test FSW_TEST_ARGS="-k framing --report /tmp/r.md --junit /tmp/r.xml"
python3 -W ignore -m unittest fsw_auto.cases.test_framing   # from tests/
```

The host build needs a C compiler and SQLite development files. The simulator
uses Python 3 and Unix PTYs. For the LEV emulator, set `LEV_TEST_PYTHON` to
a Python interpreter with NumPy and pySerial installed. The soak and fuzz
tests use `FSW_SOAK_N`, `FSW_SOAK_P99_MS`, `FSW_FUZZ_N` and `FSW_FUZZ_SEED`.

## How it works
`fixtures.Fsw` starts `build-host/dal_obc_fsw` with every path redirected to a temp dir and the
RS-422, EXP-UART and PDU ports on PTYs. A stub `systemctl` records requests so the tests can verify that retired debug
commands leave the serial port alone. `bdal.py` independently implements framing and CRC.

The CSP worker tests in `make check` use the native status reports and Collect
configuration through `01/16`. The C test checks cache freshness and retention
directly. A request for the retired snapshot at `02/0F` must return `FF/03`.
Use a separate `FSW_DATA_DIR=$(mktemp -d /tmp/DAL_DATA_TEST.XXXXXX)` for each
concurrent run.

## Safety rules for new cases
- All fixtures set `DAL_OBC_REBOOT_SIMULATE=1`. Never send the valid `01/01` OBC reboot object/action outside that guarded fixture on a development host. `test_reboot.py` verifies acceptance, strict keys and deduplication without invoking systemctl.
- RTC SET tests (4-byte epoch or 8-byte OBC_RTC SET) must enable `DAL_OBC_RTC_SIMULATE=1`.
- The file backend is redirected with `DAL_DATA_DIR` (production default stays
  `/home/bee/data`). The framework uses `$FSW_DATA_DIR`, default `/tmp/DAL_DATA_TEST_DIR`, and
  empties it at start and stop; it refuses any directory whose name does not start with
  `DAL_DATA_TEST`. `dat_del` is therefore safe inside the sim, but still not outside it.
- The PDU port is served by `fake_pdu.FakePdu` (a Modbus RTU slave following the DAL_PDU register
  map; `pdu.online = False` silences it, each unanswered request costs ~0.5 s). The EXP port is served
  by `FakeExp` with optional `fake_exp.ExpModel` responses. OBC rails are LED-class files
  under `fsw.leds`. Use `Fsw(pdu_initial={...})` for values read on the first PDU poll.

## Layout
| File | Cases |
| --- | --- |
| `cases/test_exp_camera.py` | Native IR configuration and separate EXP model tests |
| `cases/test_flow.py` | Native flow control and configuration, signed values, flags and console/RS-422 parity |
| `cases/test_framing.py` | T-FRM-01…13 |
| `cases/test_telemetry.py` | T-PING, T-TM with 57-byte `tm_get` payload and 64-byte frame |
| `cases/test_negative.py` | T-NEG: unimplemented sweep, length rules, seeded fuzz |
| `cases/test_data_xfer.py` | T-DAT: list, select, chunk download, marks, delete, length rules |
| `cases/test_system_power.py` | T-SYS, T-RTC, T-VOUT, T-PEN, T-PST, `pwr_stat` (needs `FakePdu`, `ExpModel`, LED files) |
| `cases/test_delivery.py` | Delivery status, configuration and control |
| `cases/test_actuators.py` | manual thermal (`thm_*`), fluidic (`fld_*`) and motor (`rba_*`) commands against `fake_actuators.py` |
| `cases/test_mipi.py` | MIPI path: the real `capture_ar2020.sh` and `--gui-hw mipi-*` against stub `media-ctl`/`v4l2-ctl`/`uname`, fake LED and sysfs files |
| `cases/test_thp.py` | `thp_cfg` heater/IR PID profiles and `thp_ctl` start/stop/status, wire and console parser |
| `cases/test_oracle.py` | fakes and expectations vs the EXP/PDU firmware sources in `ref/` or sibling `../linux_DAL_ref/` (skipped if absent) |
| `cases/test_debug.py` | Rejection of shell and serial handoff requests |
| `cases/test_console.py` | T-CON: JSON schema, parity with wire, limits, load |
| `cases/test_inventory.py` | drift detection: dispatcher source and `help` vs `inventory.py` |
| `cases/test_icd_v12_audit.py` | Independent 42-row PDF v1.2 inventory, native envelopes, missing handlers, transfer offsets/CRC, UART settings and known-limit characterization; see `docs/icd-v1p2-communication-checklist.md` |

Sensor configuration and status are covered in `cases/test_sensor_v12.py`.

Target and hardware-in-the-loop tests are separate from this simulator.
