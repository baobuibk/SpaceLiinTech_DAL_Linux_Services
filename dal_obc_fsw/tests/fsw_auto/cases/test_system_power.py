"""T-SYS / T-VOUT / T-PEN / T-PST: sys_info, PDU VOUT, power enable and status (tier A).

Backed by FakePdu (Modbus slave following the DAL_PDU register map), ExpModel (EXP CLI) and
fake LED-class files for the OBC rails. Peripheral facts: docs/flight_sw_test_plan.md section 2.4.
"""
import json
import os
import re
import struct
import time
import unittest

from fsw_auto import fixtures
from fsw_auto.fake_exp import ExpModel
from fsw_auto.fixtures import FswTestCase

SYS_INFO, SYS_RTC, VOUT, PEN, PST = 0x00, 0x01, 0x02, 0x03, 0x04


class RtcSandbox(unittest.TestCase):
    def test_set_and_read_without_changing_host_clock(self):
        fsw = fixtures.Fsw(extra_env={"DAL_OBC_RTC_SIMULATE": "1"}).start()
        try:
            host_before = time.time()
            epoch = 1_700_000_000
            reply = json.loads(fsw.console.run("--json", "sys_rtc_cfg", str(epoch)))
            self.assertTrue(reply["ok"], reply)
            self.assertEqual(bytes.fromhex(reply["payload_hex"]), struct.pack("<I", epoch))
            readback = fsw.link.txrx(1, SYS_RTC).expect_ack(1, SYS_RTC, 4)
            self.assertAlmostEqual(struct.unpack("<I", readback)[0], epoch, delta=2)
            self.assertTrue(json.loads(fsw.console.run("--json", "sys_rtc_cfg", "rtc", "set", str(epoch+30)))["ok"])
            fsw.link.txrx(1, SYS_RTC, bytes.fromhex("0100000000000000")).expect_err(0)
            readback = fsw.link.txrx(1, SYS_RTC).expect_ack(1, SYS_RTC, 4)
            self.assertAlmostEqual(struct.unpack("<I", readback)[0], epoch+30, delta=2)
            self.assertAlmostEqual(time.time(), host_before, delta=5)
        finally:
            fsw.stop()
OBC, EXP, PDU = 3, 4, 5

# gui_state.h
TRANS_ON, ENABLED, SET_VALID, VOLT_VALID, CURR_VALID = 0x01, 0x02, 0x04, 0x08, 0x10
# power_stat.c
CONTROL_KNOWN, CONTROL_ON, VOLT_OK, CURR_OK, FRESH = 0x01, 0x02, 0x04, 0x08, 0x10

CONFIG = (fixtures.ROOT / "include/dal_obc_config.h").read_text()


def config(name):
    return int(re.search(rf"#define {name}\s+(\d+)", CONFIG).group(1))


def records(payload):
    return [payload[12 + 28 * i: 40 + 28 * i] for i in range(3)]


class Base(FswTestCase):
    exp_responder = ExpModel()

    def setUp(self):
        super().setUp()
        self.fsw.pdu.reset()
        self.fsw.pdu.online = True
        self.fsw.pdu.requests.clear()
        model = self.exp_responder
        model.__init__()
        for led in self.fsw.leds.iterdir():
            (led / "brightness").write_text("0\n")

    def led(self, name):
        return (self.fsw.leds / name / "brightness").read_text().strip()


class SysInfo(unittest.TestCase):
    def start(self, **pdu):
        self.fsw = fixtures.Fsw(exp_responder=ExpModel(), pdu_initial=pdu)
        self.addCleanup(self.fsw.stop)
        self.link = self.fsw.start().link
        if pdu.get("online", True):
            # Wait for the first version poll, including malformed replies.
            deadline = time.monotonic() + 4
            while (3, 99, 10) not in self.fsw.pdu.requests:
                self.assertLess(time.monotonic(), deadline, "missing PDU identity probe")
                time.sleep(0.05)
            if pdu.get("patch", 0) <= 255:
                while not self.link.txrx(1, SYS_INFO).expect_ack(1, SYS_INFO, 96)[2] & 1:
                    self.assertLess(time.monotonic(), deadline, "PDU identity not cached")
                    time.sleep(0.05)


    def test_sys_01_layout_without_csp(self):
        self.start()
        p = self.link.txrx(1, SYS_INFO).expect_ack(1, SYS_INFO, 96)
        self.assertEqual(p[0:2], bytes((1, 3)))
        self.assertEqual(p[2] & 7, 0b101)  # No CSP identity in this fixture
        self.assertAlmostEqual(struct.unpack_from("<I", p, 4)[0], time.time(), delta=5)
        pdu, exp, obc = records(p)
        self.assertEqual(pdu[:8], bytes((1, 1, 1, 0, 0, 0, 1, 0)))     # hw 1.0.0, fw 0.1.0
        self.assertEqual(pdu[8:28].rstrip(b"\0"), b"01A2B3C4")        # 8 hex digits of the build
        self.assertEqual(exp[:8], bytes((2, 0)) + bytes([255]) * 6)
        self.assertEqual(exp[8:], bytes(20))
        self.assertEqual(obc[:8], bytes((3, 1, config("DAL_OBC_HW_VERSION_MAJOR"),
                                         config("DAL_OBC_HW_VERSION_MINOR"),
                                         config("DAL_OBC_HW_VERSION_PATCH"),
                                         config("DAL_OBC_VERSION_MAJOR"),
                                         config("DAL_OBC_VERSION_MINOR"),
                                         config("DAL_OBC_VERSION_PATCH"))))
        self.assertEqual(obc[8:], bytes(20))

    def test_sys_sd_usage_header(self):
        self.start()
        p = self.link.txrx(1, SYS_INFO).expect_ack(1, SYS_INFO, 96)
        path = "/home/bee/data"
        if not os.path.ismount(path):
            self.assertEqual((p[3], p[8:12]), (0, bytes(4)))
            return
        fs = os.statvfs(path)
        self.assertTrue(1 <= p[3] <= 49)
        used, size = struct.unpack_from("<HH", p, 8)
        self.assertEqual(size, (fs.f_blocks * fs.f_frsize) >> (p[3] - 1))
        self.assertLessEqual(used, size)

    def test_sys_02_payload_not_allowed(self):
        self.start()
        self.link.txrx(1, SYS_INFO, b"\0").expect_err(0)

    def test_sys_03_pdu_offline(self):
        self.start(online=False)
        p = self.link.txrx(1, SYS_INFO, timeout=10).expect_ack(1, SYS_INFO, 96)
        pdu = records(p)[0]
        self.assertEqual(p[2] & 7, 0b100)
        self.assertEqual(pdu[:8], bytes((1, 0, 1, 0, 0, 0xFF, 0xFF, 0xFF)))
        self.assertEqual(pdu[8:], bytes(20))

    def test_sys_04_no_uart_identity_substitution(self):
        self.start()
        p = self.link.txrx(1, SYS_INFO).expect_ack(1, SYS_INFO, 96)
        self.assertEqual(records(p)[1][1], 0)
        self.assertNotIn("version", self.fsw.exp.commands)

    def test_sys_05_pdu_identity_must_match(self):
        self.start(version=0x0203, patch=7)
        p = self.link.txrx(1, SYS_INFO).expect_ack(1, SYS_INFO, 96)
        self.assertEqual(records(p)[0][5:8], bytes((2, 3, 7)))

    def test_sys_06_patch_must_fit_a_byte(self):
        self.start(version=0x0203, patch=0x0100)
        p = self.link.txrx(1, SYS_INFO).expect_ack(1, SYS_INFO, 96)
        self.assertEqual((p[2] & 1, records(p)[0][1]), (0, 0))


class Rtc(Base):
    def test_rtc_01_get(self):
        p = self.link.txrx(1, SYS_RTC).expect_ack(1, SYS_RTC, 4)
        self.assertAlmostEqual(struct.unpack("<I", p)[0], time.time(), delta=3)

    def test_object_actions_and_reserved_bytes(self):
        for obj, action, reserved, arg in [(0,1,0,0),(2,2,0,0),(3,1,1,0),(4,1,0,1)]:
            self.link.txrx(1, SYS_RTC, struct.pack("<BBHI", obj, action, reserved, arg)).expect_err(0)
        for args in [("rtc","get"), ("obc","reboot"), ("exp","reset"), ("pdu","reset"), ("pdu","bootloader")]:
            reply = json.loads(self.fsw.console.run("--json", "sys_rtc_cfg", *args))
            self.assertTrue(reply["ok"], reply)
            self.assertEqual(len(bytes.fromhex(reply["payload_hex"])), 4)
        self.assertIn("reset", self.fsw.exp.commands)
        self.assertIn((6,59,0xA501), self.fsw.pdu.requests)
        self.assertIn((6,59,0xB007), self.fsw.pdu.requests)

    def test_rtc_03_bad_lengths(self):
        # never a 4-byte payload here: that sets the host clock
        for n in (1, 2, 3, 5, 7, 9):
            self.link.txrx(1, SYS_RTC, bytes(n)).expect_err(0)


class Vout(Base):
    def vout(self, payload=b""):
        return self.link.txrx(1, VOUT, payload)

    def fields(self, tm):
        return struct.unpack("<HHHH", tm.expect_ack(1, VOUT, 8))

    def test_vout_01_get_before_any_setpoint(self):
        self.assertEqual(self.fields(self.vout()), (0xFFFF, 0, 0, VOLT_VALID | CURR_VALID))

    def test_vout_02_set_programs_pdu_and_reads_back(self):
        setpoint, mv, ma, flags = self.fields(self.vout(struct.pack("<H6x", 5000)))
        self.assertEqual((setpoint, mv, ma), (5000, 0, 0))                     # VOUT output still off
        self.assertEqual(flags, TRANS_ON | SET_VALID | VOLT_VALID | CURR_VALID | 0x20)  # TRANS powered first
        self.assertEqual([w for w in self.fsw.pdu.writes()], [(6, 0, 5000)])

    def test_vout_03_range(self):
        for mv, ok in ((799, False), (800, True), (20000, True), (20001, False)):
            with self.subTest(mv):
                tm = self.vout(struct.pack("<H6x", mv))
                tm.expect_ack(1, VOUT, 8) if ok else tm.expect_err(1)
        self.assertEqual([w[2] for w in self.fsw.pdu.writes()], [800, 20000])  # rejects never reach the PDU

    def test_vout_04_length_rules(self):
        for n in (1, 3, 4):
            self.vout(bytes(n)).expect_err(0)

    def test_vout_05_pdu_down(self):
        self.fsw.pdu.online = False
        deadline = time.monotonic() + 12
        while not self.vout().is_err:
            self.assertLess(time.monotonic(), deadline, "offline PDU still cached")
            time.sleep(0.2)
        self.vout().expect_err(3)
        self.link.txrx(1, VOUT, struct.pack("<H6x", 5000), timeout=10).expect_err(3)

    def test_vout_06_pdu_rejects_value(self):
        # OBC accepts 800..20000, so make the PDU the one that refuses
        import fsw_auto.fake_pdu as fp
        old = fp.SETPOINT_RANGE
        fp.SETPOINT_RANGE = (6000, 7000)
        try:
            self.link.txrx(1, VOUT, struct.pack("<H6x", 5000)).expect_err(3)
        finally:
            fp.SETPOINT_RANGE = old

    def test_vout_07_identity_is_checked_before_a_write(self):
        self.fsw.pdu.build = 0
        self.fsw.pdu.requests.clear()
        self.link.txrx(1, VOUT, struct.pack("<H6x", 5000)).expect_ack(1, VOUT, 8)
        self.assertEqual(self.fsw.pdu.requests[0], (3, 99, 2))                  # identity first


class PowerEnable(Base):
    def pen(self, board, select=None, on=0, flags=0, timeout=10):
        shift = {OBC: 0, EXP: 8, PDU: 11}[board]
        word = 0 if select is None else (select << shift) | (bool(on) << 13) | (flags << 14)
        payload = b"" if select is None else struct.pack("<H", word)
        return self.link.txrx(1, PEN, payload, timeout=timeout)

    def rails(self, board, reply):
        word, = struct.unpack("<H", reply.expect_ack(1, PEN, 2))
        shift, mask = {OBC: (0, 255), EXP: (8, 7), PDU: (11, 3)}[board]
        return (word >> shift) & mask

    def test_pen_01_get_all_boards(self):
        word, = struct.unpack("<H", self.pen(OBC).expect_ack(1, PEN, 2))
        self.assertTrue(word & 0x2000)
        self.assertEqual(word & 0xff, 0)

    def test_pen_02_bad_lengths_and_retired_address(self):
        for n in (1, 3, 5, 6, 7):
            self.link.txrx(1, PEN, bytes(n)).expect_err(0)
        self.link.txrx(1, 0x32, bytes([OBC])).expect_err(3)

    def test_pen_03_select_rules(self):
        for word in (0, 0x8001, 0x4001, 0x6100, 0x4900):
            self.link.txrx(1, PEN, struct.pack("<H", word)).expect_err(1)
        self.assertEqual(self.fsw.pdu.writes(), [])

    def test_pen_04_every_obc_output_switches_its_led(self):
        names = ["pow_onoff_ai", "pow_onoff_fpga", "usb_1_pwr_en", "usb_2_pwr_en",
                 "usb_3_pwr_en", "usb_4_pwr_en", "pow_mipicam_1", "pow_mipicam_2"]
        for bit, name in enumerate(names):
            with self.subTest(name):
                self.assertEqual(self.rails(OBC, self.pen(OBC, 1 << bit, 1 << bit)), 1 << bit)
                self.assertEqual(self.led(name), "1")
                self.assertEqual(sum(self.led(n) == "1" for n in names), 1)
                self.assertEqual(self.rails(OBC, self.pen(OBC, 1 << bit, 0)), 0)
                self.assertEqual(self.led(name), "0")

    def test_pen_05_camera_off_also_disables_its_i2c_switch(self):
        (self.fsw.leds / "en_i2c_mipicam_2" / "brightness").write_text("1\n")
        self.pen(OBC, 0x80, 0x80)
        self.assertEqual(self.led("en_i2c_mipicam_2"), "1")   # power-on leaves the I2C switch alone
        self.pen(OBC, 0x80, 0)
        self.assertEqual((self.led("pow_mipicam_2"), self.led("en_i2c_mipicam_2")), ("0", "0"))

    def test_pen_06_obc_multiple_outputs_in_one_request(self):
        self.assertEqual(self.rails(OBC, self.pen(OBC, 0x3F, 0x3F)), 0x3F)
        self.assertEqual(self.rails(OBC, self.pen(OBC, 0xFF, 0)), 0)

    def test_pen_07_obc_led_missing_is_reported_as_failed(self):
        led = self.fsw.leds / "usb_3_pwr_en"            # bit 4; removing the directory, not just the
        (led / "brightness").unlink()                   # file: the OBC would re-create a bare file
        led.rmdir()
        try:
            self.pen(OBC, 0x10, 0x10).expect_err(1)
        finally:
            led.mkdir()
            (led / "brightness").write_text("0\n")

    def test_pen_10_pdu_vout_needs_a_setpoint(self):
        self.pen(PDU, 1, 1).expect_err(1)     # PDU refuses, bit 0 failed

    def test_pen_11_pdu_sequence(self):
        self.link.txrx(1, VOUT, struct.pack("<H6x", 5000)).expect_ack(1, VOUT, 8)
        self.assertEqual(self.rails(PDU, self.pen(PDU, 1, 1)), 3)     # VOUT on pulled TRANS on
        self.assertEqual(self.rails(PDU, self.pen(PDU, 2, 0)), 0)     # TRANS off dropped VOUT too
        self.assertEqual(self.rails(PDU, self.pen(PDU, 3, 3)), 3)
        self.assertEqual(self.rails(PDU, self.pen(PDU, 1, 0)), 2)     # VOUT off, TRANS stays

    def test_pen_12_pdu_down_is_a_hardware_error(self):
        self.fsw.pdu.online = False
        word, = struct.unpack("<H", self.pen(PDU).expect_ack(1, PEN, 2))
        self.assertTrue(word & 0x2000)  # OBC rail status remains available
        self.pen(PDU, 2, 2).expect_err(1)

    def test_retired_pdu_commands_do_not_write_modbus(self):
        self.fsw.pdu.latched_fault = True
        for addr, payload in ((0x1c, b""), (0x1c, b"\x01"), (0x1d, b""),
                              (0x1d, struct.pack("<BI", 2, 1500))):
            self.link.txrx(1, addr, payload).expect_err(3)
        for args in (("pdu_fault_clear",), ("pdu_heartbeat", "off", "750"),
                     ("pdu_heartbeat", "enable", "off")):
            self.assertFalse(json.loads(self.fsw.console.run("--json", *args))["ok"])
        self.assertTrue(self.fsw.pdu.latched_fault)
        self.assertEqual(self.fsw.pdu.writes(), [])

    def test_pdu_bootloader_accepts_key_and_then_goes_offline(self):
        self.link.txrx(1, 0x1e, b"\x01").expect_err(3)
        response = json.loads(self.fsw.console.run("--json", "sys_rtc_cfg", "pdu", "bootloader"))
        self.assertTrue(response["ok"], response)
        self.assertEqual(len(bytes.fromhex(response["payload_hex"])), 4)
        self.assertIn((6, 59, 0xB007), self.fsw.pdu.writes())
        self.assertTrue(self.fsw.pdu.bootloader_requested)
        self.assertFalse(self.fsw.pdu.online)

    def test_pen_20_exp_switching_and_force(self):
        model = self.exp_responder
        self.assertEqual(self.rails(EXP, self.pen(EXP, 1, 1)), 1)
        self.assertEqual(self.rails(EXP, self.pen(EXP, 7, 7)), 7)
        model.refuse_normal_off = {"motor"}
        self.pen(EXP, 4, 0).expect_err(1)     # refused: motor stays on, bit 2 failed
        self.assertEqual(self.rails(EXP, self.pen(EXP, 4, 0, flags=1)), 3)
        self.assertIn("power_motor_off force", self.fsw.exp.commands)

    def test_pen_21_exp_unreachable(self):
        self.exp_responder.extra["power_all_get"] = ""
        self.pen(EXP, 4, 4).expect_err(1)

    def test_pen_22_exp_readback_clears_missing_uart_ack(self):
        self.assertEqual(self.rails(EXP, self.pen(EXP, 4, 4)), 4)
        model = self.exp_responder
        def missing_ack(command):
            if command == "power_motor_off":
                model.power["motor"] = False
                return "power_motor_off"  # command applied, expected OK line lost
            return model(command)
        self.fsw.exp.responder = missing_ack
        self.assertEqual(self.rails(EXP, self.pen(EXP, 4, 0)), 0)

    def test_pen_23_exp_all_uses_one_mcu_command(self):
        before = len(self.fsw.exp.commands)
        self.assertEqual(self.rails(EXP, self.pen(EXP, 7, 7)), 7)
        self.assertEqual(self.fsw.exp.commands[before:],
                         ["power_all_on", "power_all_get"])
        self.exp_responder.refuse_normal_off = {"motor"}
        before = len(self.fsw.exp.commands)
        self.pen(EXP, 7, 0).expect_err(1)
        self.assertEqual(self.fsw.exp.commands[before:],
                         ["power_all_off", "power_all_get"])
        before = len(self.fsw.exp.commands)
        self.assertEqual(self.rails(EXP, self.pen(EXP, 7, 0, flags=1)), 0)
        self.assertEqual(self.fsw.exp.commands[before:],
                         ["power_all_off force", "power_all_get"])

    def test_console_exp_readback_uses_global_mask(self):
        reply = json.loads(self.fsw.console.run("--json", "pwr_en", "EXP", "get"))
        self.assertTrue(reply["ok"], reply)
        self.assertEqual((reply["type"], reply["address"]), (1, PEN))
        self.assertEqual(bytes.fromhex(reply["payload_hex"]), self.pen(EXP).expect_ack(1, PEN, 2))


class PowerStatus(Base):
    def wait_pdu(self, predicate):
        deadline = time.monotonic() + 12
        while True:
            records = self.stat(PDU)[2]
            if predicate(records):
                return records
            self.assertLess(time.monotonic(), deadline, f"PDU cache did not update: {records}")
            time.sleep(0.2)

    def stat(self, board, mask=0, timeout=10):
        # Board/mask is a local test filter; native TC always uses report 0.
        p=self.link.txrx(1,PST,b"\x00",timeout=timeout).expect_ack(1,PST)
        schema,count,errors=struct.unpack_from("<HHH",p)
        self.assertEqual(schema,0x200);self.assertEqual(len(p),22+6*count)
        self.assertLessEqual(len(p),200)
        recs=[]
        for at in range(6,len(p)-16,6):
            d,mv,ma=struct.unpack_from("<HHh",p,at);bit=d&15;flags=d>>7&31
            if (d>>4&7)==board and (not mask or mask&(1<<bit)):
                recs.append((bit,flags,0 if flags&FRESH else 0xffff,mv,ma))
        return board,0,recs

    def test_pst_01_pdu_values_and_flags(self):
        pdu = self.fsw.pdu
        pdu.setpoint, pdu.vout_en, pdu.trans_en = 5000, True, True
        recs = self.wait_pdu(lambda rows: rows[0][3] == 5000)
        by = {r[0]: r for r in recs}
        self.assertEqual(sorted(by), [0, 1, 2, 3])
        self.assertEqual(by[0][1], CONTROL_KNOWN | CONTROL_ON | VOLT_OK | CURR_OK | FRESH)
        self.assertEqual((by[0][3], by[0][4]), (5000, pdu.vout_ma))
        self.assertEqual((by[1][3], by[1][4]), (4980, 300))
        self.assertEqual(by[2][1], VOLT_OK | FRESH)                      # INPUT_12V: voltage only
        self.assertEqual(by[2][3], 11900)
        self.assertEqual(by[3][3], 5010)

    def test_pst_02_unavailable_current_clears_its_flag(self):
        self.fsw.pdu.vout_ma = 0xFFFF
        self.fsw.pdu.trans_en = True
        recs = self.wait_pdu(lambda rows: rows[0][1] & CONTROL_KNOWN and not rows[0][1] & CURR_OK)
        by = {r[0]: r for r in recs}
        self.assertEqual(by[0][1] & CURR_OK, 0)
        self.assertEqual(by[0][1] & VOLT_OK, VOLT_OK)

    def test_pst_03_local_filter_selects_records(self):
        _, _, recs = self.stat(PDU, 0b0101)
        self.assertEqual([r[0] for r in recs], [0, 2])
        _, _, recs = self.stat(PDU, 0b1000)
        self.assertEqual([r[0] for r in recs], [3])

    def test_pst_04_invalid_board_or_mask(self):
        for board, mask in ((0, 0), (1, 0), (6, 0), (PDU, 0x10), (EXP, 0x80)):
            with self.subTest((board, mask)):
                self.link.txrx(1, PST, struct.pack("<BH", board, mask)).expect_err(0)
        for n in (0, 2, 3, 4):
            self.link.txrx(1, PST, bytes(n)).expect_err(0)

    def test_pst_05_pdu_down_reports_everything_unavailable(self):
        self.fsw.pdu.online = False
        recs = self.wait_pdu(lambda rows: all(not row[1] for row in rows))
        for rec in recs:
            self.assertEqual((rec[1], rec[2]), (0, 0xFFFF))

    def test_pst_10_obc_rails_and_controls(self):
        self.fsw.write_snapshot()
        self.fsw.wait_tm_get()
        self.fsw.write_snapshot(pac_u2_valid=0)
        deadline = time.monotonic() + 5
        while True:
            _, _, recs = self.stat(OBC)
            if recs[4][1] == 0:
                break
            self.assertLess(time.monotonic(), deadline, "cache never saw pac_u2_valid=0")
            time.sleep(0.3)
        self.assertEqual(len(recs), 16)
        self.assertEqual(recs[0][1], VOLT_OK | CURR_OK | FRESH)
        self.assertEqual((recs[0][3], recs[0][4]), (5010, -125))
        self.assertEqual(recs[1][3:5], (5000, 200))
        for i in range(4, 8):                                    # U2 invalid: unavailable, zeroed
            self.assertEqual((recs[i][1], recs[i][2], recs[i][3], recs[i][4]), (0, 0xFFFF, 0, 0))
        for i in range(8, 16):
            self.assertEqual((recs[i][1], recs[i][2]), (CONTROL_KNOWN | FRESH, 0))
        self.link.txrx(1, PEN, struct.pack("<H", 0x2002)).expect_ack(1, PEN, 2)
        _, _, recs = self.stat(OBC, 1 << 9)
        self.assertEqual(recs[0][:2], (9, CONTROL_KNOWN | CONTROL_ON | FRESH))

    def test_pst_11_uart_state_does_not_substitute_for_csp(self):
        self.exp_responder.power["motor"] = True
        before = len(self.fsw.exp.commands)
        _, epoch, recs = self.stat(EXP)
        self.assertEqual(epoch, 0)
        self.assertEqual(len(recs), 7)
        for record in recs:
            self.assertEqual(record[1:], (0, 0xffff, 0, 0))
        self.assertNotIn("power_all_get", self.fsw.exp.commands[before:])

    def test_pst_12_pdu_poll_does_not_interfere(self):
        # Wait for the first healthy sample after the preceding offline case.
        self.wait_pdu(lambda rows: rows[2][3] == self.fsw.pdu.in12_mv)
        for _ in range(20):
            self.stat(PDU)
            self.link.txrx(1, VOUT).expect_ack(1, VOUT, 8)
        self.assertFalse([r for r in self.fsw.pdu.requests if r[0] in (5, 6)])


class ConsolePower(Base):
    def wait_report(self, predicate):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            reply = json.loads(self.fsw.console.run("--json", "pwr_stat", "all"))
            self.assertTrue(reply["ok"], reply)
            payload = bytes.fromhex(reply["payload_hex"])
            self.assertEqual(len(payload), 184)
            trailer = struct.unpack_from("<HHBBhIHH", payload, -16)
            if predicate(trailer):
                return payload, trailer
            time.sleep(0.2)
        self.fail(f"PDU trailer did not update: {trailer}")

    def test_con_07_pdu_status(self):
        self.fsw.pdu.setpoint, self.fsw.pdu.trans_en = 7000, True
        data, status = self.wait_report(lambda t: t[6] == 7000)
        self.assertEqual(status[4], 251)
        self.assertEqual(status[3], 3)
        self.assertEqual(struct.unpack_from("<H", data, -26)[0], 11900)
        self.assertEqual(struct.unpack_from("<H", data, -20)[0], 5010)
        self.assertFalse(json.loads(self.fsw.console.run("--json", "gui_state"))["ok"])

    def test_con_07b_pdu_silent(self):
        self.wait_report(lambda t: t[0])
        self.fsw.pdu.online = False
        _, status = self.wait_report(lambda t: not t[0])
        self.assertEqual(status[4:7], (-32768, 0xffffffff, 0xffff))
