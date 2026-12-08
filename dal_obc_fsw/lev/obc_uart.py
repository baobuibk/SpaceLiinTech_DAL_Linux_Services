#!/usr/bin/env python3
"""Query the DAL-OBC FPGA and control its two diagnostic LEDs."""
import argparse
import json

from obc_protocol import (decode_cal_ref, decode_led, decode_reply, encode_query,
                          encode_set_cal_ref, encode_set_led)


def read_exact(uart, count):
    data = bytearray()
    while len(data) < count:
        chunk = uart.read(count - len(data))
        if not chunk:
            raise TimeoutError(f'FPGA reply stopped after {len(data)}/{count} bytes')
        data.extend(chunk)
    return bytes(data)


def transact(uart, command, request, sequence=0):
    if uart.write(request) != len(request):
        raise IOError('Incomplete UART request')
    uart.flush()
    header = read_exact(uart, 5)
    if header[0] != 0xf1 or header[4] > 132:
        raise ValueError('Invalid FPGA reply header')
    return decode_reply(header + read_exact(uart, header[4] + 2),
                        command, sequence)


def parse_id(payload):
    return {'magic': payload[:4].decode('ascii'),
            'protocol_version': payload[4], 'channels': payload[5],
            'firmware_revision': list(payload[6:10]),
            'device_dna': f'{int.from_bytes(payload[10:], "little"):015x}'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('port', help='OBC UART device, e.g. /dev/ttyS1')
    commands = parser.add_subparsers(dest='command', required=True)
    for name in ('get-id', 'get-phases', 'led-get', 'led-auto', 'cal-ref-on', 'cal-ref-off'):
        commands.add_parser(name)
    led_set = commands.add_parser('led-set')
    led_set.add_argument('led', type=int, choices=(0, 1))
    led_set.add_argument('action', choices=('off', 'on', 'toggle'))
    args = parser.parse_args()

    try:
        import serial
    except ImportError as exc:
        raise SystemExit('Install pyserial: python3 -m pip install pyserial') from exc

    with serial.Serial(args.port, baudrate=230400, bytesize=8, parity='N',
                       stopbits=1, timeout=2, write_timeout=2,
                       xonxoff=False, rtscts=False, dsrdtr=False) as uart:
        if args.command == 'get-id':
            payload = transact(uart, 1, encode_query(1))
            result = parse_id(payload)
        elif args.command == 'get-phases':
            payload = transact(uart, 2, encode_query(2))
            result = {'commit_count': int.from_bytes(payload[:4], 'little'),
                      'phases': list(payload[4:])}
        elif args.command in ('cal-ref-on', 'cal-ref-off'):
            on = args.command == 'cal-ref-on'
            result = {'cal_ref_40khz': decode_cal_ref(
                transact(uart, 3, encode_set_cal_ref(on)))}
        else:
            if args.command == 'led-get':
                request, command = encode_query(4), 4
            elif args.command == 'led-auto':
                request, command = encode_set_led(0, 'auto'), 3
            else:
                request = encode_set_led(args.led, args.action)
                command = 3
            led0, led1, automatic = decode_led(transact(uart, command, request))
            result = {'led0': led0, 'led1': led1, 'automatic': automatic}
    print(json.dumps(result))


if __name__ == '__main__':
    main()
