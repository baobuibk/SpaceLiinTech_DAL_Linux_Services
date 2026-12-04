"""EXP CAN polling continues when the wall clock is wrong at startup."""

import subprocess
import time

from fsw_auto.fixtures import Fsw


def wait_until(predicate, timeout, message):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.05)
    raise AssertionError(message)


def main():
    fsw = Fsw()
    calls = fsw.tmp / "calls"
    can_up = fsw.tmp / "can_up"
    client = fsw.tmp / "fake-lite-client"
    client.write_text(
        "#!/usr/bin/env python3\n"
        "import os, sys\n"
        f"CALLS={str(calls)!r}\n"
        f"CAN_UP={str(can_up)!r}\n"
        "verb=next(arg for arg in sys.argv if arg in ('ping','getall'))\n"
        "with open(CALLS,'a') as out:out.write(verb+'\\n')\n"
        "if not os.path.exists(CAN_UP):sys.exit(1)\n"
        "if verb=='ping':print('reply in 1 ms')\n"
    )
    client.chmod(0o755)

    # Only the daemon sees a wall clock one day ahead. With the old
    # CLOCK_REALTIME deadline, its first failed CAN poll was followed by a
    # pthread_cond_timedwait scheduled one day into the real future.
    source = fsw.tmp / "clock_ahead.c"
    library = fsw.tmp / "clock_ahead.so"
    source.write_text(
        "#define _GNU_SOURCE\n"
        "#include <time.h>\n"
        "#include <sys/syscall.h>\n"
        "#include <unistd.h>\n"
        "int clock_gettime(clockid_t clock, struct timespec *ts) {\n"
        "  int rc = syscall(SYS_clock_gettime, clock, ts);\n"
        "  if (!rc && clock == CLOCK_REALTIME) ts->tv_sec += 86400;\n"
        "  return rc;\n"
        "}\n"
    )
    subprocess.run(["cc", "-shared", "-fPIC", "-o", str(library), str(source)],
                   check=True)
    fsw.extra_env = {
        "DAL_EXP_CSP_ENABLE": "1",
        "DAL_EXP_CSP_CLIENT": str(client),
        "DAL_EXP_CSP_RS485_ENABLE": "0",
        "LD_PRELOAD": str(library),
    }
    try:
        fsw.start()
        wait_until(lambda: calls.exists() and calls.read_text().count("ping\n") >= 1,
                   5, "initial CAN poll was not attempted")
        can_up.touch()
        wait_until(lambda: calls.read_text().count("ping\n") >= 2,
                   5, "CAN polling stopped after the first failed attempt")
        print("CAN polling survives a bad wall clock: OK")
    finally:
        fsw.stop()


if __name__ == "__main__":
    main()
