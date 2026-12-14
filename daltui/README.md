# daltui

Terminal UI for the three DAL subsystems: **OBC**, **EXP** and **PDU**.
Layout and look follow `sltui` (blue header, tab bar, status box, footer hints).
Built on ratatui/crossterm, so it runs over SSH or a serial console.

**Data sources** (switch on the CFG tab or with a flag):

| Source | Flag | What it does |
| --- | --- | --- |
| Console (default when its socket exists) | `--console [PATH]` | Text commands on the flight console socket (`json <cmd>`), run on the OBC as root. |
| RS-422 | `--rs422 [PATH]` | The same requests as binary `A5…CRC16` frames, for protocol checks. PATH is the flight frame socket (`DAL_OBC_RS422_SOCKET`) or a serial device. |
| Simulator | `--sim` | Built-in model; nothing is sent anywhere. Used when no console socket exists. |

Both live sources fill the same panels. Values the active source cannot provide show `n/a`
(for example CPU/memory, frame counters, EXP sensors, and PDU temperature/mode over RS-422), and
controls with no flight command behind them show `[ n/a ]` and refuse to run.

```bash
cargo build --release          # add --offline to use the local cargo cache
./target/release/daltui        # interactive (console if its socket exists, else simulator)
./target/release/daltui --rs422 /run/dal/dal_obc_fsw/rs422.sock
./target/release/daltui --console --poll   # opt in to periodic housekeeping reads
./target/release/daltui --console --manual # reads only when UPDATE is requested
./target/release/daltui --console /tmp/x/console.sock --rs422 /tmp/x/rs422.sock --compare   # protocol check
./target/release/daltui --dump exp 120x40 enter,j,j,right   # render a tab as text, no tty
```

Live mode starts in **AUTO** and requests housekeeping every two seconds by default.
Use `--manual` to request each round with UPDATE, or `--control-only` to start
with background housekeeping and UPDATE disabled. On SYSTEM → Overview, select
**Mode** and press Enter to start or stop automatic housekeeping. The flight
software's own housekeeping worker continues independently.

EXP rail OFF first sends a normal request. If EXP refuses because a consumer owns
the rail, DALTUI reads `power_all_get` to verify ownership, including in control-only
mode, then opens **CANCEL / FORCE OFF** (default CANCEL, no countdown). Select
FORCE OFF with arrows or Tab and press Enter to cut power even while it is owned;
Esc cancels. This applies to EXP 12 V, SLN / HD and the shared MOTOR rail in
Overview, Motors and Burn wire. All rails OFF can switch off unowned rails first;
the dialog targets only rails whose owner refusal was confirmed. Force OFF cuts
power to every consumer on those rails. Communication failures do not offer force.
The ICD `pwr_en` command (01/03, global mask and force flag) is used in console and
RS-422 modes; no new frame fields are introduced.

On **EXP → Motor**, turn **MOTOR rail** ON and select **Initialize driver**.
Use **Driver status** to read the **Initialized** and **Fault** fields.

Use a terminal of at least 100x35 (120x40 recommended).

On **CFG**, press `p` to open the flight software port editor. It reads saved
values from `/etc/default/dal-obc-fsw` through the local flight console.
Select a row and press Enter to save a device path or numeric setting, then
select **Restart FSW** to apply it. The page covers ground RS-422, EXP UART
CLI (default `/dev/ttyS4`, 250000 baud), PDU Modbus (`/dev/ttyS3`, unit 1),
and EXP CSP RS-485 (`/dev/ttyS2`, 115200 baud, address 2). PDU and EXP CSP
RS-485 must use separate devices. This page requires **CONSOLE** mode and
the updated flight software; simulator and RS-422 cannot edit service ports.
Restarting briefly interrupts the console and any ground RS-422 connection.

For the board deploy package, run `make -C service deploy` from `~/Linux_DAL`.
This cross-builds DALTUI and stages `service/deploy/daltui/daltui`. Copy the
whole `service/deploy/` directory to `/home/root/deploy/` on the OBC, then run
`make -C /home/root/deploy install` as root. It installs DALTUI at
`/home/root/tools/bin/daltui` and enables and starts `dal_obc_fsw.service`.
Launch the TUI with `TERM=xterm-256color /home/root/tools/bin/daltui --console`.

## Tabs and pages

OBC and EXP tabs have several pages, switched with `<` / `>` (or `,` / `.`). The strip above the panels shows them.

| Tab | Pages |
| --- | --- |
| SYSTEM | Housekeeping, Power Supply and Self-test each show status on the left and controls in the right third. On wide terminals the control column lines up with the PDU card below. |
| OBC | **Overview**: system, devices, temperatures, 8 PAC1934 rails; eFuses, editable UTC Set Time, reboot. **Camera**: USB controls and JPEG capture on the left; CAMERA_LED PWM, four USB power switches, camera selection and manual exposure/focus. Select **Resolution**, choose the MJPG size, then press Enter to apply it to the selected USB camera (Esc cancels). The OBC saves the verified size and selects the matching frame rate. The initial resolution is 1920x1080. Choose **Frame rate (fps)** and press Enter to send a rate-only `uvc_cfg` request for that camera. The row initially shows 60 (default) and displays the verified rate after a configuration reply. With the HD USB Camera (05a3:4689), select **Capture JPEG** directly to capture at 1920x1080 and 60 fps. A saved resolution takes precedence. Under **Settings**, edit **Exposure** and **Focus**, then select **Apply settings** to send them to that camera. MIPI controls and PNG capture on the right; two boards with four sensors each. Select the board and sensor, turn Power (selected) ON and press Capture PNG. The original RAW is retained. Capture status and saved paths appear below the controls. |
| EXP | **Overview**: rails, heaters, IR, burn wire, MCU reset. **Pump U11** (single pump): set/read type, detect, init, frequency, voltage, enable. **Pump U15** (four-channel): detect, init, channel, shared frequency, per-channel voltage, enable. **Flow sensors**: F1/F2 status and settings. **Motor**: MOTOR rail, DRV8910, per-motor mode, max speed, PWM, optical MIN/MAX mapping and polarity; separate MANUAL and OPERATION command panels. **Delivery_cfg**: hardware mapping and the B1–B3 sequence. **Collection_cfg**: valve and pump mapping, auto-stop and collection status. **IR LEDs**: output status and limits, select channel, stage duty and PWM limits, queue configuration, read status, on/off. **IR Camera**: configure either EXP MLX9064x camera, enable its I2C buffer, detect/init/capture, inspect the PSRAM object ID, automatically display the full-frame maximum and its coordinates after capture, and request fresh point/window temperatures using center X/Y and delta. **IR Temp**: temperature monitor and heater control. **Burn wire**: runtime and both wire status cards, separate controls per wire, Set config, Read status, and a timed Burn request confirmation. **Heater**: manual limits/duty, PID profile configuration, auto start/stop/resume and profile status. **Sensor**: BME688 and IMU settings. |
| PDU | Mode, flags, VOUT/+12/+5_TRANS/+5 rails, faults, events; VOUT/TRANS enable, setpoint, fault clear, PDU reset |
| LOG | Every command, refusal and fault, newest last |

On RS-422, **SYSTEM → Run self-test** sends sys_info with one byte (01). **Result CSV [Data transfer]** opens the file page. After completion, list files, choose HK, select the index showing ST_MMDDHHMMSS.csv, then download. The local console also supports Read status.

Capture JPEG and USB self-test produce one encrypted 7z archive per shot. In SCI1,
download the archive and open it with 7-Zip using the shared password `slt_dal`.
The enclosed JPEG retains the archive stem and EXIF capture metadata.

Capture paths follow the flight software: USB `/home/bee/data/images/usb/USBn_MMDDHHMMSS.7z`
(MJPG), MIPI `/home/bee/data/images/mipi/Mcs_NNNNNN.png` with a matching `.raw`
(5120x3840 BG10) retained alongside it.
Frequency, voltage and speed values are *staged*: they change on screen (yellow `->` shows
the pending value) and are only sent by the matching Set / Jog action, like the firmware CLI.

For Motor 1, turn on MOTOR power and initialize the DRV8910. Select MANUAL or
OPERATION and press **Set mode**. For a relative move, set **Direction**, **Speed**
and **Move dimensions (mm)**, then press **Move CW/CCW** or **Move with limits**.
The HOME/MIN to MAX travel is 16.15 mm (680 steps). DALTUI rounds the entered
distance to the nearest whole step and sends signed steps over the existing motor
command. When EXP reports a valid position reference, DALTUI also checks the
requested destination against 0–680 steps. **STOP MOTOR** interrupts the move
and holds the current winding phase. Press it again to release.
In the MCU's default MANUAL mode, **Jog** and finite **Move CW/CCW** do not supervise optical
limits. MANUAL **HOME** still uses its mapped switch. In OPERATION mode, **Move with limits**
supervises the mapped MIN/MAX switches; **HOME** still uses HOME. Read settings to confirm the
mapping before those actions. The built-in simulator models mode selection and finite steps,
but does not simulate physical optical switch transitions.

In **OBC → Camera**, set **Video duration (s)** (1–60, initially 10), select **Record video**, and watch the USB capture status. **Stop recording** finishes the selected camera's clip early. The OBC also finishes it if the PC disconnects. After **Video saved**, list SCI1 products in Data Transfer and download `USBn_MMDDHHMMSSV.7z`. Open it in 7-Zip with the shared password `slt_dal` to extract `USBn_MMDDHHMMSS.avi`. Finalizing includes encryption and archive verification.

## EXP heater control

Open **EXP → Heater**. The status panel shows all four heater profiles (0–3), each mapped to the heater channel with the same number. Use the four **Profile 0–3** Start/Stop actions to control each profile independently; a stale status triggers a fresh cache read before the action. Start requires the EXP 12 V rail to be ON; switch it on from the manual panel before starting. Select **Profile number** in the profile panel to edit that profile; the corresponding heater channel is shown as read-only. Use **Read limits** and **Read profile** to load MCU settings. The manual panel sets duty, duration, maximum duty, slew and maximum ON time. **Apply limits** writes the selected heater limits; **Set manual duty** runs for the entered duration, and **Manual OFF** stops it. A running or errored profile owns its heater: stop the profile before either manual command. DALTUI checks fresh table-3 status and the EXP MCU enforces the same ownership rule.

The right control panel edits the automatic temperature profile: main and secondary NTC channels, target, allowed NTC difference, overtemperature cutoff, sensor timeout, restart policy, duty slew and PID gains. Temperatures are entered in centi-°C (`3000 cC = 30.0 °C`); the equivalent Celsius value is shown next to each cC field. Gains are entered multiplied by 1000 (`1500` = 1.500). Stop a running profile before **Apply profile**. Use **Resume auto** and **Read status** for the selected profile or the four Start/Stop actions above. The status panel shows applied/requested duty, NTC readings, phase, fault and configuration from FSW's cached RPARAM table 3. FSW housekeeping updates table 3 continuously. DALTUI's **Housekeeping AUTO** round reads that cache together with the other telemetry; in **MANUAL** it reads on **UPDATE**. Opening the Heater page does not issue a separate read. A profile button fetches a fresh state if needed, and a control action schedules one confirmation read. After three seconds without a refresh, the last values remain visible in gray with a `stale` age label; values never received show `n/a`. Status reads use ICD `02/0F` with table ID `3` and do not send UART status commands. Manual and auto controls still use ICD `01/13`, `01/14`, `02/03` and `02/04` over either console or RS-422.

Use Enter to edit/select a field; `<` and `>` switch between the two control panels. `,` and `.` change EXP pages.


## Keys

`[` `]` / `Tab` / `1-6` switch tab · `,` `.` switch page · `<` `>` switch control panel · `k/j` select within that panel · `Enter`/`Space` edit, toggle or run ·
`u` update housekeeping now (live sources) · `f` inject a fault on the current subsystem
(OBC: NTC1 over-temp, EXP: CAN link loss, PDU: TRANS eFuse fault) · `p` pause the simulation (SIM only) · `q` quit.
OBC Reboot, EXP Reset MCU and Reset PDU use a CANCEL/REBOOT or
CANCEL/RESET confirmation dialog, initially on CANCEL. Select with arrows/Tab and press Enter;
Esc cancels. There is no countdown, and opening the dialog sends no command.
OBC Reboot sends `sys_reboot confirm` through DAL extension 01/37 after REBOOT
is selected and confirmed. FSW replies accepted, then requests graceful Linux
reboot after about one second; console and RS-422 disconnect until it returns.
ACK does not mean the reboot has completed. Update FSW and DALTUI together. Other `[ ! ]` controls retain their Y confirmation. Burn request keeps its separate
timed CANCEL/FIRE dialog.

Step-by-step procedures (simulation, rig, running on the board, cross-build with `tools/build-board.sh`) are in the MkDocs site: `mkdocs/docs/operation.md` (`cd mkdocs && mkdocs serve`).

## Update Housekeeping: AUTO / MANUAL

In SYSTEM → Overview → Housekeeping Control, select **Mode** with ↑/↓ and press Enter to toggle **[AUTO]** and **[MANUAL]**.

* **CONTROL ONLY** (`--control-only`): no automatic reads. Only commands selected by the operator are sent; the UPDATE button is disabled.
* **AUTO** (default, or `--poll`): one round of read-only commands every poll interval (CFG, 2 s by default).
* **MANUAL**: nothing is polled. `UPDATE` (select it and press `Enter`, or press `u` on any tab) sends one round
  (14 commands on the console, 13 on RS-422), waits for all replies, then shows `last HH:MM:SS  N/M replies OK  X ms`
  and writes one line to LOG. The raw TC/TM of each command is in the CFG command history. Use it to test commands
  without the flight log scrolling. Control actions (rails, pumps, motors) are still sent when you press them.
* Start in MANUAL with `daltui --manual`. In SIM there is no link, so UPDATE only prints a note.

In **CFG → Configuration**, **HK0 interval** controls OBC CSV logging and **HK1 interval** controls EXP CSV logging. Select a row, press Enter, type whole seconds (1–4294967295) and press Enter to apply. R reads both intervals. Live values come from the OBC reply. The FSW default is 60 seconds per file at each service start. The separate Poll interval controls DALTUI reads.

In OBC → Camera → USB cameras, select the camera, edit Auto Capture Interval (s), then press Auto Capture to enable it. If it shows [READ], press Enter to read the current enabled flags first. The first JPEG is due after one interval. Disable stops future shots. Busy slots are skipped. FSW schedules the captures while DALTUI is disconnected. After an FSW restart, set the interval and enable the schedule again.

## Talking to the flight software

Each request is one `Cmd` (`src/proto.rs`) with two forms: the console text line and the binary
`(type, addr, payload)`. The console translates its text into the same triple, and its `json`
reply carries the TM payload as `payload_hex`, so one decoder serves both transports and
`--compare` can check them byte for byte. Polling runs on a worker thread (`src/link.rs`); the UI
only queues jobs and drains results, so a slow EXP command never blocks the keys.

| Panel | Command (TYPE/ADDR) |
| --- | --- |
| OBC onboard temp, NTC1-4, BME688, PAC U6/U2 | `tm_obc_get` 04/02 |
| EXP NTC0-3, board temperature, BME688, SLF flow | ICD v1.2 `tm_get` 04/00, empty TC / 57-byte TM payload |
| OBC eFuse, USB, MIPI switches; set | `pwr_stat OBC` 01/04; `pwr_en on\|off <global_mask>` 01/03 |
| EXP rails, heaters, IR | `pwr_stat all`, `pwr_en on\|off <global_mask>`; `thm_stat` 01/15, `thm_ctl heater` 01/14 |
| Pumps U11/U15 | `fld_stat` 01/18; `fld_ctl pump` 01/17; `fld_cfg pump detect`/`pump_type` 01/16; `exp_run pump_init` |
| Delivery | `exp_cfg delivery` 02/01 reads and applies configuration or status. `exp_ctl delivery` 02/02 starts or stops the sequence. |
| DRV8910, motors | `rba_stat` 01/1B; `rba_ctl init\|home\|stop\|stop_hold` 01/1A; `exp_run motor5_mode_set`, `motor5_run`, `motor5_move`, `motor5_cfg_set`, `motor5_pwm_freq_set`, `motor5_limits_set`, `limit_cfg_set` 02/0C |
| PDU VOUT, TRANS, inputs, setpoint | `pwr_stat PDU`, `pwr_adj_cfg get\|set` 01/02, `pwr_en on\|off <global_mask>` |
| PDU latched eFuse fault clear | `pdu_fault_clear` 01/1C; PDU refuses while a live fault remains |
| Reset PDU | `sys_rtc_cfg pdu reset` 01/01 restarts the PDU application |
| PDU temperature, mode | `gui_state` (console only) |
| Board online, versions | `sys_info` 01/00 |
| USB camera capture | `uvc_ctl` 01/11, `uvc_stat` 01/12 |
| EXP IR camera | `exp_run camera_config`, `camera_buffer_enable/disable`, `camera_detect`, `camera_init`, `camera_capture`, `camera_status`, `camera_point` 02/0C |

The EXP IR Camera page uses the MCU's 32×24 thermal sensor frame. Enable the selected I2C buffer,
detect and initialize the sensor, then capture. The capture action polls `camera_status` until
the MCU reports a final result and shows its PSRAM object ID. Set **Center X**, **Center Y**
and **Delta**, then choose **Measure temperature**. This queues `camera_point` and reads
a fresh frame in SRAM without requiring a saved capture. Results include the center
pixel and maximum/mean of the inclusive, edge-clipped square. Delta 0 is one pixel.
Temperature is displayed in °C; the MCU sends centi-°C.
An object ID identifies image data held on the EXP MCU. Flight software downloads it to
`images/exp` under `DAL_EXP_DATA_DIR` after a table-6 notification and CRC verification;
the object ID alone is not a Linux image path.
The IR Camera panel shows **Saved image** after the flight software's table-6
snapshot confirms the matching boot ID and object ID were written on the OBC.
The capture action checks for completion automatically; **Read status** checks
again on demand. Use `dat_lst` to browse saved files.
The staged I2C address in **Apply settings** selects an address already programmed on the sensor.
**Program sensor addr** changes the physical address with only that branch enabled; power-cycle
the sensor if the MCU reports `restart_required=1`.

Capture PNG selects the MIPI route and captures through `uvc_ctl` (01/11), and status uses `uvc_stat` (01/12) on both links. RS-422 clients require updated OBC FSW; they poll the
accepted job until PNG saved or failed, even in control-only mode. PNG/RAW files
remain on OBC; use SCI1 Data transfer to download them. EXP temperatures and flows use
native ICD v1.2 `tm_get` in Console and RS-422 modes. EXP reset sends `sys_rtc_cfg exp reset`.
Reset PDU sends `sys_rtc_cfg pdu reset`. Both use explicit button
confirmation. Ranges for pump frequency/voltage and motor speed are the firmware
limits from `flight_console_service.c`.

The rig's EXP model implements the PC CLI replies expected by `exp_cfg` and `exp_ctl`.
If `exp_cfg valve map 0 1 2 3` returns flight error `0x01` in an older rig process,
restart `python3 tools/fsw_rig.py`: its generic `OK` reply does not match the MCU's
`OK pc_valve_conf_channel`. This error is a rejected response, not a valve-map range error.

### Trying it without hardware

```bash
cd ~/Linux_DAL/service/daltui
cargo build --release           # rebuild daltui after source changes
./target/release/daltui --sim   # UI-only simulation; no flight software needed
make -C ../dal_obc_fsw          # rebuild host FSW and console client for the rig
python3 tools/fsw_rig.py        # host FSW + fake EXP/PDU/MIPI; prints CONSOLE, RS422, MIPI_DATA
python3 tools/fsw_rig.py -v     # same, and print the fsw -v log plus the commands it sends to the EXP and PDU
python3 tools/fsw_rig.py -v --quiet-housekeeping  # hide routine FSW/EXP/PDU polling traces
# Restart the rig after editing tools/rig_pc.py; a running process keeps its old model.
python3 tools/fsw_rig.py --periodic-logs off  # show commands and frames; hide routine CSP/PDU polling
python3 tools/fsw_rig.py --periodic-logs on   # show routine CSP/PDU polling again
./target/release/daltui --console <CONSOLE> --rs422 <RS422> --compare
./target/release/daltui --console <CONSOLE>
```

Run the rig and daltui in separate terminals. In Console mode, MIPI capture writes a
synthetic 5120×3840 PNG and its RAW frame under the printed `MIPI_DATA` directory.
Inspect or copy them before stopping the rig; Ctrl+C removes its temporary directory.

On the OBC set `DAL_OBC_RS422_SOCKET=/run/dal/dal_obc_fsw/rs422.sock` in `/etc/default/dal-obc-fsw`
and restart `dal_obc_fsw`. The frame socket serves one client at a time, so daltui keeps a single
connection and closes it when it exits or you change source.

## Simulated behaviour

The sim mirrors the firmware rules from the reference code, so interlocks can be exercised:
heaters and IR need EXP 12 V; burn needs the MOTOR rail, a valid persisted configuration and a fresh five-second arm; pump detect/init/enable need SLN/HD (and the pump type can only change with SLN/HD off); the motor driver needs the MOTOR rail and must be detected then initialized before a jog; a USB capture needs a powered camera; rails refuse to
switch off while a consumer owns them, VOUT needs TRANS (and turning TRANS off drops VOUT),
a PDU fault latches ERROR mode until cleared, heaters trip at 60 °C.

## Where things live

- `src/controls.rs` control tables (add a control here, then handle its `id` in `sim.rs`)
- `src/sim.rs` subsystem state and simulator rules; the structs are shaped like the real telemetry
  and are filled by `src/live.rs` when a real source is selected
- `src/proto.rs` frames, CRC, command builders, payload decoders (with unit tests on captured payloads)
- `src/link.rs` console and RS-422 transports and the worker thread; `src/json.rs` small JSON reader
- `src/live.rs` control id to command (`plan`), reply to model (`decode`/`apply`), polling
- `tools/fsw_rig.py` hardware-free sandbox around the host flight software
- `src/app.rs` state and keys, `src/ui/` drawing


IR LEDs uses three columns with IR 0 above IR 1 in each column:
**Output / EXP** shows the last confirmed applied configuration and live duty,
**Config draft** shows edits, and **Control** has independent EDIT/Set buttons
for Max duty, Duty, PWM, and On time. Each Set writes only that field and reads
back EXP status, including when polling is disabled. Drafts are never overwritten
by status. If confirmation times out, Output retains the last observed values.
IR ON uses the applied duty on EXP. Set Duty while ON changes output without restarting the running timer.
With EXP build 465+, enabled logical duty 0–100% maps to physical PWM 14–100%
(`14 + 0.86*duty`) for AL8834. Manual ON at 0% means 14% PWM; use OFF to stop.
PI positive output uses the same mapping, while zero PI demand is OFF.
Status and max-duty limits remain logical values (25% means 35.5% physical PWM).

Duty and Max duty span 0–100%; maximum defaults to 100%. On time spans 0–5000 ms;
zero stays on until OFF. Changes to On time apply on the next ON. Settings are RAM
only. With EXP firmware build 476 and matching OBC FSW, Set config applies all four staged IR fields in one A2 request. Individual Set actions update one field. The control header shows the one-based ICD index alongside the physical channel. Read status requests `thm_cfg get` and `thm_stat`.

### IR camera point measurements

The status cards show **Max temperature** and **Max position** for the latest
completed capture, updated by the automatic capture-status follow-up even with
background polling disabled. These fields require EXP firmware with
`CAMERA_PEAK` support; older firmware leaves them unavailable.

**Point measurement** uses **Center X** (0–31), **Center Y** (0–23), and **Delta**
(0–31 pixels). The square includes both endpoints and is clipped to the image
edges: center (10,10), delta 2 measures (8,8) through (12,12); center (0,0),
delta 2 measures (0,0) through (2,2). Delta 0 measures a single pixel.
**Measure max** and **Measure average** report **Point max** and **Point average**
on the status card. Changing the region or capturing a new frame clears these
point results. Neither measurement takes a new capture; capture again for a new
sample. Average measurement requires the new EXP firmware's optional `mean` mode.

### Burn request confirmation

On **Burn wire**, each wire has **Set config**, **Read status**, and **Burn request [RUN]**.
Burn request opens a five-second dialog with **CANCEL** selected by default and
sends the internal arm request for that wire. Use arrows or Tab to select CANCEL
or FIRE, then Enter; Esc cancels. FIRE requires a matching, unexpired arm
confirmation. Waiting for arm confirmation does not restart the dialog timer.
The countdown uses monotonic wall time, including while simulation is paused.
Timeout and cancellation close the dialog and send the internal abort/disarm
command. Neither can fire. Navigation cannot change wire or page while the
dialog is open. The Overview Burn request shortcut uses the same dialog.

### EXP automatic IR temperature monitor

With EXP firmware build 456 or later, use **Start monitor temp** and
**Stop monitor temp** for each camera in EXP > IR Camera. Monitoring defaults to
OFF after boot and reconfiguration. Start accepted during Initialize is preserved. When started, EXP's Camera worker
samples that initialized camera at the configured interval (10 seconds by default) independently of DALTUI.
Stop prevents new samples and cancels the active monitor read at the next I2C/conversion boundary (`stopping...`, then `stopped`); it preserves the last successful temperatures. Capture image can queue behind an in-progress monitor read; the
monitor no longer causes an immediate BUSY refusal. Capture and point requests run
before the next periodic sample, so monitoring can remain enabled. The last measured values remain visible.
Monitoring uses internal RAM and does not publish/store an image in PSRAM.
Existing branch-enable/address rules apply: enable both branches only with
verified distinct sensor addresses. Configure and Initialize each camera first.

Run DALTUI with `--poll` to retrieve `camera_status 0/1` each housekeeping round.
EXP > IR Camera starts with `Auto monitor`, `Average temp`, `Max temp / pos`, and `Min temp / pos`, in that order.
Whole-frame statistics follow the latest acquisition; point/window results and saved image IDs are displayed separately.
The last successful temperatures stay visible regardless of age. Status reports
initialization, disabled I2C buffer, sensor restart, or read errors directly;
there is no STALE state. Before the first successful sample temperatures are n/a.
`--manual` retrieves the same cached values on UPDATE or Read status.
Use a terminal at least 120 columns by 46 rows for all camera/transfer rows.
The sampling cadence can slip during manual work or sensor timeouts.

### Reset EXP

In EXP → Overview, select **Reset EXP** in the **Reset** group. The confirmation
dialog opens on CANCEL. Select RESET and press Enter to send
`sys_rtc_cfg exp reset` through Console or RS-422. Read EXP status after
startup to confirm recovery.

### Native ICD v1.2 sensor configuration

EXP → Sensor reads effective BME688 and LSM6DSOX configuration through `01/05`.
GET has no payload and returns both sensors in eight packed bytes. Draft edits
stay local; each Set command submits only one sensor/parameter group and updates
status from verified FSW readback. Read BME/IMU status uses `01/06` with a one-byte
selector. Use a matching FSW build; older FSW does not implement these endpoints.
See `../dal_obc_fsw/docs/icd-v1p2-console-mapping.md` for exact layouts and limits.

Native ICD v1.2 power/thermal update: power polling now sends one aggregate
`pwr_stat all` request (one-byte TC, at most 168-byte TM). Thermal status
requires eight payload bytes, including two reserved zero bytes. Update the OBC
FSW and DALTUI on OBC/Pi together; the older power board/mask request is rejected.


### OBC → Data transfer (ICD v1.2)

DALTUI reads the complete ASCII basename from the 20-byte filename field of the native `dat_sel` reply. New OBC filenames occupy at most 19 bytes including the extension. The file category and naming convention identify the source folder under the data root. A basename occupying all 20 bytes needs no terminator. A valid unfamiliar SCI basename is downloaded under sci1 or sci2. Names longer than 20 bytes cannot be represented in native metadata.

Use List files → Select file → Download file → optional Mark selected → Deselect file.
The status panel shows OBC counts and selected metadata, transfer progress, CRC32 and local filename.
Read next chunk transfers one sequential chunk; Pause download stops after the pending chunk.
Download resumes until completion. Delete selected file requires explicit confirmation and never runs automatically.

`dat_sel` now sends seven bytes (U8 type, U32 index, U16 chunk size); update OBC FSW with DALTUI.
Chunks are 1–32768 bytes. Empty files have zero chunks. Downloads mirror the OBC
relative path under `./data` on the client machine, or `$DAL_TUI_DOWNLOAD_DIR`:
`logs/hk`, `images/exp`, `images/usb`, `images/mipi`, `logs/lwl`.
The final basename is identical to the source, with no prefix or suffix; existing
destinations are rejected rather than renamed or overwritten. Partial files retain `.part` and final
files are published only after size/CRC32 verification. RS-422 has a 2000 ms deadline for each complete frame from START. At selection the requested payload is capped to one second of wire time at the configured 8N1 baud rate, including the seven framing bytes. After two unsuccessful retries, an automatic download reselects the same file with half-size chunks (down to 512 bytes), checks its name, category, index, size and CRC32, and resumes at the confirmed byte offset. If the link still fails at the minimum size, press Download file to continue in the same session. After restarting DALTUI, list and select again. A fresh download preserves an earlier partial file by using a numbered temporary filename.
Only one file-transfer client may use the OBC selection at a time. Simulation does not download files.

The DAL native integration profile authorizes HK and self-test CSV in category 0 and USB 7z (JPEG or AVI), legacy AVI, MIPI RAW/PNG and IR BIN in category 1 as product-format exceptions to ICD rev 1.2 p. 35. Category 2 includes binary LWL logs. Every product uses the same indexed chunks and file CRC32. The native RTC supports read and set only. Reboot and reset use the local OBC console.


### Windows x64 terminal client

Prebuilt package: `target/windows-x64/daltui-windows-x64.zip`.
Extract it and open PowerShell in the extracted folder:

```powershell
.\daltui.exe --sim
.\daltui.exe --rs422 COM3 --baud 921600 --poll
```

Use the actual USB-RS422 COM port (including COM10+). No `TERM` variable is needed.
Windows supports simulation and physical COM serial, not Linux console/frame sockets.
Local-console-only controls remain unavailable over RS-422.

Build from Linux with Rust, MinGW-w64 x64 GCC/binutils, and Python 3:

```sh
tools/build-windows.sh
# Or from Linux_DAL: make -C service daltui-windows
# Custom compiler: WINDOWS_CC=/path/to/x86_64-w64-mingw32-gcc tools/build-windows.sh
```

Build natively from PowerShell with Rust + MSVC C++ Build Tools/Windows SDK:

```powershell
.\tools\build-windows.ps1
```

Both scripts package EXE/README/SHA256SUMS under `target/windows-x64/`.
The Windows dependency is target-specific; the Linux transport is retained.
For downloads, set `$env:DAL_TUI_DOWNLOAD_DIR` to a writable local NTFS folder;
otherwise files go to `.\data` with the same subdirectories as on the OBC.
Existing CRC-verified publication uses hard links.
See [Windows setup and build guide](../dal_obc_fsw/docs/daltui-windows.md).
The Windows GNU build is cross-compiled; physical Windows adapter testing remains required.

PDU status: `pwr_stat` uses schema/report 0x0200|report, K source records and a 16-byte PDU trailer (184 bytes for all). TRANS OFF shows TPS NOT POWERED; invalid values show N/A. Temperature/mode/TPS now update over physical RS-422 too. Update FSW and clients together.

## ICD v1.2 payload alignment

Use this build with the matching OBC flight-software deploy package. Native ICD
commands retain the PDF lengths and uptime ACKs. DALTUI uses separate DAL
extensions for selected profile GETs, board power masks and detailed motor,
pump and capture jobs; these extensions no longer overload native ICD addresses.
See the [payload contracts](../dal_obc_fsw/docs/icd-v1p2-payload-contracts.md).

### Fresh EXP point/window temperature

Use the matching EXP firmware with `camera_point` support and this DALTUI build.
In EXP > IR Camera, initialize the sensor, edit X/Y/Delta and run **Measure temperature**.
The status card shows **Point (x,y,d)**, **Point center**, and **Point max / avg**.
The command is asynchronous; DALTUI polls `camera_status` even in control-only mode.
The window clips to x=0..31 and y=0..23. Changing draft coordinates preserves the
previous result and its measured coordinates until a new request completes.
The former separate Measure max/Measure average actions and width/height ROI CLI
are removed. Whole-frame statistics and retained image IDs remain separate from point results.

### IR monitor update interval

Each IR Camera control provides **Monitor interval [EDIT]** (whole seconds,
1–3600, default 10) and **Set monitor interval [RUN]**. Editing changes only the
local draft; Set sends `camera_monitor_period <camera> <seconds>` through EXP_RUN
and reads back `period_ms`. Auto monitor shows the actual interval from EXP.
The value can change while monitoring or saving an image, without reinitializing
or stopping. Each camera has an independent interval. It is runtime-only and
returns to 10 seconds on EXP restart/Reset defaults; Initialize and Start/Stop
preserve it. Requires EXP build 460 or later. It does not change sensor refresh
rate or DALTUI housekeeping polling. The next read is scheduled a full new
interval from Set; active acquisition is allowed to finish.

### IR camera point-temperature PI heating

Requires EXP build 464+. Camera 0 controls LED 0; Camera 1 controls LED 1.
Both Control and Status cards follow Config → Capture image → Temperature control.

1. Enable 12V_EXP and the camera I2C buffer; apply camera settings and initialize.
2. Edit Point (x,y), Target temp, Overtemp, PI max duty, PI Kp and PI Ki.
   Coordinates are zero-based: x=0..31, y=0..23. Gains use milli units (1000=1.000).
3. Press **Set config** to send the draft to EXP. This does not start heating.
4. Press **Start** to immediately request heating with the confirmed configuration.
   Start never sends an edited draft. It enables monitoring and waits for a fresh
   matching point sample before applying nonzero duty.
5. **Stop** stops only this pair's LED. Monitoring and the other pair continue.
   Stop and wait for STOPPED before applying another configuration.

Feedback is the exact configured pixel in the existing monitor frame; global
minimum/average/maximum remain available. The same frame's global maximum trips
Overtemp. Point changes invalidate the old point until a matching frame arrives.
Status shows confirmed settings, independently of unsent edits.
Monitor interval defaults to 10s; the console can change it with
`exp_camera_monitor_period <camera> <seconds>`. The UI preserves confirmed
feedback timeout/rise limit when applying settings (otherwise defaults 30s/5% per s).
Timeout must exceed interval + 1s and actual acquisition latency.
Camera errors, stopped monitoring, feedback timeout, power faults and overheating
turn output off. Profiles are RAM-only. Closing DALTUI or stopping OBC FSW does
not stop heating; send Stop to each active pair.

### EXP Overview NTC telemetry over RS-422

AUTO polling and manual UPDATE include native ICD v1.2 `tm_get` (04/00) in both
Console and RS-422 modes. Its 57-byte payload carries EXP NTC0..3 at payload
offsets 15/17/19/21 (frame offsets 20/22/24/26), signed little-endian I16 in
0.01 °C. These readings feed EXP > Overview, independently of OBC NTC1..4 from
`tm_obc_get` (04/02). The same native reply supplies EXP board, BME and flow data.
No console-only `gui_state` call or additional EXP capture/read is needed.

`0x8000` is unavailable and displays n/a; valid negative values and real 0 °C
are preserved. Partial system status does not hide valid NTCs. Invalid length,
native error or transport failure clears the affected EXP telemetry instead of
retaining a stale reading. Control-only mode still needs explicit UPDATE/manual
or `--poll` for automatic collection. No new ICD payload fields or schema are added.

Burn wire power: both BURN 0 CONTROL and BURN 1 CONTROL start with
**Power → Motor power [ON/OFF]**. This is the same shared MOTOR 12 V rail as
EXP Overview and Motor, using native ICD `pwr_en on 0x400` or `pwr_en off 0x400` (01/03).
Turning the rail ON does not arm or fire a wire. Burn request keeps its separate
CANCEL/FIRE confirmation; the existing MCU power-ownership interlocks govern OFF.

OBC BME688 **Gas resist** is the compensated gas resistance in **Ohm**, not
a percentage or IAQ value. Missing/invalid gas samples show `n/a`; humidity
continues to use `%RH`. The FSW wire payload remains unchanged.

## EXP → Delivery_cfg: Primer / Dose / Delivery

The editable process parameters are Vprime (default 100 uL), Vdrop
(default 23 uL), Delivery time (default 1000 ms), common per-step Timeout
(default 3000 ms), and Inter-step delay (default 10 ms). Vgen1 and Time/Volume mode have been removed. B2 measures
Vdrop directly; no fixed volume is added. Hardware frequency/amplitude remain
separate drive settings.

Choose physical V1/V2, P1 water pump, P2 and P4 air pumps, and F1, then Apply configuration.
Start B1: open both valves, start P1 and P4, detect liquid, integrate Vprime, stop both pumps;
close both valves. Water already present is accepted without a prior air event.
Start B2 after B1 DONE: open both valves, start P1 and P4, measure Vdrop, stop both pumps,
close V1 and V2. Start B3 after B2 DONE: V1 and V2 closed, P2 ON for
Delivery time, then OFF. B3 does not depend on flow readiness.

Choose the individual buttons or **Run all steps**. In automatic mode EXP waits the configured delay after B1 and B2 have closed both valves. Each step shows its own MCU state;
the status panel identifies the current step and phase. Timeout starts at each
step request, including preparation/valves/water detection. On Timeout or STOP,
stop the pump and close valves; wait for busy=0. The next allowed step resets
to B1 after failure, STOP or Apply. Editing changes only the draft; QUEUED is not
completion. Update EXP firmware, FSW and DALTUI together. See
`dal_obc_fsw/docs/exp-dosing.md` for commands and exact semantics.

## EXP → Flow sensors

Two EXP-owned flow channels use zero-based indices 0/1 and addresses 0x0A/0x0B.
Enable/disable via Sensor Manager, initialize, stage water/IPA calibration then
Set calibration, read status/cached samples/identity, or queue Acquire sample.
Requests are polled to DONE/terminal error; queued is never physical completion.
The status shows signed µL/min, °C, validity, desired/applied enable, MCU mode,
product/error and sample-matched air/high-flow/smoothing flags. Periodic data
comes from cached `exp_csp_snapshot 2`; CLI details are read on request, with no
extra acquisition task. Flow samples are available live in the EXP panel. Update OBC FSW and DALTUI together. The current EXP Flow Service CLI
is required; some older firmware documentation incorrectly labels channels 1/2.
See `dal_obc_fsw/docs/exp-flow-sensors.md` for the complete workflow.

Flow sensors layout and controls
Flow and Temperature occupy separate, stable rows for both measurements and n/a.
Both Enable and Disable remain visible and selectable. Enable is dimmed gray when
MCU-applied enable is true; Disable is dimmed gray when it is false. Unknown state
leaves both in their normal colors. This matches the camera buffer button style.

### MIPI result priority during polling

With `--rs422 ... --poll`, MIPI status queries bypass queued housekeeping reads
and are issued once per second after the previous status reply. There is at most
one outstanding MIPI request. Explicit operator commands retain higher priority;
the current serial exchange always finishes before another frame is sent.
While a MIPI job is active, background reads requiring direct EXP/PDU transactions
are postponed. Already queued slow reads are locally skipped and excluded from
housekeeping success/error counts. Fast OBC/cache reads continue; the full polling
set resumes after completion, rejection or timeout. Explicit operator reads are
preserved. A transient status transport error triggers another status read. This scheduling change needs only a rebuilt
DALTUI client; it does not change FSW or RS-422 frame/payload definitions.

### EXP Collection_cfg

In **EXP**, use `.` or `,` to reach **Collection_cfg** (between Delivery_cfg and IR LEDs). **Read status** shows the phase, firmware error and transport.
**Start collection** asks for confirmation. **Stop collection** requests that
EXP stop the pumps and park the collection path. The panel distinguishes an
accepted command from the subsequent EXP phase. If the outcome is unconfirmed,
read status before trying again.

Use **Hardware** to select two distinct valve outputs and two distinct U15
pump channels for Pump 3 and Pump 5. Set frequency and voltage in the
**Pump U11 / Pump U15** panels for both Collect and Delivery. **Auto-stop after**
is in seconds (0 = manual). The timer starts when EXP enters COLLECTING, independently
of DALTUI or OBC. Apply is accepted only in STANDBY with Delivery idle. Use
**Read configuration** to verify the EXP values without replacing the draft.
Configuration resets on EXP reboot. F2 is fixed.

Collect requires `--rs422` with matching OBC FSW and EXP
firmware that exposes the Collect commands over RGOSH. DALTUI uses `fld_ctl`
for Start/Stop, `fld_cfg` for results and phase, and `fld_stat` for normal
fluidic readback. FSW handles CAN as
primary and CSP/KISS over RS-485 as backup. Simulation does not actuate or
simulate the Collect sequence.

### SYSTEM → Experiment

On SYSTEM, → or `.` moves through Overview → Delivery → Collect → Overview.
Use ← or `,` to move back. Configure the pumps,
valves, flow sensor, motor limits and driver on EXP first. Motor 1 must be in OPERATION
with a valid reference at HOME. Power the LEV FPGA on OBC and select phase correction,
points per segment and frame interval. The SYSTEM plan uses those LEV settings.

Within Experiment, use ↑/↓ to select a field and Enter to edit.
Select **LEV starting Position (X Y Z:mm)** or **LEV ending Position (X Y Z:mm)** and press Enter.
In the dialog, enter X, Y and Z in separate columns, with up to three decimal places.
Use Tab or ←/→ to change columns, Enter to save all three coordinates and Esc to cancel.
Collect takes its starting position from the last completed Delivery.
The RBA target follows Delivery start Z or Collect end Z, in the LEV coordinate system.
Enter a nozzle Z from 26.285 mm (680 steps) to 42.435 mm (HOME, 0 steps).
RBA uses the nearest motor step and LEV uses the nearest 0.1 mm on the wire.
The Delivery destination can be outside nozzle travel. Collect Time is entered in milliseconds.
Choose Start and press Enter again to confirm. The OBC sequences the run
independently of the terminal. Status shows the run ID, phase, elapsed time, fault and
age of the last report. Press `r` to refresh. Motion completion and fluid state come from
hardware telemetry. Confirm droplet presence visually where required.

Delivery goes to the dispensing point, holds the static trap, runs B1–B3, homes RBA
and moves the trap to the destination. Collect inherits that confirmed destination,
positions RBA at the collection end, moves and holds the trap there, then starts suction.
**Collect Time (0 = Unlimited / ms)** starts at the first confirmed COLLECTING report.
For 1–86400000 ms, the OBC stops suction at the deadline, verifies STANDBY and homes RBA.
Zero disables the OBC deadline. Set EXP → Collection_cfg → Auto-stop after to 0 as well
for continuous suction. The OBC monitors Collect until operator Stop or a fault. Stop cancels the remaining steps and leaves recovery or
homing to the operator. After an OBC FSW restart a new Delivery must establish a handoff.
