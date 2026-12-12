"""Exercise the LEV wire contract through real FSW and the FPGA protocol emulator."""
import json
import os
import pty
import select
import threading
import struct
import subprocess
import sys
import time
import unittest
from pathlib import Path

from fsw_auto.fixtures import Fsw


class LevTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        python = os.getenv('LEV_TEST_PYTHON', sys.executable)
        if subprocess.call([python, '-c', 'import numpy, serial'], stderr=subprocess.DEVNULL):
            raise unittest.SkipTest('Set LEV_TEST_PYTHON to Python with numpy and pyserial')

    def test_lev_wire_and_operations(self):
        fsw = Fsw()
        service = Path(__file__).resolve().parents[3] / 'lev' / 'dal_lev.py'
        sock = fsw.tmp / 'lev.sock'
        store = fsw.tmp / 'fpga'
        (store/'lev-presets').mkdir(parents=True)
        (store/'lev-presets/1.json').write_text(json.dumps(dict(
            waypoints_mm=[[0, 30, 0], [0, 31, 0]], steps_per_segment=5,
            interval_ms=50, mode='once', end='off')))
        backend = subprocess.Popen([os.getenv('LEV_TEST_PYTHON', sys.executable), str(service),
                                    '--port', 'emulator', '--socket', str(sock), '--store', str(store)])
        try:
            fsw.extra_env['DAL_LEV_SOCKET'] = str(sock)
            fsw.start()

            def req(addr, payload=b''):
                return fsw.link.txrx(1, addr, payload)

            def status():
                return struct.unpack('<4B2H2I', req(0x23).expect_ack(1, 0x23, 16))

            def wait(state):
                deadline = time.monotonic()+4
                while time.monotonic() < deadline:
                    tm = status()
                    if tm[0] == state:
                        return tm
                    time.sleep(.015)
                self.fail(f'expected state {state}, received {tm}')

            def ctl(op, arg=0, ch=0, val=0):
                return req(0x22, struct.pack('<4BI', op,ch,val,0,arg))

            def ack(op, **kw):
                ctl(op, **kw).expect_ack(1, 0x22, 4)

            deadline = time.monotonic()+5
            while not sock.exists() and time.monotonic()<deadline and backend.poll() is None:
                time.sleep(.02)
            self.assertTrue(sock.exists())
            wait(0)
            self.assertEqual(req(0x20).expect_ack(1,0x20,130),bytes(130))
            req(0x20,b"\0").expect_err(0)
            cal = bytes([1,0]+[n%32 for n in range(128)])
            req(0x20,cal).expect_ack(1,0x20,130)
            self.assertEqual(req(0x20).payload, cal)
            req(0x20,b"\0").expect_err(0)
            req(0x20,cal[:-1]+b'\x20').expect_err(0)
            self.assertEqual(req(0x20).payload, cal)
            cfg = struct.pack('<4B3hHII12x',1,1,1,0,0,300,0,0,0,42)
            self.assertEqual(req(0x21,cfg).expect_ack(1,0x21,32),cfg)
            ctl(1,43).expect_err(1)
            ack(1,arg=42)
            tm = wait(3)
            self.assertEqual((tm[1]&7, tm[3], tm[7]),(7,128,42))
            ack(1,arg=42)
            self.assertEqual(status()[6],tm[6])
            ack(6)
            self.assertEqual(wait(0)[3],0)
            ack(8,val=1)
            self.assertTrue(wait(1)[1]&8)
            ack(7,arg=180,ch=64,val=12)
            self.assertEqual(wait(3)[3],1)
            self.assertEqual(wait(0)[3],0)
            cfg = struct.pack('<4B3hHII12x',1,4,1,0,0,0,0,1,0,43)
            req(0x21,cfg).expect_ack(1,0x21,32)
            ctl(3,43).expect_err(1)
            ack(2,arg=43)
            self.assertEqual(wait(4)[4],0)
            ack(4,arg=43)
            self.assertEqual(wait(4)[4],1)
            ctl(3,43).expect_err(1)
            ack(5,arg=43)
            self.assertEqual(wait(4)[4],0)
            ack(3,arg=43)
            self.assertEqual(wait(0)[3],0)
            ack(2,arg=43)
            wait(4)
            ack(3,arg=43)
            ack(6)
            self.assertEqual(wait(0)[3],0)
            self.assertIn('IDLE',fsw.console.run('lev_stat'))
            move = struct.pack('<BB3h',10,0,0,0,190)
            req(0x22,move).expect_err(1)
            self.assertIn('OK',fsw.console.run('lev_ctl trap_at 0 0 0 0'))
            initial = wait(3)
            self.assertEqual(initial[3],128)
            self.assertEqual(struct.unpack_from('<3h',req(0x21).payload,4),(0,300,0))
            req(0x22,struct.pack('<BB3h',10,0,0,300,0)).expect_err(0)
            self.assertEqual(status()[6],initial[6])
            req(0x22,move).expect_ack(1,0x22,4)
            # Every intermediate confirmed readback has the array energised.
            deadline = time.monotonic()+10
            while time.monotonic()<deadline:
                latest=status()
                self.assertEqual(latest[3],128)
                if latest[0]==3:
                    break
                self.assertEqual(latest[0],5)
                time.sleep(.03)
            self.assertEqual(latest[0],3)
            self.assertEqual(latest[6]-initial[6],38)
            self.assertEqual(struct.unpack_from('<3h',req(0x21).payload,4),(0,300,190))
            self.assertIn('OK',fsw.console.run('lev_ctl move_to 0 0 190'))
            self.assertEqual(status()[6],latest[6])  # retry does not replay the path
            destination = struct.pack('<BB3h',10,0,0,0,0)
            for count,interval in [(1,40),(501,40),(10,9),(10,5001)]:
                req(0x22,destination+struct.pack('<HH',count,interval)).expect_err(0)
            started = time.monotonic()
            import zlib
            cfg = struct.pack('<BB3h2H20x',2,10,0,0,0,6,80)
            self.assertEqual(req(0x21,cfg).expect_ack(1,0x21,32),cfg)
            move_request = struct.pack('<B3xI',11,zlib.crc32(cfg[:12]))
            req(0x22,move_request).expect_ack(1,0x22,4)
            finished = wait(3)
            self.assertGreaterEqual(time.monotonic()-started, .39)
            self.assertEqual(finished[6]-latest[6],5)
            self.assertEqual(finished[3],128)
            self.assertEqual(struct.unpack_from('<3h',req(0x21).payload,4),(0,300,0))
            def timed_move(point, steps, interval):
                cfg = bytes([2,10])+point[2:]+struct.pack('<HH20x',steps,interval)
                req(0x21,cfg).expect_ack(1,0x21,32)
                req(0x22,struct.pack('<B3xI',11,zlib.crc32(cfg[:12]))).expect_ack(1,0x22,4)
            timed_move(move,2,10)
            self.assertEqual(wait(3)[6]-finished[6],1)
            timed_move(destination,500,5000)
            ack(6)
            self.assertEqual(wait(0)[3],0)
            req(0x23,b'x').expect_err(0)
            backend.terminate()
            backend.wait(timeout=5)
            req(0x23).expect_err(1)
        finally:
            if backend.poll() is None:
                backend.terminate()
                backend.wait(timeout=5)
            fsw.stop()

    def test_lev_uart_loss_during_stop(self):
        """Exercise the real pyserial path and withhold the FPGA's STOP reply."""
        modules = Path(__file__).resolve().parents[3] / 'lev'
        sys.path.insert(0, str(modules))
        try:
            from obc_emulator import FPGAEmulator
        finally:
            sys.path.pop(0)
        model = FPGAEmulator()
        master, slave = pty.openpty()
        lost, done = threading.Event(), threading.Event()

        def emulator():
            while not done.is_set():
                if select.select([master], [], [], .05)[0]:
                    model.write(os.read(master, 512))
                    reply = model.read(256)
                    if reply and not lost.is_set():
                        os.write(master, reply)

        peer = threading.Thread(target=emulator)
        peer.start()
        fsw = Fsw()
        sock = fsw.tmp / "lev.sock"
        backend = subprocess.Popen([os.getenv('LEV_TEST_PYTHON', sys.executable),
                                    str(modules/'dal_lev.py'), '--port', os.ttyname(slave),
                                    '--socket', str(sock), '--store', str(fsw.tmp/'fpga')])
        try:
            fsw.extra_env['DAL_LEV_SOCKET'] = str(sock)
            fsw.start()

            def wait_state(state):
                deadline = time.monotonic()+5
                while time.monotonic() < deadline:
                    tm = fsw.link.txrx(1, 0x23)
                    if not tm.is_err and tm.payload[0] == state:
                        return tm.payload
                    time.sleep(.02)
                self.fail(f'LEV state {state} not reached')

            def command(op, ch=0, val=0, arg=0):
                return fsw.link.txrx(1, 0x22, struct.pack('<4BI',op,ch,val,0,arg)).expect_ack(1,0x22,4)

            wait_state(0)
            command(7, 0, 3, 5000)
            wait_state(3)
            self.assertEqual(model.active[71], 3)  # A-LS1 -> J12, reversed first octet
            lost.set()
            command(6)
            fault = wait_state(7)
            self.assertFalse(fault[1] & 2)
            self.assertEqual(fault[3],255)
            self.assertEqual(model.active, [32]*128)  # TX still works without a return wire
            lost.clear()
            command(6)
            self.assertEqual(wait_state(0)[3], 0)
            self.assertEqual(model.active,[32]*128)
        finally:
            backend.terminate()
            backend.wait(timeout=5)
            done.set()
            peer.join()
            os.close(slave)
            os.close(master)
            fsw.stop()
