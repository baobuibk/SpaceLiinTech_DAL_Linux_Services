"""ICD v1.2 flow commands map wire channel 2 to EXP CLI sensor 1."""
import json
import struct
from fsw_auto.fixtures import FswTestCase


def respond(command):
    words = command.split()
    if words[0] in ('flow_init', 'flow_read_all', 'flow_mode_set'):
        return f'FLOW QUEUED id=17 sensor={words[1]}'
    if command == 'flow_result 17':
        return 'FLOW DONE id=17 sensor=1 error=0'
    if command == 'sensor_status flow1':
        return 'SENSOR flow1 desired=1 applied=1 pending=0 lifecycle=ready status=valid valid=1'
    if words[0] == 'flow_status':
        i = words[1]
        return (f'Flow {i}: address=0x0B state=ready desired=ipa mode=water configured=1 valid=1 '
                'product=0x06020300 error=0 sequence=15 generation=2 errors=0\r\n'
                f'Flow {i}: medium=AIR_DETECTED detection_valid=1')
    if words[0] == 'flow_get':
        return (f'Sensor {words[1]}: Flow=-12.345 uL/min, Temp=24.50 C, Flags=0x0021 '
                'AirInLine=1 HighFlow=0 Smoothing=1 sequence=15 age_ms=20\r\n'
                f'Flow {words[1]}: medium_at_sample=AIR_DETECTED')
    if words[0] in ('sensor_enable', 'sensor_disable'):
        return f'SENSOR QUEUED id=8 name={words[1]}'
    if command == 'sensor_result 8':
        return 'SENSOR DONE id=8 name=flow1 desired=1 applied=1 generation=2 persist=pending'
    return 'OK'


class FlowGateway(FswTestCase):
    exp_responder = staticmethod(respond)

    def test_flow_control_and_snapshot_match_console_and_rs422(self):
        for op, name, result in ((1, "enable", "sensor_result 8"), (2, "init", "flow_result 17")):
            request = bytes((4, 2, op)) + bytes(5)
            self.link.txrx(1, 0x17, request).expect_ack(1, 0x17, 4)
            self.assertEqual(self.fsw.exp.commands[-1], result)
            reply = json.loads(self.fsw.console.run("--json", "fld_ctl", "flow", "1", name))
            self.assertTrue(reply["ok"], reply)
            self.assertEqual(self.fsw.exp.commands[-1], result)

        for op, args in ((3, ("mode", "ipa")), (4, ("status",)), (5, ("get",))):
            request = bytes((4, 2, op, int(op == 3))) + bytes(28)
            wire = self.link.txrx(1, 0x16, request).expect_ack(1, 0x16, 32)
            reply = json.loads(self.fsw.console.run("--json", "fld_cfg", "flow", "1", *args))
            self.assertTrue(reply["ok"], reply)
            self.assertEqual(bytes.fromhex(reply["payload_hex"]), wire)
            self.assertEqual(wire[:3], request[:3])
            if op == 5:
                self.assertEqual(wire[3:22], struct.pack("<ffHIIB", -12.345, 24.5, 33, 15, 20, 1))
            else:
                self.assertEqual(wire[3:9], bytes([0x97, 2, 0, 1, 1, 0]))
                self.assertEqual(struct.unpack_from("<III", wire, 9), (0x06020300, 15, 0))

    def test_retired_flow_gateway_does_not_forward_commands(self):
        before = len(self.fsw.exp.commands)
        self.link.txrx(2, 12, b"flow_init 1").expect_err(3)
        reply = json.loads(self.fsw.console.run("--json", "exp_run", "flow_init", "1"))
        self.assertFalse(reply["ok"])
        self.assertNotIn("flow_init 1", self.fsw.exp.commands[before:])
