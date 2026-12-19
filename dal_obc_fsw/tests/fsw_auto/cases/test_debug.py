"""ICD v1.2 rejects the former shell and serial handoff on both transports."""
import json
from fsw_auto.fixtures import FswTestCase


class DebugDisabled(FswTestCase):
    def test_shell_frames_are_rejected_without_side_effects(self):
        marker = self.fsw.tmp / "shell-marker"
        for payload in (b"", b"echo hi", f"touch {marker}".encode(), b"\xa5\x00\xff",
                        b"x" * 2048, b"x" * 2049):
            with self.subTest(length=len(payload)):
                self.link.txrx(0xff, 1, payload).expect_err(0)
        for command in (("shell", "echo", "hi"), ("gui_shell", "2", "echo", "hi")):
            self.assertFalse(json.loads(self.fsw.console.run("--json", *command))["ok"])
        self.assertFalse(marker.exists())
        self.link.txrx(0, 0).expect_ack(0, 0, 4)

    def test_handoff_cannot_release_serial_port(self):
        for payload in (b"", b"DEBUG_HANDOFF_NO", b"DEBUG_HANDOFF_OK!", b"DEBUG_HANDOFF_OK"):
            self.link.txrx(0xff, 0, payload).expect_err(0)
        self.link.txrx(0, 0).expect_ack(0, 0, 4)
        self.assertFalse(self.fsw.systemctl_log.exists())

    def test_rejected_shell_does_not_block_next_frame(self):
        self.link.send(0xff, 1, b"sleep 5")
        self.link.send(0, 0)
        self.link.read_tm(2).expect_err(0)
        self.link.read_tm(2).expect_ack(0, 0, 4)
