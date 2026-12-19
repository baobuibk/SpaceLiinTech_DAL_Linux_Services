"""End-to-end table-6 notification and UART data collection."""
import pathlib
import sqlite3
import json
import time
import unittest
import zlib
import struct
import threading

from fsw_auto.fake_exp import ExpModel
from fsw_auto.fixtures import Fsw
from test_exp_csp import ICD_ROWS, INVENTORY_ROWS, ROWS, THERMAL_ROWS


BOOT, OBJECT = 9, 17
PAYLOAD = bytes(range(96))
CRC = zlib.crc32(PAYLOAD)


class DataExp(ExpModel):
    def __init__(self, ack_path, corrupt=False, noisy=False):
        super().__init__()
        self.ack_path = ack_path
        self.corrupt = corrupt
        self.noisy = noisy
        self.reads = {}

    def __call__(self, command):
        if command == f"data_ready_collect {OBJECT}":
            return (f"DATA boot={BOOT} object={OBJECT} type=3 source=1 encoding=2 "
                    f"width=32 height=24 length={len(PAYLOAD)} crc32=0x{CRC:08X} "
                    "run=5 seq=11 ms=100000")
        if command.startswith("data_read "):
            _, boot, obj, offset, length = command.split()
            if (int(boot), int(obj)) != (BOOT, OBJECT):
                return "DATA result=5"
            start, count = int(offset), int(length)
            self.reads[start] = self.reads.get(start, 0) + 1
            if self.noisy and start == 32 and self.reads[start] == 1:
                return "[async] no hex response this time"
            data = PAYLOAD[start:start + count]
            if self.corrupt and start == 32:
                data = bytes([data[0] ^ 0xFF]) + data[1:]
            hex_line = " ".join(f"{v:02X}" for v in data)
            if self.noisy:
                return ("[async] background log\r\n" * 40) + hex_line
            return hex_line
        if command == f"data_ready_done {BOOT} {OBJECT} {len(PAYLOAD)} {CRC}":
            if self.noisy and not getattr(self, "ack_retried", False):
                self.ack_retried = True
                return "DATA result=5"
            self.ack_path.write_text("acked")
            return "DATA result=0"
        return super().__call__(command)


def make_client(path, ack_path, icd_rows=ICD_ROWS):
    path.write_text(
        "#!/usr/bin/env python3\n"
        "import pathlib, sys\n"
        f"ROWS={ROWS!r}\nTHERMAL={THERMAL_ROWS!r}\nICD={icd_rows!r}\n"
        f"INVENTORY={INVENTORY_ROWS!r}\nACK=pathlib.Path({str(ack_path)!r})\n"
        f"CRC={CRC}\nLENGTH={len(PAYLOAD)}\n"
        "verb=sys.argv[2]\n"
        "if verb == 'ping': print('reply in 1 ms')\n"
        "elif verb == 'getall':\n"
        "  table=sys.argv[4]\n"
        "  if table == '2': print(ROWS)\n"
        "  elif table == '3': print(THERMAL)\n"
        "  elif table == '12':\n"
        "    print(ACK.with_name('table12').read_text() if ACK.with_name('table12').exists() else ICD)\n"
        "    ACK.with_name('table12_read').touch()\n"
        "  elif table == '6':\n"
        "    rows=[]\n"
        "    values={'pending': 0 if ACK.exists() else 1, 'ready': 0 if ACK.exists() else 1,\n"
        "      'object_id': 0 if ACK.exists() else 17, 'length': 0 if ACK.exists() else LENGTH,\n"
        "      'crc32': 0 if ACK.exists() else CRC, 'type_count': '0 0 0' if ACK.exists() else '0 0 1'}\n"
        "    for row in INVENTORY.splitlines():\n"
        "      p=row.split()\n"
        "      if len(p)>2 and p[1] in values: row=' '.join(p[:3]+[str(values[p[1]])])\n"
        "      rows.append(row)\n"
        "    print('\\n'.join(rows))\n"
        "  else: print('OK')\n"
        "else: print('OK')\n"
    )
    path.chmod(0o755)


class ExpDataCollection(unittest.TestCase):
    def run_case(self, corrupt, noisy=False):
        fsw = Fsw()
        ack = fsw.tmp / "ack"
        client = fsw.tmp / "lite-client"
        make_client(client, ack)
        fsw.exp_responder = DataExp(ack, corrupt, noisy)
        fsw.extra_env = {"DAL_EXP_CSP_ENABLE": "1", "DAL_EXP_CSP_CLIENT": str(client),
                         "DAL_EXP_DATA_ENABLE": "1", "DAL_EXP_DATA_DIR": str(fsw.data_dir)}
        folder = fsw.data_dir
        try:
            fsw.start()
            deadline = time.monotonic() + 14
            while time.monotonic() < deadline and not (ack.exists() if not corrupt else list(folder.glob("IR1_*.bin"))):
                time.sleep(0.1)
            if corrupt:
                self.assertFalse(ack.exists(), fsw.log_tail())
                self.assertEqual(list(folder.glob("IR1_*.bin")), [], fsw.log_tail())
                self.assertIn("[EXP-DATA] CRC mismatch:", fsw.log_tail())
            else:
                self.assertTrue(ack.exists(), fsw.log_tail())
                path, = folder.glob("IR1_*.bin")
                self.assertRegex(path.name, r"^IR1_\d{10}\.bin$")
                self.assertEqual(path.read_bytes(), PAYLOAD)
                if noisy:
                    self.assertEqual(fsw.exp_responder.reads, {0: 1, 32: 2, 64: 1})
                    self.assertIn("retry read:", fsw.log_tail())
                self.assertIn("data_ready_done", " ".join(fsw.exp.commands))
                with sqlite3.connect(folder / ".exp_objects.sqlite") as db:
                    self.assertEqual(db.execute("SELECT boot,object,encoding,source,name FROM objects").fetchall(),
                                     [(BOOT, OBJECT, 2, 1, path.name)])
        finally:
            fsw.stop()
            if fsw.proc and fsw.proc.stdout:
                fsw.proc.stdout.close()

    def test_profile_reads_during_image_transfer_and_after_stale_cache(self):
        fsw = Fsw()
        ack = fsw.tmp / "ack"
        client = fsw.tmp / "lite-client"
        rows = ICD_ROWS.replace("layout_ver U8 1", "layout_ver U8 2")
        rows += "0x005B ir_pi0 U32 0x11080183 0xfffffb2e 12 124000\n"
        rows += "0x006B ir_pi1 U32 0x03020183 3750 25 124010\n"
        make_client(client, ack, rows)
        started, release = threading.Event(), threading.Event()
        model = DataExp(ack)
        def respond(command):
            if command.startswith("data_read "):
                started.set()
                release.wait(5)
            return model(command)
        fsw.exp_responder = respond
        fsw.extra_env = {"DAL_EXP_CSP_ENABLE": "1", "DAL_EXP_CSP_CLIENT": str(client),
                         "DAL_EXP_DATA_ENABLE": "1", "DAL_EXP_DATA_DIR": str(fsw.data_dir)}
        try:
            fsw.start()
            self.assertTrue(started.wait(6), fsw.log_tail())
            for channel, x, y, temperature in [(1, 8, 17, -1234), (2, 2, 3, 3750)]:
                prefix = bytes((3, channel, 1))
                expected = prefix + bytes((3, 1, x, y)) + struct.pack("<i", temperature) + bytes(21)
                self.assertEqual(fsw.link.txrx(1, 0x13, prefix+bytes(29)).payload, expected)
                reply = json.loads(fsw.console.run("--json", "thm_cfg", "profile", str(channel), "sample"))
                self.assertEqual(reply["payload_hex"], expected.hex())
            self.assertEqual(fsw.link.txrx(1, 0x15).payload[6:], bytes((0x83, 0x83)))
            self.assertFalse(ack.exists())
            release.set()
            deadline = time.monotonic()+5
            while not ack.exists() and time.monotonic()<deadline:
                time.sleep(.05)
            self.assertTrue(ack.exists())
            image, = fsw.data_dir.glob("IR1_*.bin")
            self.assertEqual(image.read_bytes(), PAYLOAD)
            # The fake publisher repeats the same table sequence. It must expire even
            # though the CAN transport still succeeds.
            time.sleep(3.2)
            fsw.link.txrx(1, 0x13, bytes((3, 1, 1)) + bytes(29)).expect_err(3)
            fsw.link.txrx(1, 0x15).expect_err(3)
            self.assertFalse(any(c.startswith("ir_temp_status") for c in fsw.exp.commands))
        finally:
            release.set()
            fsw.stop()
            if fsw.proc and fsw.proc.stdout:
                fsw.proc.stdout.close()

    def test_post_control_waits_for_new_exp_publication(self):
        fsw = Fsw()
        ack = fsw.tmp / "ack"
        client = fsw.tmp / "lite-client"
        model = ExpModel()
        model.thermal.ir[0] = bytes(29)
        fsw.exp_responder = model
        def table(seq, boot, state):
            rows = ICD_ROWS.replace("layout_ver U8 1", "layout_ver U8 2")
            rows = rows.replace("seq U32 52", f"seq U32 {seq}").replace("boot_id U32 9", f"boot_id U32 {boot}")
            return rows + f"0x005B ir_pi0 U32 {state} 0 0 0\n0x006B ir_pi1 U32 132 0 0 0\n"
        make_client(client, ack, table(52, 9, 128))
        fsw.extra_env = {"DAL_EXP_CSP_ENABLE": "1", "DAL_EXP_CSP_CLIENT": str(client)}
        def states():
            return fsw.link.txrx(1, 0x15).payload[6:]
        def wait_states(expected):
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                if states() == expected:
                    return
                time.sleep(.05)
            self.fail(f"Expected {expected.hex()} in thm_stat")
        try:
            fsw.start()
            wait_states(bytes((128,132)))
            start = bytes((3,1,1)) + bytes(5)
            fsw.link.txrx(1,0x14,start).expect_ack(1,0x14,4)
            wait_states(bytes((255,132)))
            # FSW uses the first post-command table as a barrier. Keep seq 52
            # until the client reads it, even on a busy build host.
            marker = fsw.tmp / "table12_read"
            marker.unlink(missing_ok=True)
            deadline = time.monotonic() + 5
            while not marker.exists() and time.monotonic() < deadline:
                time.sleep(.05)
            self.assertTrue(marker.exists(), "No post-control table 12 read")
            self.assertEqual(states(), bytes((255,132)))
            # Configured + Starting + Camera init, followed by a fresh sample.
            preparing = 0x80 | (12 << 3) | 1
            (fsw.tmp / "table12").write_text(table(53, 9, preparing))
            wait_states(bytes((preparing,132)))
            (fsw.tmp / "table12").write_text(table(54, 9, 131))
            wait_states(bytes((131,132)))
            # A reboot can reuse the preceding publication sequence.
            (fsw.tmp / "table12").write_text(table(54, 10, 128))
            wait_states(bytes((128,132)))
            self.assertFalse(any(c.startswith("ir_temp_status") for c in fsw.exp.commands))
        finally:
            fsw.stop()
            if fsw.proc and fsw.proc.stdout:
                fsw.proc.stdout.close()

    def test_download_verifies_crc_then_acknowledges(self):
        self.run_case(False)

    def test_noisy_uart_retries_only_failed_chunk(self):
        self.run_case(False, noisy=True)

    def test_corrupt_uart_data_remains_on_mcu(self):
        self.run_case(True)


if __name__ == "__main__":
    unittest.main()
