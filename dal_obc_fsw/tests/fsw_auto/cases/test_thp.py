"""Unimplemented thermal-profile addresses must never dispatch commands to EXP."""
from fsw_auto.fixtures import FswTestCase


class Thp(FswTestCase):
    def test_thp_unsupported_on_wire_and_console(self):
        before = len(self.fsw.exp.commands)
        for addr, payload in ((3, b""), (3, bytes(32)), (4, b""), (4, b"\x01"), (4, b"\x02")):
            with self.subTest(addr=addr, payload=payload):
                self.link.txrx(2, addr, payload).expect_err(3)
        for name in ("thp_cfg", "thp_en"):
            self.assertNotIn(name, self.fsw.console.run("help"))
        self.assertFalse(any(cmd.startswith(("thp_wire_ctl", "thp_wire_cfg"))
                             for cmd in self.fsw.exp.commands[before:]))
