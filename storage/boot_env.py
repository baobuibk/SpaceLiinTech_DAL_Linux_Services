"""Install DAL boot selection in a mounted, native rootfs's FAT boot partition."""
import os
from pathlib import Path
import sys
import zlib


def encode(original, index):
    payload = original[4:]
    if (len(original) != 16384 or int.from_bytes(original[:4], "little") !=
            zlib.crc32(payload) or b"\0\0" not in payload):
        raise ValueError("unexpected uboot.env size, format or CRC")
    env = dict(item.split("=", 1) for item in
               payload.split(b"\0\0", 1)[0].decode("ascii").split("\0"))
    native = "/dev/mmcblk" + index + "p2"
    args = env["bootargs"].split()
    if "root=" + native not in args:
        raise ValueError("bootargs and installed rootfs disagree")
    for i in ("0", "1"):
        args_i = ["root=/dev/mmcblk" + i + "p2" if a == "root=" + native else a
                  for a in args if a != "rootwait" and not a.startswith("panic=")]
        env["dal_args" + i] = " ".join(args_i + ["rootwait=10", "panic=10"])
        env["dal_boot" + i] = (
            f"setenv bootargs ${{dal_args{i}}}; "
            f"if fatload mmc {i}:1 0x63000000 sama7g5ek.itb; "
            "then bootm 0x63000000#kernel_dtb; fi")
    # A byte on FAT records an unconfirmed attempt across a reset. Using
    # a file avoids depending on a particular compiled saveenv backend.
    env["bootcmd"] = (
        "if fatload mmc 0:1 0x63000000 DALREADY 1; then "
        "if fatload mmc 0:1 0x63000000 DALTRY 1; then echo eMMC boot unconfirmed; "
        "else if fatwrite mmc 0:1 0x63000000 DALTRY 1; then run dal_boot0; fi; fi; fi; "
        "run dal_boot1")
    data = b"\0".join(f"{k}={v}".encode("ascii") for k, v in env.items()) + b"\0\0"
    if len(data) > len(payload):
        raise ValueError("environment exceeds reserved size")
    data = data.ljust(len(payload), b"\xff")
    return zlib.crc32(data).to_bytes(4, "little") + data


def publish(path, data):
    temporary = path.with_suffix(".new")
    with temporary.open("wb") as out:
        out.write(data)
        out.flush()
        os.fsync(out.fileno())
    os.replace(temporary, path)
    os.sync()


def install(directory, index):
    path = directory / "uboot.env"
    original = path.read_bytes()
    updated = encode(original, index)
    if original != updated:
        backup = directory / "uboot.dal-original"
        if not backup.exists():
            publish(backup, original)
        publish(path, updated)
    if index == "0" and not (directory / "DALREADY").exists():
        publish(directory / "DALREADY", b"1")


if __name__ == "__main__":
    install(Path(sys.argv[1]), sys.argv[2])
