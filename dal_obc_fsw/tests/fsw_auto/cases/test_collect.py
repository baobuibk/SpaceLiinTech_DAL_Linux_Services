"""Exercise Collect through the real TM/TC gateway and a fake CSP client."""
import struct
import time
import unittest

from fsw_auto.bdal import encode_tc
from fsw_auto.fixtures import Fsw


class CollectTest(unittest.TestCase):
    def test_can_primary_rs485_backup_and_uncertain_control(self):
        fsw = Fsw()
        self.addCleanup(fsw.stop)
        client = fsw.tmp / "csp-client"
        mode = fsw.tmp / "csp-mode"
        calls = fsw.tmp / "csp-calls"
        config = fsw.tmp / "config"
        config.write_text("3 4 2 3 200 100 0")
        mode.write_text("primary")
        client.write_text(f"""#!/usr/bin/env python3
import sys
from pathlib import Path
args = sys.argv[1:]
if "run" not in args:
    sys.exit(1)
link = "RS485" if any(arg.startswith("-k") for arg in args) else "CAN"
command = args[-1]
mode = Path({str(mode)!r}).read_text()
with Path({str(calls)!r}).open("a") as log:
    print(link, command, file=log)
if ((mode == "backup" and link == "CAN") or mode == "unavailable"):
    sys.exit(1)
if command == "collect_status":
    print("collect state=STANDBY error=NONE")
elif mode == "lost":
    sys.exit(1)
elif mode == "refused":
    print("ERROR collect BUSY")
    sys.exit(1)
elif command.startswith("collect_config_"):
    config = Path({str(config)!r})
    if command.startswith("collect_config_set "):
        config.write_text(command.split(" ", 1)[1])
    print("collect config=" + config.read_text())
else:
    print("OK collect request accepted")
""")
        client.chmod(0o755)
        fsw.extra_env.update(DAL_EXP_CSP_ENABLE="1", DAL_EXP_CSP_CLIENT=str(client),
                             DAL_EXP_CSP_RS485_ENABLE="1")
        fsw.start()

        def payload(op, token, offset=0, size=32):
            return (bytes([9, 1, op]) + token.to_bytes(4, "little")
                    + bytes([offset])).ljust(size, b"\0")

        token = 0

        def run(op, settings=b""):
            nonlocal token
            token += 1
            if op in (1, 2):
                fsw.link.txrx(1, 0x17, payload(op, token, size=8)).expect_ack(1, 0x17, 4)
            else:
                request = payload(op, token)
                request = request[:8] + settings + request[8 + len(settings):]
                self.assertEqual(fsw.link.txrx(1, 0x16, request)
                                 .expect_ack(1, 0x16, 32), bytes(32))
            deadline = time.monotonic() + 8
            detail = bytearray()
            while time.monotonic() < deadline:
                reply = fsw.link.txrx(1, 0x16, payload(3, token, len(detail)))
                data = reply.expect_ack(1, 0x16, 32)
                state, length, offset = data[:3]
                self.assertEqual(offset, len(detail))
                if state in (3, 4):
                    detail.extend(data[3:3 + min(29, length - offset)])
                    if len(detail) == length:
                        return state, detail.decode()
                else:
                    self.assertIn(state, (1, 2))
                    self.assertEqual(data[1:], bytes(31))
                    time.sleep(0.05)
            self.fail(f"Collect token {token} did not finish")

        self.assertEqual(encode_tc(1, 0x18), bytes.fromhex("A5 01 18 00 00 FF FF"))
        self.assertEqual(run(0), (3, "CAN state=STANDBY error=NONE"))
        self.assertIn("CAN request accepted", run(1)[1])
        mode.write_text("backup")
        self.assertEqual(run(0), (3, "RS485 state=STANDBY error=NONE"))
        self.assertIn("RS485 request accepted", run(2)[1])
        mode.write_text("lost")
        self.assertEqual(run(1), (4, "CAN outcome unconfirmed; read status before retrying"))
        mode.write_text("refused")
        self.assertEqual(run(1), (4, "CAN EXP refused: BUSY"))
        mode.write_text("unavailable")
        self.assertEqual(run(2)[0], 4)
        self.assertEqual([line for line in calls.read_text().splitlines()
                          if not line.endswith("collect_status")],
                         ["CAN collect_start", "RS485 collect_stop",
                          "CAN collect_start", "CAN collect_start"])
        fsw.link.txrx(1, 0x17, payload(1, token, size=8)).expect_err(1)
        fsw.link.txrx(1, 0x17, payload(1, 77, size=8)[:-1]).expect_err(0)
        fsw.link.txrx(1, 0x16, payload(3, 0)).expect_err(1)
        fsw.link.txrx(1, 0x16, payload(3, token, 127)).expect_err(1)
        fsw.link.txrx(1, 0x16, payload(0, 77)[:-1] + b"\x01").expect_err(1)
        fsw.link.txrx(2, 0x20, b"\x01").expect_err(3)

        mode.write_text("primary")
        self.assertEqual(run(4), (3, "CAN config=3 4 2 3 200 100 0"))
        settings = struct.pack("<4BHBI", 2, 1, 4, 1, 0, 0, 120)
        self.assertEqual(run(5, settings), (3, "CAN config=2 1 4 1 0 0 120"))
        self.assertEqual(run(4), (3, "CAN config=2 1 4 1 0 0 120"))
        mode.write_text("refused")
        self.assertEqual(run(5, settings), (4, "CAN EXP refused: BUSY"))
        self.assertEqual(config.read_text(), "2 1 4 1 0 0 120")
        for bad in (struct.pack("<4BHBI", 2, 2, 4, 1, 0, 0, 120),
                    struct.pack("<4BHBI", 2, 1, 4, 4, 0, 0, 120),
                    struct.pack("<4BHBI", 2, 1, 4, 1, 0, 0, 86401)):
            request = payload(5, token + 1)
            fsw.link.txrx(1, 0x16, request[:8] + bad + request[19:]).expect_err(1)
