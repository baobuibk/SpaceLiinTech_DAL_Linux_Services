"""Validate browser calibration files and convert requested phases to drive codes."""
import numpy as np

SCHEMA = 'dal_obc_calibration_v1'
ORDER = 'A_LS1-LS64_B_LS1-LS64'


def validate_profile(profile):
    """Return 128 integer corrections in LS order; reject incomplete profiles."""
    if not isinstance(profile, dict) or profile.get('schema') != SCHEMA or profile.get('order') != ORDER:
        raise ValueError('Expected a DAL-OBC calibration JSON file in A/B LS order')
    steps = profile.get('correction_steps')
    if not isinstance(steps, list) or len(steps) != 128:
        raise ValueError('Calibration must contain 128 correction steps')
    if any(type(step) is not int or not 0 <= step < 32 for step in steps):
        raise ValueError('Calibrate all 128 emitters before applying this profile')
    return np.asarray(steps, dtype=int)


def drive_codes(codes, steps):
    """Add measured corrections; preserve off (32), including for frame arrays."""
    codes = np.asarray(codes, dtype=int)
    if steps is None:
        return codes
    return np.where(codes == 32, 32, (codes + steps) % 32)
