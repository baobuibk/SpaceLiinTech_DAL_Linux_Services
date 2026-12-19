"""Exercise the CSP worker with a one-shot lite-client stand-in."""

import json
import struct
import time

from fsw_auto.cases.test_delivery import DeliveryObject
from fsw_auto.collect import collect_payload, collect_result
from fsw_auto.fixtures import Fsw


ROWS = """\
0x0000 schema U16 6
0x0002 seq U32 42
0x0006 tick_ms U32 123456
0x000A supported U16 1023
0x000C valid U16 1023
0x000E status U8 2 2 2 2 2 2 2 2 2 2
0x0018 age_ms U32 1 1 1 1 1 1 1 1 1 1
0x0040 ntc_mC I32 25000 26000 27000 28000
0x0050 board_mC I32 30000
0x0054 bme_mC I32 23000
0x0058 bme_Pa U32 100000
0x005C bme_mRH U32 45000
0x0060 accel_mg I32 1 2 3
0x006C gyro_mdps I32 1000 2000 3000
0x0078 imu_mC I32 22000
0x007C flow_x100 I32 1234 5678
0x0084 flow_mC I32 10000 20000
0x008C voltage_mV U32 12000 12100 5000 5100
0x009C current_mA I32 1 2 3 4
0x00AC power_mW I32 12 24 15 20
0x00BC rail_enabled U8 1 0 1
0x00BF sample_seq U32 10 11 12 13 14 15 16 17 18 19
0x00E7 last_error U8 0 0 0 0 0 0 0 0 0 0
0x00F1 desired U8 1 1 1 1 1 1 1 1 1 1
0x00FB applied U8 1 1 1 1 1 1 1 1 1 1
0x0105 imu_mask U8 7
0x0106 bme_gas_ohm U32 0
0x010A bme_gas_valid U8 0
"""

THERMAL_ROWS = """\
0x0000 schema U16 6
0x0002 seq U32 53
0x0006 tick_ms U32 124200
0x000A state U8 5 0 8 0
0x000E enabled U8 1 0 0 0
0x0012 fault U8 0 0 3 0
0x0016 configured U8 1 1 1 1
0x001A sensors_valid U8 1 1 0 1
0x001E main_ntc U8 0 0 1 2
0x0022 sec_ntc U8 1 1 2 3
0x0026 main_mC I32 24500 25000 0 26000
0x0036 sec_mC I32 24700 25200 0 26200
0x0046 setpoint_mC I32 30000 30000 30000 30000
0x0056 request_pct U8 20 0 0 0
0x005A applied_pct U8 18 0 0 0
0x005E limit_pct U8 80 80 80 80
0x0062 main_age_ms U32 30 30 4294967295 30
0x0072 sec_age_ms U32 30 30 4294967295 30
0x0082 owner_kind U8 2 0 0 0
0x0086 owner_profile U8 0 255 255 255
0x008A owner_valid U8 1 1 1 1
0x008E pid_demand F32 20.5 0.0 0.0 0.0
0x009E output_ms U32 124000 124000 124000 124000
0x00AE config_gen U32 1 1 1 1
"""

INVENTORY_ROWS = """\
0x0000 schema U16 6
0x0002 seq U32 51
0x0006 tick_ms U32 124000
0x000A boot_id U32 9
0x000E ready U8 1
0x000F result U8 0
0x0010 pending U32 2
0x0014 published U32 7
0x0018 acknowledged U32 3
0x001C discarded U32 1
0x0020 dropped U32 0
0x0024 type_count U8 0 0 2
0x0027 capacity U8 8
0x0028 max_read U16 192
0x002A object_id U32 17
0x002E length U32 1000
0x0032 crc32 U32 305419896
0x0036 type U8 3
0x0037 source U8 1
0x0038 encoding U8 2
0x0039 width U16 32
0x003B height U16 24
0x003D run_id U32 5
0x0041 object_seq U32 11
0x0045 created_ms U32 100000
0x0049 image_count U8 0 2
"""

ICD_ROWS = """\
0x0000 schema U16 6
0x0002 seq U32 52
0x0006 tick_ms U32 124100
0x000A boot_id U32 9
0x000E layout_ver U8 1
0x000F valid_mask U8 31
0x0010 group_tick_ms U32 124000 124000 124000 124000
0x0020 thm_stat U8 10 20 30 40 50 60
0x0026 fld_stat U8 1 2 0 0 0 0 0 0 0 0 0 0 0 0 0 0
0x0036 rba_stat U8 1 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0
0x0047 build_id STR "20261101abc"
"""

IDENTITY_ROWS = """\
0x0000 schema U16 6
0x000E board STR "DAL_EXP"
0x001E firmware STR "1.0.0"
0x002E hardware STR "1.1"
0x0067 boot_id U32 9
"""


def wait_until(predicate, seconds, message):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.05)
    raise AssertionError(message)


def submit_config(fsw, token):
    settings = struct.pack("<4BHBI", 2, 1, 4, 1, 0, 0, 120)
    request = (collect_payload(5, token)[:8] + settings).ljust(32, bytes(1))
    reply = fsw.link.txrx(1, 0x16, request).expect_ack(1, 0x16, 32)
    assert reply == bytes(32), reply


def main():
    fsw = Fsw(exp_responder=DeliveryObject.respond)
    client = fsw.tmp / "fake-lite-client"
    calls = fsw.tmp / "csp_calls"
    polls = fsw.tmp / "csp_polls"
    bad_icd = fsw.tmp / "bad_icd"
    sensor_file = fsw.tmp / "sensor_rows"
    sensor_file.write_text(ROWS)
    identity_file = fsw.tmp / "identity_rows"
    boot_file = fsw.tmp / "boot_id"
    client.write_text("#!/usr/bin/env python3\n"
                      "import sys, time\n"
                      f"ROWS = {ROWS!r}\n"
                      f"SENSOR_FILE = {str(sensor_file)!r}\n"
                      f"INVENTORY_ROWS = {INVENTORY_ROWS!r}\n"
                      f"THERMAL_ROWS = {THERMAL_ROWS!r}\n"
                      f"ICD_ROWS = {ICD_ROWS!r}\n"
                      f"IDENTITY_ROWS = {IDENTITY_ROWS!r}\n"
                      f"IDENTITY_FILE = {str(identity_file)!r}\n"
                      f"BOOT_FILE = {str(boot_file)!r}\n"
                      f"CALLS = {str(calls)!r}\n"
                      f"POLLS = {str(polls)!r}\n"
                      f"BAD_ICD = {str(bad_icd)!r}\n"
                      "verb = sys.argv[2]\n"
                      "if verb == 'ping': print('reply in 1 ms')\n"
                      "elif verb == 'getall':\n"
                      "    with open(POLLS, 'a') as f: f.write(sys.argv[4] + ' ' + str(time.monotonic()) + '\\n')\n"
                      "    table = sys.argv[4]\n"
                      "    if table == '0': print(open(IDENTITY_FILE).read() if __import__('os').path.exists(IDENTITY_FILE) else IDENTITY_ROWS)\n"
                      "    elif table == '2': print(open(SENSOR_FILE).read())\n"
                      "    elif table == '3': print(THERMAL_ROWS)\n"
                      "    elif table == '12':\n"
                      "        tick = int(time.monotonic() * 1000) & 0xffffffff\n"
                      "        rows = ICD_ROWS.splitlines()\n"
                      "        boot = open(BOOT_FILE).read().strip() if __import__('os').path.exists(BOOT_FILE) else '9'\n"
                      "        for i, row in enumerate(rows):\n"
                      "            if row.startswith('0x000A boot_id '): rows[i] = f'0x000A boot_id U32 {boot}'\n"
                      "            if row.startswith('0x0002 seq '): rows[i] = f'0x0002 seq U32 {tick}'\n"
                      "            elif row.startswith('0x0006 tick_ms '): rows[i] = f'0x0006 tick_ms U32 {tick}'\n"
                      "            elif row.startswith('0x0010 group_tick_ms '): rows[i] = '0x0010 group_tick_ms U32 ' + ' '.join([str(tick)] * 4)\n"
                      "        print('bad' if __import__('os').path.exists(BAD_ICD) else '\\n'.join(rows))\n"
                      "    elif table == '6': print(INVENTORY_ROWS)\n"
                      "    else: sys.exit(1)\n"
                      "elif verb == 'run' and sys.argv[-1] == 'collect_status':\n"
                      "    print('collect state=STANDBY error=NONE')\n"
                      "elif verb == 'run' and sys.argv[-1] == 'collect_config_set 2 1 4 1 0 0 120':\n"
                      "    open(CALLS, 'w').write(sys.argv[-1])\n"
                      "    time.sleep(1.5)\n"
                      "    print('collect config=2 1 4 1 0 0 120')\n"
                      "else: sys.exit(1)\n")
    client.chmod(0o755)
    fsw.extra_env = {"DAL_EXP_CSP_ENABLE": "1", "DAL_EXP_CSP_CLIENT": str(client)}
    try:
        fsw.start()
        snapshot = fsw.tmp / "exp_data.json"
        def sensors():
            return json.loads(snapshot.read_text())

        wait_until(lambda: snapshot.exists() and sensors().get("data_valid") == 1, 5,
                   "CSP worker did not publish schema-6 EXP data")
        data = sensors()
        assert data["rparam_schema"] == 6 and data["sensor_status"][9] == 2
        assert data["sensor_seq"] == 42 and data["sensor_sample_seq"][9] == 19
        first, second = data["flow_channels"]
        assert first["valid"] and abs(first["flow_ul_min"] - 12.34) < 0.001, first
        assert second["valid"] and second["temp_c"] == 20.0, second
        wait_until(lambda: "EXP online" in fsw.console.run("sys_info"), 5, "EXP offline")
        info = fsw.console.run("sys_info")
        assert "EXP online hardware=1.1.0 firmware=1.0.0 build=20261101abc" in info, info
        record = fsw.link.txrx(1, 0).expect_ack(1, 0, 96)[40:68]
        assert record[:8] == bytes([2, 1, 1, 1, 0, 1, 0, 0]), record
        assert record[8:].rstrip(bytes(1)) == b"20261101abc", record
        assert "version" not in fsw.exp.commands, fsw.exp.commands
        for command, expected in (("thm_stat", bytes([10, 20, 30, 40, 50, 60, 255, 255])),
                                  ("fld_stat", bytes([1, 2]) + bytes(11) + bytes([0x97, 0x97, 0])),
                                  ("rba_stat", bytes([1, 1, 1]) + bytes(13)),
                                  ("exp_stat", bytes([0x40]))):
            reply = json.loads(fsw.console.run("--json", command))
            assert reply["ok"] and bytes.fromhex(reply["payload_hex"]) == expected, reply
        before_uart = fsw.exp.commands.count("power_all_get")
        rail = json.loads(fsw.console.run("--json", "pwr_en", "EXP", "get"))
        assert rail["ok"] and rail["address"] == 3 and rail["length"] == 2, rail
        assert int.from_bytes(bytes.fromhex(rail["payload_hex"]), "little") & 0x4700 == 0x4500, rail
        power = json.loads(fsw.console.run("--json", "pwr_stat", "all"))
        assert power["ok"] and power["length"] == 184, power
        records = bytes.fromhex(power["payload_hex"])[6:-16]
        assert [(int.from_bytes(records[i:i+2],"little")>>7)&31 for i in range(0,len(records),6) if ((int.from_bytes(records[i:i+2],"little")>>4)&7)==4 and (int.from_bytes(records[i:i+2],"little")&15)>=4] == [0x13,0x11,0x13],power
        assert fsw.exp.commands.count("power_all_get") == before_uart
        def poll_entries():
            return [line.split()[0] for line in polls.read_text().splitlines()]

        wait_until(lambda: all(poll_entries().count(t) >= 2 for t in ("2", "3", "6", "12")),
                   6, "Missing repeated CSP polls")
        assert poll_entries().count("0") == 1, poll_entries()
        identity_file.write_text(IDENTITY_ROWS.replace("1.0.0", "2.3.4")
                                 .replace("boot_id U32 9", "boot_id U32 10"))
        boot_file.write_text("10")
        wait_until(lambda: "firmware=2.3.4" in fsw.console.run("sys_info"), 6,
                   "EXP boot change did not refresh table 0")
        assert poll_entries().count("0") >= 2
        bad_icd.touch()
        wait_until(lambda: fsw.link.txrx(1, 0x15).is_err, 5, "Stale ICD data still served")
        fsw.link.txrx(1, 0x15).expect_err(3)
        assert "EXP online" in fsw.console.run("sys_info")
        wait_until(lambda: "EXP offline" in fsw.console.run("sys_info"), 15,
                   "persistent table 12 loss did not expire EXP link")
        bad_icd.unlink()
        wait_until(lambda: "EXP online" in fsw.console.run("sys_info"), 6, "ICD did not recover")

        def flow():
            return struct.unpack("<H4h", fsw.link.txrx(1, 6, bytes([4])).expect_ack(1, 6, 10))

        assert flow() == (15, 12, 1000, 56, 2000), flow()
        sensor_file.write_text(ROWS.replace("flow_x100 I32 1234", "flow_x100 I32 -1234"))
        wait_until(lambda: flow() == (15, -12, 1000, 56, 2000), 6, "Negative flow lost")
        assert abs(sensors()["flow_channels"][0]["flow_ul_min"] + 12.34) < 0.001
        sensor_file.write_text(ROWS.replace("status U8 2 2 2 2 2 2 2 2 2 2",
                                            "status U8 2 2 2 2 2 2 2 2 5 2"))
        wait_until(lambda: flow() == (12, -32768, -32768, 56, 2000), 6, "Disabled flow valid")
        channel = sensors()["flow_channels"][0]
        assert channel["status"] == 5 and not channel["valid"], channel
        assert channel["flow_ul_min"] is None and channel["temp_c"] is None, channel
        csvs = list(fsw.data_dir.glob("HK1_*.csv"))
        assert len(csvs) == 1 and "sensor_seq" in csvs[0].read_text()
        assert not list(fsw.data_dir.glob("HK2*.csv"))
        sensor = json.loads(fsw.console.run("--json", "sen_stat", "bme"))
        assert sensor["ok"] and bytes.fromhex(sensor["payload_hex"]) == struct.pack(
            "<H3h", 7, 2300, 10000, 4500), sensor

        submit_config(fsw, 1)
        wait_until(calls.exists, 4, "Collect write was never dispatched")
        start = time.monotonic()
        fsw.link.txrx(0, 0).expect_ack(0, 0, 4)
        assert time.monotonic() - start < 1, "CSP write blocked ping"
        result = collect_result(fsw.link, 1)
        assert result == (3, "CAN config=2 1 4 1 0 0 120"), result
        print("CSP worker, schema-6 snapshot, and nonblocking dispatch passed")
    finally:
        fsw.stop()


if __name__ == "__main__":
    main()
