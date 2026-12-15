"""T-THM / T-FLD / T-RBA: manual thermal, fluidic and motor commands against the scripted EXP (tier A).

The EXP side is `Actuators` (fake_actuators.py), which answers in the firmware's reply formats.
"""
import json
import struct
import time

from fsw_auto.fake_exp import ExpModel
from fsw_auto.fixtures import FswTestCase

THM_CFG, THM_CTL, THM_STAT = 0x13, 0x14, 0x15
FLD_CFG, FLD_CTL, FLD_STAT = 0x16, 0x17, 0x18
RBA_CTL, RBA_STAT = 0x1A, 0x1B


def tc8(a, b, c, d, value=0):
    return bytes((a, b, c, d)) + struct.pack("<I", value & 0xFFFFFFFF)


class ActuatorCase(FswTestCase):
    exp_responder = ExpModel()

    def setUp(self):
        super().setUp()
        m = self.exp_responder
        m.thermal.__init__()
        m.act.reset()
        m.power.update(exp12v=True, sln_hd=True, motor=True)
        self.seen = len(self.fsw.exp.commands)

    @property
    def act(self):
        return self.exp_responder.act

    def sent(self):
        return self.fsw.exp.commands[self.seen:]

    def tx(self, addr, payload=b"", **kw):
        return self.link.txrx(1, addr, payload, **kw)


class Thermal(ActuatorCase):
    def test_single_heater_profile(self):
        cfg = self.link.txrx(2, 3).expect_ack(2, 3, 32)
        self.assertEqual(cfg[1:7], bytes.fromhex("00 00 00 00 e8 03"))
        wire = bytearray(cfg)
        wire[0] = 1
        wire[5:7] = struct.pack("<h", 1250)
        self.assertEqual(self.link.txrx(2, 3, wire).expect_ack(2, 3, 32), wire)
        before = len(self.sent())
        for offset in (2, 3, 4):
            invalid = wire.copy()
            invalid[offset] = 1
            self.link.txrx(2, 3, invalid).expect_err(1)
        for channel in (1, 2, 3):
            for action in range(4):
                self.link.txrx(2, 4, bytes([channel | action << 3])).expect_err(1)
        self.assertEqual(len(self.sent()), before)
        self.assertEqual(self.link.txrx(2, 4, bytes([8])).expect_ack(2, 4, 1)[0], 0xc1)
        self.assertEqual(self.link.txrx(2, 4, bytes([16])).expect_ack(2, 4, 1)[0], 0x40)

    def test_heater_apply_preserves_timing_on_both_links(self):
        old = bytearray(self.link.txrx(2, 3).expect_ack(2, 3, 32))
        old[0] = 1
        old[11:13] = struct.pack("<H", 3456)
        old[14:16] = bytes([7, 12])
        self.assertEqual(self.link.txrx(2, 3, old).expect_ack(2, 3, 32), old)
        request = old.copy()
        request[11:13] = request[14:16] = bytes(2)
        request[5:7] = struct.pack("<h", 1234)
        old[5:7] = request[5:7]
        self.assertEqual(self.link.txrx(2, 3, request).expect_ack(2, 3, 32), old)
        reply = json.loads(self.fsw.console.run("--json", "thp_cfg", "heater", "apply",
                                                "1234", "500", "8000", "0", "1.5", "0.25", "0"))
        self.assertTrue(reply["ok"], reply)
        self.assertEqual(self.sent()[-1], "thp_wire_cfg " + request.hex())
        request[14] = 1
        self.link.txrx(2, 3, request).expect_err(1)
        self.assertEqual(self.link.txrx(2, 3).expect_ack(2, 3, 32)[1:], old[1:])
        self.assertEqual(self.link.txrx(2, 4).expect_ack(2, 4, 1), bytes([0x40]))

    # -- thm_cfg ---------------------------------------------------------------------------
    def test_thm_01_get_returns_the_limit_record(self):
        p = self.tx(THM_CFG).expect_ack(1, THM_CFG, 32)
        self.assertEqual(p[:2], bytes((2, 0x3F)))
        self.assertEqual(self.sent(), ["thm_cfg"])

    def test_thm_02_single_and_full_records(self):
        for args, head, channel, expected in [
            ("heater 4 set max_duty 80 slew 10 max_on_ms 1000","a104500ae8030000",14,"500a6400"),
            ("heater 4 set slew 20","01040214000000",14,"50146400"),
            ("ir 2 set max_duty 80 duty 60 pwm_hz 1000 on_ms 300","a202503ce80300002c01",25,"503ce803002c01"),
            ("ir 2 set duty 45","0202042d000000",25,"502de803002c01")]:
            before=self.tx(THM_CFG).payload
            output=json.loads(self.fsw.console.run("--json","thm_cfg",*args.split()))
            self.assertTrue(output["ok"],output)
            wire=bytes.fromhex(head).ljust(32,bytes(1))
            self.assertEqual(self.sent()[-1],"thm_cfg set "+wire.hex())
            result=self.tx(THM_CFG,wire).expect_ack(1,THM_CFG,32)
            expected=bytes.fromhex(expected)
            self.assertEqual(result,before[:channel]+expected+before[channel+len(expected):])

    def test_thm_03_invalid_sets_never_reach_exp(self):
        for head in ["a101656000000000","a10401010b000000","a202143ce80300000000",
                     "02000164000000","01050364000000","0201020a000000","02010563000000",
                     "02020689130000","0101013200000001"]:
            self.tx(THM_CFG,bytes.fromhex(head).ljust(32,bytes(1))).expect_err(1)
        self.assertEqual(self.sent(),[])

    def test_thm_04_lengths(self):
        for n in (1, 31, 33):
            with self.subTest(n):
                self.tx(THM_CFG, bytes(n)).expect_err(0x00)

    def test_thm_05_exp_refusal_is_a_data_error(self):
        req=bytes.fromhex("02010464000000").ljust(32,bytes(1))
        self.tx(THM_CFG,req).expect_err(1)  # Exceeds the current maximum
        self.assertEqual(len(self.sent()), 1)

    def test_thm_06_a_short_or_masked_reply_is_rejected(self):
        self.exp_responder.extra["thm_cfg"] = "THM_CFG " + (bytes((1, 0x0F)) + bytes(30)).hex()
        self.tx(THM_CFG).expect_err(0x01)
        self.exp_responder.extra["thm_cfg"] = "THM_CFG 0102"
        self.tx(THM_CFG).expect_err(0x01)

    # -- thm_ctl / thm_stat ----------------------------------------------------------------
    def test_ir_feedback_requires_csp_and_never_queries_uart(self):
        for n in (1, 2):
            self.tx(THM_CFG, bytes((3,n,1)) + bytes(29)).expect_err(3)
        self.assertEqual(self.sent(), [])

    def test_ir_temperature_profiles_on_both_links(self):
        for i in range(2):
            n = str(i + 1)
            record = bytearray(32)
            record[:8] = bytes((1, 1, i, i, 16+i, 12, 1, 1))
            struct.pack_into("<hhhHHBBfff", record, 8, 4000, 6000, 32767, 0, 30000, 80, 5, 1, .01, 0)
            cmd = "thp_wire_cfg " + record.hex()
            self.exp_responder.extra[cmd] = "THP_CFG " + record.hex()
            try:
                response = json.loads(self.fsw.console.run("--json", "thm_cfg", "profile", n, "set",
                    str(16+i), "12", "4000", "6000", "30000", "80", "5", "1", ".01"))
                self.assertTrue(response["ok"], response)
                self.assertTrue(any(c.startswith(cmd + " ") for c in self.sent()))
            finally:
                del self.exp_responder.extra[cmd]
            self.exp_responder.thermal.ir[i] = bytes(record[3:])
            record[:3] = bytes((3, i+1, 0))
            self.assertEqual(self.tx(THM_CFG, bytes((3,i+1))+bytes(30)).payload, bytes(record))
            self.tx(THM_CTL, tc8(3,i+1,1,0)).expect_ack(1,THM_CTL,4)
            self.assertEqual(self.tx(THM_STAT).payload[6+i], 0xff)
            response = json.loads(self.fsw.console.run("--json", "thm_ctl", "profile", n, "stop"))
            self.assertTrue(response["ok"],response)
            self.assertEqual(self.tx(THM_STAT).payload[6+i], 0xff)
        self.tx(THM_CTL, tc8(3,3,1,0)).expect_err(1)

    def test_ir_control_rejects_wrong_request_ack(self):
        model = self.fsw.exp.responder
        def stale_ack(command):
            if command.startswith("thp_wire_ctl "):
                return "IR_ACK 0c 00000000 0"
            return model(command)
        self.fsw.exp.responder = stale_ack
        try:
            self.tx(THM_CTL, tc8(3,1,1,0)).expect_err(1)
            self.assertEqual(len(self.sent()), 1)
        finally:
            self.fsw.exp.responder = model

    def test_thm_10_heater_manual_set_and_off(self):
        self.tx(THM_CTL, tc8(1, 3, 1, 40, 5000)).expect_ack(1, THM_CTL, 4)
        self.assertEqual(self.sent(), ["thm_wire_ctl 0 2 1 40 5000"])
        stat = self.tx(THM_STAT).expect_ack(1, THM_STAT, 8)
        self.assertEqual(stat, bytes((0, 0, 0x80 | 40, 0, 0, 0, 255, 255)))
        self.tx(THM_CTL, tc8(1, 3, 0, 0, 0)).expect_ack(1, THM_CTL, 4)
        self.assertEqual(self.tx(THM_STAT).payload, bytes(6) + b"\xff\xff")

    def test_thm_11_ir_manual_and_stop(self):
        self.tx(THM_CTL, tc8(2, 2, 1, 10)).expect_ack(1, THM_CTL, 4)
        self.assertEqual(self.tx(THM_STAT).payload[5], 0x80 | 10)
        self.tx(THM_CTL, tc8(2, 2, 0, 0)).expect_ack(1, THM_CTL, 4)
        self.assertEqual(self.tx(THM_STAT).payload[5], 0)

    def test_thm_ir_config_console_and_rs422(self):
        for channel in (0, 1):
            for field, name, value in ((1,"max_duty",100),(4,"duty",85),(5,"pwm_hz",100000),(6,"on_ms",5000)):
                req=bytearray(32)
                struct.pack_into("<BBBI", req, 0, 2, channel+1, field, value)
                config=bytearray(32)
                config[:2]=bytes((2,63))
                o=18+7*channel
                config[o:o+7]=bytes.fromhex("6455a086018813")
                self.exp_responder.extra["thm_cfg set "+req.hex()]="THM_CFG "+config.hex()
                self.tx(THM_CFG, bytes(req)).expect_ack(1,THM_CFG,32)
                reply=json.loads(self.fsw.console.run("--json","thm_cfg","ir",str(channel+1),"set",name,str(value)))
                self.assertTrue(reply["ok"],reply)
                self.assertIn("duty=85% pwm_hz=100000 on_ms=5000",reply["text"])
            self.exp_responder.extra[f"thm_wire_ctl 1 {channel} 3 0 0"]="THM_CTL 1 0 77"
            self.tx(THM_CTL,tc8(2,channel+1,3,0)).expect_ack(1,THM_CTL,4)
            reply=json.loads(self.fsw.console.run("--json","thm_ctl","ir",str(channel+1),"on"))
            self.assertTrue(reply["ok"],reply)
        self.exp_responder.extra["thm_wire_stat all"]="THM_STAT6 0000000080e4"
        self.assertEqual(self.tx(THM_STAT).payload,bytes.fromhex("0000000080e4ffff"))
        self.exp_responder.extra.pop("thm_wire_stat all")

    def test_thm_12_request_shape_is_validated_before_the_wire(self):
        bad = {"kind 2": tc8(2, 0, 0, 0), "heater 4": tc8(1, 5, 1, 10, 1000), "ir 2": tc8(2, 3, 1, 10),
               "action 3": tc8(1, 1, 3, 0), "duty 101": tc8(1, 1, 1, 101, 1000),
               "off with duty": tc8(1, 1, 0, 5), "off with duration": tc8(1, 1, 0, 0, 5),
               "heater no duty": tc8(1, 1, 1, 0, 1000), "heater no duration": tc8(1, 1, 1, 10, 0),
               "heater 600001 ms": tc8(1, 1, 1, 10, 600001), "ir with duration": tc8(2, 1, 1, 10, 5),
               "ir duty 101": tc8(2, 1, 1, 101), "heater feedback": tc8(1, 1, 2, 0),
               "feedback with duty": tc8(2, 1, 2, 5)}
        for name, payload in bad.items():
            with self.subTest(name):
                self.tx(THM_CTL, payload).expect_err(0x01)
        self.assertEqual(self.sent(), [])
        self.tx(THM_CTL, bytes(7)).expect_err(0x00)

    def test_thm_13_exp_refusals(self):
        self.exp_responder.power["exp12v"] = False
        self.tx(THM_CTL, tc8(1, 1, 1, 10, 1000)).expect_err(0x01)
        self.exp_responder.power["exp12v"] = True
        self.tx(THM_CTL, tc8(1, 1, 1, 90, 1000)).expect_err(0x01)                  # above the 80 % ceiling
        self.tx(THM_CTL, tc8(1, 1, 1, 10, 20000)).expect_err(0x01)                 # longer than max on time
        self.assertEqual(self.tx(THM_STAT).payload, bytes(6) + b"\xff\xff")

    def test_thm_13b_profile_owner_refuses_manual_commands(self):
        self.assertEqual(self.exp_responder.thermal.ctl("08", True), "THP_CTL c1")
        self.tx(THM_CTL, tc8(1, 1, 1, 10, 1000)).expect_err(0x01)
        self.tx(THM_CTL, tc8(1, 1, 0, 0)).expect_err(0x01)
        self.assertEqual(self.act.heater_duty[0], 0)

    def test_thm_14_stat_rejects_inconsistent_replies(self):
        for name, reply in {"duty over 100": "THM_STAT6 65" + "00" * 5,
                            "flag without duty": "THM_STAT6 80" + "00" * 5,
                            "short": "THM_STAT6 0000", "no prefix": "OK",
                            "unavailable": "ERROR THM_STAT UNAVAILABLE"}.items():
            with self.subTest(name):
                self.exp_responder.extra["thm_wire_stat all"] = reply
                self.tx(THM_STAT).expect_err(0x01)
        self.tx(THM_STAT, b"x").expect_err(0x00)

    def test_thm_15_silent_exp_returns_the_uart_error(self):
        self.exp_responder.extra["thm_wire_stat all"] = ""
        self.tx(THM_STAT, timeout=20).expect_err(0x01)


class Fluidic(ActuatorCase):
    def refreshed_status(self):
        # Legacy UART status is published by the periodic poller. Wait for it
        # to finish FLD and move to RBA before reading this test's snapshot.
        commands = self.fsw.exp.commands
        start = len(commands)
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            recent = commands[start:]
            if "fld_wire_stat" in recent and "rba_wire_stat" in recent[recent.index("fld_wire_stat")+1:]:
                return self.tx(FLD_STAT)
            time.sleep(0.05)
        self.fail("EXP status poll did not complete")

    def test_retired_valve_mask_is_rejected(self):
        self.tx(FLD_CTL, tc8(1, 1, 1, 5)).expect_err(1)
        self.assertFalse(any(command.startswith("pc_") for command in self.sent()))

    def test_fld_02_pump_needs_a_configured_type(self):
        self.tx(FLD_CTL, tc8(2, 1, 1, 0)).expect_err(0x01)                          # "Pump type unconfigured"
        self.tx(FLD_CFG, self.cfg(8, 1)).expect_ack(1, FLD_CFG, 32)
        self.assertEqual(self.sent()[-1], "pump_type_set highdriver")
        self.tx(FLD_CTL, tc8(2, 1, 1, 0)).expect_ack(1, FLD_CTL, 4)

    @staticmethod
    def cfg(sub, value=0, a=0, b=0):
        p = bytearray(32)
        if sub == 8:
            p[:3] = bytes((2, 1, 1))
        elif a:
            p[:3] = bytes((8, 1, 1))
        else:
            p[:3] = bytes((2+b, 1, 2))
        struct.pack_into("<I", p, 3, value)
        return bytes(p)

    def test_retired_fluidic_selectors(self):
        for header in ("01 01 01 01 02 03 04", "04 02 01", "a5 02 02 05", "06 01 01", "07 01 01"):
            self.tx(FLD_CFG, bytes.fromhex(header).ljust(32, bytes(1))).expect_err(1)
        self.assertFalse(any(command.startswith("pc_") for command in self.sent()))

    def test_fld_03_pump_values_and_ranges(self):
        self.tx(FLD_CFG, self.cfg(8, 0)).expect_ack(1, FLD_CFG, 32)                 # lowdriver
        ok = {(1, 2, 0, 100): "pump_set_freq 100", (1, 3, 0, 120): "pump_set_volt 120",
              (2, 2, 0, 400): "pump4_set_freq 400", (2, 3, 2, 200): "pump4_set_volt 2 200",
              (2, 1, 0, 0): "pump4_enable", (1, 0, 0, 0): "pump_disable"}
        for (pump, op, ch, value), want in ok.items():
            with self.subTest(want):
                self.tx(FLD_CTL, tc8(pump+1, ch+1, op, 0, value)).expect_ack(1, FLD_CTL, 4)
                self.assertEqual(self.sent()[-1], want)
        bad = {"u11 freq 7": (1, 2, 0, 7), "u11 freq 1993": (1, 2, 0, 1993), "u11 volt 151": (1, 3, 0, 151),
               "u15 freq 49": (2, 2, 0, 49), "u15 freq 801": (2, 2, 0, 801), "u15 volt 251": (2, 3, 0, 251),
               "u15 channel 4": (2, 3, 4, 10), "u11 channel": (1, 3, 1, 10), "op 4": (1, 4, 0, 0),
               "on with value": (1, 1, 0, 5), "unassigned device 05": (4, 1, 0, 0)}
        before = len(self.sent())
        for name, (pump, op, ch, value) in bad.items():
            with self.subTest(name):
                self.tx(FLD_CTL, tc8(pump+1, ch+1, op, 0, value)).expect_err(0x01)
        self.assertEqual(len(self.sent()), before)
        self.tx(FLD_CTL, bytes(7)).expect_err(0x00)

    def test_fld_04_valve_request_shape(self):
        for payload in (tc8(0, 0, 0, 16), tc8(0, 1, 0, 1), tc8(0, 0, 1, 1), tc8(0, 0, 0, 1, 1), tc8(9, 0, 0, 0)):
            with self.subTest(payload.hex()):
                self.tx(FLD_CTL, payload).expect_err(0x01)
        self.assertEqual(self.sent(), [])

    def test_fld_05_stat_layout(self):
        self.tx(FLD_CFG, self.cfg(8, 1)).expect_ack(1, FLD_CFG, 32)
        self.tx(FLD_CTL, tc8(2, 1, 1, 0)).expect_ack(1, FLD_CTL, 4)
        self.tx(FLD_CTL, tc8(2, 1, 2, 0, 250)).expect_ack(1, FLD_CTL, 4)
        self.tx(FLD_CTL, tc8(3, 2, 3, 0, 90)).expect_ack(1, FLD_CTL, 4)
        st = self.refreshed_status().expect_ack(1, FLD_STAT, 16)
        self.assertEqual(st[3], 2)                                                   # high driver
        self.assertEqual(struct.unpack_from("<H", st, 4)[0], 250)
        self.assertTrue(st[2] & 4)                                                   # U11 enabled
        self.assertEqual(st[9:13], bytes((0, 90, 0, 0)))

    def test_fld_06_stat_rejects_malformed_replies(self):
        good = bytearray(16)
        cases = {"reserved bit in byte 0": bytes((0x10,)) + good[1:],
                 "reserved bit in byte 1": bytes((0, 0x10)) + good[2:],
                 "pump type 3": bytes(3) + bytes((3,)) + good[4:],
                 "byte 13 set": bytes(13) + bytes((1, 0, 0)),
                 "byte 15 set": bytes(15) + bytes((1,))}
        for name, raw in cases.items():
            with self.subTest(name):
                self.exp_responder.extra["fld_wire_stat"] = "FLD_STAT " + raw.hex()
                self.refreshed_status().expect_err(0x01)
        self.exp_responder.extra["fld_wire_stat"] = "FLD_STAT " + bytes(17).hex()      # 17 bytes: too long
        self.refreshed_status().expect_err(0x01)
        self.exp_responder.extra["fld_wire_stat"] = "ERROR fld_wire_stat NOT_READY"
        self.refreshed_status().expect_err(0x01)
        for invalid in (bytes([0]), bytes([1]), bytes([2, 1])):
            self.tx(FLD_STAT, invalid).expect_err(0x00)

    def test_fld_07_pump_detect_and_result_tickets(self):
        self.tx(FLD_CFG, self.cfg(8, 0)).expect_ack(1, FLD_CFG, 32)
        out = self.tx(FLD_CFG, self.cfg(9, 0, a=0, b=0)).expect_ack(1, FLD_CFG, 32)    # queue detect
        ticket = struct.unpack_from("<I", out, 4)[0]
        self.assertEqual(out[8], 0)                                                     # queued
        self.assertEqual(self.sent()[-1], "pump_detect")
        res = self.tx(FLD_CFG, self.cfg(9, ticket, a=1, b=0xFF)).expect_ack(1, FLD_CFG, 32)
        self.assertEqual(res[8], 2)                                                     # done
        # D22: the EXP now says "Pump result replaced or unknown"; the OBC still looks for "expired or unknown"
        # (bee_dal_tmtc_service.c), so a stale ticket is a data error instead of status 11.
        self.tx(FLD_CFG, self.cfg(9, 9999, a=1, b=0xFF)).expect_err(0x01)

    def test_fld_08_pump_detect_without_a_type_reports_not_ready(self):
        out = self.tx(FLD_CFG, self.cfg(9)).expect_ack(1, FLD_CFG, 32)
        self.assertEqual(out[8], 9)


class FlowSensors(ActuatorCase):
    def test_fld_flow_sensor_on_both_links(self):
        extra = self.exp_responder.extra
        for i in range(2):
            ch = i + 1
            status = (f"Flow {i}: address=0x0{10+i:X} state=ready desired=ipa mode=ipa configured=1 "
                      "valid=1 product=0x1234ABCD error=0 sequence=32 generation=3 errors=2")
            health = f"SENSOR flow{i} desired=1 applied=1 pending=0 lifecycle=ready status=valid valid=1 valid_mask=0x01 error=none persist=committed"
            sample = (f"Sensor {i}: Flow=-123.125 uL/min, Temp=24.50 C, Flags=0x0021 AirInLine=1 HighFlow=0 Smoothing=1 sequence=32 age_ms=25"
                      f"\r\nFlow {i}: medium_at_sample=AIR_DETECTED")
            replies = {f"flow_status {i}":status, f"flow_get {i}":sample,
                       f"sensor_status flow{i}":health, f"flow_id {i}":f"Flow {i} cached product=0x1234ABCD",
                       "flow_result 23":f"FLOW DONE id=23 sensor={i}",
                       "sensor_result 44":f"SENSOR DONE id=44 name=flow{i} desired=1 applied=1 generation=1 persist=committed"}
            for op in ("init","read_all","mode_set"):
                cmd = f"flow_{op} {i}" + (" ipa" if op=="mode_set" else "")
                replies[cmd] = f"FLOW QUEUED id=23 sensor={i}"
            for op in ("enable","disable"):
                replies[f"sensor_{op} flow{i}"]=f"SENSOR QUEUED id=44 name=flow{i}"
            extra.update(replies)
            self.addCleanup(lambda keys=tuple(replies): [extra.pop(k,None) for k in keys])
            for action in range(4):
                self.tx(FLD_CTL,tc8(4,ch,action,0)).expect_ack(1,FLD_CTL,4)
            for action in (3,4,5,6):
                req=bytes((4,ch,action,int(action==3)))+bytes(28)
                tm=self.tx(0x16,req).expect_ack(1,0x16,32)
                self.assertEqual(tm[:3],req[:3])
                if action==5:
                    self.assertEqual(struct.unpack_from("<ffHIIB",tm,3),(-123.125,24.5,33,32,25,1))
                elif action==6:
                    self.assertEqual(struct.unpack_from("<I",tm,3)[0],0x1234ABCD)
                else:
                    self.assertEqual(tm[3:9],bytes([0x97,2,1,1,1,0]))
            self.assertIn("product=0x1234abcd",self.fsw.console.run("fld_cfg","flow",str(i),"id"))
            self.fsw.console.run("fld_ctl","flow",str(i),"init")
            self.assertIn(f"flow_init {i}",self.sent()[-2:])
        for raw in [tc8(4,0,1,0),tc8(4,1,9,0),tc8(4,1,1,2)]:
            self.tx(FLD_CTL,raw).expect_err(1)
        for raw in [(4,0,4,0), (4,1,3,2), (4,1,5,1), (4,2,7,0)]:
            self.tx(FLD_CFG,bytes(raw)+bytes(28)).expect_err(1)
        self.tx(FLD_CFG,bytes((4,2,5))+bytes(28)+b"\x01").expect_err(1)
        self.tx(FLD_STAT,b"\x04").expect_err(0)
        self.assertEqual(self.tx(FLD_STAT).expect_ack(1,FLD_STAT,16)[13:16],bytes([0x97,0x97,0]))
        extra["flow_result 23"]="FLOW DONE id=23 sensor=0"
        self.tx(FLD_CTL,tc8(4,2,3,0)).expect_err(1)
        extra["flow_get 1"]="Error: Flow cache unavailable, disabled, failed or stale"
        self.tx(0x16,bytes((4,2,5))+bytes(29)).expect_err(1)


class Motors(ActuatorCase):
    def mv(self, op, motor=0, speed=0, value=0):
        return tc8(0xA1 if motor == 2 else 1, 1 if motor == 2 else motor+1, op, speed, value)

    def init(self):
        self.tx(RBA_CTL, self.mv(1, 2)).expect_ack(1, RBA_CTL, 4)

    def test_rba_01_init_move_goto_and_result(self):
        self.init()
        self.assertEqual(self.sent(), ["motor5_init"])
        self.tx(RBA_CTL, self.mv(2, 0, 0, 500)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.sent()[-1], "motor5_move 0 500")
        self.tx(RBA_CTL, self.mv(2, 0, 50, -200)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.sent()[-1], "motor5_move 0 -200 50")
        self.tx(RBA_CTL, self.mv(3, 1, 0, 1234)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.sent()[-1], "motor5_goto 1 1234")
        self.tx(RBA_CTL, self.mv(8, 2, 0, 1)).expect_err(1)

    def test_rba_clear_faults_waits_for_driver(self):
        cmd, poll = "drv8910_fault_clear", "motor5_result 42"
        extra = self.exp_responder.extra
        extra[cmd] = "QUEUED request=42 position=0"
        extra[poll] = "DONE request=42 position=0"
        self.addCleanup(extra.pop, cmd)
        self.addCleanup(extra.pop, poll)
        self.fsw.console.run("rba_ctl", "clear_faults")
        self.assertEqual(self.sent(), [cmd, poll])
        frame = self.mv(8, 2)
        self.tx(RBA_CTL, frame).expect_ack(1, RBA_CTL, 4)
        for reply in ("ERROR FAULT request=42 position=0", "DONE request=41 position=0"):
            extra[poll] = reply
            self.tx(RBA_CTL, frame).expect_err(1)
        count = len(self.sent())
        for invalid in (self.mv(8, 0), self.mv(8, 2, 1), self.mv(8, 2, value=1)):
            self.tx(RBA_CTL, invalid).expect_err(1)
        self.assertEqual(len(self.sent()), count)

    def test_rba_02_run_stop_disable_and_home(self):
        self.init()
        self.tx(RBA_CTL, self.mv(4, 1, 30, 1)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.sent()[-1], "motor5_run 1 cw 30")
        self.assertEqual(self.tx(RBA_STAT).expect_ack(1, RBA_STAT, 16)[5], 2)           # RUNNING
        self.tx(RBA_CTL, self.mv(4, 0, 0, 0xFFFFFFFF)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.sent()[-1], "motor5_run 0 ccw 0")
        self.tx(RBA_CTL, self.mv(9, 1)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.sent()[-1], "motor5_stop 1 hold")
        self.assertEqual(self.tx(RBA_STAT).expect_ack(1, RBA_STAT, 16)[5], 4)
        self.tx(RBA_CTL, self.mv(6, 2)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.sent()[-1], "motor5_stop all")
        self.tx(RBA_CTL, self.mv(5, 0)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.sent()[-1], "motor5_home 0")
        self.tx(RBA_CTL, self.mv(7, 2)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.sent()[-1], "motor5_disable")

    def test_rba_03_motion_before_init_is_refused(self):
        self.tx(RBA_CTL, self.mv(2, 0, 0, 10)).expect_err(0x01)                          # ERROR NOT_READY
        self.init()
        self.tx(RBA_CTL, self.mv(7, 2)).expect_ack(1, RBA_CTL, 4)
        self.tx(RBA_CTL, self.mv(2, 0, 0, 10)).expect_err(0x01)                          # asleep again

    def test_rba_04_exp_error_states_map_to_data_errors(self):
        self.init()
        for state in ("REFUSED", "BUSY", "NOT_HOMED", "LIMIT_REACHED", "FAULT"):
            with self.subTest(state):
                self.act.refuse_motor = state
                self.tx(RBA_CTL, self.mv(2, 0, 0, 10)).expect_err(0x01)

    def test_rba_05_request_shape_is_validated_before_the_wire(self):
        bad = {"reserved object": tc8(3, 1, 1, 0), "invalid group": tc8(0xA1, 2, 6, 0),
               "op 0": self.mv(0), "op 10": self.mv(10), "init motor 0": self.mv(1, 0),
               "init speed": self.mv(1, 2, 5), "move motor 2": self.mv(2, 2, 0, 5),
               "move zero": self.mv(2, 0, 0, 0), "move INT32_MIN": self.mv(2, 0, 0, -2 ** 31),
               "speed 201": self.mv(2, 0, 201, 5), "reserved byte": tc8(2, 0, 0, 1, 5),
               "run value 2": self.mv(4, 0, 10, 2), "home with speed": self.mv(5, 0, 10),
               "home motor 2": self.mv(5, 2), "stop motor 3": self.mv(6, 3),
               "stop value": self.mv(6, 0, 0, 1), "hold all": self.mv(9, 2),
               "hold speed": self.mv(9, 0, 10), "hold value": self.mv(9, 0, 0, 1),
               "disable motor 0": self.mv(7, 0),
               "unassigned group action": self.mv(11, 2), "init with value": self.mv(1, 2, 0, 1)}
        for name, payload in bad.items():
            with self.subTest(name):
                self.tx(RBA_CTL, payload).expect_err(0x01)
        self.assertEqual(self.sent(), [])
        self.tx(RBA_CTL, bytes(7)).expect_err(0x00)

    def test_rba_06_clear_faults_rejects_nonzero_argument(self):
        self.init()
        self.tx(RBA_CTL, self.mv(8, 2, 0, 424242)).expect_err(1)

    def test_rba_10_stat_layout(self):
        self.init()
        self.tx(RBA_CTL, self.mv(2, 1, 0, -300)).expect_ack(1, RBA_CTL, 4)
        self.tx(RBA_CTL, self.mv(5, 0)).expect_ack(1, RBA_CTL, 4)
        st = self.tx(RBA_STAT).expect_ack(1, RBA_STAT, 16)
        self.assertEqual(st[0] & 3, 1)                                                    # initialised, awake
        self.assertEqual(struct.unpack_from("<ii", st, 6), (0, -300))
        self.assertEqual(st[3] & 3, 1)                                                    # motor 0 reference valid
        self.assertEqual(st[4:6], bytes((0, 4)))                                          # homed = stopped, move = HOLDING

    def test_rba_13_finished_move_holds_and_can_move_again(self):
        self.init()
        self.tx(RBA_CTL, self.mv(2, 0, 0, 40)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.tx(RBA_STAT).expect_ack(1, RBA_STAT, 16)[4], 4)             # HOLDING after the move
        self.tx(RBA_CTL, self.mv(2, 0, 0, -10)).expect_ack(1, RBA_CTL, 4)                # no release needed (ddc3ae2)
        self.assertEqual(struct.unpack_from("<i", self.tx(RBA_STAT).expect_ack(1, RBA_STAT, 16), 6)[0], 30)
        self.tx(RBA_CTL, self.mv(6, 0)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.tx(RBA_STAT).expect_ack(1, RBA_STAT, 16)[4], 0)             # stop releases the hold

    def test_rba_14_speed_cap_is_200_although_the_exp_now_takes_1000(self):
        """D21: the OBC rejects 201..255 and rba_stat rejects a speed byte above 200; the EXP allows 1000 and clamps to 255."""
        self.init()
        self.tx(RBA_CTL, self.mv(2, 0, 200, 5)).expect_ack(1, RBA_CTL, 4)
        sent = len(self.sent())
        self.tx(RBA_CTL, self.mv(2, 0, 201, 5)).expect_err(0x01)
        self.assertEqual(len(self.sent()), sent)
        self.act.speed[0] = 1000                                                        # what the firmware can now run
        self.assertEqual(self.act.c_rba_wire_stat([], None).split()[1][28:30], "FF")     # clamped to one byte
        self.tx(RBA_STAT).expect_err(0x01)

    def test_rba_11_stat_rejects_malformed_replies(self):
        ok = bytearray(16)
        cases = {"reserved bits byte 0": bytes((0x40,)) + ok[1:],
                 "active without valid": bytes((0, 1, 0)) + ok[3:],
                 "reserved bits byte 1": bytes((0, 0x10, 0x10)) + ok[3:],
                 "reserved bits byte 3": bytes(3) + bytes((0x10,)) + ok[4:],
                 "state 6": bytes(4) + bytes((6,)) + ok[5:],
                 "speed 201": bytes(14) + bytes((201, 0)),
                 "speed 201 motor 1": bytes(15) + bytes((201,)),
                 "speed 255 (clamped 1000 sps)": bytes(14) + bytes((255, 0))}
        for name, raw in cases.items():
            with self.subTest(name):
                self.exp_responder.extra["rba_wire_stat"] = "RBA_STAT " + raw.hex().upper()
                self.tx(RBA_STAT).expect_err(0x01)
        self.exp_responder.extra["rba_wire_stat"] = "NOT_READY"
        self.tx(RBA_STAT).expect_err(0x01)
        self.tx(RBA_STAT, b"x").expect_err(0x00)
        self.exp_responder.extra.pop("rba_wire_stat")             # the responder outlives the test

    def test_rba_cfg_get_and_selected_set(self):
        def record(*fields):
            return struct.pack("<6H", *fields) + bytes((1,1,1,2))*2 + bytes(12)

        self.assertEqual(self.tx(0x19).expect_ack(1, 0x19, 32), record(100,50,2000,100,50,2000))
        self.tx(RBA_CTL, self.mv(1, 2)).expect_ack(1, RBA_CTL, 4)
        for field, value, expected in [
                (1, 550, (550,50,2000)), (2, 68, (550,68,2000)), (3, 80, (550,68,80))]:
            reply = self.tx(0x19, struct.pack("<BBBH27x", 1, 2, field, value)).expect_ack(1, 0x19, 32)
            self.assertEqual(reply, record(100,50,2000,*expected))
        text = self.fsw.console.run("rba_cfg", "set", "0", "drive_pct", "41")
        self.assertIn("Motor 0 max_speed_sps=100 drive_pct=41 pwm_freq_hz=2000", text)
        self.assertIn("Motor 1 max_speed_sps=550 drive_pct=68 pwm_freq_hz=80", self.fsw.console.run("rba_cfg", "get"))

    def test_rba_burn_wire_config_control_and_status(self):
        replies = {
            "burn_info": "BURN_INFO 5000 0 0 30000 12 230",
            "burn_cfg_set 1 burn_time_ms 30000": "OK persisted",
            "burn_arm 1": "OK armed for 5 s", "burn_fire 1": "OK firing",
            "burn_abort": "OK both outputs off",
            "rba_wire_stat": "RBA_STAT " + bytes([0, 0x10, 0x70, 0xe0] + [0]*12).hex(),
        }
        extra = self.exp_responder.extra
        extra.update(replies)
        self.addCleanup(lambda: [extra.pop(key, None) for key in replies])
        for value in (49, 30001):
            self.tx(0x19, struct.pack("<BBBH27x", 2, 2, 1, value)).expect_err(1)
        self.tx(0x19, struct.pack("<BBBH27x", 2, 1, 1, 30000)).expect_err(1)
        for op in (1, 2):
            self.tx(RBA_CTL, tc8(2, 1, op, 0)).expect_err(1)
        for args in (("rba_cfg", "set", "0", "burn_time_ms", "30000"),
                     ("rba_ctl", "burn_arm", "0"), ("rba_ctl", "burn_fire", "0")):
            self.assertFalse(json.loads(self.fsw.console.run("--json", *args))["ok"])
        self.assertFalse(self.sent())
        cfg = self.tx(0x19, struct.pack("<BBBH27x", 2, 2, 1, 30000)).expect_ack(1, 0x19, 32)
        self.assertEqual(struct.unpack_from("<6H", cfg, 20), (0, 0, 0, 30000, 12, 230))
        self.assertIn("wire1 burn_time_ms=30000", self.fsw.console.run("rba_cfg","set","1","burn_time_ms"))
        self.tx(RBA_CTL, tc8(2, 2, 1, 0)).expect_ack(1, RBA_CTL, 4)
        self.tx(RBA_CTL, tc8(2, 1, 2, 0)).expect_err(1)
        self.tx(RBA_CTL, tc8(2, 2, 2, 0)).expect_ack(1, RBA_CTL, 4)
        self.assertEqual(self.sent()[-2:], ["burn_arm 1", "burn_fire 1"])
        self.assertEqual(self.tx(RBA_STAT).expect_ack(1, RBA_STAT, 16)[1:4], bytes([0,0x70,0xe0]))
        extra["rba_wire_stat"] = "RBA_STAT " + bytes([16, 0xf1, 0x71, 0xa3] + [0]*12).hex()
        self.assertEqual(self.tx(RBA_STAT).expect_ack(1, RBA_STAT, 16)[:4], bytes([16, 1, 1, 3]))
        self.tx(RBA_CTL, tc8(0xa2, 1, 2, 0)).expect_err(1)
        self.fsw.console.run("rba_ctl","burn_abort")
        self.assertEqual(self.sent()[-1], "burn_abort")

    def test_rba_cfg_mode_roundtrip(self):
        self.init()
        self.tx(RBA_CTL, self.mv(10, 1, 80, 250)).expect_err(1)
        self.assertNotIn("motor5_move 1 250 80", self.sent())
        text = self.fsw.console.run("rba_cfg", "set", "1", "mode", "1")
        self.assertIn("mode=OPERATION", text)
        self.assertIn("motor5_mode_set 1 operation", self.sent())
        report = self.tx(0x19).expect_ack(1, 0x19, 32)
        self.tx(RBA_CTL, self.mv(10, 1, 80, 250)).expect_ack(1, RBA_CTL, 4)
        self.assertIn("motor5_move 1 250 80", self.sent())
        self.assertEqual(report[12:20], bytes((1,1,1,2,2,1,1,2)))

    def test_rba_cfg_invalid_and_refused(self):
        for motor, field, value in [(2,1,50), (0,0,1), (0,1,1001), (1,2,0), (0,2,81), (1,3,400)]:
            self.tx(0x19, struct.pack("<BBBH27x", 1, motor+1, field, value)).expect_err(1)
        self.tx(0x19, struct.pack("<BBBH26xB", 1,1,1,100,1)).expect_err(1)
        self.tx(0x19, bytes(31)).expect_err(0)
        self.assertFalse(any(c.startswith("motor5_") for c in self.sent()))
        self.tx(0x19, struct.pack("<BBBH27x", 1,1,3,100)).expect_err(1)
        extra = self.exp_responder.extra
        try:
            extra["motor5_pwm_freq_get 1"] = "motor=0 pwm_freq_hz=2000"
            self.tx(0x19).expect_err(1)
            del extra["motor5_pwm_freq_get 1"]
            extra["motor5_cfg_set 0 drive_pct 41"] = "DONE request=42 position=0"
            self.tx(0x19, struct.pack("<BBBH27x", 1,1,2,41)).expect_err(1)
            extra["motor5_cfg_set 0 drive_pct 41"] = "ACCEPTED request=42 position=0"
            extra["motor5_result 42"] = "DONE request=43 position=0"
            self.tx(0x19, struct.pack("<BBBH27x", 1,1,2,41)).expect_err(1)
        finally:
            for key in ("motor5_pwm_freq_get 1", "motor5_cfg_set 0 drive_pct 41", "motor5_result 42"):
                extra.pop(key, None)
