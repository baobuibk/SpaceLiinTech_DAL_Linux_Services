# DAL USB camera capture

The `target` build embeds the Python helper, camera map and the single-shot
adaptation of `linux_DAL_ref/usb_cam/chup_yocto.sh` in a shell wrapper at
`build-target/usb_cam`. `deploy` stages it at `service/deploy/usb_cam/usb_cam`.

```sh
make -C service/usb_cam target
make -C service/usb_cam deploy
```

The service-level `make -C service deploy` also stages this command. Install
the staged helper at `/home/root/tools/bin/usb_cam` on the OBC. It needs Python
3, Bash 5+, `v4l2-ctl`, `uvcvideo`, awk, coreutils or equivalent BusyBox
utilities, and access to the USB camera GPIO controls.

The bundled map is in `files/usb-cam.json`. The board's SEL1–SEL0 positions
`00`, `01`, `10`, and `11` select cameras 1–4, respectively. Because the JSON
stores `[SEL0, SEL1]`, its entries are `[0,0]`, `[1,0]`, `[0,1]`, and `[1,1]`.
An external map can be supplied with `--config` without rebuilding. The
program leaves selected camera power and switch state in place after use.
The switch OE is active low: the command sets `en_switch_usb=1` while changing
SEL0/SEL1. A powered and enabled route with matching select pins and a live UVC node is reused. When switching, the helper then sets `en_switch_usb=0` and checks it before using the camera.

The flight software's `uvc_cfg <camera> set led_pwm <0..100>` stores CAMERA_LED
duty in byte 31 of that camera's 32-byte profile (field mask bit 12). The
`usb_cam` tool preserves this field while applying and reading V4L2 settings;
it does not control PWM itself. During `uvc_ctl <camera> capture <request_id>`,
the flight software sets PWM before invoking `usb_cam` and turns it off after
the capture. Profiles live in `/var/lib/dal/uvc/cameraN.bin`; set
`DAL_UVC_PROFILE_DIR` to override that directory in a test environment.

For the Arducam USB 8 MP, DALTUI's **UVC params** applies both manual settings
in one `01/10` request. The equivalent console command for camera 1 is:

```sh
dal_flight_console uvc_cfg usb 1 set exposure manual exposure_time 157 autofocus off focus 280
```

Exposure uses units of 100 µs (157 = 15.7 ms). Focus is an absolute lens
position (1–1023). The tool selects the manual modes, sets both controls,
reads the values back, and saves the profile for subsequent captures.

USB1–USB4 use manual focus. The saved position takes priority. With no
position in the profile, including a legacy autofocus-on profile, the default
is 280. Requests to enable autofocus fail. A camera without a focus control
can still capture using its fixed lens if the profile requests no position.

For a manual-focus JPEG, the helper disables autofocus when available and
starts one MJPEG stream. The embedded script warms up for 1 second, checks
the format, disables autofocus again and sets the absolute position while
streaming. It drains frames for 1.5 seconds, extracts one complete JPEG and
checks the controls again. A readback mismatch prevents publication. The
same sequence runs for scheduled captures and the USB self-test. Video
recording retains its separate recording pipeline.

### USB camera MJPG modes

The default resolution is 1920×1080. At this resolution the HD USB Camera
with USB ID `05a3:4689` uses 60 fps on any mux port. Capture JPEG works with an empty profile directory. A configuration GET verifies the effective mode even before the first SET. The tool selects the rate
from the attached camera's USB ID when it loads an existing 1080p port profile.
For this camera at 1080p60, each capture discards one frame after starting
the stream because the first frame can contain a duplicated 32-byte JPEG
header. The tool takes the next frame from the same stream (one frame period
is approximately 16.7 ms).
A saved resolution takes precedence over the default. Capture sets MJPG size
and frame rate on the streaming device handle and checks the JPEG header
dimensions before publishing the file.

For the reference Arducam, the 3264×2448 and
2592×1944 modes use 15 fps. The 1920×1080, 1600×1200, 1280×720,
800×600 and 640×480 modes use 30 fps. Setting a new resolution selects
its corresponding frame rate. An explicit incompatible size/rate pair
returns an error. For one-frame JPEG capture, a different reported rate produces a warning and capture continues. Configuration requests still verify the requested rate. The stored rate is the configured frame rate read back
through V4L2, rather than a measurement of frame arrival times.

```sh
dal_flight_console uvc_cfg usb 1 set resolution 3264x2448 fps 15
```

The accepted ranges are exposure time 1–5000, focus 1–1023, gain 0–100,
brightness −64 to 64 and manual white-balance temperature 2800–6500 K.
These settings apply to both the socket console and RS-422 paths.

### Encrypted still photos

Each successful capture (including USB self-test) publishes one AES-256 7z archive
with encrypted headers and the Store method. The output keeps the requested suffix: `-o cam1.jpg` publishes an encrypted archive named `cam1.jpg`, and `-o cam1.7z` publishes `cam1.7z`. Both contain the tagged JPEG named `cam1.jpg`. Extract into a different directory to keep both files. Plain JPEG staging uses a
private directory on /dev/shm. If a stream returns an invalid JPEG or a capture command fails, the helper looks up the video node again on the same route and retries the frame once. It tests the archive before publishing it.
Extract the JPEG with 7-Zip on the receiver using the fixed shared password
`slt_dal`. The deploy installer supplies the password file at
`/etc/dal/usb-camera.pass` (mode 0600) and the standalone ARM archiver.
Anyone with the installer or this password can decrypt the photos.

The offline vendor archive is 7-Zip 26.06 from
https://github.com/ip7z/7zip/releases/tag/26.06 (7z2606-linux-arm.tar.xz,
SHA-256 aeac17d8740c10419fb15759d2831a5221e7b8c0fd3f665cb0564fcec5832c59).
Its upstream license is staged as LICENSE-7zip. Host camera tests use 7z or 7zz.

### JPEG capture metadata

USB JPEG captures include JSON in EXIF IFD0 `ImageDescription`. Inspect an extracted
file with `exiftool -s3 -ImageDescription USB0_MMDDHHMMSS.jpg`. The record contains
the camera port, UTC time when the OBC starts the capture command, image dimensions,
and the saved profile's requested LED PWM percentage. The `requested` and
`pre_stream_readback` objects record the settings applied for this capture and the
camera controls read immediately before starting the stream. They include focus,
autofocus, exposure mode, exposure time in units of 100 µs, gain and FPS as a fraction.
A missing value is JSON `null`. The manual position is set after stream
startup, so `pre_stream_readback.focus` is null. The script verifies the
position in camera units and reports it in `in_stream_readback.focus`.
Readback confirms the control value only. Check optical sharpness on the board.
If existing camera EXIF is malformed or too large to extend, the capture keeps it
and places the same JSON in JPEG `Comment` (read with `exiftool -s3 -Comment`).

### USB video

Use `usb_cam 1 --record 10 -o cam1.avi` on the board for a ten-second clip. The installed `usb_video` companion buffers validated MJPEG in a 16 MiB GStreamer queue before avimux and filesink. The camera and AVI writer run on separate streaming threads. It copies MJPEG from the selected camera, discards the first frame, and checks subsequent JPEG headers, dimensions and end markers. Frame counts, rejected buffers and peak sampled queue size are written to stderr (FSW journal). The recording starts its timer on receiving valid video. Duration accepts 1–60 seconds. A recording with no valid frames, a stalled stream, an I/O failure, or less than 100 MiB of free storage fails. After AVI finalization the helper encrypts the clip with the photo archive settings and verifies it before publication. A manual output of `cam1.avi` produces `cam1.jpg` containing `cam1.avi`. Flight names are `USBn_MMDDHHMMSSV.jpg` containing `USBn_MMDDHHMMSS.avi`. Recording uses an unnamed, seekable working file on the selected volume. Allow room for both the AVI and archive plus the 100 MiB reserve. The working file is released when closed. Its disk blocks can contain plaintext. Flight recordings use the same per-camera profile, LED duty and exclusive mux lock as JPEG capture.
