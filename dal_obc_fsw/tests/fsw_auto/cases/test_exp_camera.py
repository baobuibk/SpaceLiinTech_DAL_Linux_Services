"""Native camera routing and separate checks of the EXP CLI simulator."""
import json
import re
import struct
import unittest

from fsw_auto.fake_exp import ExpModel
from fsw_auto.fixtures import FswTestCase


class ExpCamera(FswTestCase):
    exp_responder = ExpModel()

    def test_native_config_matches_console_for_both_cameras(self):
        for channel in (0, 1):
            address = 51 + channel
            request = bytes([3, channel, 0, 1, 1, address, 2, 2]) + struct.pack("<H", 1000) + bytes(22)
            wire = self.link.txrx(1, 0x10, request).expect_ack(1, 0x10, 32)
            self.assertEqual(wire, request)
            reply = json.loads(self.fsw.console.run("--json", "uvc_cfg", "ir", str(channel),
                                                    "set", "mlx90640", str(address), "float32", "2", "1000"))
            self.assertTrue(reply["ok"], reply)
            self.assertEqual(bytes.fromhex(reply["payload_hex"]), request)
            self.assertEqual(self.exp_responder.cameras[channel]["address"], address)

    def test_retired_gateway_does_not_forward_camera_commands(self):
        for command in ("camera_capture 0", "camera_address_set 1 52", "camera_monitor_period 0 45",
                        "camera_point 0 0 0 2", "ir_temp_start 1"):
            before = len(self.fsw.exp.commands)
            self.link.txrx(2, 0x0c, command.encode()).expect_err(3)
            reply = json.loads(self.fsw.console.run("--json", "exp_run", *command.split()))
            self.assertFalse(reply["ok"])
            self.assertNotIn(command, self.fsw.exp.commands[before:])


class CameraModel(unittest.TestCase):
    """The EXP-only CLI commands remain useful to model firmware state transitions."""

    def setUp(self):
        self.command = ExpModel()

    def test_exp_camera_config_capture_and_fresh_point(self):
        self.assertIn("OK", self.command("camera_config 0 mlx90642 102 float32 8 1000"))
        self.assertIn("ENABLED", self.command("camera_buffer_enable 0"))
        self.assertIn("QUEUED", self.command("camera_init 0"))
        self.assertIn("QUEUED", self.command("camera_point 0 0 0 2"))
        status = self.command("camera_status 0")
        self.assertIn("object=0", status)
        self.assertIn("CAMERA_POINT", status)
        self.assertIn("center_cC=2400", status)
        self.assertIn("max_cC=2412", status)
        self.assertIn("mean_cC=2406", status)
        self.assertIn("QUEUED", self.command("camera_capture 0"))
        self.assertIn("object=1", self.command("camera_status 0"))

    def test_exp_camera_program_address_reports_restart(self):
        self.command("camera_buffer_enable 1")
        self.assertIn("result=QUEUED", self.command("camera_address_set 1 52"))
        self.assertIn("restart_required=1", self.command("camera_status 1"))

    def test_monitor_interval_gateway_and_per_camera_readback(self):
        self.assertIn("period_ms=45000", self.command("camera_monitor_period 0 45"))
        self.assertIn("period_ms=45000", self.command("camera_status 0"))
        self.assertIn("period_ms=10000", self.command("camera_status 1"))
        self.assertIn("ERROR usage", self.command("camera_monitor_period 0 0"))
        self.assertIn("period_ms=45000", self.command("camera_status 0"))

    def test_monitor_minimum_is_forwarded_without_publishing_image(self):
        self.command("camera_config 0 mlx90640 51 float32 2 1000")
        self.command("camera_buffer_enable 0")
        self.command("camera_init 0")
        previous_object=re.search(r"object=(\d+)",self.command("camera_status 0")).group(1)
        self.assertIn("enabled=1", self.command("camera_monitor 0 1"))
        status=self.command("camera_status 0")
        self.assertIn("min_cC=-1300 min_x=0 min_y=23",status)
        self.assertIn("max_cC=4100 mean_cC=1400",status)
        self.assertIn(f"object={previous_object}",status)
        self.command("camera_monitor 0 0")

    def test_minimum_pi_pairs_configure_start_and_stop_independently(self):
        for channel in (0,1):
            self.command(f"camera_config {channel} mlx90640 {51+channel} float32 2 1000")
            self.assertIn("ENABLED", self.command(f"camera_buffer_enable {channel}"))
            self.assertIn("QUEUED", self.command(f"camera_init {channel}"))
            reply=self.command(f"ir_pi_cfg {channel} 10 12 4000 6000 25 1.000 0.010 30 5")
            self.assertIn(f"IR_PI_CONFIG channel={channel} configured=1",reply)
            self.assertIn("STARTING",self.command(f"ir_temp_start {channel}"))
        self.assertIn("STOP_REQUESTED",self.command("ir_temp_stop 0"))
        self.assertIn("IR_PI_SAMPLE channel=0 phase=0",self.command("ir_temp_status 0"))
        self.assertIn("IR_PI_SAMPLE channel=1 phase=2",self.command("ir_temp_status 1"))
        self.assertIn("feedback=MONITOR_POINT x=10 y=12",self.command("ir_temp_status 1"))
        self.assertIn("ERROR",self.command("ir_pi_cfg 0 32 0 4000 6000 25 1.000 0.010 30 5"))
        self.command("ir_temp_stop 1")
