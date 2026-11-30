"""Native camera commands on both transports against the EXP camera simulator."""
import struct
import time
import unittest
from fsw_auto.fixtures import Fsw
from fsw_auto.fake_exp import ExpModel

class IrCameraWire(unittest.TestCase):
    def test_buffer_state_before_first_control(self):
        peer = ExpModel()
        peer.cameras[0]["buffer"] = True
        with Fsw(exp_responder=peer) as f:
            self.assertEqual(f.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)[4:], bytes([0xc0, 0x80]))
            peer.cameras[0]["buffer"], peer.cameras[1]["buffer"] = False, True
            status = f.console.run("uvc_stat")
            self.assertIn("ir0 state=idle buffer=off", status)
            self.assertIn("ir1 state=idle buffer=on", status)
            peer.extra["camera_status 0"] = "CAMERA buffer=0 ENABLED result=1\r\nCAMERA buffer=1 DISABLED result=0"
            self.assertEqual(f.link.txrx(1, 0x12).expect_ack(1, 0x12, 6)[4:], bytes([0, 0x80]))

    def test_camera1_config_init_capture(self):
        with Fsw(exp_responder=ExpModel()) as f:
            link = f.link
            self.assertIn("OK uvc_cfg", f.console.run("uvc_cfg","ir","1","set","mlx90642","51","float32","8","975"))
            profile = bytes((3,1,0,1,2,51,2,8)) + struct.pack('<H',975) + bytes(22)
            self.assertEqual(link.txrx(1,0x10,profile).expect_ack(1,0x10,32), profile)
            def ctl(action, req):
                return link.txrx(1,0x11,struct.pack('<BBBBI',3,1,0,action,req))
            def wait(phase):
                deadline = time.monotonic()+5
                while time.monotonic() < deadline:
                    state = link.txrx(1,0x12).expect_ack(1,0x12,6)
                    self.assertEqual(state[:5], bytes(4) + b"\x80")
                    if state[5] & 7 == phase:
                        return state[5]
                    time.sleep(.1)
                self.fail(f"IR1 phase {phase} never arrived: {state.hex()}")
            ctl(1,100).expect_err(1)
            ctl(3,101).expect_ack(1,0x11,4)
            self.assertEqual(wait(0)&0xc0,0xc0)
            ctl(2,102).expect_ack(1,0x11,4)
            wait(6)
            self.assertIn("OK uvc_ctl",f.console.run("uvc_ctl","ir","1","capture","103"))
            wait(2)
            ctl(1,103).expect_ack(1,0x11,4)
            wait(2)
            ctl(2,103).expect_err(1)
            link.txrx(1,0x11,bytes.fromhex("02 01 00 00 E9 03 00 00")).expect_err(1)
            self.assertIn("ir1 state=captured_on_exp",f.console.run("uvc_stat"))

    def test_saved_requires_matching_collected_file(self):
        from test_exp_data import DataExp, make_client, OBJECT, PAYLOAD
        fsw = Fsw()
        gate = fsw.tmp / "ack"
        gate.touch()  # Publish the EXP boot ID first, with an empty queue.
        client = fsw.tmp / "lite-client"
        make_client(client, gate)
        peer = DataExp(gate)
        peer.cameras[1].update(initialized=True, buffer=True, object=OBJECT-1)
        fsw.exp_responder = peer
        fsw.extra_env.update(DAL_EXP_CSP_ENABLE="1", DAL_EXP_CSP_CLIENT=str(client),
                             DAL_EXP_DATA_ENABLE="1", DAL_EXP_DATA_DIR=str(fsw.data_dir))
        with fsw:
            deadline = time.monotonic()+12
            while not any("table 6" in line.lower() or "inventory" in line.lower() for line in fsw.log):
                if time.monotonic() >= deadline: break
                time.sleep(.05)
            fsw.link.txrx(1,0x11,struct.pack("<BBBBI",3,1,0,1,1001)).expect_ack(1,0x11,4)
            deadline = time.monotonic()+6
            def phase():
                return fsw.link.txrx(1,0x12).expect_ack(1,0x12,6)[5] & 7
            while phase()!=2:
                self.assertLess(time.monotonic(),deadline)
                time.sleep(.1)
            gate.unlink()
            deadline = time.monotonic()+12
            while phase()!=3:
                self.assertLess(time.monotonic(),deadline,fsw.log_tail())
                time.sleep(.1)
            self.assertEqual(next((fsw.data_dir/"images/exp").glob("*.bin")).read_bytes(),PAYLOAD)
