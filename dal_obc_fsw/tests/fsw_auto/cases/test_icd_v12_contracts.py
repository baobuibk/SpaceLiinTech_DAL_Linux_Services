"""PDF v1.2 envelopes and DAL payload definitions, using PTYs and fake devices.

Native ACKs must contain uptime, never a job ID. Rich job queries use separate
extension addresses. No clock-setting requests or production files are used.
"""
import json
import struct
import time
import zlib
from unittest.mock import patch

from fsw_auto.fake_exp import ExpModel
from fsw_auto.fixtures import FswTestCase


def control(action, channel=0, value=0):
    return struct.pack('<BBBBI', action, channel, 0, 0, value)


class IcdV12Contracts(FswTestCase):
    exp_responder = ExpModel()

    def setUp(self):
        super().setUp()
        self.exp_responder.__init__()
        self.exp_responder.power.update(exp12v=True, sln_hd=True, motor=True)
        self.exp_responder.extra['dose_stop'] = 'OK dose stop requested; query dose_status'

    def local_self_test_status(self):
        reply = json.loads(self.fsw.console.run("--json", "sys_info", "self_test", "status"))
        self.assertTrue(reply["ok"], reply)
        return bytes.fromhex(reply["payload_hex"])

    def ack_uptime(self, ty, addr, payload):
        before = struct.unpack('<I', self.link.txrx(0, 0).expect_ack(0, 0, 4))[0]
        tm = self.link.txrx(ty, addr, payload)
        uptime = struct.unpack('<I', tm.expect_ack(ty, addr, 4))[0]
        self.assertEqual(len(tm.raw), 11)
        self.assertGreaterEqual(uptime, before)
        self.assertLessEqual(uptime, before + 10)

    def test_icd12_sys_info_self_test(self):
        for board in (1, 2):
            (self.fsw.leds / f"pow_mipicam_{board}/brightness").write_text("0\n")
        self.exp_responder.extra.update({"rtc_get hard": "--> Hard RTC: 04:05:06, 29/02/2024",
                                         "psram_id": "PSRAM ID: 9D 5D 01 02 03 04 05 06",
                                         "sln_detect": "QUEUED id=17; use sln_result 17",
                                         "sln_result 17": "id=17 result=DONE complete=0x00 uncertain=0x00\r\nread_mask=0x03 STATUS=0x0000AA01 CFG_CH0=0x7F7F00C0",
                                         "drv8910_detect": "ACCEPTED request=1 position=0\r\nDRV8910 identity=UNAVAILABLE result=ACCEPTED",
                                         "motor5_result 1": "DONE request=1 position=0\r\nDRV8910 config_ctrl=0x10 ic_id=1 expected_id=1 match=1",
                                         "device_presence FRAM": "PRESENCE FRAM OK",
                                         "device_presence U11": "PRESENCE U11 OK",
                                         "device_presence U15": "PRESENCE U15 MISS"})
        exp_file = self.fsw.tmp / "exp_data.json"
        self.addCleanup(exp_file.unlink, missing_ok=True)
        exp_file.write_text(json.dumps({"online": 1, "data_valid": 1, "obc_timestamp": int(time.time()),
                                        "board_temp_c": 30.25, "bme_temp_c": 31, "bme_press_pa": 72703,
                                        "bme_hum_rh": 46, "bme_gas_valid": 0, "imu_mask": 7,
                                        "imu_temp_c": 34, "imu_accel_mg": [50,-89,-988],
                                        "imu_gyro_dps": [0.28,-0.1,0], "pwr_volt_mv": [11449,11437,5006,4992],
                                        "pwr_curr_ma": [19,-10,149,4], "pwr_mw": [160,-55,718,4],
                                        "sensor_valid_mask": 247, "sensor_age_ms": [0] * 8,
                                        "sensor_status": [2, 2, 2, 4, 2, 2, 2, 2], "ntc_c": [-0.25, 0, 17.75, 99]}))
        self.fsw.write_snapshot()
        time.sleep(1.1)  # allow the one-second HK reader to consume the fresh fixture
        self.link.txrx(1, 0, bytes([2])).expect_err(0)
        idle = self.local_self_test_status()
        self.assertEqual(idle[:2], bytes([2, 0]))
        p = self.link.txrx(1, 0, b'\x01').expect_ack(1, 0, 96)
        self.assertEqual(p[:2], bytes([2, 1]))
        run_id = p[4:8]
        deadline = time.monotonic() + 35
        while p[1] == 1 and time.monotonic() < deadline:
            time.sleep(0.1)
            p = self.local_self_test_status()
            self.assertEqual(p[4:8], run_id)
        self.assertIn(p[1], (2, 3, 4))
        self.assertEqual(p[68], 2)
        name = p[48:68].split(bytes(1))[0].decode()
        self.assertRegex(name, r"^ST_[0-9]{10}\.csv$")
        import csv
        with (self.fsw.data_dir / name).open() as report:
            rows = list(csv.DictReader(report))
        self.assertEqual(set(rows[0]), {"board", "device", "test", "value", "status"})
        for i, board in enumerate(("OBC", "EXP", "PDU")):
            items = [row for row in rows if row["board"] == board]
            counts = [sum(row["status"] == status for row in items)
                      for status in ("OK", "FAIL", "MISS", "BLOCK", "UNSUP")]
            self.assertEqual(list(p[12+8*i:19+8*i]), [len(items), len(items), *counts])
        obc = {(r["device"], r["test"]): (r["value"], r["status"])
               for r in rows if r["board"] == "OBC"}
        self.assertTrue({"Storage", "CAT93", "S25", "FPGA"}.isdisjoint(device for device, _ in obc))
        self.assertEqual(obc["BoardTemp", "sample"], ("25.25", "OK"))
        self.assertEqual(obc["BME688", "sample"], ("T_C=24.00 P_Pa=101325 RH_pct=48.50 gas_ohm=123456", "OK"))
        expected_rails = [
            ("PAC-U6", "CH1_5V_SAMA7", "5.010 V -0.125 A"),
            ("PAC-U6", "CH2_5V_FPGA", "5.000 V 0.200 A"),
            ("PAC-U6", "CH3_3V3", "3.300 V 0.300 A"),
            ("PAC-U6", "CH4_5V_AI", "5.000 V 0.400 A"),
            ("PAC-U2", "CH1_PMIC_3V3", "3.300 V 0.100 A"),
            ("PAC-U2", "CH2_PMIC_DDR_1V35", "1.350 V 0.200 A"),
            ("PAC-U2", "CH3_PMIC_CORE_1V15", "1.150 V 0.300 A"),
            ("PAC-U2", "CH4_PMIC_CPU_1V15", "1.150 V 0.400 A"),
        ]
        for chip, channel, value in expected_rails:
            self.assertEqual(obc[chip, channel], (value, "OK"))
        exp = {(r["device"], r["test"]): (r["value"], r["status"])
               for r in rows if r["board"] == "EXP"}
        for key, value in {
            ("RTC", "clock"): "2024-02-29T04:05:06Z",
            ("FRAM", "id"): "manufacturer=0x04",
            ("PSRAM", "id"): "9D 5D 01 02 03 04 05 06",
            ("BoardTemp", "sample"): "30.25",
            ("BME688", "sample"): "T_C=31.00 P_Pa=72703 RH_pct=46.00 gas_ohm=NA",
            ("IMU", "sample"): "T_C=34.00 accel_mg=50/-89/-988 gyro_dps=0.280/-0.100/0.000",
            ("PAC1934", "CH1_12V_MOTOR"): "11.449 V 0.019 A 160 mW",
            ("PAC1934", "CH2_12V_EXP"): "11.437 V -0.010 A -55 mW",
            ("PAC1934", "CH3_5V_EXP"): "5.006 V 0.149 A 718 mW",
            ("PAC1934", "CH4_5V_SLN_HD"): "4.992 V 0.004 A 4 mW",
        }.items():
            self.assertEqual(exp[key], (value, "OK"))
        self.assertEqual(exp["MAX22200", "ack"], ("CFG_CH0=0x7F7F00C0", "OK"))
        self.assertEqual(exp["DRV8910", "chip_id"], ("ic_id=1", "OK"))
        self.assertNotIn(("U35", "ack"), exp)
        skipped = {
            "EXP": {"Valve1", "Valve2", "Valve3", "Valve4", "Motor0", "Motor1",
                    "Burn0", "Burn1", "Heater1", "Heater2", "Heater3", "Heater4",
                    "IRLED0", "IRLED1", "Bubble0", "Bubble1"},
            "PDU": {"Watchdog", "24C04", "TRANS-eFuse", "HeartbeatLED"},
        }
        for board, devices in skipped.items():
            self.assertTrue(devices.isdisjoint(r["device"] for r in rows if r["board"] == board))
        pump_results = {r["device"]: r["status"] for r in rows if r["device"] in ("U11", "U15")}
        self.assertEqual(pump_results, {"U11": "OK", "U15": "MISS"})
        pump_commands = [cmd for cmd in self.fsw.exp.commands
                         if "pump" in cmd.lower() or cmd.endswith((" U11", " U15"))]
        self.assertEqual(pump_commands, ["device_presence U11", "device_presence U15"])
        ntc = {(r["board"], r["device"]): (r["value"], r["status"]) for r in rows
               if r["device"].startswith("NTC")}
        for board, expected in (("OBC", ["12.34", "30.50", "30.00", "40.00"]),
                                ("EXP", ["-0.25", "0.00", "17.75"])):
            for channel, value in enumerate(expected, 1):
                self.assertEqual(ntc[board, f"NTC{channel}"], (value, "OK"))
        self.assertEqual(ntc["EXP", "NTC4"], ("", "FAIL"))
        self.assertEqual(ntc["PDU", "NTC"], ("25.10", "OK"))
        mipi = [(r["device"], r["test"], r["value"], r["status"]) for r in rows
                if r["device"] in ("MIPI1", "MIPI2")]
        self.assertEqual(mipi, [(board, "i2c", "power_off", "BLOCK") for board in ("MIPI1", "MIPI2")])
        cameras = [row for row in rows if row["test"] == "capture"]
        self.assertEqual([row["device"] for row in cameras], ["USB1", "USB2", "USB3", "USB4"])
        self.assertEqual([row["status"] for row in cameras], ["OK", "FAIL", "FAIL", "OK"])
        images = {row["value"] for row in cameras if row["status"] == "OK"}
        self.assertEqual(images, {name[:-4] + "U1.jpg", name[:-4] + "U4.jpg"})
        hk, sci1, _ = struct.unpack("<III", self.link.txrx(3, 0, b'\xff').expect_ack(3, 0, 12))
        found = set()
        for index in range(sci1):
            meta = self.link.txrx(3, 1, struct.pack("<BIH", 1, index, 4096)).expect_ack(3, 1, 41)
            image = meta[9:29].split(bytes(1))[0].decode()
            if image in images:
                found.add(image)
                data = self.link.txrx(3, 2, bytes(4)).expect_ack(3, 2)
                self.assertEqual(data, (self.fsw.data_dir / image).read_bytes())
        self.assertEqual(found, images)
        for index in range(hk):
            meta = self.link.txrx(3, 1, struct.pack("<BIH", 0, index, 128)).expect_ack(3, 1, 41)
            if meta[9:29].split(bytes(1))[0] == name.encode():
                size, crc, count = struct.unpack_from("<III", meta, 29)
                data = b"".join(self.link.txrx(3, 2, struct.pack("<I", chunk)).expect_ack(3, 2)
                                for chunk in range(count))
                self.assertEqual((len(data), zlib.crc32(data)), (size, crc))
                self.assertEqual(data, (self.fsw.data_dir / name).read_bytes())
                self.link.txrx(3, 3).expect_ack(3, 3, 4)
                break
        else:
            self.fail("report absent from HK catalog")
        self.link.txrx(1, 0, b'\x00').expect_err(0)
        self.link.txrx(1, 0, b'\x01\x00').expect_err(0)

    def test_icd12_adjustable_power_has_eight_byte_set(self):
        self.link.txrx(1, 2).expect_ack(1, 2, 8)
        self.link.txrx(1, 2, struct.pack('<H6x', 12000)).expect_ack(1, 2, 8)
        self.link.txrx(1, 2, struct.pack('<H', 12000)).expect_err(0)
        self.link.txrx(1, 2, struct.pack('<HH4x', 12000, 1)).expect_err(1)
        self.assertEqual(self.fsw.pdu.setpoint, 12000)

    def test_system_power_supply_all_rails(self):
        before = self.local_self_test_status()
        self.link.txrx(1, 2, struct.pack('<H6x', 9000)).expect_ack(1, 2, 8)
        self.exp_responder.power.update(exp12v=False, sln_hd=False, motor=False)
        reply = self.link.txrx(1, 3, bytes.fromhex("ff 3f")).expect_ack(1, 3, 2)
        self.assertEqual(reply, bytes.fromhex("ff ff"))
        self.assertEqual(self.fsw.pdu.setpoint, 9000)
        self.assertTrue(all(self.exp_responder.power.values()))
        idle = self.local_self_test_status()
        self.assertEqual(idle, before)

    def test_system_power_supply_unset_vout(self):
        self.fsw.pdu.reset()
        self.assertEqual(self.link.txrx(1, 3, bytes.fromhex("ff 3f")).expect_ack(1, 3, 2), b"\xff\xff")
        self.assertEqual(self.fsw.pdu.setpoint, 12000)
        before_repeat = len(self.fsw.pdu.requests)
        self.link.txrx(1, 3, bytes.fromhex("ff 3f")).expect_ack(1, 3, 2)
        self.assertNotIn((6, 0, 12000), self.fsw.pdu.requests[before_repeat:])
        self.assertTrue(self.fsw.pdu.trans_en)
        self.assertTrue(self.fsw.pdu.vout_en)

    def test_system_power_supply_unreadable_target(self):
        pdu = self.fsw.pdu
        pdu.reset()
        pdu.setpoint = 9000
        handle = pdu.handle

        def fail_target_read(func, offset, value):
            if (func, offset) == (3, 0):
                return pdu._exception(func, 4)
            return handle(func, offset, value)

        with patch.object(pdu, "handle", side_effect=fail_target_read):
            self.link.txrx(1, 3, bytes.fromhex("ff 3f")).expect_err(1)
        self.assertEqual(pdu.setpoint, 9000)
        self.assertFalse(pdu.vout_en)

    def test_icd12_power_mask_changes_only_selected_rails(self):
        self.link.txrx(1, 3, struct.pack('<H', 0x2001)).expect_ack(1, 3, 2)
        self.assertEqual((self.fsw.leds / 'pow_onoff_ai/brightness').read_text(), '1\n')
        self.assertEqual((self.fsw.leds / 'pow_onoff_fpga/brightness').read_text(), '0\n')
        p = self.link.txrx(1, 3).expect_ack(1, 3, 2)
        word, = struct.unpack('<H', p)
        self.assertTrue(word & 1)
        self.assertTrue(word & (1 << 13))  # OBC board readback valid
        self.link.txrx(1, 3, struct.pack('<H', 1)).expect_ack(1, 3, 2)
        self.link.txrx(1, 3, b'\x03').expect_err(0)
        self.link.txrx(1, 3, bytes(6)).expect_err(0)
        self.link.txrx(1, 0x32, bytes([3])).expect_err(3)
        self.link.txrx(1, 3, bytes(2)).expect_err(1)

    def test_icd12_all_sensor_selectors_and_invalid_sentinels(self):
        for selector, size in [(0, 58), (1, 24), (2, 8), (3, 16), (4, 10)]:
            with self.subTest(selector=selector):
                p = self.link.txrx(1, 6, bytes([selector])).expect_ack(1, 6, size)
                self.assertLessEqual(len(p), 200)
                if selector in (2, 3, 4):
                    # No EXP snapshot: unknown temperatures are not encoded as 0 C.
                    self.assertEqual(p[:2], b'\0\0')
                    self.assertEqual(p[2:], b'\0\x80' * ((size - 2) // 2))
        self.link.txrx(1, 6, b'\x05').expect_err(0)

    def test_icd12_camera_empty_get_and_aggregate_status(self):
        p = self.link.txrx(1, 0x10).expect_ack(1, 0x10, 32)
        self.assertEqual(p[0], 1)
        self.link.txrx(1, 0x10, b'\x02').expect_err(0)
        self.link.txrx(1, 0x12, bytes(5)).expect_err(0)
        started = int(time.time())
        request_id = 78120
        self.ack_uptime(1, 0x11, struct.pack('<BBBBI', 1, 2, 0, 1, request_id))
        deadline = time.monotonic() + 3
        while True:
            p = self.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)
            states, mipi, ir = struct.unpack('<HHH', p)
            if (states >> 4) & 15 == 3:
                break
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.02)
        self.assertEqual(mipi, 0)
        self.assertEqual(ir, 0x8080)  # Both MCU buffer outputs are known low.
        images = list((self.fsw.data_dir).glob("USB1_*.jpg"))
        assert len(images) == 1
        assert images[0].name in {time.strftime("USB1_%m%d%H%M%S.jpg", time.gmtime(t))
                                  for t in range(started, int(time.time()) + 1)}
        # The fixture uses a separate capture directory. Register the JPEG at
        # its normal catalog location and verify all 19 filename bytes on wire.
        image = images[0]
        catalog = self.fsw.data_dir / "images/usb" / image.name
        catalog.parent.mkdir(parents=True, exist_ok=True)
        catalog.write_bytes(image.read_bytes())
        self.addCleanup(catalog.unlink)
        _, count, _ = struct.unpack("<III", self.link.txrx(3, 0, b'\xff').expect_ack(3, 0, 12))
        names = [self.link.txrx(3, 1, struct.pack("<BIH", 1, i, 512)).expect_ack(3, 1, 41)[9:29]
                 for i in range(count)]
        self.assertIn(image.name.encode().ljust(20, bytes(1)), names)
        self.link.txrx(1, 0x31, struct.pack("<BI", 2, request_id)).expect_err(3)

    def test_icd12_fluid_motor_and_experiment_ack_are_uptime(self):
        self.link.txrx(1, 0x17, bytes([1, 1, 1, 5, 0, 0, 0, 0])).expect_err(1)
        self.ack_uptime(1, 0x1a, bytes.fromhex("a101010000000000"))
        self.ack_uptime(1, 0x1a, bytes.fromhex("a101060000000000"))
        self.ack_uptime(2, 2, bytes([1, 1, 2]) + bytes(5))
        self.link.txrx(1, 0x1a, control(8, 2, 100)).expect_err(1)

    def test_icd12_profile_native_and_retired_query(self):
        self.link.txrx(2, 3).expect_ack(2, 3, 32)
        self.link.txrx(2, 4).expect_ack(2, 4, 1)
        self.link.txrx(2, 3, bytes(32)).expect_err(1)
        self.link.txrx(2, 0x10, bytes([0, 0, 2]) + bytes(29)).expect_err(3)

    def test_icd12_console_native_and_extension_routes(self):
        for command, ty, addr, length in [
            ('pwr_en get', 1, 3, 2),
            ('pwr_en OBC get', 1, 3, 2),
            ('uvc_cfg get', 1, 0x10, 32),
            ('uvc_cfg 1 get', 1, 0x10, 32),
            ('uvc_stat', 1, 0x12, 6),
            ('rba_ctl init', 1, 0x1a, 4),
        ]:
            with self.subTest(command=command):
                reply = json.loads(self.fsw.console.run('--json', *command.split()))
                self.assertTrue(reply['ok'], reply)
                self.assertEqual((reply['type'], reply['address'], reply['length']), (ty, addr, length))

    def test_icd12_retired_commands_are_rejected_on_both_transports(self):
        for ty, addresses, error in [(1, (7, 0x1c, 0x1d, 0x1e, 0x30, 0x31, 0x32, 0x36, 0x37, 0x38), 3),
                                     (2, (*range(10, 17), 0x12), 3),
                                     (4, (2,), 0), (255, (0, 1), 0)]:
            for address in addresses:
                with self.subTest(ty=ty, address=address):
                    self.link.txrx(ty, address).expect_err(error)
        for table in (0, 2, 3, 6, 12):
            self.link.txrx(2, 0x0f, bytes([table])).expect_err(3)
        for command in ("exp_run help", "exp_csp_snapshot 2", "exp_csp_snapshot 6",
                        "exp_csp_set 5 apply_profile 128", "exp_csp_result 1", "exp_csp_refresh 0",
                        "tm_obc_get", "gui_state",
                        "port_cfg get", "sys_reboot", "shell echo", "uvc_cfg 2 get",
                        "thp_cfg heater get 2", "exp_cfg get 1", "fld_cfg get 1"):
            with self.subTest(command=command):
                self.assertFalse(json.loads(self.fsw.console.run("--json", *command.split()))["ok"])

    def test_icd12_rejects_non_pdf_lengths_for_every_native_handler(self):
        addresses = {0: [0], 1: [0, 1, 2, 3, 4, 5, 6, 0x10, 0x11, 0x12,
                                 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b],
                     2: list(range(3)), 3: list(range(6)), 4: [0]}
        # No native TC in these PDF tables has LENGTH 3.
        for ty, commands in addresses.items():
            for addr in commands:
                with self.subTest(type=ty, addr=addr):
                    self.link.txrx(ty, addr, bytes(3)).expect_err(0)
