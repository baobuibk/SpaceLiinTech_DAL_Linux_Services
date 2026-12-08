"""Software model of the OBC FPGA's UART protocol (no RTL, no timing).

Mirrors docs/protocol.md: FE + 128 codes (0..32) + FD commits; F0 queries
(GET_ID, GET_PHASES, SET_LED, GET_LED) return F1 replies with CRC-16/CCITT-FALSE.
Quacks like a pyserial port (write/read/flush/reset_input_buffer/close) so the
host flow can be exercised without hardware. It does not model the 25 us
commit boundary or the 595 outputs; the RTL regression covers those.
"""
from obc_protocol import _crc16


class FPGAEmulator:
    def __init__(self):
        self.active = [32] * 128
        self.commit_count = 0
        self.led_state = 0x81
        self.cal_ref_enable = False
        self.rejected_frames = 0
        self._rx = bytearray()   # unparsed bytes
        self._tx = bytearray()   # pending reply bytes
        self._frame = None       # list while inside FE..FD

    # --- pyserial-like surface ---
    def write(self, data):
        for byte in bytes(data):
            self._byte(byte)
        return len(data)

    def read(self, size=1):
        chunk = bytes(self._tx[:size])
        del self._tx[:size]
        return chunk

    def flush(self):
        pass

    def reset_input_buffer(self):
        self._tx.clear()

    def close(self):
        pass

    # --- protocol ---
    def _byte(self, byte):
        if self._rx:  # inside a query packet
            self._rx.append(byte)
            self._query_progress()
            return
        if byte == 0xF0:
            self._frame = None
            self._rx.append(byte)
            return
        if byte == 0xFE:
            self._frame = []
        elif byte == 0xFD:
            if self._frame is not None and len(self._frame) == 128:
                self.active = self._frame
                self.commit_count += 1
            elif self._frame is not None:
                self.rejected_frames += 1
            self._frame = None
        elif self._frame is not None:
            if len(self._frame) < 128 and byte <= 32:
                self._frame.append(byte)
            else:
                self._frame = None
                self.rejected_frames += 1

    def _query_progress(self):
        if len(self._rx) < 4:
            return
        total = 4 + self._rx[3] + 2
        if len(self._rx) < total:
            return
        packet, self._rx = bytes(self._rx), bytearray()
        body, crc = packet[1:-2], int.from_bytes(packet[-2:], 'little')
        if _crc16(body) != crc:
            return  # invalid CRC is discarded without a reply
        command, sequence, length = body[:3]
        payload = body[3:]
        status, reply = 0, b''
        if command == 1:
            reply = b'DAL1' + bytes((1, 128, 3, 0, 0, 0)) + bytes(8)
        elif command == 2:
            reply = self.commit_count.to_bytes(4, 'little') + bytes(self.active)
        elif command == 4:
            reply = bytes((self.led_state | (4 if self.cal_ref_enable else 0),))
        elif command == 3 and length == 2 and payload[0] == 2 and payload[1] in (0, 1):
            self.cal_ref_enable = bool(payload[1])
            reply = bytes((self.led_state | (4 if self.cal_ref_enable else 0),))
        elif command == 3 and length == 2 and payload[0] <= 1 and payload[1] <= 3 \
                and not (payload[1] == 3 and payload[0] != 0):
            target, action = payload
            if action == 3:
                self.led_state = 0x81
            else:
                self.led_state &= 3
                mask = 1 << target
                self.led_state = (self.led_state & ~mask if action == 0 else
                                  self.led_state | mask if action == 1 else
                                  self.led_state ^ mask)
            reply = bytes((self.led_state | (4 if self.cal_ref_enable else 0),))
        else:
            status = 3 if command == 3 else 1
        out = bytes((command, sequence, status, len(reply))) + reply
        self._tx += b'\xf1' + out + _crc16(out).to_bytes(2, 'little')
