"""Implemented RS-422 commands (TYPE, ADDR) -> console name. Single source of truth for the
sweep/coverage/drift tests. Keep in step with dispatch() in src/services/bee_dal_tmtc_service.c;
test_inventory.py fails when the source and this table disagree."""

IMPLEMENTED = {
    (0x00, 0x00): "ping",
    (0x01, 0x00): "sys_info", (0x01, 0x01): "sys_rtc_cfg", (0x01, 0x02): "pwr_adj_cfg",
    (0x01, 0x05): "sen_cfg", (0x01, 0x06): "sen_stat",
    (0x01, 0x03): "pwr_en", (0x01, 0x04): "pwr_stat",
    (0x01, 0x10): "uvc_cfg", (0x01, 0x11): "uvc_ctl", (0x01, 0x12): "uvc_stat",
    (0x01, 0x13): "thm_cfg", (0x01, 0x14): "thm_ctl", (0x01, 0x15): "thm_stat",
    (0x01, 0x16): "fld_cfg", (0x01, 0x17): "fld_ctl", (0x01, 0x18): "fld_stat",
    (0x01, 0x19): "rba_cfg", (0x01, 0x1A): "rba_ctl", (0x01, 0x1B): "rba_stat",
    (0x01, 0x20): "lev_calib", (0x01, 0x21): "lev_cfg",
    (0x01, 0x22): "lev_ctl", (0x01, 0x23): "lev_stat",
    (0x02, 0x03): "thp_cfg", (0x02, 0x04): "thp_en",
    (0x02, 0x00): "exp_stat", (0x02, 0x01): "exp_cfg", (0x02, 0x02): "exp_ctl",
    (0x03, 0x00): "dat_lst", (0x03, 0x01): "dat_sel", (0x03, 0x02): "dat_get",
    (0x03, 0x03): "dat_des", (0x03, 0x04): "dat_del", (0x03, 0x05): "dat_mrk",
    (0x04, 0x00): "tm_get",
}

# Console-only names (no TYPE/ADDR of their own).
CONSOLE_ONLY = ["help", "raw"]
# Console routes that ride on an existing wire command.
CONSOLE_ALIASES = {}

# A zero-length TC must be rejected with invalid-TC (0x00) by these.
NEEDS_PAYLOAD = {(1, a) for a in (4, 6, 0x11, 0x14, 0x17, 0x1a, 0x22)} | {
    (2, 2), (3, 0), (3, 1), (3, 2), (3, 4), (3, 5)}


def unimplemented_error(type_, addr):
    """Error code the dispatcher returns for an address that is not implemented."""
    if (type_, addr) in IMPLEMENTED:
        raise ValueError("implemented")
    if type_ == 2 and addr in (7, 8):  # the sweep sends zero bytes; these require 32
        return 0x00
    if type_ in (0x01, 0x02, 0x05):
        return 0x03
    if type_ == 0x04 and addr == 0x01:   # tm_cfg is explicitly "unknown"
        return 0x03
    return 0x00                          # falls through to invalid-TC
