"""PDF revision 1.2 envelope audit, separate from DAL extension tests.

The 42-row inventory below is transcribed from the detailed PDF tables, not
from the dispatcher. Missing commands and known limitations are characterized,
not treated as evidence of full ICD compliance. All devices/files are fixtures.
"""
import struct
import termios
import time
import zlib

from fsw_auto import bdal
from fsw_auto.fake_exp import ExpModel
from fsw_auto.fixtures import FswTestCase


# type, address, name, allowed TC payload lengths.
ROWS = [
    (0, 0, "ping", (0,)),
    (1, 0, "sys_info", (0, 1)), (1, 1, "sys_rtc_cfg", (0, 4)),
    (1, 2, "pwr_adj_cfg", (0, 8)), (1, 3, "pwr_en", (0, 2)),
    (1, 4, "pwr_stat", (1,)), (1, 5, "sen_cfg", (0, 8)),
    (1, 6, "sen_stat", (1,)),
    (1, 0x10, "uvc_cfg", (0, 32)), (1, 0x11, "uvc_ctl", (8,)),
    (1, 0x12, "uvc_stat", (0,)), (1, 0x13, "thm_cfg", (0, 32)),
    (1, 0x14, "thm_ctl", (8,)), (1, 0x15, "thm_stat", (0,)),
    (1, 0x16, "fld_cfg", (0, 32)), (1, 0x17, "fld_ctl", (8,)),
    (1, 0x18, "fld_stat", (0,)), (1, 0x19, "rba_cfg", (0, 32)),
    (1, 0x1a, "rba_ctl", (8,)), (1, 0x1b, "rba_stat", (0,)),
    (1, 0x20, "lev_calib", (0, 130)), (1, 0x21, "lev_cfg", (0, 32)),
    (1, 0x22, "lev_ctl", (8,)), (1, 0x23, "lev_stat", (0,)),
    (2, 0, "exp_stat", (0,)), (2, 1, "exp_cfg", (0, 32)),
    (2, 2, "exp_ctl", (8,)), (2, 3, "thp_cfg", (0, 32)),
    (2, 4, "thp_en", (0, 1)), (2, 5, "mon_cfg", (0, 32)),
    (2, 6, "mon_en", (0, 1)), (2, 7, "rsv_op1", (32,)),
    (2, 8, "rsv_op2", (32,)), (2, 9, "rsv_op3", (0, 32)),
    (3, 0, "dat_lst", (1,)), (3, 1, "dat_sel", (7,)),
    (3, 2, "dat_get", (4,)), (3, 3, "dat_des", (0,)),
    (3, 4, "dat_del", (5,)), (3, 5, "dat_mrk", (1,)),
    (4, 0, "tm_get", (0,)), (4, 1, "tm_cfg", (0, 8)),
]
MISSING = {(1, a) for a in (0x20, 0x21, 0x22, 0x23)} | {
    (2, a) for a in range(5, 10)} | {(4, 1)}


class IcdV12Audit(FswTestCase):
    exp_responder = ExpModel()
    exp_responder.extra["cfg_json_pc"] = '{"schema":1,"configured":true}'
    exp_responder.extra["pc_stop"] = "pc stop sent"
    exp_responder.extra["pc_wire_stat"] = "PC_STAT 00"

    def ack(self, kind, addr, request=b"", length=None):
        tm = self.link.txrx(kind, addr, request, timeout=12)
        payload = tm.expect_ack(kind, addr, length)
        self.assertEqual(len(tm.raw), len(payload) + 7)
        self.assertEqual(tm.raw[:5], bytes((0xa5, kind, addr)) +
                         struct.pack("<H", len(payload)))
        self.assertEqual(tm.raw[-2:], struct.pack("<H", bdal.crc16(payload)))
        return payload

    def test_retired_job_addresses_are_rejected(self):
        for addr in (0x33, 0x34, 0x35):
            with self.subTest(addr=addr):
                self.link.txrx(1, addr, bytes(8)).expect_err(3)

    def test_pdf_inventory_and_missing_handlers(self):
        self.assertEqual(len(ROWS), 42)
        self.assertEqual(len({(t, a) for t, a, _, _ in ROWS}), 42)
        self.assertEqual(len(MISSING), 10)
        for kind, addr, name, lengths in ROWS:
            if (kind, addr) in MISSING:
                for length in lengths:
                    with self.subTest(command=name, length=length):
                        self.link.txrx(kind, addr, bytes(length)).expect_err(3)

    def test_all_32_implemented_commands_reject_wrong_lengths(self):
        for kind, addr, name, lengths in ROWS:
            if (kind, addr) in MISSING:
                continue
            for length in (3, 9):
                with self.subTest(command=name, length=length):
                    self.assertNotIn(length, lengths)
                    tm = self.link.txrx(kind, addr, bytes(length))
                    tm.expect_err(0)
                    self.assertEqual(tm.raw, bytes.fromhex("a5 ff 00 00 00 ff ff"))

    def test_native_get_response_envelopes(self):
        # Status fallbacks are populated by the real EXP UART polling worker.
        deadline = time.monotonic() + 10
        while not all(c in self.fsw.exp.commands for c in
                      ("thm_wire_stat all", "fld_wire_stat", "pc_wire_stat")):
            self.assertLess(time.monotonic(), deadline, "initial UART cache not populated")
            time.sleep(0.05)
        cases = [(0, 0, 4), (1, 0, 96), (1, 1, 4), (1, 2, 8),
                 (1, 3, 2), (1, 5, 8), (1, 0x10, 32), (1, 0x12, 6),
                 (1, 0x13, 32), (1, 0x15, 8), (1, 0x16, 32),
                 (1, 0x18, 16), (1, 0x19, 32), (1, 0x1b, 16), (2, 0, 1),
                 (2, 1, 32), (2, 3, 32), (2, 4, 1), (4, 0, 57)]
        for kind, addr, length in cases:
            with self.subTest(kind=kind, addr=addr):
                self.ack(kind, addr, length=length)
        self.ack(1, 0, b"\x01", 96)  # self-test form

    def test_power_and_sensor_report_selectors_and_caps(self):
        for addr, selectors in ((4, range(4)), (6, range(5))):
            for selector in selectors:
                with self.subTest(addr=addr, selector=selector):
                    p = self.ack(1, addr, bytes((selector,)))
                    self.assertGreater(len(p), 0)
                    self.assertLessEqual(len(p), 200)
            self.link.txrx(1, addr, b"\xff").expect_err(0)

    def test_generic_ack_is_uptime_not_job_ticket(self):
        # Native actions; do not substitute DAL extension addresses 33/34/35.
        self.exp_responder.power.update(exp12v=True, sln_hd=True, motor=True)
        for kind, addr, req in ((1, 0x14, bytes([1,1])+bytes(6)),
                                (1, 0x11, b"\x01\x01\x00\x01" + struct.pack("<I", 901)),
                                (1, 0x17, bytes(8)),
                                (1, 0x1a, b"\xa1\x01\x01" + bytes(5)),
                                (2, 2, b"\x08" + bytes(7)), (3, 3, b"")):
            with self.subTest(kind=kind, addr=addr):
                before = float(open("/proc/uptime").read().split()[0])
                p = self.ack(kind, addr, req, 4)
                after = float(open("/proc/uptime").read().split()[0])
                self.assertTrue(before - 1 <= struct.unpack("<I", p)[0] <= after + 1)

    def test_data_metadata_chunks_mark_and_delete(self):
        data = bytes(range(256)) * 129  # 33024 bytes: full 32768 + tail
        path = self.fsw.data_dir / "logs/hk/HK0_20000101.csv"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        self.assertEqual(struct.unpack("<III", self.ack(3, 0, b"\xff", 12)), (1, 0, 0))
        meta = self.ack(3, 1, struct.pack("<BIH", 0, 0, 32768), 41)
        self.assertEqual(struct.unpack("<BII20sIII", meta),
                         (0, 0, 32768, path.name.encode().ljust(20, b"\0"),
                          len(data), zlib.crc32(data), 2))
        full = self.ack(3, 2, struct.pack("<I", 0), 32768)
        tail = self.ack(3, 2, struct.pack("<I", 1), 256)
        self.assertEqual(full + tail, data)
        self.ack(3, 5, b"\x07", 4)
        self.assertEqual(struct.unpack("<III", self.ack(3, 0, b"\x07", 12)), (1, 0, 0))
        self.ack(3, 1, struct.pack("<BIH", 0, 0, 32), 41)
        # Characterize a DAL restriction absent from the PDF's U8 MarkValue definition.
        self.link.txrx(3, 5, b"\xff").expect_err(0)
        self.assertEqual(struct.unpack("<III", self.ack(3, 4, struct.pack("<BI", 0, 0), 12)),
                         (0, 0, 0))
        self.assertFalse(path.exists())

    def test_tm_get_missing_mlx_average_is_explicit(self):
        p = self.ack(4, 0, length=57)
        self.assertEqual(struct.unpack_from("<h", p, 23)[0], -32768)
        self.assertEqual(p[4], 1)  # current implementation always reports partial

    def test_crc_reference_vectors(self):
        self.assertEqual(bdal.crc16(b"123456789"), 0x29b1)
        self.assertEqual(zlib.crc32(b"123456789"), 0xcbf43926)
        self.assertEqual(bdal.encode_tc(0, 0), bytes.fromhex("a5 00 00 00 00 ff ff"))
        # Exercise the C decoder using a separately known CRC, not only the Python oracle.
        self.link.write(bytes.fromhex("a5 00 00 09 00") + b"123456789" + b"\xb1\x29")
        self.link.read_tm().expect_err(0)  # decoded correctly, wrong ping length

    def test_serial_configuration_on_pty(self):
        attrs = termios.tcgetattr(self.fsw.rs_master)
        self.assertEqual(attrs[4:6], [termios.B921600, termios.B921600])
        self.assertEqual(attrs[2] & termios.CSIZE, termios.CS8)
        self.assertFalse(attrs[2] & (termios.PARENB | termios.CSTOPB | termios.CRTSCTS))
        self.assertFalse(attrs[0] & (termios.IXON | termios.IXOFF))

    def test_characterize_decoder_cap_and_timeout_scope(self):
        # General PDF LENGTH allows 65535; current C decoder silently rejects >32768.
        for length in (32769, 65535):
            self.link.write(b"\xa5\x00\x00" + struct.pack("<H", length))
            self.link.expect_silence(0.05, "oversize header")
            self.ack(0, 0, length=4)
        # A complete frame can take >2000 ms if no individual gap reaches 2000 ms.
        # This documents inter-byte semantics, not compliance with a total-frame deadline.
        frame = bdal.encode_tc(0, 0)
        self.link.write(frame[:2])
        for part in (frame[2:3], frame[3:4], frame[4:]):
            time.sleep(0.8)
            self.link.write(part)
        self.link.read_tm().expect_ack(0, 0, 4)
