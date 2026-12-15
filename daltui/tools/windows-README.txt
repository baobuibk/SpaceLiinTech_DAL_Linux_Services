DALTUI for Windows x64 (terminal application)

OBC > LEV: Start trap holds at the entered coordinates in mm from the array
center. Start move moves the held trap to its destination and keeps holding.
Install matching DAL deploy on the OBC. Read status verifies FPGA output.
Move trap defaults to 401 points, 40 ms between frames. LEV uses 60 mm array spacing. See deploy/LEV_ICD.md.

EXP > Flow sensors: two real EXP Flow Service channels (0/1, I2C 0x0A/0x0B).
Enable/initialize, select water/IPA then Set calibration, read cached status/data,
or Acquire sample. Requests are followed to completion; QUEUED is not DONE.
Periodic CSP data shows signed uL/min, Celsius, validity and enable metadata.
Read cached sample for sample-matched air/high-flow/smoothing flags.
Flow samples are available live in the EXP panel. The current EXP Flow Service firmware is required.

CFG > Configuration: select HK0 interval (OBC) or HK1 interval (EXP), press Enter,
type the interval in seconds and press Enter to apply. R reads both values.
The OBC starts with 60 seconds per file.

In OBC > Camera > USB cameras, select the camera, edit Auto Capture Interval (s), then press Auto Capture to enable it. If it shows [READ], press Enter to read the current enabled flags first. The first JPEG is due after one interval. Disable stops future shots. Busy slots are skipped. FSW schedules the captures while DALTUI is disconnected. After an FSW restart, set the interval and enable the schedule again.

Extract this entire ZIP to a writable folder. Open Windows Terminal or PowerShell
in that folder. Do not run the Linux/Pi binary on Windows.

Simulation (no hardware required):
  .\daltui.exe --sim

Physical RS-422 (replace COM3 with the adapter's port in Device Manager):
  .\daltui.exe --rs422 COM3 --baud 921600 --poll

COM10 and higher are supported. Serial settings: 8 data bits, no parity,
1 stop bit, no hardware/software flow control. The USB-RS422 driver must support
921600 baud. Close other programs using the same COM port. OBC FSW stays running.

Housekeeping starts in AUTO. Use --manual for UPDATE on request or --control-only
to disable housekeeping reads at startup. Press Enter on SYSTEM > Overview > Mode
to switch AUTO/MANUAL. Right or period cycles through Overview, Delivery, Collect, then
Overview. Left or comma moves back.
On SYSTEM > Experiment, press Enter on LEV starting Position (X Y Z:mm) or LEV ending Position (X Y Z:mm).
Enter X, Y and Z in the three columns. Tab or Left/Right selects a column,
Enter saves the position and Esc cancels. Collect inherits its start from Delivery.
RBA follows Delivery start Z or Collect end Z. Enter 26.285 mm (680 steps) to
42.435 mm (HOME). XYZ accepts three decimals. LEV rounds to 0.1 mm.
Press Enter on Collect Time to enter milliseconds. Set Collect Time and EXP > Collection_cfg > Auto-stop after to 0
for continuous suction. Select Stop in SYSTEM > Collect to end the run.
The Windows client supports simulation and physical COM ports. --console and
--compare use Linux Unix sockets and are not available on Windows.

Use a terminal at least 120x40 (120x46 for the IR Camera page). Exit with q.
No TERM environment variable is required on Windows.

OBC > Data transfer mirrors the source path under .\data in the working directory:
  .\data\logs\hk\SOURCE_NAME       (HK)
  .\data\images\exp\SOURCE_NAME    (EXP images)
  .\data\images\usb\SOURCE_NAME    (USB images)
  .\data\images\mipi\SOURCE_NAME   (MIPI images)
  .\data\logs\lwl\SOURCE_NAME      (LWL logs)
  .\data\logs\pc\SOURCE_NAME       (PC logs)
Completed files keep the exact source basename, with no prefix or suffix.
An existing destination is rejected, never automatically renamed or overwritten.
To choose a destination in PowerShell:
  $env:DAL_TUI_DOWNLOAD_DIR = "$env:USERPROFILE\Downloads\DAL"
  .\daltui.exe --rs422 COM3 --baud 921600 --poll
Use a local NTFS destination: verified downloads are published using a hard link.
During Download file, DALTUI can reduce the chunk size and resume automatically after repeated RS-422 errors. If paused, press Download file again in the same session. Wait for "DONE: saved, CRC32 verified". Partial files retain .part.
Use only one file-transfer client at a time.

DALTUI reads the complete ASCII basename from the 20-byte filename field of the native dat_sel reply. New OBC filenames occupy at most 19 bytes including the extension. The file category and naming convention identify the source folder under the data root. Legacy names that fill the field cannot be recovered through this interface.

File types: HK (0) housekeeping, SCI1 (1) images, SCI2 (2) LWL/PC logs.
Update OBC FSW to the matching ICD v1.2 build (dat_sel uses a U32 file index).
This Windows client does not require changes to EXP firmware.

Build validation is performed by cross-compilation and automated tests; physical
Windows USB-RS422 acceptance must be checked with the actual adapter and OBC.

PDU status requires the matching OBC FSW with the 16-byte PDU trailer
(pwr_stat all payload 184 bytes). Temperature, mode and TPS state update over COM.
TRANS OFF is NOT POWERED, not a communication fault. Invalid values show N/A.

This build uses the ICD v1.2 native payload lengths and separate DAL job/query
extensions. Update dal_obc_fsw on the OBC from the matching deploy package.

EXP IR Camera point measurement requires EXP firmware build 457 or later.
Edit Center X, Center Y and Delta, then Measure temperature. The fresh SRAM-only
read returns center/max/average and creates no PSRAM image. Capture and point
requests can run while monitoring remains enabled.

EXP build 458 or later: monitor samples each camera every 10 s. Stop cancels
the active monitor read at driver boundaries and preserves the previous sample.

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

## EXP → Delivery_cfg: Primer / Dose / Delivery

The step parameters are Vprime (default 100 uL), Vdrop
(default 23 uL), Delivery time (default 1000 ms), and common per-step Timeout
(default 3000 ms). Vgen1 and Time/Volume mode have been removed. B2 measures
Vdrop directly; no fixed volume is added. Hardware frequency/amplitude remain
separate drive settings.

Choose physical V1/V2, P1 water pump, P2 air pump and F1, then Apply configuration.
Start B1: open both valves, start P1, detect liquid, integrate Vprime, stop P1;
close both valves. Water already present is accepted without a prior air event.
Start B2 after B1 DONE: open both valves, start P1, measure Vdrop, stop P1,
close V1 and V2. Start B3 after B2 DONE: both valves closed, P2 ON for
Delivery time, then OFF. B3 does not depend on flow readiness.

Run each step manually or select Run all steps. EXP waits the configured inter-step delay (default 10 ms) after closing both valves in B1 and B2. Each step shows its own MCU state;
the status panel identifies the current step and phase. Timeout starts at each
step request, including preparation/valves/water detection. On Timeout or STOP,
stop the pump and close valves; wait for busy=0. The next allowed step resets
to B1 after failure, STOP or Apply. Editing changes only the draft; QUEUED is not
completion. Update EXP firmware, FSW and DALTUI together. See
`dal_obc_fsw/docs/exp-dosing.md` for commands and exact semantics.


Flow sensors layout and controls
Flow and Temperature occupy separate, stable rows for both measurements and n/a.
Both Enable and Disable remain visible and selectable. Enable is dimmed gray when
MCU-applied enable is true; Disable is dimmed gray when it is false. Unknown state
leaves both in their normal colors. This matches the camera buffer button style.


MIPI capture over physical RS-422
Requires updated OBC flight software with the matching camera-family payloads on uvc_cfg 01/10, uvc_ctl 01/11 and uvc_stat 01/12.
Run: .\daltui.exe --rs422 COM30 --baud 921600 --poll
Open OBC -> Camera, select MIPI Camera 1/2 and Sensor 0..3, switch Power (selected) ON, then press Capture PNG.
OBC runs RAW capture and PNG conversion in the background. DALTUI follows the
job until Saved or Failed, including in control-only mode. The result is saved
on OBC, not downloaded automatically. Use OBC -> Data transfer, SCI1 to retrieve.
The capture/conversion deadline on OBC is 600 seconds. For failure details:
journalctl -u dal_obc_fsw -n 100 --no-pager | grep MIPI

MIPI with --poll (priority scheduling)
MIPI result queries run between housekeeping exchanges, once per second after
the preceding query finishes, with at most one queued/in-flight query. Operator
commands have priority over MIPI result queries; background housekeeping follows.
While a MIPI route/capture job is active, direct EXP/PDU background reads are
postponed, including those already queued. Fast OBC/cache reads continue. The
full housekeeping set resumes after Saved, Failed, rejection or job timeout.
A transaction already in progress is allowed to finish; RS-422 frames are never
interleaved. Explicit operator-requested slow reads remain available.
A status transport error is retried rather than treated as a failed capture.
Install matching OBC flight software and DALTUI builds.

USB videos: download USBn_MMDDHHMMSSV.jpg from SCI1 and open it in 7-Zip with password slt_dal to extract the AVI.
USB still photos: download the .jpg from SCI1. Open in 7-Zip with password slt_dal to extract the original JPEG with EXIF.
