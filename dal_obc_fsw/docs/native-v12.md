# DAL native RS-422 integration profile

Reference: BEE-DAL_ICDr1p2_EE-TMTC.pdf, rev 1.2, printed pages 7–35. The DALTUI serial and binary socket paths use Native. The local flight console is a separate maintenance interface.

| Command | TC bytes | Successful TM bytes | Binding |
|---|---:|---:|---|
| 01/01 RTC | 0 or 4 | 4 | Empty GET or SET with U32 little-endian UTC epoch. Legacy local console reset aliases remain available. |
| 01/16 fluid configuration | 0 or 32 | 32 | Default GET returns flow sensor 1 configuration/status from EXP, device 4, instance 1, operation 4. Target-specific configuration records include a device selector. |
| 02/01 experiment configuration | 0 or 32 | 32 | Empty GET reads the live Delivery configuration, including valve and pump mappings. The 32-byte records also support the separate SYSTEM sequencer. |
| 01/20 LEV calibration | 0 or 130 | 130 | Empty GET. An all-zero result indicates no stored profile; a version-1 profile with zero offsets is valid calibration. |
| 01/21, 01/22 LEV timed move | 32, then 8 | 32, then uptime U32 | Configure the destination while holding a trap, then start the matching configuration. |
| 02/02 board restart (DAL extension) | 8 | 4 | `05 01 01 TT 00 00 00 00`. TT = 02 OBC, 03 EXP, 04 PDU. ACK returns OBC uptime in seconds (U32 LE) after submission. Use `exp_ctl reset obc\|exp\|pdu` on the console. |
| 02/03 thermal profile | 0 or 32 | 32 | Empty GET reads heater 0. SET uses the existing EXP thermal profile record. Bytes 0–2 specify write (1), heater/IR (0/1), and channel. Payload validation and application occur at EXP. |
| 02/04 thermal profile enable | 0 or 1 | 1 | Empty GET reads heater 0. The selector encodes channel in bits 0–1, heater/IR in bit 2, and status/start/stop/resume in bits 3–4. IR supports status/start/stop. The returned status contains phase, reason, configured and running flags. |
| 04/01 tm_cfg | 0 or 8 | 8 | Empty GET returns HK0 and HK1 CSV intervals. SET updates the requested intervals and returns both applied values. |

The DAL binding of the opaque eight-byte payload on printed page 34 uses two U32 little-endian values in seconds, HK0 at offset 0 and HK1 at offset 4. Positive values up to 4294967295 select the minimum time between rows. In SET, zero preserves that channel. Two zero values or an invalid length return ERR 00. Both intervals start at 60 seconds each time FSW starts. Writers use the new intervals on their next collection cycle. The DALTUI display poll interval is a separate local setting.

For timed LEV moves, the configuration starts with bytes 02 0A, followed by three I16 coordinates (tenths of a millimetre in the LEV frame), U16 point count and U16 interval in ms. Bytes 12–31 are zero. The control payload contains opcode 11, three zero bytes and CRC32 ISO-HDLC of the first 12 configuration bytes as a U32. The backend binds this configuration to the active trap and consumes it on successful start. A missing or superseded configuration yields an error. The two commands do not start motion until the control is accepted.

Native framing uses A5, little-endian fields and a U16 payload length. The two native receivers enforce a 2000 ms package deadline from observed START through CRC and use payload-only CRC16. A complete file can span many packages. The maximum dat_get chunk is 32768 bytes. dat_sel carries up to 20 bytes of basename, with zero padding for shorter names. The catalog omits filenames that would be truncated. dat_mrk handles U8 mark values; FF as a dat_lst filter lists all files.

DALTUI applies the command response wait until START. Once START arrives in time, the complete reply must arrive within 2000 ms of START. A dat_sel TC with chunk size zero or greater than 32768 yields ERR 00 (invalid TC). A valid dat_sel request for an unavailable file yields a data error.

For sys_info (01/00), an empty native TC reads identity. A single byte 01 starts self-test and returns the initial 96-byte summary. All other selectors receive ERR 00. After the test completes, list HK files, select ST_MMDDHHMMSS.csv and download it using dat_get. Detailed progress is available on the local console with `sys_info self_test status`.

## Automatic heater profile (02/03 and 02/04)

The automatic heater profile is fixed to Heater 0 and NTC0. The heater record has zero at offsets 1–4 (kind, channel and both NTC fields). The default target is 1000 centi-degrees Celsius, encoded as E8 03 at offsets 5–6. Manual heater and IR controls retain their own channel selectors.

A heater SET from DALTUI leaves bytes 11–12 and 14–15 zero. Together these request that EXP retain its current sensor timeout and both duty slew rates. Factory values are 1000 ms and 5 percentage points per second in each direction. Legacy SET records with all three values supplied still apply them. Partial timing groups are refused. The 32-byte reply reports the applied values. Heater status uses the empty 02/04 GET.

Console syntax: `thp_cfg heater apply <target_cC> <delta_cC> <cutoff_cC> <resume_0_or_1> <kp> <ki> <kd>`.

## RBA burn wire

The OBC exposes EXP Burn wire 1 on native channel 2. For `rba_cfg` (01/19), the first five SET bytes for the 30000 ms operator default are `02 02 01 30 75`. Pad the payload to 32 bytes with zeros. Readback bytes 20–25 are reserved and zero, and bytes 26–31 report duration, attempts and peak current delta. The local console accepts `rba_cfg set 1 burn_time_ms` to apply the default. GET reports the actual EXP value.

Individual wire actions in `rba_ctl` (01/1A) require channel 2. The shared abort remains available. Object 02 with channel 1 returns ERR 0x01 on SET or control. In `rba_stat` (01/1B) the upper nibble of byte 1 is reserved and zero. Byte 2 carries the Burn wire 1 outcome in its upper nibble. Check byte 3 bit 7 before decoding burn telemetry.

## Periodic USB JPEG capture

The native envelopes follow ICD rev 1.2 printed pages 16–17. The following camera actions and status bits are DAL payload assignments. Offsets are relative to the payload. Camera numbers are 1–4.

| Command | TC payload in wire order | Successful TM payload |
|---|---|---|
| `uvc_cfg` 01/10, set schedule interval | 32 bytes: `01 camera 00 02`, U32 LE interval in seconds (1–4294967295), then 24 zero bytes | 32-byte applied schedule record, identical to TC |
| `uvc_ctl` 01/11, enable / disable | 8 bytes: `01 camera 00 action`, nonzero U32 LE request ID. Action 04 enables, 05 disables. | Uptime U32 LE (4 bytes) |
| `uvc_stat` 01/12 | Empty | 6 bytes. Bits 0–3 of byte 2 give the enabled flags for USB1–USB4. Bits 4–7 of byte 2 and all of byte 3 are reserved and sent as zero. Bytes 0–1 carry USB job states and bytes 4–5 carry IR status. Camera family 2 (MIPI) is retired in 01/10 and 01/11 and returns ERR 0x01. |

FSW starts with every schedule disabled and its interval unset. Configure before enabling. The first JPEG is due one full interval after Enable. The FSW checks monotonic deadlines on its one-second main-loop tick. Updating an active schedule with a different interval starts a new period; repeating the same interval or Enable preserves the deadline. When USB is busy the elapsed slot is skipped. Competing due cameras rotate priority. Disable cancels future captures and lets an accepted job finish. Each successful shot follows the manual JPEG path, including profile, metadata, encryption and SCI1 publication. Closing the ground connection has no effect on the OBC schedule.

The existing empty `uvc_cfg` GET still returns the USB1 camera profile. Interval confirmation comes from the 32-byte SET readback. After reconnect, use `uvc_stat` to read the four enabled flags.

## Approved product-format exceptions

New USB stills, including self-test photos, use the .jpg suffix for the encrypted 7z archive. Extract the JPEG of the same name into another directory. USB video uses V.jpg.

The operator retains HK/self-test CSV, USB password-protected 7z containing JPEG or AVI, legacy USB AVI, MIPI RAW/PNG and IR BIN in the existing RS-422 catalog. These formats extend the HK binary and SCI1 JPG descriptions on printed page 35. SCI2 carries binary data. Archiving leaves package timeout, chunk index, per-frame CRC16 and full-file CRC32 unchanged.

## Open integration decisions

MON configuration/enable (02/05–06) and reserved operations (02/07–09) have no functional binding here. Valid-length requests to these addresses receive ERR 03. The PDF lists SFU and KISS without specifying corresponding detailed commands or wrapper settings. The delivered interface uses Native framing. In the 57-byte tm_get response, MLX Avg Temp is unavailable and system status is partial. No synthetic measurement is supplied. A physical link qualification and agreement on the remaining fields are needed for a full conformance claim.

## Host audit of 12 December 2026

The reference PDF SHA-256 was `16602c30a6bd8dc3be32e2586930bbac9f3c768dab88e52f2447a6cae6972a81`. The detailed tables on printed pages 12–34 contain 42 addresses. With valid field values at each address, the FSW native TC length gate and the DALTUI native TC and successful TM length gates matched the reference for all U16 lengths (0–65535). This checks the gates, independently of command execution. The two bounded word-array responses have even lengths up to 200 bytes and the file chunk limit is 32768 bytes.

| Native check on host | Observation |
|---|---|
| Release DALTUI → FSW over a simulated serial link | All 11 read commands in DALTUI compare mode matched the console for the compared fields. The comparator masks time-dependent fields. |
| Self-test from SYSTEM | Run sent `A5 01 00 01 00 01 D1 F1`. The former selector 02 received `A5 FF 00 00 00 FF FF`. Opening the CSV page and retrieving the result used dat_lst, dat_sel and dat_get. The downloaded CSV matched the report generated by FSW byte for byte. |
| File transfer on a host PTY | Retrieved 8,388,625 bytes in 257 chunks, including a 17-byte final chunk. Each frame passed CRC16 and the reconstructed file had the advertised CRC32 of 505FDD73. |
| Command and package deadlines | DALTUI accepted a reply whose START arrived within the command wait and whose CRC arrived within 2000 ms of START. A reply taking longer than 2000 ms from START failed even with short inter-byte gaps. |
