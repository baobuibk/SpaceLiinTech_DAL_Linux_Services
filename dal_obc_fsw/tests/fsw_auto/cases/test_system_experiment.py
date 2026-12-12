"""SYSTEM sequencing through the production dispatcher, EXP PTY and LEV socket."""
import socket
import struct
import threading
import time
import unittest

from fsw_auto.fake_actuators import Actuators
from fsw_auto.fixtures import Fsw


class SystemExperiment(unittest.TestCase):
    def setUp(self):
        self.motor = Actuators()
        self.motor.motor_init = self.motor.reference_valid[1] = True
        self.motor.motor_mode[1] = "operation"
        self.doses = 0
        self.bad_ticket = False
        self.slow_motor = False
        self.motor_request = threading.Event()
        self.motor_reply = threading.Event()
        self.events = []
        self.fsw = Fsw(self.exp)
        self.addCleanup(self.fsw.stop)
        self.lev = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.lev.bind(str(self.fsw.tmp / "lev.sock"))
        self.lev.listen()
        self.lev.settimeout(.1)
        self.quit = threading.Event()
        self.thread = threading.Thread(target=self.serve_lev, daemon=True)
        self.thread.start()
        self.addCleanup(self.stop_lev)
        client = self.fsw.tmp / "csp"
        self.collect_state = self.fsw.tmp / "collect-state"
        self.collect_state.write_text("STANDBY")
        client.write_text(f"""#!/usr/bin/env python3
import sys
from pathlib import Path
state = Path({str(self.collect_state)!r})
cmd = sys.argv[-1]
if cmd == "collect_status":
    print("collect state=" + state.read_text() + " error=NONE")
elif cmd in ("collect_start", "collect_stop"):
    state.write_text("COLLECTING" if cmd=="collect_start" else "STANDBY")
    print("OK collect request accepted")
else:
    sys.exit(1)
""")
        client.chmod(0o755)
        self.fsw.extra_env.update(DAL_EXP_CSP_ENABLE="1", DAL_EXP_CSP_CLIENT=str(client))
        self.fsw.start()

    def stop_lev(self):
        self.quit.set()
        self.thread.join(2)
        self.lev.close()

    def serve_lev(self):
        ident = 0
        xyz = (0, 0, 0)
        while not self.quit.is_set():
            try:
                client, _ = self.lev.accept()
            except socket.timeout:
                continue
            with client:
                req = client.recv(132)
                if req[0] == 0x23:
                    payload = struct.pack("<4B2H2I", 3 if ident else 0, 3, 0,
                                          128 if ident else 0, 0, 0, ident, ident)
                elif req[0] == 0x22:
                    xyz = struct.unpack_from("<3h", req, 3)
                    ident += 1
                    self.events.append((req[1], xyz))
                    payload = b""
                elif req[0] == 0x21:
                    x, y, z = xyz
                    payload = struct.pack("<4B3hHII12x", 1, 2, 0, 0, x, y+300, z, 0, 0, ident)
                else:
                    client.send(b"\x01")
                    continue
                client.send(b"\0" + payload)

    def exp(self, cmd):
        if cmd.startswith(("motor5_move ", "motor5_home ")):
            self.events.append(cmd)
        if self.slow_motor and cmd.startswith("motor5_move "):
            self.motor_request.set()
            self.motor_reply.wait(5)
        if self.bad_ticket and cmd.startswith("motor5_result "):
            return "DONE request=999 position=100"
        if cmd == "dose_status":
            state = "DONE" if self.doses else "IDLE"
            step = "DONE" if self.doses else "WAITING"
            return (f"dose id={self.doses} state={state} busy=0 error=NONE elapsed_ms=0 volume_uL=0 flow_uL_min=0 valid=1 configured=1 step=0 measuring=0\n"
                    "v1=1 v2=2 pump=0 air=1 flow=1 Hz=0 Vpp=0 prime=100 drop=23 delivery_ms=10 timeout_ms=3000 delay_ms=10 p4=3\n"
                    f"steps B1={step} B2={step} B3={step} next=1\nflow_medium=NO_AIR_DETECTED flow_flags=0x0 detection_valid=1")
        if cmd == "dose_start all":
            self.doses += 1
            self.events.append(cmd)
            return f"QUEUED dose id={self.doses}; query dose_status"
        return self.motor.handle(cmd, None) or "ERROR unknown"

    def plan(self, kind, token, start, end, dwell=0, steps=100):
        record = struct.pack("<4B6h3H2I2x", kind, 1, 1, 0, *start, *end, steps, 2, 10, dwell, token)
        self.assertEqual(self.fsw.link.txrx(2, 1, record).expect_ack(2, 1, 32), record)

    def ctl(self, kind, token, op=1):
        return self.fsw.link.txrx(2, 2, struct.pack("<4BI", kind, 1, op, 0, token))

    def wait(self, wanted, phase=None):
        until = time.monotonic()+20
        while time.monotonic()<until:
            r=self.fsw.link.txrx(2, 1, bytes([3, 1, 3])+bytes(29)).expect_ack(2, 1, 32)
            if r[3]==wanted and (phase is None or r[4]==phase):
                return r
            self.assertNotEqual(r[3], 5, (r[:16],self.fsw.exp.commands[-12:]))
            time.sleep(.02)
        self.fail(f"Timed out at {r[:16]!r}")

    def test_delivery_collect_and_replay(self):
        start, held, end = (0,-10,2),(10,12,14),(0,15,3)
        self.plan(4, 21, held, end, 120)
        self.ctl(4,21).expect_err(1)
        self.plan(3,20,start,held)
        self.ctl(3,20).expect_ack(2,2,4)
        self.ctl(3,20).expect_ack(2,2,4)
        r=self.wait(2)
        self.assertEqual((r[6],struct.unpack_from("<3h",r,16)),(1,held))
        self.assertEqual(self.events, ["motor5_move 1 100", (9,start), "dose_start all",
                                       "motor5_home 1", (10,held)])
        self.ctl(4,21).expect_ack(2,2,4)
        self.assertEqual(self.wait(2)[6:8], bytes([0,4]))
        self.assertEqual(self.events[-3:], ["motor5_move 1 100",(10,end),"motor5_home 1"])
        self.assertEqual(self.collect_state.read_text(),"STANDBY")

    def test_home_nozzle_operates_without_motor_motion(self):
        start, end = (0, 0, 424), (0, 0, 0)
        self.plan(3, 62, start, end, steps=0)
        self.ctl(3, 62).expect_ack(2, 2, 4)
        self.wait(2)
        self.plan(4, 63, end, start, dwell=1, steps=0)
        self.ctl(4, 63).expect_ack(2, 2, 4)
        self.wait(2)
        self.assertEqual(self.events, [(9, start), "dose_start all", (10, end), (10, start)])

    def test_status_and_stop_while_motor_reply_is_pending(self):
        self.slow_motor = True
        self.plan(3, 54, (0,0,0), (1,2,3))
        self.ctl(3,54).expect_ack(2,2,4)
        try:
            self.assertTrue(self.motor_request.wait(3))
            status = bytes([3,1,3])+bytes(29)
            self.assertEqual(self.fsw.link.txrx(2,1,status,timeout=1).expect_ack(2,1,32)[3:5], bytes([1,2]))
            self.fsw.link.txrx(2,2,struct.pack("<4BI",3,1,2,0,54),timeout=1).expect_ack(2,2,4)
        finally:
            self.motor_reply.set()
        self.wait(4)
        self.assertEqual(self.events, ["motor5_move 1 100"])

    def test_wrong_motor_result_never_dispenses(self):
        self.bad_ticket = True
        self.plan(3, 55, (1,2,3), (4,5,6))
        self.ctl(3,55).expect_ack(2,2,4)
        self.assertEqual(self.wait(5)[4:6],bytes([2,2]))
        self.assertEqual(self.doses,0)
        self.assertEqual(self.events, ["motor5_move 1 100"])

    def test_fault_during_suction_does_not_home(self):
        a,b=(1,2,3),(4,5,6)
        self.plan(3,30,a,b)
        self.ctl(3,30).expect_ack(2,2,4)
        self.wait(2)
        self.plan(4,31,b,a,60000)
        self.ctl(4,31).expect_ack(2,2,4)
        self.wait(1,8)
        self.collect_state.write_text("FAULT")
        self.assertEqual(self.wait(5)[4:6],bytes([8,4]))
        self.assertEqual(self.events[-1],(10,a))
        self.assertEqual(self.collect_state.read_text(),"STANDBY")

    def test_stop_during_dwell(self):
        a,b=(1,2,3),(4,5,6)
        self.plan(3,5,a,b)
        self.ctl(3,5).expect_ack(2,2,4)
        self.wait(2)
        self.plan(4,6,b,a,60000)
        self.ctl(4,6).expect_ack(2,2,4)
        self.wait(1,8)
        self.ctl(4,7,2).expect_err(1)
        self.fsw.link.txrx(1,0x22,bytes([6])+bytes(7)).expect_err(1)
        self.ctl(4,6,2).expect_ack(2,2,4)
        self.wait(4)
        self.assertEqual(self.collect_state.read_text(),"STANDBY")
        self.assertEqual(self.events[-1],(10,a))

    def test_zero_collect_time_waits_for_operator_stop(self):
        start, end = (1, 2, 3), (4, 5, 6)
        self.plan(3, 60, start, end)
        self.ctl(3, 60).expect_ack(2, 2, 4)
        self.wait(2)
        self.plan(4, 61, end, start, 0)
        self.ctl(4, 61).expect_ack(2, 2, 4)
        self.wait(1, 8)
        time.sleep(1.2)  # Remain in suction across a telemetry poll.
        status = bytes([4, 1, 3]) + bytes(29)
        self.assertEqual(self.fsw.link.txrx(2, 1, status).expect_ack(2, 1, 32)[3:5], bytes([1, 8]))
        self.assertEqual(self.collect_state.read_text(), "COLLECTING")
        self.ctl(4, 61, 2).expect_ack(2, 2, 4)
        self.wait(4)
        self.assertEqual(self.collect_state.read_text(), "STANDBY")
        self.assertEqual(self.events[-1], (10, start))
