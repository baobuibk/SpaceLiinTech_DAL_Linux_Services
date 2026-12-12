# DAL native RS-422 integration profile

Reference: BEE-DAL_ICDr1p2_EE-TMTC.pdf, rev 1.2, printed pages 7–35. The DALTUI serial and binary socket paths use Native. The local flight console is a separate maintenance interface.

| Command | TC bytes | Successful TM bytes | Binding |
|---|---:|---:|---|
| 01/01 RTC | 0 or 4 | 4 | Empty GET or SET with U32 little-endian UTC epoch. Reboot and reset are available on the local console. |
| 01/16 fluid configuration | 0 or 32 | 32 | Default GET returns flow sensor 1 configuration/status from EXP, device 4, instance 1, operation 4. Target-specific configuration records include a device selector. |
| 02/01 experiment configuration | 0 or 32 | 32 | Empty GET reads the live Delivery configuration, including valve and pump mappings. The 32-byte records also support the separate SYSTEM sequencer. |
| 01/20 LEV calibration | 0 or 130 | 130 | Empty GET. An all-zero result indicates no stored profile; a version-1 profile with zero offsets is valid calibration. |
| 01/21, 01/22 LEV timed move | 32, then 8 | 32, then uptime U32 | Configure the destination while holding a trap, then start the matching configuration. |
| 02/03 thermal profile | 0 or 32 | 32 | Empty GET reads heater 0. SET uses the existing EXP thermal profile record. Bytes 0–2 specify write (1), heater/IR (0/1), and channel. Payload validation and application occur at EXP. |
| 02/04 thermal profile enable | 0 or 1 | 1 | Empty GET reads heater 0. The selector encodes channel in bits 0–1, heater/IR in bit 2, and status/start/stop/resume in bits 3–4. IR supports status/start/stop. The returned status contains phase, reason, configured and running flags. |

For timed LEV moves, the configuration starts with bytes 02 0A, followed by three I16 coordinates (tenths of a millimetre in the LEV frame), U16 point count and U16 interval in ms. Bytes 12–31 are zero. The control payload contains opcode 11, three zero bytes and CRC32 ISO-HDLC of the first 12 configuration bytes as a U32. The backend binds this configuration to the active trap and consumes it on successful start. A missing or superseded configuration yields an error. The two commands do not start motion until the control is accepted.

Native framing uses A5, little-endian fields and a U16 payload length. The two native receivers enforce a 2000 ms package deadline from observed START through CRC and use payload-only CRC16. A complete file can span many packages. The maximum dat_get chunk is 32768 bytes. dat_sel carries up to 20 bytes of basename, with zero padding for shorter names. The catalog omits filenames that would be truncated. dat_mrk handles U8 mark values; FF as a dat_lst filter lists all files.

## Approved product-format exceptions

The operator retains HK/self-test CSV, USB password-protected 7z containing JPEG or AVI, legacy USB AVI, MIPI RAW/PNG and IR BIN in the existing RS-422 catalog. These formats extend the HK binary and SCI1 JPG descriptions on printed page 35. SCI2 carries binary data. Archiving leaves package timeout, chunk index, per-frame CRC16 and full-file CRC32 unchanged.

## Open integration decisions

MON configuration/enable (02/05–06), TM configuration (04/01), and reserved operations (02/07–09) have no functional binding here. Valid-length requests to these addresses receive ERR 03. The PDF lists SFU and KISS without specifying corresponding detailed commands or wrapper settings. The delivered interface uses Native framing. In the 57-byte tm_get response, MLX Avg Temp is unavailable and system status is partial. No synthetic measurement is supplied. A physical link qualification and agreement on the remaining fields are needed for a full conformance claim.
