"""
repl.py -- interactive command layer for the BEE-DAL
"""
import os
import sys
import cmd
import time
import zlib
import struct
import argparse
import datetime

try:
    import serial
except ImportError:
    print("pyserial not installed -- run: pip install -r requirements.txt")
    sys.exit(1)

from . import protocol
from .transport import SerialLink


def print_table(headers, rows):
    widths = [len(h) for h in headers]
    for row in rows:
        for i, cell in enumerate(row):
            widths[i] = max(widths[i], len(cell))

    def fmt_row(cells):
        return "| " + " | ".join(c.ljust(w) for c, w in zip(cells, widths)) + " |"

    sep = "+-" + "-+-".join("-" * w for w in widths) + "-+"

    print(sep)
    print(fmt_row(headers))
    print(sep)
    for row in rows:
        print(fmt_row(row))
    print(sep)


class BeeDalRepl(cmd.Cmd):
    intro = ("BEE-DAL RS-422 test REPL\n"
             "Type 'help' for commands, 'quit' to exit.\n")
    prompt = "bee-dal> "

    def __init__(self, link: SerialLink):
        super().__init__()
        self.link = link
        self.timeout = 3.0  
        self.selection = None 

    # -- commands ----------------------------------------------------------
    def do_ping(self, arg):
        "ping -- Communication check, expect ACK + system uptime. TYPE=0x00 ADDR=0x00"
        payload = self.link.txrx(0x00, 0x00, timeout_s=self.timeout)
        if payload is not None and len(payload) >= 4:
            (uptime,) = struct.unpack(protocol.PING_TM_FMT, payload[:4])
            print(f"    uptime = {uptime} s")

    def do_sys_info(self, arg):
        "sys_info -- Get hw/fw version. TYPE=0x01 ADDR=0x00"
        payload = self.link.txrx(0x01, 0x00, timeout_s=self.timeout)
        if payload is None:
            return
        if len(payload) != 96:
            print(f"[!] expected 96 bytes, received {len(payload)}")
            return
        for i, name in enumerate(("PDU", "EXP", "OBC")):
            offset = 12 + 28*i
            row = payload[offset:offset+28]
            firmware = ".".join(str(v) for v in row[5:8])
            print(f"    {name} online={row[1]} firmware={firmware}")

    def do_sys_rtc_cfg(self, arg):
        "sys_rtc_cfg [epoch|now|rtc get|rtc set <epoch>|obc reboot|exp reset|pdu reset|pdu bootloader]"
        args = arg.lower().split()
        actions = {("rtc", "get"): (1, 0), ("obc", "reboot"): (2, 1),
                   ("exp", "reset"): (3, 1), ("pdu", "reset"): (4, 1),
                   ("pdu", "bootloader"): (4, 2)}
        epoch = None
        try:
            if tuple(args) in actions:
                payload = struct.pack("<BBHI", *actions[tuple(args)], 0, 0)
            elif len(args) == 3 and args[:2] == ["rtc", "set"]:
                epoch = int(args[2], 0)
                payload = struct.pack("<BBHI", 1, 1, 0, epoch)
            elif len(args) == 1:
                epoch = int(time.time()) if args[0] == "now" else int(args[0], 0)
                payload = struct.pack(protocol.SYS_RTC_TC_FMT, epoch)
            elif not args:
                payload = b""
            else:
                raise ValueError
        except (ValueError, struct.error, OverflowError):
            print(self.do_sys_rtc_cfg.__doc__)
            return
        resp = self.link.txrx(0x01, 0x01, payload, timeout_s=self.timeout)
        if resp is None:
            return
        if len(resp) != struct.calcsize(protocol.SYS_RTC_TM_FMT):
            print(f"[!] unexpected payload length {len(resp)} (expected 4)")
            return
        (reported,) = struct.unpack(protocol.SYS_RTC_TM_FMT, resp)
        dt = datetime.datetime.fromtimestamp(reported, datetime.timezone.utc)
        action = "system epoch" if epoch is None else "applied epoch"
        print(f"    {action} = {reported}  ({dt.isoformat()})")

    def do_pwr_adj_cfg(self, arg):
        "pwr_adj_cfg get | set <mV> -- Read or change PDU VOUT. TYPE=0x01 ADDR=0x02"
        parts = arg.split()
        if parts == ["get"]:
            payload = b""
            selected_count = 0
        elif len(parts) == 2 and parts[0] == "set":
            try:
                millivolts = int(parts[1], 0)
            except ValueError:
                millivolts = -1
            if not 800 <= millivolts <= 20000:
                print("VOUT must be 800..20000 mV")
                return
            payload = struct.pack(protocol.PDU_VOUT_TC_FMT, millivolts)
        else:
            print("usage: pwr_adj_cfg get | pwr_adj_cfg set <800..20000 mV>")
            return
        resp = self.link.txrx(0x01, 0x02, payload, timeout_s=self.timeout)
        if resp is None:
            return
        if len(resp) != struct.calcsize(protocol.PDU_VOUT_TM_FMT):
            print(f"[!] unexpected payload length {len(resp)} (expected 8)")
            return
        setpoint, voltage, current, flags = struct.unpack(protocol.PDU_VOUT_TM_FMT, resp)
        print(f"    TRANS={'on' if flags & 1 else 'off'}  VOUT={'on' if flags & 2 else 'off'}")
        print(f"    setpoint={setpoint if flags & 4 else 'unavailable'} mV  "
              f"measured={voltage if flags & 8 else 'unavailable'} mV  "
              f"current={current if flags & 16 else 'unavailable'} mA")

    def do_pwr_en(self, arg):
        "pwr_en <OBC|EXP|PDU> get | <output> on|off | set <select_mask> <on_mask> [force]"
        parts = arg.split()
        if len(parts) < 2 or parts[0].upper() not in ("OBC", "EXP", "PDU"):
            print("usage: pwr_en <OBC|EXP|PDU> get | <output> on|off | set <select_mask> <on_mask> [force]")
            return
        addr = {"OBC": 3, "EXP": 4, "PDU": 5}[parts.pop(0).upper()]
        limit = {3: 0x00ff, 4: 0x0007, 5: 0x0003}[addr]
        names = {
            3: ("AI_power", "FPGA_power", "USB1_power", "USB2_power",
                "USB3_power", "USB4_power", "MIPI1_power", "MIPI2_power"),
            4: ("EXP12V", "SLN_HD", "MOTOR"),
            5: ("VOUT", "TRANS"),
        }[addr]
        if parts == ["get"]:
            payload = b""
            selected_count = 0
        elif len(parts) in (2, 3) and parts[0].lower() in (name.lower() for name in names):
            bit = [name.lower() for name in names].index(parts[0].lower())
            state = parts[1].lower()
            force = len(parts) == 3 and parts[2].lower() == "force"
            if state not in ("on", "off") or (len(parts) == 3 and not force) or \
                    (force and (addr != 4 or state != "off")):
                print("invalid power state or force option")
                return
            select = 1 << bit
            on = select if state == "on" else 0
            shift = {3: 0, 4: 8, 5: 11}[addr]
            payload = struct.pack("<H", select << shift | bool(on) << 13 | force << 14)
            selected_count = 1
        elif len(parts) in (3, 4) and parts[0] == "set":
            try:
                select, on = int(parts[1], 0), int(parts[2], 0)
            except ValueError:
                select, on = -1, -1
            force = len(parts) == 4 and parts[3] == "force"
            if not 0 < select <= limit or on not in (0, select) or \
                    select & ~limit or (len(parts) == 4 and not force) or \
                    (force and (addr != 4 or on)) or \
                    (addr == 5 and select == 3 and on == 1):
                print("invalid power mask or force option")
                return
            shift = {3: 0, 4: 8, 5: 11}[addr]
            payload = struct.pack("<H", select << shift | bool(on) << 13 | force << 14)
            selected_count = bin(select).count("1")
        else:
            print("usage: pwr_en <board> get | <output_name> on|off [force for EXP off]")
            print("outputs: " + ", ".join(names))
            print("for multiple outputs: set <select_mask> <on_mask> [force for EXP off]")
            return
        timeout = max(self.timeout, 15.0 * (selected_count + 1)) if addr == 4 else self.timeout
        reply = self.link.txrx(1, 3, payload, timeout_s=timeout)
        if reply is None:
            return
        if len(reply) != 2:
            print("[!] expected a two-byte power summary")
            return
        word, = struct.unpack("<H", reply)
        print(f"    global_on_mask=0x{word & 0x1fff:04X} OBC_valid={word >> 13 & 1} "
              f"EXP_valid={word >> 14 & 1} PDU_valid={word >> 15}")

    def do_pwr_stat(self, arg):
        "pwr_stat all|monitor|enable|error -- ICD v1.2 one-byte report selector"
        reports = {"all": 0, "monitor": 1, "enable": 2, "error": 3}
        name = arg.strip().lower()
        if name not in reports:
            print("usage: pwr_stat all|monitor|enable|error")
            return
        reply = self.link.txrx(1, 4, bytes([reports[name]]), timeout_s=max(self.timeout, 15))
        if reply is None:
            return
        if len(reply) < 6 or len(reply) > 200:
            print("[!] invalid pwr_stat length")
            return
        schema, count, errors = struct.unpack_from("<HHH", reply)
        if schema != 0x200 | reports[name] or len(reply) != 22 + 6 * count or errors & ~0x8007:
            print("[!] invalid pwr_stat header")
            return
        print(f"report={name} availability_errors=0x{errors & 7:04X} hardware_faults=unavailable")
        for off in range(6, len(reply)-16, 6):
            desc, mv, ma = struct.unpack_from("<HHh", reply, off)
            board, source, flags = desc >> 4 & 7, desc & 15, desc >> 7 & 31
            state = "unknown" if not flags & 1 else "on" if flags & 2 else "off"
            print(f"  board={board} source={source} state={state} "
                  f"voltage={str(mv)+' mV' if flags & 4 else 'unavailable'} "
                  f"current={str(ma)+' mA' if flags & 8 else 'unavailable'}")

        valid, flags, mode, tps, temp, age, setpoint, reserved = struct.unpack_from("<HHBBhIHH", reply, len(reply)-16)
        names = ["UNKNOWN", "UNPOWERED", "STARTING", "READY", "COMM_ERROR"]
        print(f"  PDU valid=0x{valid:04X} flags=0x{flags:04X} mode={mode} TPS={names[tps] if tps<5 else 'INVALID'} age_ms={age}")
        if valid & 4:
            print(f"  temperature={temp/10:.1f} C")

    def do_tm_get(self, arg):
        "tm_get -- Get payload telemetry. TYPE=0x04 ADDR=0x00"
        payload = self.link.txrx(0x04, 0x00, timeout_s=self.timeout)
        if payload is None:
            return
        expected = struct.calcsize(protocol.TM_GET_FMT)
        if len(payload) != expected:
            print(f"[!] unexpected payload length {len(payload)} (expected {expected})")
            return

        values = struct.unpack(protocol.TM_GET_FMT, payload)
        rows = []
        for (name, dtype, size, offset), val in zip(protocol.TM_GET_LAYOUT, values):
            if name == "sys_time_epoch":
                dt = datetime.datetime.utcfromtimestamp(val)
                result = f"{val}  ({dt.isoformat()}Z)"
            elif (dtype == "I16" and val == -32768) or (dtype == "U16" and val == 65535):
                result = "unavailable"
            else:
                result = str(val)
            rows.append((name, dtype, str(offset), str(size), result))

        print_table(["Field", "Data type", "Address", "Size", "Value"], rows)

    def do_sen_cfg(self, arg):
        "sen_cfg get | set bme <temp_os> <press_os> <hum_os> <filter> | set imu <operation> <value> <value> -- Sensor configuration (01/05)"
        parts = arg.lower().split()
        try:
            if parts == ["get"]:
                payload = b""
            elif parts[:2] == ["set", "bme"] and len(parts) == 6:
                oversampling = ("1x", "2x", "4x", "8x", "16x")
                filters = ("off", "1", "3", "7", "15", "31", "63", "127")
                codes = [oversampling.index(value) + 1 for value in parts[2:5]]
                payload = bytes([1, 0, *codes, filters.index(parts[5]), 0, 0])
            elif parts[:2] == ["set", "imu"] and len(parts) == 5:
                op = ("accel", "gyro", "freefall", "wakeup").index(parts[2])
                if op < 2:
                    rates = ("off", "12.5hz", "26hz", "52hz", "104hz", "208hz", "416hz", "833hz")
                    scales = (("2g", "16g", "4g", "8g"), ("125dps", "250dps", "500dps", "1000dps", "2000dps"))
                    a, b = rates.index(parts[3]), scales[op].index(parts[4])
                else:
                    a, b = (int(value, 0) for value in parts[3:])
                    max_a, max_b = (7, 63) if op == 2 else (63, 3)
                    if not (0 <= a <= max_a and 0 <= b <= max_b):
                        raise ValueError
                payload = bytes([2, op, a, b, 0, 0, 0, 0])
            else:
                raise ValueError
        except ValueError:
            print(self.do_sen_cfg.__doc__)
            return
        reply = self.link.txrx(1, 5, payload, timeout_s=max(self.timeout, 15))
        if reply is None:
            return
        if len(reply) != 8:
            print("[!] invalid sen_cfg length")
            return
        if reply[0] & 0x40:
            print(f"BME oversampling codes (T/P/H)={reply[0]&7}/{reply[0]>>3&7}/{reply[1]&7} filter_code={reply[1]>>3&7}")
        else:
            print("BME unavailable")
        if reply[6] & 0x20:
            print(f"IMU accel={reply[2]&7}/{reply[2]>>3&3} gyro={reply[2]>>5}/{reply[3]&7} "
                  f"freefall={reply[6]&7}/{reply[4]&63} wakeup={reply[5]&63}/{reply[4]>>6}")
        else:
            print("IMU unavailable")

    def do_sen_stat(self, arg):
        "sen_stat all|temperature|bme|imu|flow -- Sensor status (01/06)"
        groups = {
            "temperature": ("OBC_board_cC", "OBC_NTC1_cC", "OBC_NTC2_cC", "OBC_NTC3_cC", "OBC_NTC4_cC",
                            "PDU_board_cC", "EXP_board_cC", "EXP_NTC1_cC", "EXP_NTC2_cC", "EXP_NTC3_cC", "EXP_NTC4_cC"),
            "bme": ("temperature_cC", "pressure_10Pa", "humidity_cPct"),
            "imu": ("temperature_cC", "accel_x_mg", "accel_y_mg", "accel_z_mg", "gyro_x_dps", "gyro_y_dps", "gyro_z_dps"),
            "flow": ("SLF1_flow_uL_min", "SLF1_temperature_cC", "SLF2_flow_uL_min", "SLF2_temperature_cC"),
        }
        name = arg.strip().lower()
        reports = ("all", *groups)
        if name not in reports:
            print(self.do_sen_stat.__doc__)
            return
        reply = self.link.txrx(1, 6, bytes([reports.index(name)]), timeout_s=max(self.timeout, 15))
        if reply is None:
            return
        selected = groups if name == "all" else (name,)
        if len(reply) != sum(2 + 2 * len(groups[group]) for group in selected):
            print("[!] invalid sen_stat length")
            return
        offset = 0
        for group in selected:
            fields = groups[group]
            mask, *values = struct.unpack_from(f"<H{len(fields)}h", reply, offset)
            offset += 2 + 2 * len(fields)
            for bit, (field, value) in enumerate(zip(fields, values)):
                print(f"{group}.{field}={value if mask & (1 << bit) else 'unavailable'}")

    def do_uvc_cfg(self, arg):
        "uvc_cfg get | usb <camera> set <field> <value> ... | mipi <board> <sensor> route <id> | ir <camera> set <model> <address> <format> <hz> <emissivity_milli>"
        parts = arg.split()
        usage = "usage: uvc_cfg get | uvc_cfg <1|2|3|4> set <setting> <value> ..."
        if parts[:1] == ["usb"]:
            parts = parts[1:]
        elif parts[:1] in (["ir"], ["mipi"]):
            try:
                data = bytearray(32)
                if parts[0] == "mipi":
                    _, board, sensor, action, request = parts
                    board, sensor, request = int(board), int(sensor), int(request, 0)
                    if action != "route" or board not in (1,2) or not 0 <= sensor <= 3 or not 0 < request <= 0xffffffff:
                        raise ValueError
                    struct.pack_into("<BBBBI", data, 0, 2, board, sensor, 1, request)
                else:
                    _, cam, action, model, address, fmt, hz, emiss = parts
                    cam, address, hz, emiss = int(cam), int(address,0), int(hz), int(emiss)
                    if action != "set" or cam not in (0,1) or not 8 <= address <= 119 or hz not in (2,4,8,16) or not 100 <= emiss <= 1000:
                        raise ValueError
                    struct.pack_into("<8BH", data, 0, 3, cam, 0, 1, ("mlx90640","mlx90642").index(model)+1,
                                     address, ("int16","float32").index(fmt)+1, hz, emiss)
            except ValueError:
                print("usage: uvc_cfg mipi <board> <sensor> route <id> | uvc_cfg ir <camera> set <model> <address> <format> <hz> <emissivity_milli>")
                return
            reply = self.link.txrx(1, 0x10, bytes(data), timeout_s=self.timeout)
            if reply is not None:
                print("    accepted" if reply == data else "[!] unexpected camera profile")
            return
        if parts == ["get"]:
            parts = ["1", "get"]
        if len(parts) < 2 or parts[0] not in ("1", "2", "3", "4"):
            print(usage)
            return
        camera = int(parts[0])
        if parts[1] == "get" and len(parts) == 2:
            if camera != 1:
                print("ICD v1.2 GET reads the default camera profile")
                return
            payload = b""
        elif parts[1] == "set" and len(parts) >= 4 and len(parts) % 2 == 0:
            data = bytearray(32)
            data[:4] = bytes((1, camera, 0, 1))
            mask = 0
            fields = {"exposure_time": (5, 17, 4), "gain": (6, 21, 2),
                      "focus": (8, 24, 2), "white_balance_temp": (10, 27, 2),
                      "brightness": (11, 29, 2), "led_pwm": (12, 31, 1)}
            try:
                for name, value in zip(parts[2::2], parts[3::2]):
                    if name == "format" and value == "MJPG":
                        data[6] = 1; mask |= 1
                    elif name == "resolution":
                        width, height = map(int, value.lower().split("x"))
                        if not 1 <= width <= 65535 or not 1 <= height <= 65535: raise ValueError
                        struct.pack_into("<HH", data, 8, width, height); mask |= 6
                    elif name == "fps":
                        fps = int(value, 0)
                        if not 1 <= fps <= 65535: raise ValueError
                        struct.pack_into("<HH", data, 12, fps, 1); mask |= 8
                    elif name == "exposure" and value in ("auto", "manual"):
                        data[16] = int(value == "manual"); mask |= 1 << 4
                    elif name == "autofocus" and value in ("on", "off"):
                        data[23] = int(value == "on"); mask |= 1 << 7
                    elif name == "white_balance" and value in ("auto", "manual"):
                        data[26] = int(value == "auto"); mask |= 1 << 9
                    elif name in fields:
                        bit, offset, size = fields[name]
                        number = int(value, 0)
                        limit = 1 << (8 * size)
                        if name == "brightness":
                            if not -32768 <= number <= 32767: raise ValueError
                        elif not 0 <= number < limit: raise ValueError
                        data[offset:offset + size] = number.to_bytes(size, "little", signed=name == "brightness")
                        mask |= 1 << bit
                    else: raise ValueError
                struct.pack_into("<H", data, 4, mask)
            except (ValueError, TypeError):
                print(usage)
                return
            payload = bytes(data)
        else:
            print(usage)
            return
        reply = self.link.txrx(0x01, 0x10, payload, timeout_s=max(self.timeout, 30))
        if reply is None:
            return
        if len(reply) != 32 or reply[:4] != bytes((1,camera,0,1)):
            print("[!] invalid uvc_cfg reply")
            return
        mask = struct.unpack_from("<H", reply, 4)[0]
        print(f"    camera={camera} mask=0x{mask:03x} format={'MJPG' if mask & 1 else 'unset'}")
        if mask & 6:
            print(f"    resolution={struct.unpack_from('<H', reply, 8)[0]}x{struct.unpack_from('<H', reply, 10)[0]}")
        if mask & 8:
            print(f"    fps={struct.unpack_from('<H', reply, 12)[0]}/{struct.unpack_from('<H', reply, 14)[0]}")
        for bit, label, offset, size in ((4, "exposure", 16, 1), (5, "exposure_time", 17, 4),
                                         (6, "gain", 21, 2), (7, "autofocus", 23, 1),
                                         (8, "focus", 24, 2), (9, "white_balance", 26, 1),
                                         (10, "white_balance_temp", 27, 2), (11, "brightness", 29, 2)):
            if mask & (1 << bit):
                value = int.from_bytes(reply[offset:offset + size], "little", signed=bit == 11)
                if bit == 4: value = "manual" if value else "auto"
                if bit == 7: value = "on" if value else "off"
                if bit == 9: value = "auto" if value else "manual"
                print(f"    {label}={value}")

    def do_uvc_ctl(self, arg):
        "uvc_ctl usb <camera> capture <id> | mipi <board> <sensor> capture <id> | ir <camera> capture|init|buffer_on|buffer_off <id>"
        parts = arg.split()
        if parts[:1] == ["usb"]:
            parts = parts[1:]
        if len(parts)==3 and parts[0] in ("1","2","3","4") and parts[1]=="capture":
            kind, device, sensor, op = 1, int(parts[0]), 0, 1
        elif len(parts)==5 and parts[0]=="mipi" and parts[1] in ("1","2") and parts[2] in ("0","1","2","3") and parts[3]=="capture":
            kind, device, sensor, op = 2, int(parts[1]), int(parts[2]), 1
        elif len(parts)==4 and parts[0]=="ir" and parts[1] in ("0","1") and parts[2] in ("capture","init","buffer_on","buffer_off"):
            kind, device, sensor, op = 3, int(parts[1]), 0, ("capture","init","buffer_on","buffer_off").index(parts[2])+1
        else:
            print(self.do_uvc_ctl.__doc__)
            return
        try:
            request_id = int(parts[-1], 0)
            if not 1 <= request_id <= 0xffffffff:
                raise ValueError
        except ValueError:
            print("request_id must be 1..4294967295")
            return
        payload = struct.pack("<BBBBI", kind, device, sensor, op, request_id)
        reply = self.link.txrx(0x01, 0x11, payload, timeout_s=self.timeout)
        if reply is not None:
            if len(reply) != 4:
                print("[!] invalid uptime ACK")
            else:
                print(f"    request accepted; uptime={struct.unpack('<I', reply)[0]} s")

    def do_uvc_stat(self, arg):
        "uvc_stat -- Read USB camera states, the latest MIPI job and both EXP IR states. TYPE=0x01 ADDR=0x12"
        if arg.strip():
            print("usage: uvc_stat")
            return
        reply = self.link.txrx(1, 0x12, b"", timeout_s=self.timeout)
        if reply is None:
            return
        if len(reply) != 6:
            print("[!] invalid UVC status length")
            return
        states, known, ir0, ir1 = struct.unpack("<HHBB",reply)
        labels = ("unknown","queued","capturing","saved","capture_failed","file_missing")
        for i in range(4):
            state = (states >> (4*i)) & 15
            print(f"    usb={i+1} state={labels[state] if state<len(labels) else 'invalid'}")
        ir_labels = ("idle","capturing","captured_on_exp","saved_on_obc","failed","initializing","initialized","unconfirmed")
        for i, state in enumerate((ir0,ir1)):
            buffer = ("on" if state & 0x40 else "off") if state & 0x80 else "unknown"
            print(f"    ir={i} state={ir_labels[state & 7]} buffer={buffer}")
        phase = (known >> 4) & 3
        if phase:
            label = ("idle", "running", "done", "failed")[phase]
            operation = "capture" if known & 64 else "route"
            print(f"    mipi state={label} board={1 + ((known >> 7) & 1)} "
                  f"sensor={(known >> 8) & 3} operation={operation} tag={known >> 10}")
        else:
            print("    mipi state=idle")

    def _lev_config(self, addr, size, arg):
        fields = arg.split()
        try:
            if not fields or fields == ["get"]:
                data = b""
            elif addr == 0x20 and fields == ["read"]:
                data = bytes(1)
            elif len(fields) == 2 and fields[0] == "set":
                data = bytes.fromhex(fields[1])
                if len(data) != size:
                    raise ValueError
            else:
                raise ValueError
        except ValueError:
            print(f"Use get or set followed by {size} hex bytes")
            return
        reply = self.link.txrx(1, addr, data, timeout_s=self.timeout)
        if reply is not None:
            if data == bytes(1) and reply == bytes(size):
                print("NULL")
            else:
                print(reply.hex() if len(reply) == size else "[!] Invalid LEV reply length")

    def do_lev_calib(self, arg):
        "lev_calib get | read | set HEX -- Read or install the 128-channel calibration"
        self._lev_config(0x20, 130, arg)

    def do_lev_cfg(self, arg):
        "lev_cfg get | set HEX -- Read or stage the 32-byte experiment configuration"
        self._lev_config(0x21, 32, arg)

    def do_lev_ctl(self, arg):
        "lev_ctl apply_static|hold_start|play|step_next|step_back ID | stop_off | drive_one CH PHASE MS | ref_set 0|1 | trap_at FLAGS X Y Z | move_to X Y Z [POINTS MS] (0.1 mm from center)"
        fields = arg.split()
        ops = ("apply_static", "hold_start", "play", "step_next", "step_back", "stop_off", "drive_one", "ref_set", "trap_at", "move_to")
        try:
            op = ops.index(fields[0]) + 1
            args = [int(v, 0) for v in fields[1:]]
            channel = value = argument = 0
            if op <= 5:
                argument, = args
            elif op == 7:
                channel, value, argument = args
            elif op == 8:
                value, = args
            elif op >= 9:
                flags = args.pop(0) if op == 9 else 0
                if flags not in range(4):
                    raise ValueError
                if op == 10 and len(args) == 5:
                    points, interval = args[3:]
                    if not 2 <= points <= 500 or not 10 <= interval <= 5000:
                        raise ValueError
                    data = struct.pack("<BB3hHH", op, flags, *args)
                else:
                    data = struct.pack("<BB3h", op, flags, *args)
            elif args:
                raise ValueError
            if op <= 8:
                data = struct.pack("<4BI", op, channel, value, 0, argument)
        except (IndexError, ValueError, struct.error):
            print(self.do_lev_ctl.__doc__)
            return
        reply = self.link.txrx(1, 0x22, data, timeout_s=self.timeout)
        if reply is not None:
            print(f"uptime={int.from_bytes(reply, 'little')} s" if len(reply) == 4 else "[!] Invalid ACK")

    def do_lev_stat(self, arg):
        "lev_stat -- Read the cached FPGA status"
        if arg.strip() not in ("", "get"):
            print(self.do_lev_stat.__doc__)
            return
        reply = self.link.txrx(1, 0x23, timeout_s=self.timeout)
        if reply is None:
            return
        if len(reply) != 16:
            print("[!] Invalid LEV status length")
            return
        state, flags, error, count, frame, age, commits, config = struct.unpack("<4B2H2I", reply)
        names = ("IDLE", "READY", "APPLYING", "ACTIVE", "HOLDING", "PLAYING", "STOPPING", "FAULT")
        print(f"{names[state] if state < len(names) else 'UNKNOWN'} online={flags&1} valid={(flags>>1)&1} "
              f"calibrated={(flags>>2)&1} M1={(flags>>3)&1} error={error} channels={count} "
              f"frame={frame} age_ms={age} commits={commits} config={config}")

    def do_dat_lst(self, arg):
        "dat_lst <mark> -- Get HK/SCI1/SCI2 file counts. TYPE=0x03 ADDR=0x00"
        try:
            mark_filt = int(arg.strip(), 0)
            if not 0 <= mark_filt <= 255:
                raise ValueError
        except ValueError:
            print("usage: dat_lst <mark>  (0-254, or 0xFF for all)")
            return
        tc_payload = struct.pack(protocol.DAT_LST_TC_FMT, mark_filt)
        self.selection = None
        payload = self.link.txrx(0x03, 0x00, tc_payload, timeout_s=self.timeout)
        if payload is None:
            return
        expected = struct.calcsize(protocol.DAT_LST_FMT)
        if len(payload) != expected:
            print(f"[!] unexpected payload length {len(payload)} (expected {expected})")
            return
        counts = struct.unpack(protocol.DAT_LST_FMT, payload)
        for name, val in zip(protocol.DAT_LST_FIELDS, counts):
            print(f"    {name:12s} = {val}")

    def do_dat_sel(self, arg):
        "dat_sel <type 0=housekeeping|1=images|2=logs> <index> <chunk_size> -- Select a file. TYPE=0x03 ADDR=0x01"
        parts = arg.split()
        if len(parts) != 3:
            print("usage: dat_sel <data_type 0|1|2> <index> <chunk_size>")
            return
        try:
            data_type, index, chunk_size = (int(x, 0) for x in parts)
        except ValueError:
            print("[!] arguments must be integers")
            return

        if not (0 <= data_type <= 2 and 0 <= index <= 0xFFFFFFFF and 1 <= chunk_size <= 32768):
            print("[!] type 0..2, index 0..4294967295, chunk_size 1..32768 required")
            return
        payload = struct.pack(protocol.DAT_SEL_TC_FMT, data_type, index, chunk_size)
        resp = self.link.txrx(0x03, 0x01, payload, timeout_s=self.timeout)
        self.selection = None
        if resp is None:
            return

        expected = struct.calcsize(protocol.DAT_SEL_TM_FMT)
        if len(resp) != expected:
            print(f"[!] unexpected payload length {len(resp)} (expected {expected})")
            return

        dtype, didx, csize, name_raw, fsize, fcrc32, nchunks = \
            struct.unpack(protocol.DAT_SEL_TM_FMT, resp)
        name = name_raw.split(b"\x00", 1)[0].decode("ascii", errors="replace")

        self.selection = {
            "data_type": dtype, "index": didx, "chunk_size": csize,
            "name": name, "size": fsize, "crc32": fcrc32, "chunk_count": nchunks,
        }

        print(f"    name        = {name}")
        print(f"    size        = {fsize} bytes")
        print(f"    crc32       = 0x{fcrc32:08X}")
        print(f"    chunk_count = {nchunks}  (chunk_size={csize})")
        print("    -> 'dat_download' to pull the whole file, or 'dat_get <n>' for one chunk")

    def do_dat_get(self, arg):
        "dat_get <chunk_index> -- Download one chunk of the selected file. TYPE=0x03 ADDR=0x02"
        parts = arg.split()
        if len(parts) != 1:
            print("usage: dat_get <chunk_index>")
            return
        try:
            chunk_index = int(parts[0], 0)
        except ValueError:
            print("[!] chunk_index must be an integer")
            return
        if not 0 <= chunk_index <= 0xFFFFFFFF:
            print("[!] chunk index must be 0..4294967295")
            return
        payload = struct.pack(protocol.DAT_GET_TC_FMT, chunk_index)
        resp = self.link.txrx(0x03, 0x02, payload, timeout_s=self.timeout)
        if resp is not None:
            shown = resp[:32].hex(" ")
            more = " ..." if len(resp) > 32 else ""
            print(f"    chunk data ({len(resp)} bytes): {shown}{more}")

    def do_dat_download(self, arg):
        "dat_download -- Download every chunk of the selected file, verify CRC-32, save to CWD"
        if not self.selection:
            print("[!] no file selected -- run dat_sel first")
            return

        sel = self.selection
        print(f"    downloading '{sel['name']}' ({sel['size']} bytes, "
              f"{sel['chunk_count']} chunks of {sel['chunk_size']})...")

        data = bytearray()
        for chunk_index in range(sel["chunk_count"]):
            payload = struct.pack(protocol.DAT_GET_TC_FMT, chunk_index)
            resp = self.link.txrx(0x03, 0x02, payload, timeout_s=self.timeout)
            if resp is None:
                print(f"[!] download aborted -- no reply for chunk {chunk_index}/{sel['chunk_count']}")
                return
            data += resp

        if len(data) != sel["size"]:
            print(f"[!] size mismatch: got {len(data)} bytes, expected {sel['size']}")

        # zlib.crc32() is the standard CRC-32/ISO-HDLC variant
        crc = zlib.crc32(bytes(data)) & 0xFFFFFFFF
        ok = (crc == sel["crc32"])
        print(f"    crc32 (computed) = 0x{crc:08X}  vs  0x{sel['crc32']:08X} (dat_sel)  "
              f"{'OK' if ok else 'MISMATCH'}")

        out_name = sel["name"] or f"dat_{sel['data_type']}_{sel['index']}.bin"
        out_path = os.path.join(os.getcwd(), out_name)
        with open(out_path, "wb") as f:
            f.write(data)
        print(f"    saved -> {out_path}  ({'CRC OK' if ok else 'CRC MISMATCH -- file may be corrupt'})")

    def do_dat_des(self, arg):
        "dat_des -- Release current file selection. TYPE=0x03 ADDR=0x03"
        self.link.txrx(0x03, 0x03, timeout_s=self.timeout)
        self.selection = None

    def do_dat_del(self, arg):
        "dat_del <type 0=housekeeping|1=images|2=logs> <index> -- Delete one file. TYPE=0x03 ADDR=0x04"
        parts = arg.split()
        if len(parts) != 2:
            print("usage: dat_del <data_type 0|1|2> <index>")
            return
        try:
            data_type, index = (int(x, 0) for x in parts)
        except ValueError:
            print("[!] arguments must be integers")
            return

        if not (0 <= data_type <= 2 and 0 <= index <= 0xFFFFFFFF):
            print("[!] type 0..2 and index 0..4294967295 required")
            return
        payload = struct.pack(protocol.DAT_DEL_TC_FMT, data_type, index)
        resp = self.link.txrx(0x03, 0x04, payload, timeout_s=self.timeout)
        self.selection = None
        if resp is None:
            return
        expected = struct.calcsize(protocol.DAT_LST_FMT)
        if len(resp) != expected:
            print(f"[!] unexpected payload length {len(resp)} (expected {expected})")
            return
        counts = struct.unpack(protocol.DAT_LST_FMT, resp)
        for name, val in zip(protocol.DAT_LST_FIELDS, counts):
            print(f"    {name:12s} = {val}")

    def do_dat_mrk(self, arg):
        "dat_mrk <mark 0-254> -- Tag the file selected by dat_sel. TYPE=0x03 ADDR=0x05"
        parts = arg.split()
        if len(parts) != 1:
            print("usage: dat_mrk <mark 0-254>")
            return
        try:
            mark = int(parts[0], 0)
        except ValueError:
            print("[!] mark must be an integer")
            return
        if not 0 <= mark < protocol.DAT_MARK_RESERVED:
            print(f"[!] mark {protocol.DAT_MARK_RESERVED:#04x} is reserved (means 'no filter')")
            return

        payload = struct.pack(protocol.DAT_MARK_TC_FMT, mark)
        resp = self.link.txrx(0x03, 0x05, payload, timeout_s=self.timeout)
        if resp is not None and len(resp) == 4:
            (uptime,) = struct.unpack(protocol.PING_TM_FMT, resp)
            print(f"    marked = {mark}  (uptime = {uptime} s)")

    def do_raw(self, arg):
        "raw <type_hex> <addr_hex> [payload bytes...] -- Send an arbitrary TC frame"
        parts = arg.split()
        if len(parts) < 2:
            print("usage: raw <type_hex> <addr_hex> [byte byte ...]  (e.g. raw 0x01 0x00)")
            return
        try:
            type_ = int(parts[0], 0)
            addr = int(parts[1], 0)
            payload = bytes(int(x, 0) for x in parts[2:])
        except ValueError:
            print("[!] arguments must be integers (hex OK, e.g. 0x01)")
            return
        self.link.txrx(type_, addr, payload, timeout_s=self.timeout)

    def do_verbose(self, arg):
        "verbose [on|off] -- toggle full frame/header/timing debug dump (no argument = show current)"
        arg = arg.strip().lower()
        if arg in ("on", "off"):
            self.link.verbose = (arg == "on")
        print(f"verbose = {'on' if self.link.verbose else 'off'}")

    def do_timeout(self, arg):
        "timeout [ms] -- set response wait timeout (default: 2000ms; no argument = show current)"
        arg = arg.strip()
        if arg:
            try:
                self.timeout = float(arg) / 1000.0
            except ValueError:
                print("[!] timeout must be a number (milliseconds)")
                return
        print(f"timeout = {self.timeout * 1000:.0f} ms")

    def do_quit(self, arg):
        "quit -- exit the REPL"
        return True

    do_exit = do_quit
    do_EOF = do_quit

    def emptyline(self):
        pass  # don't repeat the last command on blank Enter

    # -- categorized help --------------------------------------------------
    CATEGORIES = [
        ("TELEMETRY", ["ping", "tm_get"]),
        ("SYSTEM", ["sys_info", "sys_rtc_cfg", "pwr_adj_cfg", "pwr_en", "pwr_stat", "sen_cfg", "sen_stat", "uvc_cfg", "uvc_ctl", "uvc_stat"]),
        ("DATA TRANSFER", ["dat_lst", "dat_sel", "dat_get", "dat_download", "dat_des", "dat_del", "dat_mrk"]),
        ("LEV", ["lev_calib", "lev_cfg", "lev_ctl", "lev_stat"]),
        ("SESSION", ["raw", "verbose", "timeout", "help", "quit"]),
    ]

    def _short_doc(self, name):
        """Plain description for the compact summary view. Docstring
        convention: "<name> [args] -- <Description>. TYPE=0xNN ADDR=0xNN"
        -- strips the leading usage prefix and the trailing TYPE/ADDR
        clause, leaving just the description. 'help <command>' still shows
        the full docstring, TYPE/ADDR included."""
        doc = (getattr(self, f"do_{name}").__doc__ or "").split("\n")[0]
        if " -- " in doc:
            doc = doc.split(" -- ", 1)[1]
        idx = doc.find(". TYPE=")
        if idx > 0:
            doc = doc[:idx]
        return doc[:1].upper() + doc[1:]

    def do_help(self, arg):
        "help [command] -- list commands by category, or show help for one command"
        if arg:
            super().do_help(arg)
            return

        name_w = max(len(n) for _, names in self.CATEGORIES for n in names)
        for title, names in self.CATEGORIES:
            print(title)
            for name in names:
                print(f"  {name:<{name_w}}  {self._short_doc(name)}")
            print()
        print("'help <command>' for full usage.")


def main():
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8", errors="replace")
        except (AttributeError, ValueError):
            pass

    ap = argparse.ArgumentParser(description="BEE-DAL REPL")
    ap.add_argument("port", help="COM port, e.g. COM5 or /dev/ttyUSB0")
    ap.add_argument("--baud", type=int, default=921600, help="default: 921600")
    ap.add_argument("--verbose", action="store_true",
                     help="dump full TX/RX frames ")
    args = ap.parse_args()

    from .transport import READ_TICK_S
    try:
        ser = serial.Serial(
            args.port, args.baud,
            bytesize=serial.EIGHTBITS,
            parity=serial.PARITY_NONE,
            stopbits=serial.STOPBITS_ONE,
            timeout=READ_TICK_S,
        )
    except serial.SerialException as e:
        print(f"[!] Failed to open {args.port}: {e}")
        sys.exit(1)

    print(f"Opened {args.port} @ {args.baud} 8N1"
          + ("  [verbose]" if args.verbose else ""))

    link = SerialLink(ser, verbose=args.verbose)
    repl = BeeDalRepl(link)
    try:
        repl.cmdloop()
    except KeyboardInterrupt:
        print()
    finally:
        ser.close()


if __name__ == "__main__":
    main()
