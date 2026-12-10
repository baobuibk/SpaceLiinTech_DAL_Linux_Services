# EXP flow sensors

DALTUI **EXP → Flow sensors** monitors both EXP SLF3S channels and operates the
existing Flow Service through FSW. The interface uses English labels and keeps
the two channel status boxes separate from the control box.

## Channels and acquisition

| DALTUI channel | EXP CLI index | Sensor Manager name | Assigned 7-bit I2C address |
| --- | ---: | --- | --- |
| Flow 0 | 0 | `flow0` | `0x0A` |
| Flow 1 | 1 | `flow1` | `0x0B` |

These indices follow the actual `cli_flow_sen.c` and `sensor_meta.c` source.
Some older EXP procedures use inconsistent 1/2 labels; do not apply those labels
as CLI arguments to this firmware.

Flow Service remains the only owner of flow hardware in EXP's existing Sensor
task. Passive sampling targets 1000 ms per channel; a Delivery/Collect lease can request
faster sampling of its selected channel. The OBC reads the existing CSP RPARAM
table 2, groups 8 and 9. This integration adds no camera or flow hardware task and
requires no new native ICD payload.

## Operate from DALTUI

1. Open DALTUI over the console socket or physical RS-422. Use `--poll` for
   periodic cache updates, or `--manual` and UPDATE for requested updates.
2. Open **EXP → Flow sensors**, then choose **Flow channel**.
3. If disabled, run **Enable sensor**. Wait for the Sensor Manager request result.
4. Use **Initialize sensor** if initialization/recovery is required. DALTUI polls
   the returned request ID; `QUEUED` and `ACCEPTED` are pending, not completion.
5. Select **Calibration** (`water` or `ipa`), then **Set calibration** if needed.
   Selecting a value changes a local draft. The effective mode is read from EXP;
   it is not changed optimistically when a command is sent. Mode is RAM-only.
6. Use **Read status + data** to read the published state and current cached
   sample. **Read cached sample** also reads the flags and liquid/air indication.
7. **Acquire sample** queues a diagnostic acquisition. It can be refused while
   an experiment owns the shared flow service. **Read identity** only reads the
   cached product ID; it does not scan or reset the device.
8. **Disable sensor** uses Sensor Manager and can be refused during a Delivery/Collect
   lease. Check the reported applied state before treating the sensor as disabled.

`<` / `>` navigate to adjacent EXP subtabs. Channel and calibration selection
stay local until an explicit RUN command. Simulation does not fabricate a
successful hardware initialization or measurement.

## Read the status

- **Flow** is signed **µL/min**. A negative reading is preserved as a measurement,
  rather than classified as a transport error. Temperature is displayed in **°C**.
- **Desired/applied enable** comes from published EXP sensor metadata.
- **MCU state, configured, desired/effective mode, product and error counts** are
  read by the explicit status/identity commands. Cached CSP updates carry the
  current health/validity, age, error and measurement sequence.
- Invalid, disabled, unavailable or expired readings display `n/a`; zero is not
  substituted for an unavailable sample. The diagnostic display age limit is
  3000 ms, distinct from the tighter experiment-control freshness policy.
- Flag bit 0 is air-in-line, bit 1 high-flow and bit 5 smoothing. Flags and medium
  are displayed only when the CLI sample sequence matches the current displayed
  sample. Use **Read cached sample** for fresh flag details. The CSP table does
  not provide these flags, so DALTUI does not infer them from flow magnitude.
- Water/IPA selects calibration; the medium indication is not chemical
  identification. Samples and flags are not a lossless event history.

## Data path and files

```text
EXP Flow Service → RPARAM table 2 → FSW CSP worker
                                     ├─ exp_data.json / flow_channels
                                     ├─ exp_csp_snapshot 2 → DALTUI
                                     └─ logs/hk/HK2_YYYYMMDD.csv

DALTUI explicit commands → exp_run → EXP UART CLI → Flow Service request/result
```

FSW adds `flow_channels[2]` to the existing EXP snapshot, with `sensor`, `valid`,
`status`, `age_ms`, `sequence`, `error`, `desired`, `applied`, `flow_ul_min` and
`temp_c`. Invalid numeric fields in these records are JSON `null`. The existing
sensor arrays and native `sen_stat`/`tm_get` contracts remain available.

Default snapshot: `/run/dal/dal_obc_fsw/exp_data.json`.
Default flow log: `/home/bee/data/logs/hk/HK2_YYYYMMDD.csv`, or the corresponding
`logs/hk` folder beneath `DAL_DATA_DIR`. Both channels are recorded every 5 s,
with validity, flow, temperature, sequence, age, status, error and desired/applied
enable fields. Invalid numeric CSV fields are blank. This is periodic snapshot
logging, not storage of every 100 ms/1000 ms firmware acquisition.

HK2 is separate so an upgrade does not append new columns below an existing HK1
header. The current day's HK2 file is protected from `dat_del`, like HK0/HK1.
It belongs to **HK**, and DALTUI file transfer saves it under
`./data/logs/hk/` with its exact basename. See [file collection](obc-file-collection.md).

## Console checks on the OBC

```sh
dal_flight_console exp_csp_snapshot 2
dal_flight_console exp_run flow_status 0
dal_flight_console exp_run flow_status 1
dal_flight_console exp_run sensor_enable flow0
# Poll sensor_result using the actual returned request ID.
dal_flight_console exp_run flow_init 0
# Poll flow_result using the actual returned request ID.
dal_flight_console exp_run flow_get 0
dal_flight_console exp_run flow_mode_set 1 ipa
journalctl -u dal_obc_fsw -n 100 --no-pager
ls -lt /home/bee/data/logs/hk/HK2_*.csv
```

The firmware's current CLI requires exact arguments and indices 0/1. MCU textual
errors can arrive inside a successful UART gateway envelope: inspect the service
result and status, not only the frame ACK.

## Installation and verification

Update matching FSW and DALTUI binaries. EXP needs firmware providing the current
Flow Service, `flow_*` CLI and sensor metadata; the firmware reference used here
already provides those interfaces. No additional EXP firmware change was made.

Host checks cover the gateway over console/RS-422, signed fractional values,
invalid/disabled sample projection, HK2 schema, request tracking and failure,
calibration drafts and subtab navigation/rendering. Physical flow calibration,
I2C behavior and real device recovery still require the actual OBC/EXP hardware.
