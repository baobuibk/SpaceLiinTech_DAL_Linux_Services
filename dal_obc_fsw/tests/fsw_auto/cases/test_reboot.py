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

    def test_reboot_console_is_strict_and_matches_wire(self):
        for args in [('sys_rtc_cfg','obc'), ('sys_rtc_cfg','obc','yes'), ('sys_rtc_cfg','obc','reboot','extra')]:
            result = json.loads(self.fsw.console.run('--json', *args))
            self.assertFalse(result['ok'], result)
        result = json.loads(self.fsw.console.run('--json', 'sys_rtc_cfg', 'obc', 'reboot'))
        self.assertTrue(result['ok'], result)
        self.assertEqual((result['type'], result['address']), (1, 1))
        self.assertEqual(len(bytes.fromhex(result['payload_hex'])), 4)
        self.wait_for_reboot()
