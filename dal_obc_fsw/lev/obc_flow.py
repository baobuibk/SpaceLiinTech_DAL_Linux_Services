#!/usr/bin/env python3
"""Scene -> simulate -> pattern -> send to the DAL-OBC FPGA -> read back & verify.

  simulate SCENE            model the field, write codes/report/heatmaps (no hardware)
  send SCENE --port DEV     send the pattern, verify readback, hold, switch off
  run SCENE --port DEV      simulate, then send (the full flow)
  Use --emulate instead of --port to run the whole flow against a software FPGA.

The layout is a placeholder unless the scene names a measured layout file, and
the array stays in whatever state you leave it: the flow always sends an
all-off frame at the end (and on error) unless --keep-on is given.
Run with the arrays unpowered or current-limited until the outputs are checked.
"""
import argparse
import json
import sys
import time
from pathlib import Path

import numpy as np

from obc_emulator import FPGAEmulator
from obc_protocol import encode_ls_phases, encode_phases, encode_query
from obc_scene import (OFF_CODE, Scene, field_map, report, write_png)
from obc_uart import transact


def ls_to_logical(codes):
    """Convert FPGA readback (J8=B, J12=A) to physical A/B LS order.

    The same permutation maps physical A/B LS codes to FPGA UART codes.
    """
    codes = list(codes)
    if len(codes) != 128:
        raise ValueError('Expected 128 phase codes')
    # FPGA data_a drives J8 (upper board B); data_b drives J12 (lower board A).
    swapped = codes[64:] + codes[:64]
    return [value for start in range(0, 128, 8)
            for value in reversed(swapped[start:start + 8])]


def frame_for(codes, order):
    codes = [int(c) for c in codes]
    if order == 'ls':
        # Scene/calibration order is physical A then B; UART order is J8/B then J12/A.
        if len(codes) != 128:
            raise ValueError('Expected 128 phase codes')
        return encode_ls_phases(codes[64:] + codes[:64])
    return encode_phases(codes)


def simulate(scene, outdir, order):
    outdir.mkdir(parents=True, exist_ok=True)
    codes = scene.codes()
    info = report(scene, codes)
    info.update(name=scene.name, order=order, codes=[int(c) for c in codes],
                frame_hex=frame_for(codes, order).hex())
    (outdir / f'{scene.name}.json').write_text(json.dumps(info, indent=2))
    center = scene.targets().mean(axis=0) if len(scene.targets()) else np.array([0, 0.1, 0])
    for plane in ('xz', 'xy'):
        values, _ = field_map(scene, codes, plane, center)
        peak = values.max()
        write_png(outdir / f'{scene.name}_{plane}.png',
                  values / peak if peak > 0 else values)
    return codes, info


def read_phases(uart, sequence):
    payload = transact(uart, 2, encode_query(2, sequence), sequence)
    return int.from_bytes(payload[:4], 'little'), list(payload[4:])


def send_and_verify(uart, codes, order, log=print, progress=None):
    """Write the frame, confirm the commit counter and the 128 readback codes.

    progress(key, **info) is called as each stage starts: id, counter, write, commit,
    readback, verify (the web page draws its progress bar from it).
    """
    def stage(key, **info):
        if progress:
            progress(key, **info)

    uart.reset_input_buffer()
    stage('id')
    identity = transact(uart, 1, encode_query(1, 0), 0)
    if identity[:4] != b'DAL1' or identity[5] != 128:
        raise RuntimeError(f'Unexpected FPGA identity {identity!r}')
    stage('counter')
    before, _ = read_phases(uart, 1)
    frame = frame_for(codes, order)
    expected = list(frame[1:-1])
    stage('write', commit_before=before)
    if uart.write(frame) != len(frame):
        raise IOError('Incomplete frame write')
    uart.flush()
    stage('commit')
    for attempt in range(5):  # commit lands at the next 25 us phase boundary
        time.sleep(0.01)
        after, readback = read_phases(uart, 2 + attempt)
        if after != before:
            break
    commits = (after - before) & 0xffffffff
    if commits != 1:
        raise RuntimeError(f'Expected exactly one commit, saw {commits}')
    stage('readback', commit_after=after)
    again, readback = read_phases(uart, 8)  # an independent read of the committed codes
    if again != after:
        raise RuntimeError(f'Commit counter moved during readback ({after} -> {again})')
    stage('verify')
    if readback != expected:
        bad = [i for i, (a, b) in enumerate(zip(readback, expected)) if a != b]
        raise RuntimeError(f'Readback differs on {len(bad)} channels, first {bad[:8]}')
    log(f'PASS send: commit {before}->{after}, 128 codes match readback')
    return readback


def all_off(uart):
    frame = encode_phases([OFF_CODE] * 128)
    uart.write(frame)
    uart.flush()


def open_port(args):
    if args.emulate:
        return FPGAEmulator()
    import serial
    return serial.Serial(args.port, 230400, bytesize=8, parity='N', stopbits=1,
                         timeout=args.timeout, write_timeout=args.timeout,
                         xonxoff=False, rtscts=False, dsrdtr=False)


def cmd_send(args, scene, outdir):
    codes, info = simulate(scene, outdir, args.order)
    print(f"scene {scene.name}: {info['channels_on']}/128 channels on"
          + ('  [PLACEHOLDER LAYOUT]' if info['placeholder_layout'] else ''))
    if args.command == 'simulate':
        for target in info['targets']:
            print(f"  target {target['point']}: efficiency "
                  f"{target['coherence_efficiency']:.2f}, xz peak offset "
                  f"{target['xz_peak_offset_mm']:.1f} mm")
        print(f'wrote {outdir}')
        return 0
    uart = open_port(args)
    try:
        readback = send_and_verify(uart, codes, args.order)
        # The FPGA reports codes in logical order; the scene is in layout order.
        in_scene_order = ls_to_logical(readback) if args.order == 'ls' else readback
        check = report(scene, np.array(in_scene_order))
        for sent, got in zip(info['targets'], check['targets']):
            print(f"  readback field at {got['point']}: efficiency "
                  f"{got['coherence_efficiency']:.2f} (simulated {sent['coherence_efficiency']:.2f})")
        if args.hold > 0:
            print(f'holding {args.hold:g} s ...')
            time.sleep(args.hold)
        return 0
    finally:
        if not args.keep_on:
            try:
                all_off(uart)
                print('all-off frame sent')
            except Exception as exc:  # report, do not mask the original error
                print(f'WARNING: could not send all-off: {exc}', file=sys.stderr)
        uart.close()


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('command', choices=('simulate', 'send', 'run'))
    parser.add_argument('scene', help='scene JSON (see scenes/)')
    parser.add_argument('--port', help='UART device, e.g. /dev/ttyUSB0')
    parser.add_argument('--emulate', action='store_true',
                        help='use the built-in software FPGA instead of a port')
    parser.add_argument('--out', default='build/obc_flow', help='output directory')
    parser.add_argument('--order', choices=('ls', 'logical'), default='ls',
                        help="channel order of the layout (default: ls designator order)")
    parser.add_argument('--hold', type=float, default=2.0, help='seconds to hold the pattern')
    parser.add_argument('--keep-on', action='store_true', help='skip the final all-off frame')
    parser.add_argument('--timeout', type=float, default=2.0)
    args = parser.parse_args(argv)
    if args.command != 'simulate' and not (args.port or args.emulate):
        parser.error('send/run need --port DEVICE or --emulate')
    try:
        return cmd_send(args, Scene.load(args.scene), Path(args.out))
    except Exception as exc:
        print(f'FAIL: {exc}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
