"""DAL-OBC logical channel encoder; no physical transducer permutation implied."""
import operator


def encode_phases(phases):
    """128 integer codes: array A 0..63, B 64..127; 0..31 phase, 32 off."""
    values = [operator.index(value) for value in phases]
    if len(values) != 128 or any(value < 0 or value > 32 for value in values):
        raise ValueError('Expected exactly 128 phase codes in 0..32')
    return bytes([0xFE, *values, 0xFD])


def encode_ls_phases(phases):
    """A LS1..LS64 then B LS1..LS64, assuming cable DATA[n] -> SER[n].

    Array schematic rev 1.0.0: QH -> first LS, QA -> eighth LS per IC.
    This is schematic designator order, not geometric row/column order.
    """
    values = list(phases)
    if len(values) != 128:
        raise ValueError('Expected 64 LS phase codes per array')
    return encode_phases([value for start in range(0, 128, 8)
                          for value in reversed(values[start:start + 8])])


def _crc16(data):
    crc = 0xffff
    for byte in data:
        crc ^= byte << 8
        for _ in range(8):
            crc = ((crc << 1) ^ (0x1021 if crc & 0x8000 else 0)) & 0xffff
    return crc


def encode_query(command, sequence=0):
    """Encode GET_ID (1), GET_PHASES (2), or GET_LED (4)."""
    if command not in (1, 2, 4) or not 0 <= sequence <= 255:
        raise ValueError('Expected command 1/2/4 and sequence 0..255')
    body = bytes((command, sequence, 0))
    return bytes((0xf0,)) + body + _crc16(body).to_bytes(2, 'little')


def encode_set_led(led, action, sequence=0):
    """Control one LED; action is off, on, toggle, or auto.

    Auto restarts the complementary one-second pattern and requires led=0.
    """
    actions = {'off': 0, 'on': 1, 'toggle': 2, 'auto': 3}
    if action not in actions or not 0 <= sequence <= 255:
        raise ValueError('Expected off/on/toggle/auto and sequence 0..255')
    if led not in (0, 1) or (action == 'auto' and led != 0):
        raise ValueError('Expected LED 0/1; auto requires LED 0')
    body = bytes((3, sequence, 2, led, actions[action]))
    return bytes((0xf0,)) + body + _crc16(body).to_bytes(2, 'little')


def encode_set_cal_ref(on, sequence=0):
    """SET_LED target 2 gates the M1 calibration reference (0=off, 1=on)."""
    if type(on) is not bool or not 0 <= sequence <= 255:
        raise ValueError('Expected a boolean reference state and sequence 0..255')
    body = bytes((3, sequence, 2, 2, int(on)))
    return bytes((0xf0,)) + body + _crc16(body).to_bytes(2, 'little')


def decode_cal_ref(payload):
    if len(payload) != 1 or payload[0] & 0x78:
        raise ValueError('Invalid calibration reference state')
    return bool(payload[0] & 4)


def decode_reply(packet, command, sequence):
    """Validate a complete reply and return its payload bytes."""
    if (len(packet) < 7 or packet[0] != 0xf1 or packet[1] != command
            or packet[2] != sequence or len(packet) != packet[4] + 7):
        raise ValueError('Invalid reply framing, command, sequence or length')
    if _crc16(packet[1:-2]) != int.from_bytes(packet[-2:], 'little'):
        raise ValueError('Invalid reply CRC')
    if packet[3] != 0:
        raise ValueError(f'FPGA status {packet[3]}')
    expected = {1: 18, 2: 132, 3: 1, 4: 1}.get(command)
    if expected is not None and packet[4] != expected:
        raise ValueError('Unexpected reply payload length')
    return packet[5:-2]


def decode_led(payload):
    """Return (LED0 on, LED1 on, automatic mode) from a LED reply."""
    if len(payload) != 1 or payload[0] & 0x78:
        raise ValueError('Invalid LED state payload')
    return bool(payload[0] & 1), bool(payload[0] & 2), bool(payload[0] & 0x80)
