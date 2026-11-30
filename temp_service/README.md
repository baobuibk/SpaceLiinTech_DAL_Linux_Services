# DAL OBC temperature service

`temp_service` reads the SAMA7 ADC channels for U12 TC1047A and four external
NTCs. It discovers the ADC IIO device by its channel attributes, so probing
U2/U6 PAC1934 cannot change which `iio:deviceN` it reads. The default output
is `/run/dal/temp/` and `hk_service` consumes it there.

```sh
make -C service/temp_service check
make -C service/temp_service deploy
```

`make -C service package-sensor-sources` refreshes the Yocto source archive.
The staged ARM binary and unit are in `service/deploy/temp_service/`. On the
board, inspect `temp_status`, `temp_timestamp`, and `temp_raw_ad*` before using
the converted temperatures. The schematic review identifies a PC22
`ADC_TEMP_1`/`ADC_TEMP1` net-name mismatch for the onboard sensor; software
cannot confirm that physical connection.


## DAL OBC AD2/AD3 loading due to inherited GPIO output direction

The affected board reported PC15/PC16 CFGR=0x00000900 (GPIO OUTPUT), while
PC17/PC20 were 0x00000800 (GPIO INPUT). Op-amp outputs were about 1.75 V;
AD2/AD3 dropped to about 1.13 V at the MPU. This explains the low raw values
and approximately 10 C displayed with the normal NTC conversion parameters.

Root cause in the built AT91Bootstrap source: `CONFIG_BOARD_QUIRK_SAMA7G5_EK=y`
enables `at91_can_stdby_dis()` in `driver/board_hw_init.c`, which drives PC15
and PC16 low as EK CAN standby outputs. DAL uses those pins for NTC1/NTC3.
Linux GPIO mux selection and bias-disable preserved DIR rather than clearing it.
The original pinconf debug output did not show direction.

The DAL board layer now patches bootstrap to configure these pins as INPUT,
adds explicit input-enable support to the PIO4 kernel driver, and requests it
for the ADC pinctrl group. Deploy the matching boot components for persistence;
this is not a temperature calibration or DALTUI/FSW payload change.

For a temporary running-system repair and before/after checks, see
[dal_ntc_pincheck](../dal_obc_fsw/tool/ntc_pincheck/README.md). Expected pad state
is FUNC=0, DIR=0, PU=0, PD=0. At 1.75 V with IIO scale 0.038146972 mV/LSB,
raw should be about 45875. Confirm on hardware after repair and after reboot.
