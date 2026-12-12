"""Local LEV backend. Only the worker thread touches the FPGA UART."""
import argparse
import copy
import fcntl
import json
import math
import logging
import os
import signal
import socket
import struct
import termios
import zlib
import threading
import time
from pathlib import Path

from obc_calibration import SCHEMA, ORDER, validate_profile
from obc_calibration_store import CalibrationStore
from obc_emulator import FPGAEmulator
from obc_flow import frame_for, read_phases, send_and_verify
from obc_protocol import decode_cal_ref, encode_query, encode_set_cal_ref
from obc_scene import Scene
from obc_trajectory import linear_points, playback_sequence
from obc_trap import trap_codes
from obc_uart import transact

CFG = struct.Struct('<4B3hHII12s')
CTL = struct.Struct('<4BI')
STAT = struct.Struct('<4B2H2I')
IDLE, READY, APPLYING, ACTIVE, HOLDING, PLAYING, STOPPING, FAULT = range(8)
APPLY, HOLD, PLAY, NEXT, BACK, STOP, DRIVE, REF = range(1, 9)
TRAP_AT, MOVE_TO = 9, 10
POINT_CTL = struct.Struct('<BB3h')
OFF = [32] * 128


def require(condition, message):
    if not condition:
        raise ValueError(message)


class Config:
    def __init__(self, raw, store):
        version, mode, flags, geometry, x, y, z, preset, self.hold, self.id, spare = CFG.unpack(raw)
        require(version == 1 and mode in (1, 2, 3, 4) and flags in (0, 1)
                and geometry in (0, 1) and not any(spare) and self.id, 'invalid configuration')
        self.frames = None
        self.raw = raw
        self.calibrated = bool(flags)
        self.steps = None
        if flags:
            profile = store.active()
            if profile is None:
                raise RuntimeError('no active calibration')
            self.steps = validate_profile(profile)
        self.trap = mode in (2, 4)
        self.trajectory = mode in (3, 4)
        self.separation = (0.06, 0.15)[geometry]
        self.layout = dict(type='opposed', pitch=0.0105, separation=self.separation, b_transform='flip_z')
        self.points = [[n / 10000 for n in (x, y, z)]]
        if self.trajectory:
            require(preset and not (x or y or z or self.hold), 'trajectory uses preset coordinates and timing')
            spec = json.loads((store.root / 'lev-presets' / f'{preset}.json').read_text())
            waypoints = spec['waypoints_mm']
            steps = spec['steps_per_segment']
            require(2 <= len(waypoints) <= 16 and type(steps) is int and steps >= 2
                    and (len(waypoints)-1)*(steps-1) < 500, 'trajectory size')
            self.interval = spec['interval_ms'] / 1000
            require(0.01 <= self.interval <= 5, 'interval')
            self.end = spec['end']
            require(self.end in ('hold', 'off'), 'end')
            self.points = []
            for a, b in zip(waypoints, waypoints[1:]):
                segment = linear_points([v/1000 for v in a], [v/1000 for v in b], steps,
                                        spec.get('easing', 'smooth')).tolist()
                self.points.extend(segment[1:] if self.points else segment)
            cycles = spec.get('cycles', 1)
            require(type(cycles) is int and 1 <= cycles <= 500, 'cycles')
            self.sequence = playback_sequence(len(self.points), spec.get('mode', 'once'), cycles)
        else:
            require(not preset, 'static preset must be zero')
        for px, py, pz in self.points:
            require(abs(px) <= 3.2768 and abs(pz) <= 3.2768 and 0 < py < self.separation, 'target outside layout')

    def codes(self, index):
        return self.codes_at(self.points[index])

    def codes_at(self, point):
        pattern = dict(type='trap' if self.trap else 'focus', point=point)
        scene = Scene(dict(layout=self.layout, pattern=pattern), self.steps)
        codes = trap_codes(scene, point)[0] if self.trap else scene.codes()
        return list(map(int, codes))


class Controller:
    def __init__(self, port, store):
        self.port, self.store = port, store
        self.cv = threading.Condition()
        self.cfg = self.pending = self.uart = self.deadline = None
        self.state, self.error, self.index = FAULT, 1, 0xffff
        self.count, self.commits, self.sample = 255, 0, 0
        self.valid = self.online = self.m1 = False
        self.expected = None
        self.identified = False
        self.stopping = self.recover_off = self.fault_latched = False
        self.last_op = None
        self.prepared_move = None
        self.cancel = threading.Event()
        self.worker = threading.Thread(target=self.run, daemon=True)
        self.worker.start()

    def handle(self, addr, data):
        with self.cv:
            if addr == 0x23 and not data:
                age = min(65535, int((time.monotonic()-self.sample)*1000)) if self.sample else 65535
                flags = int(self.online) | (int(self.valid)<<1) | (int(bool(self.cfg and self.cfg.calibrated))<<2) | (int(self.m1)<<3)
                return STAT.pack(self.state, flags, self.error, self.count, self.index, age,
                                 self.commits, self.cfg.id if self.cfg else 0)
            if addr == 0x21 and len(data) == CFG.size and data[:2] == bytes((2, MOVE_TO)):
                self.prepared_move = None
                x, y, z, points, interval = struct.unpack_from('<3h2H', data, 2)
                require(not any(data[12:]) and 2 <= points <= 500 and 10 <= interval <= 5000,
                        'invalid move configuration')
                if self.state != ACTIVE or not self.valid or not self.cfg:
                    raise RuntimeError('start a trap first')
                self.prepared_move = (zlib.crc32(data[:12]), self.cfg.id, (x, y, z), (points, interval))
                return data
            if addr == 0x22 and len(data) == CTL.size and data[0] == 11:
                op, ch, val, reserved, config_id = CTL.unpack(data)
                require(not (ch or val or reserved), 'reserved fields')
                move = self.prepared_move
                if not move or not self.cfg or move[:2] != (config_id, self.cfg.id):
                    raise RuntimeError('stale move configuration')
                self.queue_point(MOVE_TO, 0, *move[2], timing=move[3])
                self.prepared_move = None
                return b''
            if addr == 0x22 and len(data) == 12 and data[0] == MOVE_TO:
                points, interval = struct.unpack_from('<HH', data, 8)
                require(2 <= points <= 500 and 10 <= interval <= 5000, 'invalid move timing')
                self.queue_point(*POINT_CTL.unpack_from(data), timing=(points, interval))
                return b''
            if addr == 0x22 and len(data) == CTL.size:
                if data[0] in (TRAP_AT, MOVE_TO):
                    self.queue_point(*POINT_CTL.unpack(data))
                else:
                    self.control(*CTL.unpack(data))
                return b''
            if addr == 0x20 and data in (b'', b'\x00'):
                profile = self.store.active()
                if profile is None:
                    return bytes(130)  # no active calibration
                return bytes([1, 0] + profile['correction_steps'])
            if addr == 0x21 and not data:
                if not self.cfg:
                    raise RuntimeError('no config')
                return self.cfg.raw
            if self.state not in (READY, IDLE, FAULT) or self.pending:
                raise RuntimeError('busy')
            if addr == 0x20 and len(data) == 130:
                require(data[:2] == b'\x01\x00' and max(data[2:]) < 32, 'invalid calibration')
                old = self.store.active()
                profile = dict(schema=SCHEMA, order=ORDER, board_id=(old or {}).get('board_id','DAL-OBC'),
                               correction_steps=list(data[2:]))
                if old == profile:
                    return data
                name = self.store.upload('icd.json', profile)
                self.store.select(name)
                self.cfg = None
                if self.state == READY:
                    self.state = IDLE
            elif addr == 0x21 and len(data) == CFG.size:
                if self.cfg and self.cfg.raw == data:
                    return data
                config = Config(data, self.store)
                require(not self.cfg or self.cfg.id != config.id, 'reuse of config id')
                self.cfg = config
                if self.state == IDLE:
                    self.state = READY
            else:
                raise ValueError('invalid request')
            return data

    def queue_point(self, op, flags, x, y, z, timing=None):
        # The origin for these two commands is midway between the arrays.
        if self.pending or self.state not in (IDLE, READY, ACTIVE):
            raise RuntimeError('trap is busy or unavailable')
        previous = None
        if self.state == ACTIVE:
            if self.last_op not in (TRAP_AT, MOVE_TO) or not self.valid:
                raise RuntimeError('no confirmed experiment trap')
            previous = self.cfg
        if op == MOVE_TO:
            require(flags == 0, 'move inherits trap settings')
            if previous is None:
                raise RuntimeError('start a trap first')
            flags = previous.raw[2] | (previous.raw[3] << 1)
        require(0 <= flags <= 3, 'invalid trap settings')
        if previous and flags != (previous.raw[2] | (previous.raw[3] << 1)):
            raise RuntimeError('geometry and calibration locked while holding')
        half_gap = 750 if flags & 2 else 300
        require(-half_gap < y < half_gap, 'target outside array gap')
        native_y = y + half_gap
        if previous and CFG.unpack(previous.raw)[4:7] == (x, native_y, z):
            return  # already holding the requested point
        config_id = ((self.cfg.id if self.cfg else 0) + 1) & 0xffffffff or 1
        raw = CFG.pack(1, 2, flags & 1, flags >> 1, x, native_y, z,
                       0, 0, config_id, bytes(12))
        if previous:
            # Freeze geometry and measured offsets across every move.
            target = copy.copy(previous)
            target.raw, target.id = raw, config_id
            target.points = [[v / 10000 for v in (x, native_y, z)]]
        else:
            target = Config(raw, self.store)
        self.state = PLAYING if previous else APPLYING
        self.deadline = None
        self.pending = (op, previous, target, timing)
        self.cv.notify()

    def control(self, op, ch, val, reserved, arg):
        require(not reserved and APPLY <= op <= REF, 'opcode')
        if op == STOP:
            require(not (ch or val or arg), 'STOP arguments')
            self.cancel.set()
            self.pending = (op, 0, 0, 0)
            self.state = STOPPING
        else:
            if op in (APPLY, HOLD, PLAY, NEXT, BACK):
                require(not (ch or val), 'reserved fields')
                if not self.cfg or self.cfg.id != arg:
                    raise RuntimeError('stale config')
                require(self.cfg.trajectory == (op != APPLY), 'wrong mode')
            elif op == DRIVE:
                require(ch < 128 and val < 32 and arg, 'channel, phase or duration')
            elif op == REF:
                require(ch == 0 and val <= 1 and not arg, 'reference arguments')
            if op == APPLY and self.state in (APPLYING, ACTIVE) and self.last_op == APPLY:
                return
            if self.pending or self.state in (APPLYING, PLAYING, STOPPING, FAULT):
                raise RuntimeError('busy or unavailable')
            if op in (PLAY, NEXT, BACK):
                if self.state != HOLDING or (op == PLAY and self.index != 0):
                    raise RuntimeError('hold start first')
                if op in (NEXT, BACK):
                    require(0 <= self.index + (1 if op == NEXT else -1) < len(self.cfg.points), 'end of trajectory')
            elif self.state not in (IDLE, READY):
                raise RuntimeError('stop first')
            self.state = PLAYING if op == PLAY else APPLYING
            self.last_op = op
            self.pending = (op, ch, val, arg)
        self.cv.notify()

    def connect(self):
        if self.uart is None:
            if self.port == 'emulator':
                self.uart = FPGAEmulator()
            else:
                import serial
                self.uart = serial.Serial(self.port, 230400, timeout=.15, write_timeout=.15, exclusive=True)
                fcntl.ioctl(self.uart.fileno(), termios.TIOCEXCL)
        self.uart.reset_input_buffer()
        ident = transact(self.uart, 1, encode_query(1))
        require(ident[:6] == b'DAL1\x01\x80', 'unexpected FPGA')
        self.revision = ident[6]
        self.identified = True

    def sample_phase(self, expected=None, expected_commit=None):
        counter, codes = read_phases(self.uart, 6)
        require(all(v <= 32 for v in codes), 'invalid phase')
        if expected is not None:
            require(bytes(codes) == frame_for(expected, 'ls')[1:-1], 'phase mismatch')
        require(expected_commit is None or counter == expected_commit, 'commit mismatch')
        with self.cv:
            self.count = sum(v != 32 for v in codes)
            self.commits, self.sample = counter, time.monotonic()
            self.online = self.valid = True
        return codes

    def drive(self, codes):
        with self.cv:
            self.valid = False
        send_and_verify(self.uart, codes, 'ls', log=lambda message: None)
        self.sample_phase(codes)
        self.expected = codes

    def finish(self, state, index=0xffff, duration=0):
        with self.cv:
            if self.pending and self.pending[0] == STOP:
                return
            self.state, self.index, self.error = state, index, 0
            self.deadline = time.monotonic() + duration/1000 if duration else None

    def timed_move(self, previous, target, count, interval_ms):
        # Frame zero is already held. Prepare the other frames while it remains active.
        points = linear_points(previous.points[0], target.points[0], count, 'smooth')
        packets = []
        for point in points[1:]:
            if self.cancel.wait(0.001):  # yield to control requests during preparation
                return
            codes = target.codes_at(point)
            packets.append(frame_for(codes, 'ls'))
        self.sample_phase(self.expected, self.commits)
        counter = self.commits
        interval = interval_ms / 1000
        next_frame = time.monotonic() + interval
        for index, packet in enumerate(packets, 1):
            if self.cancel.wait(max(0, next_frame - time.monotonic())):
                return
            next_frame = time.monotonic() + interval
            with self.cv:
                self.valid = False
            if self.uart.write(packet) != len(packet):
                raise IOError('short frame')
            self.uart.flush()
            self.index = index
        if self.cancel.wait(0.02):  # allow the FPGA to latch the final frame
            return
        self.sample_phase(codes, (counter + count - 1) & 0xffffffff)
        self.expected = codes

    def execute(self, op, ch, val, arg):
        self.connect()
        if op == STOP:
            self.drive(OFF)
            self.fault_latched = self.recover_off = False
            self.finish(IDLE)
        elif op in (TRAP_AT, MOVE_TO):
            previous, target = ch, val
            points = target.points
            if arg is not None:
                self.timed_move(previous, target, *arg)
                if self.cancel.is_set():
                    return
                points = []
            elif previous:
                self.sample_phase(self.expected, self.commits)
                start, end = previous.points[0], target.points[0]
                steps = max(1, math.ceil(math.dist(start, end) / 0.0005))
                points = ([a + (b-a)*i/steps for a,b in zip(start, end)]
                          for i in range(1, steps+1))
            for point in points:
                if self.cancel.is_set():
                    return
                codes = target.codes_at(point)
                if self.cancel.is_set():
                    return
                self.drive(codes)
                if previous and self.cancel.wait(0.05):
                    return
            with self.cv:
                self.cfg = target
                self.last_op = op
                self.finish(ACTIVE)
        elif op == REF:
            require(self.revision >= 3, 'M1 requires revision 3')
            enabled = decode_cal_ref(transact(self.uart, 3, encode_set_cal_ref(bool(val))))
            require(enabled == bool(val), 'M1 mismatch')
            self.m1 = enabled
            self.finish(READY if self.cfg else IDLE)
        elif op == DRIVE:
            codes = OFF.copy()
            codes[ch] = val
            self.drive(codes)
            self.finish(ACTIVE, duration=arg)
        elif op == PLAY:
            cfg = self.cfg
            self.sample_phase(cfg.frames[0], self.commits)
            start = self.commits
            with self.cv:
                self.valid = False
            for index in cfg.sequence[1:]:
                if self.cancel.is_set():
                    return
                tick = time.monotonic()
                codes = cfg.frames[index]
                packet = frame_for(codes, 'ls')
                if self.uart.write(packet) != len(packet):
                    raise IOError('short frame')
                self.uart.flush()
                self.index = index
                if self.cancel.wait(max(0, cfg.interval - (time.monotonic()-tick))):
                    return
            self.sample_phase(codes, (start+len(cfg.sequence)-1) & 0xffffffff)
            self.expected = codes
            if cfg.end == 'off':
                self.drive(OFF)
                self.finish(IDLE)
            else:
                self.finish(ACTIVE, index)
        else:
            index = {NEXT:self.index+1, BACK:self.index-1}.get(op, 0)
            if self.cfg.trajectory and self.cfg.frames is None:
                frames = []
                for i in range(len(self.cfg.points)):
                    if self.cancel.is_set():
                        return
                    frames.append(bytes(self.cfg.codes(i)))
                self.cfg.frames = frames
            codes = self.cfg.frames[index] if self.cfg.trajectory else self.cfg.codes(index)
            if self.cancel.is_set():
                return
            self.drive(codes)
            self.finish(ACTIVE if op == APPLY else HOLDING, index, self.cfg.hold if op == APPLY else 0)

    def poll(self):
        self.connect()
        self.m1 = decode_cal_ref(transact(self.uart, 4, encode_query(4)))
        self.sample_phase(self.expected)
        if self.recover_off:
            self.drive(OFF)
            self.recover_off = False
        with self.cv:
            if self.state == FAULT and not self.fault_latched and not self.count and not self.pending:
                self.state, self.error = (READY if self.cfg else IDLE), 0
            elif self.expected is None and self.count and not self.pending:
                self.state, self.error = FAULT, 2

    def failed(self, exc, action):
        logging.warning('LEV %s: %s', action, exc)
        with self.cv:
            if action or self.state in (ACTIVE, HOLDING, PLAYING, STOPPING):
                self.fault_latched = self.recover_off = True
            self.state = STOPPING if self.pending and self.pending[0] == STOP else FAULT
            self.valid = self.online = self.m1 = False
            self.error = 2 if isinstance(exc, ValueError) else 1
            self.count, self.index = 255, 0xffff
            self.expected = self.deadline = None
        if self.uart:
            # If only the return wire has failed, TX may still be usable.
            # Never turn this unconfirmed write into an IDLE acknowledgement.
            if self.recover_off and self.identified:
                try:
                    self.uart.write(frame_for(OFF, 'ls'))
                    self.uart.flush()
                except OSError:
                    pass
            self.identified = False
            if self.port != 'emulator':
                try:
                    fcntl.ioctl(self.uart.fileno(), termios.TIOCNXCL)
                except OSError:
                    pass
            self.uart.close()
            self.uart = None

    def run(self):
        next_poll = 0
        while True:
            with self.cv:
                now = time.monotonic()
                if self.pending:
                    job, self.pending = self.pending, None
                    self.cancel.clear()
                elif self.stopping:
                    return
                elif self.deadline and now >= self.deadline:
                    job = (STOP, 0, 0, 0)
                    self.state = STOPPING
                elif now >= next_poll:
                    job = None
                else:
                    wake = min(next_poll, self.deadline or next_poll)
                    self.cv.wait(max(0, wake-now))
                    continue
            try:
                if job:
                    self.execute(*job)
                else:
                    self.poll()
            except (OSError, RuntimeError, ValueError) as exc:
                self.failed(exc, job)
                if job and job[0] != STOP:
                    # The last frame may already have reached the FPGA. Attempt
                    # verified off while keeping the failed operation visible.
                    try:
                        self.connect()
                        self.drive(OFF)
                        self.recover_off = False
                    except (OSError, RuntimeError, ValueError) as off_exc:
                        self.failed(off_exc, STOP)
            next_poll = time.monotonic() + 1

    def close(self):
        with self.cv:
            self.stopping = True
            self.control(STOP, 0, 0, 0, 0)
        self.worker.join()


def serve(path, controller):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.unlink(missing_ok=True)
    with socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET) as server:
        server.bind(str(path))
        path.chmod(0o600)
        server.listen(8)
        server.settimeout(.5)
        running = threading.Event()
        for sig in (signal.SIGINT, signal.SIGTERM):
            signal.signal(sig, lambda *_: running.set())
        while not running.is_set():
            try:
                client, _ = server.accept()
            except socket.timeout:
                continue
            with client:
                client.settimeout(.3)
                try:
                    request = client.recv(256)
                    if not request:
                        continue
                    reply = b'\x00' + controller.handle(request[0], request[1:])
                except (ValueError, KeyError, TypeError, struct.error):
                    reply = b'\x01'  # invalid TC
                except (OSError, RuntimeError):
                    reply = b'\x02'  # unavailable
                try:
                    client.sendall(reply)
                except OSError:
                    pass


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--port', default='/dev/ttyS5')
    parser.add_argument('--socket', default='/run/dal-lev/control.sock')
    parser.add_argument('--store', default='/home/bee/fpga')
    args = parser.parse_args()
    if args.port != 'emulator':
        import serial  # Fail startup explicitly if the board lacks pyserial.
    backend = Controller(args.port, CalibrationStore(args.store))
    try:
        serve(args.socket, backend)
    finally:
        backend.close()
