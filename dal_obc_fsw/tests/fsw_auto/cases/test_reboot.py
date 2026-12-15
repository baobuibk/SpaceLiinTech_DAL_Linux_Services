"""OBC reboot extension. Every case uses Fsw's mandatory simulation guard."""
import json
import time
import unittest

from fsw_auto.fixtures import Fsw


class ObcReboot(unittest.TestCase):
    def setUp(self):
        self.fsw = Fsw().start()
        self.link = self.fsw.link

    def tearDown(self):
        self.fsw.stop()

    def wait_for_reboot(self):
        end = time.monotonic() + 3
        while time.monotonic() < end:
            if any('[OBC-REBOOT] simulated reboot;' in line for line in self.fsw.log):
                return
            time.sleep(.02)
        self.fail('simulated reboot worker did not execute')

    def test_reboot_wire_rejects_wrong_action_and_nonzero_reserved_fields(self):
        for payload in ("0200000000000000", "0201010000000000", "0201000001000000"):
            self.link.txrx(1, 1, bytes.fromhex(payload)).expect_err(0)
        self.assertFalse(any('[OBC-REBOOT] accepted;' in line for line in self.fsw.log))
        self.link.txrx(0, 0).expect_ack(0, 0)

    def test_reboot_ack_precedes_execution_and_requests_are_deduplicated(self):
        start = time.monotonic()
        self.link.txrx(1, 1, bytes.fromhex('0201000000000000')).expect_err(0)
        first = bytes.fromhex(json.loads(self.fsw.console.run('--json', 'sys_rtc_cfg', 'obc', 'reboot'))['payload_hex'])
        self.assertAlmostEqual(int.from_bytes(first, 'little'), time.time(), delta=3)
        self.assertLess(time.monotonic() - start, .9)
        self.assertFalse(any('[OBC-REBOOT] simulated reboot;' in line for line in self.fsw.log))
        second = json.loads(self.fsw.console.run('--json', 'sys_rtc_cfg', 'obc', 'reboot'))
        self.assertTrue(second['ok'], second)
        self.assertEqual(len(bytes.fromhex(second['payload_hex'])), 4)
        self.wait_for_reboot()
        self.assertEqual(sum('[OBC-REBOOT] accepted;' in line for line in self.fsw.log), 1)
        self.assertEqual(sum('[OBC-REBOOT] simulated reboot;' in line for line in self.fsw.log), 1)
        self.assertFalse(self.fsw.systemctl_log.exists(), 'simulation must never execute systemctl')
        self.link.txrx(0, 0).expect_ack(0, 0)

    def test_exp_ctl_board_reset_targets_and_console(self):
        self.fsw.pdu.online = True
        ping = int.from_bytes(self.link.txrx(0, 0).expect_ack(0, 0, 4), "little")
        for target, name in [(3, "exp"), (4, "pdu"), (2, "obc")]:
            payload = bytes([5, 1, 1, target, 0, 0, 0, 0])
            ack = self.link.txrx(2, 2, payload).expect_ack(2, 2, 4)
            self.assertAlmostEqual(int.from_bytes(ack, "little"), ping, delta=5)
            reply = json.loads(self.fsw.console.run("--json", "exp_ctl", "reset", name))
            self.assertTrue(reply["ok"], reply)
            self.assertEqual((reply["type"], reply["address"]), (2, 2))
        self.wait_for_reboot()
        self.assertEqual(self.fsw.exp.commands.count("reset"), 2)
        self.assertEqual(self.fsw.pdu.requests.count((6, 59, 0xA501)), 2)
        self.assertNotIn((6, 59, 0xB007), self.fsw.pdu.requests)
        self.assertEqual(sum("[OBC-REBOOT] accepted;" in line for line in self.fsw.log), 1)

    def test_exp_ctl_invalid_board_records_have_no_effect(self):
        valid = bytes([5, 1, 1, 3, 0, 0, 0, 0])
        for request in (b"", valid[:1], valid[:-1], valid + bytes(1)):
            self.link.txrx(2, 2, request).expect_err(0)
        for idx, value in [(1, 0), (2, 2), (3, 0), (3, 5), (4, 1), (5, 1), (6, 1), (7, 1)]:
            req = bytearray(valid)
            req[idx] = value
            self.link.txrx(2, 2, req).expect_err(1)
        for args in [(), ("bootloader",), ("exp", "extra")]:
            response = json.loads(self.fsw.console.run("--json", "exp_ctl", "reset", *args))
            self.assertFalse(response["ok"], response)
        self.assertNotIn("reset", self.fsw.exp.commands)
        self.assertNotIn((6, 59, 0xA501), self.fsw.pdu.requests)
        self.assertFalse(any("[OBC-REBOOT] accepted;" in line for line in self.fsw.log))

    def test_reboot_console_is_strict_and_matches_wire(self):
        for args in [('sys_rtc_cfg','obc'), ('sys_rtc_cfg','obc','yes'), ('sys_rtc_cfg','obc','reboot','extra')]:
            result = json.loads(self.fsw.console.run('--json', *args))
            self.assertFalse(result['ok'], result)
        result = json.loads(self.fsw.console.run('--json', 'sys_rtc_cfg', 'obc', 'reboot'))
        self.assertTrue(result['ok'], result)
        self.assertEqual((result['type'], result['address']), (1, 1))
        self.assertEqual(len(bytes.fromhex(result['payload_hex'])), 4)
        self.wait_for_reboot()
