"""EXP thermal camera commands through the ICD 02/0C gateway."""
import struct

from fsw_auto.fake_exp import ExpModel
from fsw_auto.fixtures import FswTestCase


class ExpCamera(FswTestCase):
    exp_responder = ExpModel()

    def command(self, text):
        payload = self.link.txrx(2, 0x0C, text.encode()).expect_ack(2, 0x0C)
        status, size = struct.unpack_from("<BH", payload)
        self.assertEqual(status, 0)
        return payload[3:3 + size].decode(errors="replace")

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
        import re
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
            self.command(f"camera_init {channel}")
            reply=self.command(f"ir_pi_cfg {channel} 10 12 4000 6000 25 1.000 0.010 30 5")
            self.assertIn(f"IR_PI_CONFIG channel={channel} configured=1",reply)
            self.assertIn("STARTING",self.command(f"ir_temp_start {channel}"))
        self.assertIn("STOP_REQUESTED",self.command("ir_temp_stop 0"))
        self.assertIn("IR_PI_SAMPLE channel=0 phase=0",self.command("ir_temp_status 0"))
        self.assertIn("IR_PI_SAMPLE channel=1 phase=2",self.command("ir_temp_status 1"))
        self.assertIn("feedback=MONITOR_POINT x=10 y=12",self.command("ir_temp_status 1"))
        self.assertIn("ERROR",self.command("ir_pi_cfg 0 32 0 4000 6000 25 1.000 0.010 30 5"))
        self.command("ir_temp_stop 1")
