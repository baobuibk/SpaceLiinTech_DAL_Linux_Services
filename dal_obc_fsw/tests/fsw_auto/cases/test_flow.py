"""Flow CLI gateway contract against current EXP CLI strings (zero-based)."""
import json
import struct
from fsw_auto.fixtures import FswTestCase


def respond(command):
    words = command.split()
    if words[0] in ('flow_init', 'flow_read_all', 'flow_mode_set'):
        return f'FLOW QUEUED id=17 sensor={words[1]}'
    if command == 'flow_result 17':
        return 'FLOW DONE id=17 sensor=1 error=0'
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

    def wire(self, command):
        payload = self.link.txrx(2, 12, command.encode()).expect_ack(2, 12)
        self.assertEqual(payload[0], 0)  # transport success; inspect MCU result separately
        self.assertEqual(struct.unpack_from('<H', payload, 1)[0], len(payload) - 3)
        return payload[3:].decode()

    def test_flow_control_and_snapshot_match_console_and_rs422(self):
        for command in ('flow_init 1', 'flow_mode_set 1 ipa', 'flow_result 17',
                        'sensor_enable flow1', 'sensor_result 8', 'flow_status 1', 'flow_get 1'):
            with self.subTest(command=command):
                wire = self.wire(command)
                console = json.loads(self.fsw.console.run('--json', 'exp_run', *command.split()))
                self.assertTrue(console['ok'], console)
                self.assertEqual(bytes.fromhex(console['payload_hex'])[3:].decode(), wire)
        text = self.wire('flow_get 1')
        self.assertIn('Flow=-12.345 uL/min', text)
        self.assertIn('Flags=0x0021', text)
        self.assertIn('medium_at_sample=AIR_DETECTED', text)
