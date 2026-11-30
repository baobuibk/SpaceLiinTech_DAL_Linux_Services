# Run DALTUI

DALTUI is the terminal interface for OBC, EXP, and PDU. Run it with the built-in simulator, against a host flight-software rig, on the OBC, or on an external computer connected by RS-422. Use a terminal of at least **100×35** cells (120×40 recommended). The source and detailed operation guide are in `service/daltui/` and `service/daltui/mkdocs/docs/operation.md`.

## Simulate on the build host

Build the host binary, then start the UI-only simulator:

```sh
cd ~/Linux_DAL/service/daltui
cargo build --release
./target/release/daltui --sim
```

`--sim` needs no flight software or devices. To exercise the real flight-software command path with simulated EXP, PDU, and cameras, use the rig in two terminals:

```sh
# Terminal 1: build the host flight software, then keep the rig running.
make -C ~/Linux_DAL/service/dal_obc_fsw
cd ~/Linux_DAL/service/daltui
python3 tools/fsw_rig.py -v --quiet-housekeeping | tee /tmp/rig.out
```

```sh
# Terminal 2: connect to the path printed as CONSOLE by the rig.
cd ~/Linux_DAL/service/daltui
./target/release/daltui --console "$(awk '/^CONSOLE / {print $2; exit}' /tmp/rig.out)"
```

The rig also prints an `RS422` Unix socket for testing binary frames locally:

```sh
./target/release/daltui --rs422 "$(awk '/^RS422 / {print $2; exit}' /tmp/rig.out)"
```

Its temporary sockets and images disappear when you stop the rig with Ctrl+C. `-v` prints flight-software RX/TX logs; `--quiet-housekeeping` hides routine device polls.

## Run on the OBC beside flight software

The complete deploy package builds the ARM binary with the Yocto SDK and
installs it together with flight software:

```sh
cd ~/Linux_DAL
make -C service deploy             # DALTUI_SDK_DIR=/path/to/sdk if needed
scp -r service/deploy root@<board-ip>:/home/root/
ssh root@<board-ip> 'make -C /home/root/deploy install'
```

Start or verify `dal_obc_fsw`, then run DALTUI through its **local console socket**:

```sh
ssh root@<board-ip> 'systemctl status dal_obc_fsw; ls -l /run/dal/dal_obc_fsw/console.sock'
ssh -t root@<board-ip> 'TERM=xterm-256color /home/root/tools/bin/daltui --console /run/dal/dal_obc_fsw/console.sock'
```

If the service is stopped, start it on the board with `systemctl start dal_obc_fsw`. The console socket is mode `0600`, so run DALTUI as root. Pass `--console` explicitly: without a reachable socket, DALTUI can start in simulator mode. Live DALTUI defaults to control-only: no automatic queries are sent. Use `--manual` to allow one housekeeping round when you press `u`, or `--poll` for automatic reads. On the board, control actions affect real hardware.

### Use the RS-422 frame socket on the same OBC

The frame socket is disabled by default. On the board, add this line to
`/etc/default/dal-obc-fsw` (keep the existing debug, port, and data settings),
then restart flight software:

```sh
DAL_OBC_RS422_SOCKET=/run/dal/dal_obc_fsw/rs422.sock
```

```sh
systemctl restart dal_obc_fsw.service
test -S /run/dal/dal_obc_fsw/rs422.sock && ls -l /run/dal/dal_obc_fsw/rs422.sock
TERM=xterm-256color /home/root/tools/bin/daltui --rs422 /run/dal/dal_obc_fsw/rs422.sock
```

Run these commands as root: the socket has mode `0600`. `--rs422` sends the
same `A5…CRC16` ICD frames as an external ground PC; it does **not** open
`/dev/ttyS1` itself. Flight software continues to serve the physical RS-422
port in parallel. The frame socket accepts one client at a time. Use
`--manual` with DALTUI to request one housekeeping update using `u`; the default
control-only mode sends no automatic reads. Use `uvc_cfg` for an explicit MIPI route, `uvc_ctl` for automatic routing and capture, and `uvc_stat` for the result on either link.

## Run from an external host over RS-422

Connect a USB–RS-422 adapter on the host to the OBC RS-422 lines. The flight software owns `/dev/ttyS1` on the OBC. With `dal_obc_fsw` running, build and start DALTUI on the **external host**:

```sh
cd ~/Linux_DAL/service/daltui
cargo build --release
./target/release/daltui --rs422 /dev/ttyUSB0 --baud 921600
```

The serial link uses 921600 baud, 8N1, and no flow control. Substitute the actual adapter device and ensure your host user can open it. DALTUI sends the ICD `A5…CRC16` frames and receives telemetry on the same serial link. The Unix `console.sock` and optional `rs422.sock` are local to the OBC and cannot be opened from an external host. OBC → Camera supports MIPI route and capture over physical RS-422. Check the **CFG** page for link status and command history.

## Collect OBC files

See [Thu thập file trên OBC bằng DALTUI và command](obc-file-collection.md) for the OBC → Data transfer workflow, Pi download folders, console commands and RS-422 command-client downloads.

## Windows terminal

Use the Windows x64 executable with `--rs422 COM3` or `--sim`. See [Windows setup and EXE build](daltui-windows.md) for the package, optional build target and PowerShell commands.

### IR temperature monitor interval

In EXP > IR Camera, each camera control has **Monitor interval [EDIT]** (1–3600 s,
default 10 s) and **Set monitor interval [RUN]**. EDIT only changes the draft.
RUN sends `exp_run camera_monitor_period <camera> <seconds>` and reads back status.
Auto monitor displays the actual returned interval, not the draft. Set works
while monitoring or storing a captured image. Start/Stop and Initialize preserve
the interval; EXP restart/Reset defaults restores 10 seconds (no FRAM write).

On the OBC console:

```sh
dal_flight_console exp_camera_monitor_period 0 30
dal_flight_console exp_run camera_status 0
```

Physical RS-422 clients use the same 02/0C gateway command and reply envelope.
This monitor interval is independent of the sensor refresh rate and DALTUI's
housekeeping polling interval.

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

### EXP Overview NTC on Console and physical RS-422

Use `--poll` or manual UPDATE to read standard ICD v1.2 `tm_get` (04/00).
EXP NTC0..3 are I16 little-endian centi-°C at payload offsets 15/17/19/21 in
the fixed 57-byte reply. The client shows `0x8000` as n/a and preserves negative
and zero readings. Board/BME/flow use the same cached telemetry reply; OBC NTCs
remain separate under 04/02. This replaces dependence on console-only gui_state
for EXP Overview. No FSW protocol or EXP firmware change is required.
