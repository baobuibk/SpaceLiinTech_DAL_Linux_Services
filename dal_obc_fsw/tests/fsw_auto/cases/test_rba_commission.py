"""Native SYSTEM commissioning over CAN with a control-only EXP PTY. Timings use the production clock."""
import time
import unittest

from fsw_auto.fixtures import Fsw


class RbaCommission(unittest.TestCase):
    def setUp(self):
        self.home = True
        self.home_delay = 0
        self.initialized_at = None
        self.post_burn_home = True
        self.moving = self.max_timeout = False
        self.rail = False
        self.reject_power = False
        self.report_rail = True
        self.power_on_at = self.abort_at = None
        self.pac = self.snapshot
        self.legacy = self.init_failed = self.asleep = False
        self.fired = self.moved = None
        self.off_at = None
        self.allow_off = True
        self.support_timed = True
        self.uart_polls = []
        self.stroke_ms = 100000
        self.step_limit = 1000
        self.motion_token = None
        self.home_timeout = self.off_unconfirmed = False
        self.fsw = Fsw(self.exp)
        self.addCleanup(self.fsw.stop)
        self.addCleanup(lambda: self.assertFalse(self.uart_polls, self.fsw.exp.commands))
        self.fire_file = self.fsw.tmp / "fire"
        self.can_mode = self.fsw.tmp / "mode"
        self.ticket = 0
        self.manual = self._testMethodName == "test_burn_can_manual"
        self.enable_can()
        self.fsw.start()

    def enable_can(self):
        from test_exp_csp import IDENTITY_ROWS, ROWS, THERMAL_ROWS, INVENTORY_ROWS, ICD_ROWS
        tables = {"0": IDENTITY_ROWS, "2": ROWS, "3": THERMAL_ROWS,
                  "6": INVENTORY_ROWS, "12": ICD_ROWS}
        self.can_mode.write_text("normal")
        self.icd = ICD_ROWS
        client = self.fsw.tmp / "fake-can"
        client.write_text("""#!/usr/bin/env python3
from pathlib import Path
import sys, time
root = Path(__file__).parent
mode = (root / 'mode').read_text()
if mode == 'offline' or any(arg.startswith('-k') for arg in sys.argv):
    sys.exit(1)
if 'ping' in sys.argv:
    print('reply in 1 ms')
    sys.exit(0)
table = sys.argv[-1]
if table != '9':
    rows = %r[table]
    if table == '12' and (root / 'cycle').exists():
        rows = (root / 'cycle').read_text()
    elif table == '12' and (root / 'fire').exists():
        seq = int(time.monotonic() * 1000) & 0xffffffff
        rows = rows.replace('seq U32 52', 'seq U32 ' + str(seq))
        rows = rows.replace('rba_stat U8 1 1 1 0', 'rba_stat U8 1 1 1 224')
    print(rows)
    sys.exit(0)
(root / 'table9').touch()
sys.exit(1)
""" % tables)
        client.chmod(0o755)
        self.fsw.extra_env = {"DAL_EXP_CSP_ENABLE": "1", "DAL_EXP_CSP_CLIENT": str(client)}

    @staticmethod
    def snapshot(volts=12.1, age=0):
        return int(volts * 1000), age

    def publish_can(self):
        if self.manual:
            return
        now = time.monotonic()
        seq = int(now * 1000) & 0xffffffff
        mv, age = self.pac() if self.rail else (0, 0)
        flags = 0x1000 if self.rail and self.report_rail else 0
        if self.initialized_at:
            flags |= 2
            if not self.asleep:
                flags |= 0x100
            if now - self.initialized_at >= self.home_delay:
                flags |= 0x800 | (0x200 if self.home else 0x400)
        token = int(self.motion_token or 0)
        code = out = back = 0
        if self.moved is not None:
            elapsed = now - self.moved
            code, out = 1, 470
            if self.max_timeout:
                code, out = 20, 1000
            elif elapsed >= 2:
                code, out, back = (276, 940, 1000) if self.home_timeout else (258, 940, 939)
                self.home = not self.home_timeout
            elif elapsed >= 1:
                code, out, back = 257, 940, 500
        rows = self.icd.replace("seq U32 52", f"seq U32 {seq}")
        rows = rows.replace("124100", str(seq)).replace("124000", str(seq))
        rows = rows.replace("rba_stat U8 1 1 1 0 0 0",
                            f"rba_stat U8 {32 if self.rail else 2} 0 0 128 0 {int(self.moving)}")
        if not self.legacy:
            rows = rows.replace("layout_ver U8 1", "layout_ver U8 3")
            rows += "0x005B ir_pi0 U32 255 0 0 0\n0x006B ir_pi1 U32 255 0 0 0\n"
            rows += (f"0x007B rba_cycle U32 {token} {code} {out} {back} {self.ticket} "
                     f"{flags} {mv} {age} {self.step_limit} {self.stroke_ms}\n")
        tmp = self.fsw.tmp / "next"
        tmp.write_text(rows)
        tmp.replace(self.fsw.tmp / "cycle")

    def exp(self, cmd):
        if cmd == "rba_wire_stat" and self.manual:
            return "RBA_STAT 02000080000000000000000000000000"
        if cmd in ("power_motor_on", "power_motor_off"):
            if cmd == "power_motor_on" and self.reject_power:
                return "ERROR refused"
            if cmd == "power_motor_off" and self.off_unconfirmed:
                return "ERROR no power acknowledgement"
            self.rail = cmd.endswith("_on")
            if self.rail:
                self.power_on_at = time.monotonic()
            return "Power MOTOR %s: OK" % ("ON" if self.rail else "OFF")
        if cmd == "burn_abort":
            self.abort_at = time.monotonic()
        if cmd == "motor5_init":
            if not self.rail or self.init_failed:
                return "ERROR REFUSED request=1 position=0"
            self.ticket += 1
            self.initialized_at = time.monotonic()
            return f"QUEUED request={self.ticket} position=0"
        if cmd.startswith("motor5_commission 1 cycle "):
            self.motion_token = cmd.split()[-1]
            self.moved = time.monotonic()
            self.home = False
            # Simulate a lost start reply. Wait for CAN instead of retrying.
            return "ERROR unreadable"
        if cmd in ("burn_commission", "burn_fire 1"):
            if cmd == "burn_commission" and not self.support_timed:
                return "ERROR unknown command"
            self.fired = time.monotonic()
            self.fire_file.write_text(str(self.fired))
            return "OK firing 30000 ms" if cmd == "burn_commission" else "OK firing"
        if cmd == "burn_off":
            self.off_at = time.monotonic()
            self.initialized_at = None
            self.home = self.post_burn_home
            return "OK both outputs off" if self.allow_off else "ERROR interlock"
        if cmd not in ("burn_arm 1", "motor5_disable", "burn_abort") and not self.manual:
            self.uart_polls.append(time.monotonic())
            return "ERROR BUSY"
        return {"burn_arm 1": "OK armed for 5 s",
                "burn_abort": "OK both outputs off", "motor5_disable": "DISABLE_REQUESTED"}.get(cmd, "ERROR unknown")

    def status(self):
        self.publish_can()
        return self.fsw.link.txrx(2, 1, bytes([6, 1, 3])+bytes(29)).expect_ack(2, 1, 32)

    def ctl(self, op, token):
        return self.fsw.link.txrx(2, 2, bytes([6, 1, op, 0])+token)

    def start(self):
        token = self.status()[22:26]
        self.assertNotEqual(token, bytes(4))
        self.ctl(1, bytes(4)).expect_err(1)
        self.ctl(1, token).expect_ack(2, 2, 4)
        self.ctl(1, token).expect_ack(2, 2, 4)
        return token

    def wait(self, condition, timeout=9):
        until = time.monotonic()+timeout
        while time.monotonic() < until:
            report = self.status()
            if condition(report):
                return report
            time.sleep(.1)
        self.fail((report[:16], self.fsw.exp.commands[-10:]))

    def test_init_without_pac_confirmation(self):
        self.report_rail = False
        self.pac = lambda: self.snapshot(0, age=4294967295)
        token = self.start()
        self.wait(lambda r: self.fired is not None, 7)
        self.assertLess(self.initialized_at - self.power_on_at, 1)
        for cmd in ("power_motor_on", "motor5_init", "burn_arm 1", "burn_commission"):
            self.assertEqual(self.fsw.exp.commands.count(cmd), 1)
        self.ctl(2, token).expect_ack(2, 2, 4)
        self.wait(lambda r: r[3] == 4)

    def test_power_command_refused(self):
        self.reject_power = True
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5)[4:6], bytes([10, 7]))
        self.assertEqual(self.fsw.exp.commands.count("power_motor_on"), 1)
        for cmd in ("motor5_init", "burn_arm 1", "burn_commission"):
            self.assertNotIn(cmd, self.fsw.exp.commands)
        self.assertFalse(self.rail)

    def test_stop_during_init(self):
        self.home_delay = 4
        token = self.start()
        self.wait(lambda r: self.initialized_at is not None)
        self.ctl(2, token).expect_ack(2, 2, 4)
        self.wait(lambda r: r[3] == 4, 5)
        self.assertIsNone(self.fired)
        self.assertFalse(self.rail)

    def test_wrong_home(self):
        self.home = False
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5, 13)[4:6], bytes([10, 8]))
        self.assertTrue(5 <= self.abort_at - self.initialized_at < 8)
        self.assertIsNone(self.fired)
        self.assertFalse(self.rail)

    def test_stop_during_home_wait(self):
        self.home = False
        token = self.start()
        self.wait(lambda r: self.initialized_at is not None and time.monotonic() - self.initialized_at > 1.2)
        self.ctl(2, token).expect_ack(2, 2, 4)
        self.wait(lambda r: r[3] == 4, 5)
        self.assertIsNone(self.fired)
        self.assertFalse(self.rail)

    def test_old_stroke_firmware_rejected_before_arm(self):
        self.legacy = True
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5, 13)[4:6], bytes([10, 8]))
        self.assertNotIn("burn_arm 1", self.fsw.exp.commands)
        self.assertIsNone(self.motion_token)
        self.assertFalse(self.rail)

    def test_wrong_stroke_deadline_rejected_before_arm(self):
        self.stroke_ms = 5000
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5, 13)[4:6], bytes([10, 8]))
        self.assertNotIn("burn_arm 1", self.fsw.exp.commands)

    def test_wrong_step_limit_rejected_before_power(self):
        self.step_limit = 1001
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5, 13)[4:6], bytes([10, 8]))
        self.assertNotIn("power_motor_on", self.fsw.exp.commands)
        self.assertNotIn("burn_arm 1", self.fsw.exp.commands)

    def test_init_refused_before_arm(self):
        self.init_failed = True
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5)[4:6], bytes([10, 10]))
        self.assertNotIn("burn_arm 1", self.fsw.exp.commands)
        self.assertFalse(self.rail)

    def test_init_done_but_driver_asleep(self):
        self.asleep = True
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5, 13)[4:6], bytes([10, 10]))
        self.assertNotIn("motor5_result 1", self.fsw.exp.commands)
        self.assertNotIn("burn_arm 1", self.fsw.exp.commands)
        self.assertFalse(self.rail)

    def test_refuse_active_axis(self):
        self.moving = True
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5)[5], 10)
        self.assertNotIn("power_motor_on", self.fsw.exp.commands)
        self.assertNotIn("motor5_disable", self.fsw.exp.commands)

    def test_max_timeout(self):
        self.max_timeout = True
        self.start()
        r = self.wait(lambda r: r[3] == 5, 80)
        self.assertEqual(r[4:6], bytes([14, 12]))
        self.assertFalse(self.rail)
        self.assertIn("motor5_disable", self.fsw.exp.commands)
        self.assertNotIn("motor5_commission 1 home", self.fsw.exp.commands)

    def test_home_error_preserved_when_rail_off_unconfirmed(self):
        self.home_timeout = self.off_unconfirmed = True
        self.start()
        r = self.wait(lambda r: r[3] == 5, 55)
        self.assertEqual(r[4:6], bytes([15, 13]))
        self.assertEqual(r[26], 4)
        self.assertIn("motor5_disable", self.fsw.exp.commands)

    def test_abort(self):
        token = self.start()
        self.wait(lambda r: self.fired is not None)
        self.fsw.link.txrx(1, 3, bytes([0, 4])).expect_err(1)
        self.fsw.link.txrx(1, 26, bytes([1, 2, 5])+bytes(5)).expect_err(1)
        self.ctl(2, token).expect_ack(2, 2, 4)
        self.wait(lambda r: r[3] == 4)
        self.assertIsNone(self.moved)
        self.assertFalse(self.rail)
        self.assertIn("burn_abort", self.fsw.exp.commands)

    def test_burn_can_disconnect(self):
        token = self.start()
        self.wait(lambda r: self.fired is not None)
        self.can_mode.write_text("offline")
        time.sleep(4.5)
        self.assertEqual(self.status()[3:5], bytes([1, 11]))
        self.fsw.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)
        commands = self.fsw.exp.commands
        self.assertEqual(commands[commands.index("burn_commission")+1:], [])
        self.assertFalse((self.fsw.tmp / "table9").exists())
        self.can_mode.write_text("normal")  # allow CAN confirmation of shutdown
        self.ctl(2, token).expect_ack(2, 2, 4)
        self.wait(lambda r: r[3] == 4)
        self.assertFalse(self.rail)
        for cmd in ("burn_arm 1", "burn_commission", "burn_abort"):
            self.assertEqual(commands.count(cmd), 1)

    def test_unsupported_timed_fire_never_retries(self):
        self.support_timed = False
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5)[4:6], bytes([11, 9]))
        self.assertEqual(self.fsw.exp.commands.count("burn_commission"), 1)
        self.assertIsNone(self.fired)
        self.assertIsNone(self.moved)
        self.assertFalse(self.rail)

    def test_burn_off_refused_blocks_motor(self):
        self.allow_off = False
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5, 50)[4:6], bytes([12, 9]))
        self.assertEqual(self.fsw.exp.commands.count("motor5_init"), 1)
        self.assertEqual(self.fsw.exp.commands.count("power_motor_on"), 1)
        self.assertIsNone(self.moved)
        self.assertFalse(self.rail)
        self.assertFalse(self.uart_polls)

    def test_post_burn_home_timeout_blocks_motion(self):
        self.post_burn_home = False
        self.start()
        self.assertEqual(self.wait(lambda r: r[3] == 5, 52)[4:6], bytes([13, 8]))
        self.assertTrue(5 <= self.abort_at - self.initialized_at < 8)
        self.assertEqual(self.fsw.exp.commands.count("motor5_init"), 2)
        self.assertEqual(self.fsw.exp.commands.count("burn_commission"), 1)
        self.assertIsNone(self.moved)
        self.assertFalse(self.rail)

    def test_burn_can_manual(self):
        link = self.fsw.link
        for op in (1, 2):
            link.txrx(1, 0x1a, bytes([2, 2, op]) + bytes(5)).expect_ack(1, 0x1a, 4)
        time.sleep(2.3)
        report = link.txrx(1, 0x1b).expect_ack(1, 0x1b, 16)
        self.assertEqual(report[3], 0xe0)
        self.assertNotIn("rba_wire_stat", self.fsw.exp.commands)
        self.can_mode.write_text("offline")
        time.sleep(2.6)
        link.txrx(1, 0x1b).expect_ack(1, 0x1b, 16)
        self.assertIn("rba_wire_stat", self.fsw.exp.commands)
        link.txrx(1, 0x1a, bytes([0xa2, 1, 6]) + bytes(5)).expect_ack(1, 0x1a, 4)

    def test_full_cycle(self):
        self.home_delay = 1.35
        self.pac = lambda: self.snapshot(0, age=4294967295)
        self.report_rail = False
        token = self.start()
        r = self.wait(lambda r: r[3] in (2, 5), 80)
        self.assertEqual(r[3:6], bytes([2, 15, 0]), self.fsw.exp.commands[-12:])
        self.assertGreaterEqual(self.off_at - self.fired, 29.999)
        self.assertLess(self.moved - self.fired, 41)
        self.assertLess(self.initialized_at - self.power_on_at, 1)
        self.assertFalse((self.fsw.tmp / "table9").exists())
        commands = self.fsw.exp.commands
        self.assertEqual(commands[commands.index("burn_commission")+1], "burn_off")
        for cmd in ("burn_fire 1", "burn_info", "burn_abort", "burn_cfg_set 1 burn_time_ms 30000"):
            self.assertNotIn(cmd, commands)
        self.assertFalse(self.uart_polls)
        self.assertTrue(self.home)
        cycle = f"motor5_commission 1 cycle {int.from_bytes(token, 'little')}"
        self.assertEqual(r[26], 0)
        self.assertTrue(any("out=940 back=939 result=2" in line for line in self.fsw.log))
        self.assertNotIn("motor5_commission 1 check", commands[commands.index(cycle):])
        self.assertNotIn("motor5_commission 1 max", commands)
        self.assertNotIn("motor5_commission 1 home", commands)
        self.assertNotIn("power_motor_off", commands)
        self.assertNotIn("power_all_on", commands)
        self.assertEqual(commands, [
            "power_motor_on", "motor5_init", "burn_arm 1", "burn_commission", "burn_off",
            "power_motor_on", "motor5_init", cycle,
        ])
        self.ctl(1, token).expect_ack(2, 2, 4)
        self.assertEqual(self.status()[3], 2)
        self.assertEqual(self.fsw.exp.commands.count("burn_commission"), 1)
