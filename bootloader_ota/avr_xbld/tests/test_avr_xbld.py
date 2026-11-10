import importlib.machinery
import importlib.util
import contextlib
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock


PROJECT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(PROJECT))
import boot_host

loader = importlib.machinery.SourceFileLoader("avr_xbld", str(PROJECT / "avr_xbld"))
spec = importlib.util.spec_from_loader(loader.name, loader)
client = importlib.util.module_from_spec(spec)
loader.exec_module(client)


class FakeLink:
    def __init__(self):
        self.writes = []

    def write(self, address, data):
        self.writes.append((address, data))


class FakePort:
    def __init__(self):
        self.request = b""
        self.writes = []

    def reset_input_buffer(self):
        pass

    def write(self, data):
        self.request = data
        self.writes.append(data)

    def flush(self):
        pass

    def read(self, _size):
        data, self.request = self.request, b""
        return data


class AvrClientTests(unittest.TestCase):
    def test_flash_entry_failure_does_not_erase_or_write(self):
        options = mock.Mock(entry="text")
        output = io.StringIO()
        with mock.patch.object(client, "resolve_image", return_value=(Path("firmware.hex"), b"image", bytes(256))), \
             mock.patch.object(client, "open_port"), \
             mock.patch.object(client, "enter_bootloader", side_effect=RuntimeError("bhold: bootloader status 2, {}")), \
             mock.patch.object(client, "write_image") as write_image, \
             mock.patch.object(client, "save_state") as save_state, \
             contextlib.redirect_stdout(output):
            with self.assertRaisesRegex(RuntimeError, "Firmware flash NOT started.*bhold.*No erase or write"):
                client.execute("flash", ["1"], options, [])
        write_image.assert_not_called()
        save_state.assert_not_called()
        self.assertNotIn("Erasing:", output.getvalue())
        self.assertNotIn("Firmware flashed successfully", output.getvalue())

    def test_flash_distinguishes_verification_from_application_start(self):
        for failure in (None, "verify", "jump", "jump_timeout"):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as directory:
                image_path = Path(directory) / "firmware.hex"
                options = mock.Mock(entry="text")
                link = mock.Mock()
                output = io.StringIO()

                def command(identifier, text):
                    if failure == "verify" and identifier == 0x42:
                        raise RuntimeError("bverify 0: bootloader status 1, {'ok': 0}")
                    if failure == "jump" and identifier == 0x43:
                        raise RuntimeError("bjump 0: bootloader status 2, {}")
                    if failure == "jump_timeout" and identifier == 0x43:
                        raise TimeoutError("Timed out waiting for bootloader response")
                    return {"ok": 1}

                link.command.side_effect = command
                with mock.patch.object(client, "resolve_image", return_value=(image_path, b"image", bytes(256))), \
                     mock.patch.object(client, "open_port"), \
                     mock.patch.object(client, "enter_bootloader", return_value=link), \
                     mock.patch.object(client, "write_image"), \
                     mock.patch.object(client, "save_state") as save_state, \
                     contextlib.redirect_stdout(output):
                    if failure == "verify":
                        with self.assertRaises(RuntimeError):
                            client.execute("flash", ["1"], options, [])
                    else:
                        client.execute("flash", ["1"], options, [])

                text = output.getvalue()
                if failure == "verify":
                    self.assertNotIn("Firmware flashed successfully", text)
                    self.assertNotIn(mock.call(0x43, "bjump 0"), link.command.call_args_list)
                    save_state.assert_called_with(image_path, "verifying")
                elif failure in ("jump", "jump_timeout"):
                    self.assertIn("[OK] Firmware flashed successfully", text)
                    self.assertIn("[WARN] Firmware flash succeeded, but application start was not confirmed", text)
                    self.assertNotIn("[FAIL]", text)
                    self.assertNotIn("[OK] Application started", text)
                    save_state.assert_called_with(image_path, "verified")
                else:
                    self.assertIn("[OK] Firmware flashed successfully", text)
                    self.assertIn("[OK] Application started", text)
                    self.assertNotIn("[WARN]", text)
                    save_state.assert_called_with(image_path, "ok")

    def test_modbus_reset_uses_holding_40060_key(self):
        frame = client.modbus_reset_frame(1)
        self.assertEqual(frame, bytes.fromhex("01 06 00 3B B0 07 CC 05"))

    def test_text_bootloader_command_precedes_binary_hold(self):
        port = FakePort()
        link = mock.Mock()
        with mock.patch.object(client, "boot_link", return_value=link), \
             mock.patch.object(client, "geometry", return_value={"hw_id": 5}), \
             mock.patch.object(client.time, "sleep"):
            self.assertIs(client.request_bootloader(port), link)
        self.assertEqual(port.writes, [b"bootloader confirm\r"])
        link.command.assert_called_once_with(0x48, "bhold")

    def test_text_entry_reboots_confirmed_legacy_app_before_bootloader_hold(self):
        port = FakePort()
        link = mock.Mock()
        link.command.side_effect = [
            boot_host.CommandError("bhold", 2, {}),
            {"mode": "app"}, {}, {"ok": 1},
        ]
        with mock.patch.object(client, "boot_link", return_value=link), \
             mock.patch.object(client, "geometry") as geometry, \
             mock.patch.object(client.time, "sleep"):
            self.assertIs(client.request_bootloader(port), link)
        self.assertEqual(port.writes, [b"bootloader confirm\r"])
        self.assertEqual(link.command.call_args_list, [
            mock.call(0x48, "bhold"), mock.call(0x02, "ping 0"),
            mock.call(0x04, "reboot 0"), mock.call(0x48, "bhold"),
        ])
        geometry.assert_called_once_with(link)

    def test_text_entry_does_not_reboot_unconfirmed_legacy_app(self):
        for probe in ({"mode": "boot"}, {}, TimeoutError("No legacy app reply")):
            with self.subTest(probe=probe):
                link = mock.Mock()
                error = boot_host.CommandError("bhold", 2, {})
                link.command.side_effect = [error, probe]
                with mock.patch.object(client, "boot_link", return_value=link), \
                     mock.patch.object(client.time, "sleep"), \
                     self.assertRaises(boot_host.CommandError) as raised:
                    client.request_bootloader(FakePort())
                self.assertIs(raised.exception, error)
                self.assertNotIn(mock.call(0x04, "reboot 0"), link.command.call_args_list)

    def test_text_entry_preserves_other_bootloader_errors(self):
        link = mock.Mock()
        link.command.side_effect = boot_host.CommandError("bhold", 1, {"ok": 0})
        with mock.patch.object(client, "boot_link", return_value=link), \
             mock.patch.object(client.time, "sleep"), \
             self.assertRaises(boot_host.CommandError):
            client.request_bootloader(FakePort())
        link.command.assert_called_once_with(0x48, "bhold")

    def test_modbus_fallback_waits_for_ack_before_binary_hold(self):
        port = FakePort()
        link = mock.Mock()
        with mock.patch.object(client, "boot_link", return_value=link), \
             mock.patch.object(client, "geometry", return_value={"hw_id": 5}), \
             mock.patch.object(client.time, "sleep"):
            self.assertIs(client.request_bootloader_modbus(port, 1), link)
        self.assertEqual(port.writes, [bytes.fromhex("01 06 00 3B B0 07 CC 05")])
        link.command.assert_called_once_with(0x48, "bhold")

    def test_packaged_image_is_accepted_and_raw_image_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            raw = Path(directory) / "raw.hex"
            packaged = Path(directory) / "packaged.hex"
            boot_host.write_hex(raw, {0: 0x0C, 1: 0x94, 2: 0x00, 3: 0x00})
            boot_host.package(raw, packaged)
            image, header = client.checked_image(packaged)
            self.assertEqual(image, bytes.fromhex("0C 94 00 00"))
            self.assertEqual(len(header), 256)
            resolved, _, _ = client.resolve_image("packaged.hex", [], Path(directory))
            self.assertEqual(resolved, packaged)
            with self.assertRaises(ValueError):
                client.checked_image(raw)

    def test_default_firmware_directory_is_pdu(self):
        self.assertEqual(client.DEFAULT_FIRMWARE_DIR, Path("/home/bee/firmware/PDU"))

    def test_writes_never_cross_avr_flash_page(self):
        link = FakeLink()
        image = bytes(range(256)) + bytes(range(44))
        header = bytes(256)
        client.write_image(link, image, header)
        self.assertEqual(link.writes[0][0], 0)
        self.assertEqual(len(link.writes[0][1]), 251)
        self.assertEqual(link.writes[1][0], 251)
        self.assertEqual(len(link.writes[1][1]), 5)
        self.assertEqual(link.writes[-1][0] + len(link.writes[-1][1]), 0x1E000)
        for address, data in link.writes:
            self.assertLessEqual(len(data), 251)
            self.assertLessEqual((address & 255) + len(data), 256)


if __name__ == "__main__":
    unittest.main()
