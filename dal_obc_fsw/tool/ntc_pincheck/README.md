# SAMA7G5 NTC pin direction diagnostic

Standalone OBC ARM binary: `service/deploy/dal_obc_fsw/dal_ntc_pincheck`.
Copy it to `/tmp/dal_ntc_pincheck` on the OBC, then run as root:

```sh
chmod 755 /tmp/dal_ntc_pincheck
systemctl stop temp.service
/tmp/dal_ntc_pincheck --read
systemctl start temp.service
```

Inspects PC15/16/17/20 (NTC1/3/2/4). Expected ADC pad settings:
FUNC=0, DIR=0 (INPUT), PU=0, PD=0. DIR=1 means the GPIO output driver is enabled.
The tool writes PIOC MSKR to select each pin, reads CFGR, and restores MSKR.
`--read` never writes CFGR or output data registers. Avoid running other pinctrl
inspection/configuration tools concurrently because they share the MSKR selector.
It needs `/dev/mem` access; report any open/mmap error instead of changing kernel
security settings. No FSW replacement or reboot is required for this diagnostic.

The register layout follows Microchip kernel tag `linux4microchip-2025.10-rc5`,
`drivers/pinctrl/pinctrl-at91-pio4.c`: PIO base E0014000, bank stride 40,
PIOC MSKR E0014080, PIOC CFGR E0014084, FUNC bits 2:0, DIR bit 8.

Host validation (no hardware access):

```sh
cc -std=c11 -Wall -Wextra -Werror -O2 -o /tmp/dal_ntc_pincheck dal_ntc_pincheck.c
/tmp/dal_ntc_pincheck --self-test
```

Cross-build with the DAL OBC SDK environment and its `$CC $CFLAGS $LDFLAGS`.
Use 64-bit file offsets for `/dev/mem`; the source enables this explicitly.


## Confirmed PC15/PC16 output-direction fault and temporary repair

On the affected OBC, PC15/PC16 read 0x00000900 (DIR=1), whereas PC17/PC20
read 0x00000800 (DIR=0). With equal 1.75 V op-amp outputs, AD2/AD3 had loaded
voltages around 1.13 V and low raw readings. Mux=GPIO and bias-disable alone
preserve DIR set before Linux; the original pinctrl debug view omits DIR.

Replace the old diagnostic binary with the current build, then:

```sh
systemctl stop temp.service
/tmp/dal_ntc_pincheck --fix-input
for ch in 2 4 3 7; do
    printf 'AD%s: ' "$ch"
    cat "/sys/bus/iio/devices/iio:device0/in_voltage${ch}_raw"
done
systemctl start temp.service
```

This mode validates that both PC15 and PC16 are GPIO, clears only DIR bit 8
on those pins, verifies readback, and restores MSKR. It leaves PC17/PC20 and
other CFGR bits unchanged. It is temporary: reboot or a later pinctrl state
change can restore the prior direction. Expected raw at 1.75 V with scale
0.038146972 mV/LSB is about 45875; verify voltages and raw on hardware.

The persistent board-layer fix is
`sources/meta-src-dalobcv110/recipes-kernel/linux/linux-mchp/0010-pinctrl-at91-pio4-input-enable.patch`
plus `input-enable` in `pinctrl_adc_dal_default` in the board DTS include.
It requires deploying both the patched Linux kernel and its matching DTB.
An old kernel does not support this new pinctrl property; do not install only
the changed DTB with the old kernel. No FSW or DALTUI change is needed.


The bootstrap source also contains the originating SAMA7G5-EK quirk:
`CONFIG_BOARD_QUIRK_SAMA7G5_EK` calls `at91_can_stdby_dis()` and sets PC15/PC16
as CAN_STDBY OUTPUT LOW. The DAL-specific bootstrap patch under
`sources/meta-src-dalobcv110/recipes-bsp/at91bootstrap/` replaces those with
NTC ADC INPUT settings. This removes loading before Linux as well.
