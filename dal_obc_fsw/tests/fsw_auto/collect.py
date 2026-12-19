"""Collect requests and paged results on the native flight link."""
import time


def collect_payload(op, token, offset=0, size=32):
    return (bytes([9, 1, op]) + token.to_bytes(4, "little")
            + bytes([offset])).ljust(size, b"\0")


def collect_result(link, token):
    deadline = time.monotonic() + 8
    detail = bytearray()
    while time.monotonic() < deadline:
        reply = link.txrx(1, 0x16, collect_payload(3, token, len(detail)))
        data = reply.expect_ack(1, 0x16, 32)
        state, length, offset = data[:3]
        assert offset == len(detail), data
        if state in (3, 4):
            assert offset < length or offset == length == 0, data
            detail.extend(data[3:3 + min(29, length - offset)])
            if len(detail) == length:
                return state, detail.decode()
        else:
            assert state in (1, 2), data
            assert data[1:] == bytes(31), data
            time.sleep(0.05)
    raise AssertionError(f"Collect token {token} did not finish")
