#!/bin/sh
set -eu
if [ -z "${LEV_PYTHON:-}" ]; then
    LEV_PYTHON=/usr/bin/python3
    if [ -x /home/root/deploy/.venv/bin/python ]; then
        LEV_PYTHON=/home/root/deploy/.venv/bin/python
    fi
fi
exec "$LEV_PYTHON" /usr/lib/dal-lev/dal_lev.py
