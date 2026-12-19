"""CSP loss falls back to validated UART param_show, then reports offline."""

import json
import time

from fsw_auto.fixtures import Fsw
from fsw_auto.collect import collect_result
from test_exp_csp import (ICD_ROWS, IDENTITY_ROWS, INVENTORY_ROWS, THERMAL_ROWS,
                          ROWS, submit_config, wait_until)



def cli_table(table, rows):
    lines = [f"=== Table {table}: DAL ===", "    Rows: 1 | Mem: 1 bytes | CRC: 0x0000", "---"]
    for row in rows.splitlines():
        _, name, kind, values = row.split(maxsplit=3)
        parts = [values] if kind == "STR" else values.split()
        for index, value in enumerate(parts):
            suffix = f"[{index}]" if len(parts) > 1 else ""
            lines.append(f"  {name:<13}{suffix:<6} = {value}")
    lines.extend(["===================", ""])
    return "\n".join(lines)


def main():
    fsw = Fsw()
    uart_down = fsw.tmp / "uart_down"
    can_up = fsw.tmp / "can_up"
    calls = fsw.tmp / "calls"
    tables = {0: IDENTITY_ROWS, 2: ROWS, 3: THERMAL_ROWS, 6: INVENTORY_ROWS, 12: ICD_ROWS}

    def respond(command):
        if not command.startswith("param_show ") or uart_down.exists():
            return "Error: parameter table is busy"
        table = int(command.split()[1])
        rows = tables[table]
        if table == 12:
            tick = int(time.monotonic() * 1000) & 0xffffffff
            rows = rows.replace("0x0002 seq U32 52", f"0x0002 seq U32 {tick}")
            rows = rows.replace("0x0006 tick_ms U32 124100", f"0x0006 tick_ms U32 {tick}")
            rows = rows.replace("124000 124000 124000 124000", " ".join([str(tick)] * 4))
        return cli_table(table, rows)

    fsw.exp_responder = respond
    client = fsw.tmp / "fake-lite-client"
    client.write_text(
        "#!/usr/bin/env python3\n"
        "import os,sys\n"
        f"UP={str(can_up)!r}\nCALLS={str(calls)!r}\n"
        "mode='rs485' if any(a.startswith('-k') for a in sys.argv) else 'can'\n"
        "verb=next(a for a in sys.argv if a in ('ping','getall','setval','getval','run'))\n"
        "with open(CALLS,'a') as f:f.write(mode+' '+verb+'\\n')\n"
        "if mode=='rs485' or not os.path.exists(UP):sys.exit(1)\n"
        "if verb=='ping':print('reply in 1 ms')\n"
        "elif verb=='getall':\n"
        f"    rows={{'0':{IDENTITY_ROWS!r},'2':{ROWS!r},'3':{THERMAL_ROWS!r},'6':{INVENTORY_ROWS!r},'12':{ICD_ROWS!r}}}\n"
        "    print(rows[sys.argv[-1]])\n"
        "else:print('ok')\n")
    client.chmod(0o755)
    fsw.extra_env = {"DAL_EXP_CSP_ENABLE": "1", "DAL_EXP_CSP_CLIENT": str(client)}
    try:
        fsw.start()

        def online():
            return "EXP online" in fsw.console.run("sys_info")

        try:
            wait_until(online, 10, "UART param_show did not restore EXP identity")
        except AssertionError as exc:
            raise AssertionError(f"{exc}; commands={fsw.exp.commands}; log={fsw.log_tail(20)}") from exc

        for table in (0, 2, 3, 6, 12):
            wait_until(lambda: f"param_show {table}" in fsw.exp.commands, 8,
                       f"UART table {table} unavailable")
        snapshot_path = fsw.tmp / "exp_data.json"
        wait_until(lambda: json.loads(snapshot_path.read_text()).get("sensor_seq") == 42,
                   5, "UART sensor table unavailable")
        thermal = fsw.link.txrx(1, 0x15).expect_ack(1, 0x15, 8)
        assert thermal == bytes([10, 20, 30, 40, 50, 60, 255, 255]), thermal
        submit_config(fsw, 1)
        state, detail = collect_result(fsw.link, 1)
        assert state == 4 and "No Collect response" in detail, (state, detail)
        assert not any(cmd.startswith("collect_config_set") for cmd in fsw.exp.commands)
        uart_down.touch()
        wait_until(lambda: "EXP offline" in fsw.console.run("sys_info"), 25,
                   "EXP was not marked offline after UART failed")
        # SYS_INFO checks the deadline at request time. JSON follows on the
        # next worker publication, which may be after that deadline.
        def offline_snapshot():
            snapshot = json.loads(snapshot_path.read_text())
            return snapshot["online"] == 0 and snapshot["data_valid"] == 0

        wait_until(offline_snapshot, 5, "EXP snapshot stayed online after UART loss")
        uart_down.unlink()
        can_up.touch()
        wait_until(lambda: any("CAN recovered" in line for line in fsw.log), 15,
                   "CAN recovery was not detected from UART mode")
        print("CSP/UART fallback, offline state, and CAN recovery: OK")
    finally:
        fsw.stop()


if __name__ == "__main__":
    main()
