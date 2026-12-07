import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from boot_env import encode, install


def original(i):
    data = f"bootargs=console=ttyS0 root=/dev/mmcblk{i}p2 rw rootwait\0bootcmd=stock\0\0".encode()
    data = data.ljust(16380, b"\xff")
    return zlib.crc32(data).to_bytes(4, "little") + data


class Boot(unittest.TestCase):
    def test_install(self):
        for i in ("0", "1"):
            with tempfile.TemporaryDirectory() as tmp:
                p = Path(tmp)
                env = p / "uboot.env"
                env.write_bytes(original(i))
                install(p, i)
                new = env.read_bytes()
                install(p, i)
                self.assertEqual(env.read_bytes(), new)
                self.assertEqual((p / "uboot.dal-original").read_bytes(), original(i))
                self.assertEqual((p / "DALREADY").exists(), i == "0")
                self.assertEqual(int.from_bytes(new[:4], "little"), zlib.crc32(new[4:]))
        with self.assertRaises(ValueError):
            encode(original("0"), "1")
        with self.assertRaises(ValueError):
            encode(bytes(16384), "0")

    def test_boot_paths(self):
        data = encode(original("0"), "0")[4:].split(b"\0\0")[0]
        env = dict(item.decode().split("=", 1) for item in data.split(b"\0"))
        # Execute the actual hush-compatible bootcmd with modeled media and bootm.
        shell = """
fatload() {
    case "$4" in
        DALREADY) test -f ready ;;
        DALTRY) test -f attempt ;;
        sama7g5ek.itb) test -f "fit${2%:1}" ;;
    esac
}
fatwrite() { test -f writable && touch attempt; }
run() { eval "$(printenv "$1")"; }
setenv() { key=$1; shift; export "$key=$*"; }
bootm() { echo "$bootargs"; exit 0; }
"""
        for files, index, attempted in [
            ("ready writable fit0 fit1", 0, True), ("ready writable fit1", 1, True),
            ("ready attempt fit0 fit1", 1, True), ("ready fit0 fit1", 1, False),
            ("fit1", 1, False),
        ]:
            with self.subTest(files=files), tempfile.TemporaryDirectory() as tmp:
                for f in files.split():
                    (Path(tmp) / f).touch()
                cmd = shell + "\n" + env["bootcmd"]
                result = subprocess.check_output(["sh", "-c", cmd], cwd=tmp,
                                                 env={**os.environ, **env}, text=True)
                self.assertIn(f"root=/dev/mmcblk{index}p2", result)
                self.assertEqual((Path(tmp) / "attempt").exists(), attempted)


if __name__ == "__main__":
    unittest.main()
