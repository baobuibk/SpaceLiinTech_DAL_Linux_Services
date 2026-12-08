"""Straight-line trajectory: one 128-code frame per point along start -> end.

Frames are computed with the same Scene physics and 32-level quantisation as a single
focus (or vortex, or levitation trap), so every frame is exactly what obc_flow would send
for that point. 'smooth' easing spaces the points with smoothstep so the motion starts and
ends slowly, which matters for a levitated drop.
"""
import math

import numpy as np

from obc_scene import OFF_CODE, PHASE_DIVS, quantize

MAX_STEPS = 500
MAX_FRAMES = 20000


def linear_points(start, end, steps, easing='linear'):
    """steps points from start to end inclusive, shape [steps, 3] (metres)."""
    if not 2 <= steps <= MAX_STEPS:
        raise ValueError(f'steps must be 2..{MAX_STEPS}')
    if easing not in ('linear', 'smooth'):
        raise ValueError("easing must be 'linear' or 'smooth'")
    start, end = np.asarray(start, float), np.asarray(end, float)
    if start.shape != (3,) or end.shape != (3,):
        raise ValueError('start and end must be [x, y, z]')
    t = np.linspace(0.0, 1.0, steps)
    if easing == 'smooth':
        t = t * t * (3 - 2 * t)  # smoothstep: zero speed at both ends
    return start + t[:, None] * (end - start)


def trajectory_codes(scene, start, end, steps, kind='focus', charge=1, rotation=0.0,
                     easing='linear', angle_deg=90.0):
    """Return (points[N,3], codes[N,128]) for a focus, twin or vortex path segment."""
    if kind not in ('focus', 'twin', 'vortex'):
        raise ValueError('trajectory supports focus, twin and vortex patterns (traps: trap_trajectory)')
    points = linear_points(start, end, steps, easing)
    if kind == 'focus':
        phases = [scene.focus_phases(p) for p in points]
    elif kind == 'twin':
        phases = [scene.twin_phases(p, angle_deg) for p in points]
    else:
        phases = [scene.vortex_phases(p, charge, rotation) for p in points]
    return points, scene.drive_codes(np.array([quantize(p) for p in phases]))


def trap_trajectory(scene, start, end, steps, offset_code='auto', easing='linear'):
    """Levitation trap moving along the line.

    Returns (points[N,3], codes[N,128], offsets[N], residuals[N]); the array-B offset is
    chosen per point when offset_code is 'auto' (it shifts the node along the array axis),
    and residual is |p| at the trap point relative to a plain focus (0 = perfect node).
    """
    from obc_trap import trap_codes
    points = linear_points(start, end, steps, easing)
    frames, offsets, residuals = [], [], []
    for point in points:
        codes, offset, residual = trap_codes(scene, point, offset_code)
        frames.append(codes)
        offsets.append(int(offset))
        residuals.append(float(residual))
    return points, np.array(frames), offsets, residuals


def motion_estimate(points, interval_s, freq_hz, easing='linear'):
    """Rough check that a levitated drop can follow the trap (linear, undamped, an estimate).

    freq_hz: small-oscillation frequency of the drop per axis {'x','y','z'} (None = unstable).
    The drop oscillates about the moving trap with amplitude ~ v/omega when frames arrive
    much faster than its natural frequency, and ~ one step when they do not. 'ok' below
    0.3 mm, 'marginal' below 0.8 mm (about the width of the well), otherwise the drop is
    probably lost. Heuristic thresholds, not measured.
    """
    points = np.asarray(points, float)
    deltas = np.diff(points, axis=0)
    steps = np.linalg.norm(deltas, axis=1)
    length = float(steps.sum())
    step = float(steps.max()) if len(steps) else 0.0
    travel_by_axis = np.abs(deltas).sum(axis=0)
    axis_length = float(np.linalg.norm(travel_by_axis))
    direction = travel_by_axis / axis_length if axis_length > 0 else np.zeros(3)
    if any(freq_hz.get(a) is None for a, d in zip('xyz', direction) if abs(d) > 1e-9):
        return {'verdict': 'unstable', 'step_mm': 1000 * step}
    natural = math.sqrt(sum((d * (freq_hz.get(a) or 0.0)) ** 2 for a, d in zip('xyz', direction)))
    frame_rate = 1.0 / interval_s
    speed = step / interval_s
    omega = 2 * math.pi * natural
    ripple = speed / omega if frame_rate >= 3 * natural and omega > 0 else step
    verdict = 'ok' if ripple < 0.0003 else 'marginal' if ripple < 0.0008 else 'lost'
    # A slower move reduces oscillation, but frames still need to arrive several
    # times per natural period. If those bounds conflict, add spatial samples.
    target_ripple = 0.00015
    max_interval = 1 / (3 * natural) if natural else None
    min_interval = step / (omega * target_ripple) if omega else None
    step_goal = min(0.0002, target_ripple * omega * interval_s) if omega else 0.0002
    recommended = math.ceil(length / step_goal * (1.5 if easing == 'smooth' else 1.0)) + 1
    return {'verdict': verdict, 'step_mm': 1000 * step, 'speed_mm_s': 1000 * speed,
            'min_interval_ms': 1000 * min_interval if min_interval else None,
            'max_interval_ms': 1000 * max_interval if max_interval else None,
            'recommended_steps': min(MAX_STEPS, recommended),
            'frame_rate_hz': frame_rate, 'natural_hz': natural,
            'frames_per_period': frame_rate / natural if natural else None,
            'ripple_mm': 1000 * ripple}


def frame_efficiency(scene, points, codes):
    """Coherence efficiency |p| / sum|p_i| at each frame's own target point."""
    props = scene.propagators(points)                      # [128, N]
    physical = codes if scene.correction_steps is None else codes - scene.correction_steps
    drive = np.where(codes >= OFF_CODE, 0.0, np.exp(2j * np.pi * physical / PHASE_DIVS))
    pressure = np.abs(np.einsum('nk,kn->n', drive, props))
    return pressure / np.abs(props).sum(axis=0)


def phase_jumps(codes):
    """Largest per-channel change (in codes, circular) between consecutive frames."""
    delta = (codes[1:] - codes[:-1]) % PHASE_DIVS
    return np.minimum(delta, PHASE_DIVS - delta).max(axis=1)


def playback_sequence(steps, mode='once', cycles=1):
    """Frame indices to play: 'once' = 0..N-1; 'pingpong' = there and back `cycles` times."""
    if mode not in ('once', 'pingpong'):
        raise ValueError("mode must be 'once' or 'pingpong'")
    sequence = list(range(steps))
    if mode == 'pingpong':
        for cycle in range(int(cycles)):
            sequence += range(steps - 2, -1, -1)
            if cycle < cycles - 1:
                sequence += range(1, steps)
    if len(sequence) > MAX_FRAMES:
        raise ValueError(f'Too many frames (max {MAX_FRAMES})')
    return sequence
