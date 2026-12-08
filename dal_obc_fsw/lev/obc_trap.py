"""Single acoustic-levitation trap between the two opposed arrays, with a Gor'kov check.

Pattern: both arrays focus on the trap point P (each emitter gets its focus code); array B
is then shifted by a common code offset so that the two waves arrive in anti-phase at P.
Between opposed arrays that makes a standing wave with a pressure node at P, where a small
liquid drop is pushed. 'auto' picks the offset (0..31) that minimises |p(P)|.

The trap is judged with the Gor'kov potential of a small sphere in a standing field,
    U = V * kappa0/4 * ( f1 |p|^2 - 1.5 f2 |grad p|^2 / k^2 ) + m g h
with f1 = 1 (liquid drop in air: compressibility ratio ~ 1e-4), f2 = 2(rho_p - rho0) /
(2 rho_p + rho0). Assumptions: sphere much smaller than the wavelength (< ~0.8 mm
radius at 40 kHz), no drop deformation, no acoustic streaming, no coupling to the arrays,
the model's piston emitters, and an emitter pressure the user supplies (it is NOT known
from the repository). Pressures are amplitudes in Pa.
"""
import math

import numpy as np

from obc_scene import PHASE_DIVS, quantize

N_PER_ARRAY = 64
AIR_DENSITY = 1.204        # kg/m^3
GRAVITY = 9.80665          # m/s^2
REF_DISTANCE = 0.1         # m, distance at which emitter_pressure is specified
FREQUENCY = 40000.0        # Hz


def emitter_pressure_from_datasheet(supply_volts, spl_db=115.0, test_vrms=10.0,
                                    test_distance=0.3, at=REF_DISTANCE):
    """Pressure amplitude [Pa] of ONE emitter at `at` metres from its datasheet SPL.

    SPL (dB re 20 uPa, rms) is specified for a sine of `test_vrms` at `test_distance`.
    The array drives each transducer with a 0..supply_volts 50 % square wave (MIC4127 from
    the +Vadj rail), whose 40 kHz component has peak 2*Vs/pi, i.e. rms 0.450*Vs. The
    transducer is taken as linear (SPL proportional to drive) and 1/d spreading is applied
    from the test distance to `at` (both are far field for a 10 mm transducer).
    """
    p_rms = 20e-6 * 10 ** (spl_db / 20)
    drive_rms = 2 * supply_volts / (math.pi * math.sqrt(2))
    return math.sqrt(2) * p_rms * (drive_rms / test_vrms) * (test_distance / at)


# default emitter pressure: datasheet minimum SPL (115 dB at 10 Vrms / 30 cm) driven from Vadj = 12 V
DEFAULTS = {'offset_code': 'auto', 'gravity': (0.0, -1.0, 0.0), 'radius': 0.0005,
            'density': 1000.0, 'particle_speed': 1500.0, 'medium_density': AIR_DENSITY,
            'emitter_pressure': emitter_pressure_from_datasheet(12.0)}


def trap_codes(scene, point, offset_code='auto'):
    """Return (codes[128], offset used, |p(P)| / |p_focus(P)| residual ratio)."""
    codes = quantize(scene.focus_phases(point))
    focus_pressure = abs(scene.field(scene.drive_codes(codes), [point])[0])
    best = None
    if offset_code == 'auto':
        offsets = range(PHASE_DIVS)
    else:
        if not isinstance(offset_code, int) or not 0 <= offset_code < PHASE_DIVS:
            raise ValueError('offset_code must be "auto" or an integer 0..31')
        offsets = [offset_code]
    for offset in offsets:
        trial = codes.copy()
        trial[N_PER_ARRAY:] = (trial[N_PER_ARRAY:] + offset) % PHASE_DIVS
        residual = abs(scene.field(scene.drive_codes(trial), [point])[0])
        if best is None or residual < best[0]:
            best = (residual, offset, trial)
    residual, offset, trial = best
    return scene.drive_codes(trial), offset, float(residual / focus_pressure) if focus_pressure else 1.0


def pressure_grid(scene, codes, center, half_span, step, emitter_pressure):
    """Complex pressure [Pa] on a cubic grid around `center`; returns (p, axes)."""
    n = int(round(half_span / step))
    axis = np.arange(-n, n + 1) * step
    axes = [center[i] + axis for i in range(3)]
    gx, gy, gz = np.meshgrid(*axes, indexing='ij')
    points = np.stack([gx, gy, gz], axis=-1).reshape(-1, 3)
    scale = emitter_pressure * REF_DISTANCE  # model propagator is directivity / d
    p = np.empty(len(points), dtype=complex)
    for start in range(0, len(points), 8000):
        p[start:start + 8000] = scale * scene.field(codes, points[start:start + 8000])
    return p.reshape(gx.shape), axes


def gorkov_potential(p, step, wavelength, radius, density,
                     particle_speed=1500.0, medium_density=AIR_DENSITY):
    """Gor'kov potential [J] of a small drop on the grid of complex amplitudes p [Pa]."""
    k = 2 * math.pi / wavelength
    sound_speed = FREQUENCY * wavelength
    kappa0 = 1.0 / (medium_density * sound_speed ** 2)
    f1 = 1.0 - medium_density * sound_speed ** 2 / (density * particle_speed ** 2)
    f2 = 2 * (density - medium_density) / (2 * density + medium_density)
    grad2 = sum(np.abs(g) ** 2 for g in np.gradient(p, step))
    volume = 4.0 / 3.0 * math.pi * radius ** 3
    return volume * kappa0 / 4 * (f1 * np.abs(p) ** 2 - 1.5 * f2 * grad2 / k ** 2)


def descend(grid, start):
    """Steepest descent over the 26-neighbourhood to a local minimum of a 3-D grid."""
    index = tuple(start)
    for _ in range(grid.size):
        lo = [max(i - 1, 0) for i in index]
        hi = [min(i + 2, n) for i, n in zip(index, grid.shape)]
        block = grid[lo[0]:hi[0], lo[1]:hi[1], lo[2]:hi[2]]
        local = np.unravel_index(np.argmin(block), block.shape)
        best = tuple(lo[i] + local[i] for i in range(3))
        if grid[best] >= grid[index]:
            return index
        index = best
    return index


def escape_barrier(grid, index):
    """Lowest pass the drop must climb to leave its well: the smallest maximum along any
    6-connected path from `index` to the grid boundary or to a lower point elsewhere."""
    import heapq
    floor = grid[index]
    seen = np.zeros(grid.shape, bool)
    heap = [(floor, index)]
    seen[index] = True
    while heap:
        level, node = heapq.heappop(heap)
        on_edge = any(node[i] in (0, grid.shape[i] - 1) for i in range(3))
        if on_edge or (grid[node] < floor - 1e-18 * abs(floor) - 1e-30):
            return float(level - floor)
        for axis in range(3):
            for step in (-1, 1):
                nxt = list(node)
                nxt[axis] += step
                if 0 <= nxt[axis] < grid.shape[axis] and not seen[tuple(nxt)]:
                    seen[tuple(nxt)] = True
                    heapq.heappush(heap, (max(level, grid[tuple(nxt)]), tuple(nxt)))
    return 0.0


def analyse(scene, codes, point, params, half_span=0.006, step=0.0004):
    """Trap quality around `point`: equilibrium, depth, lift capacity, slices for display."""
    gravity = np.asarray(params['gravity'], float)
    gravity = gravity / np.linalg.norm(gravity)           # direction gravity pulls
    radius, density = params['radius'], params['density']
    volume = 4.0 / 3.0 * math.pi * radius ** 3
    weight = density * volume * GRAVITY
    p, axes = pressure_grid(scene, codes, point, half_span, step, params['emitter_pressure'])
    u_acoustic = gorkov_potential(p, step, scene.wavelength, radius, density,
                                  params['particle_speed'], params['medium_density'])
    mesh = np.stack(np.meshgrid(*axes, indexing='ij'), axis=-1)
    height = -(mesh - np.asarray(point)) @ gravity        # metres opposite to gravity
    u_total = u_acoustic + weight * height
    force = [-g for g in np.gradient(u_acoustic, step)]   # acoustic force components [N]
    force_magnitude = np.sqrt(sum(component ** 2 for component in force))
    lift = force[0] * -gravity[0] + force[1] * -gravity[1] + force[2] * -gravity[2]

    # Equilibrium = the local minimum reached by descending from P (the nearest well; a
    # global minimum would just be the next well down under gravity).
    start = tuple(n // 2 for n in u_total.shape)
    index = descend(u_total, start)
    equilibrium = np.array([axes[i][index[i]] for i in range(3)])
    depth = escape_barrier(u_total, index)
    dist = np.linalg.norm(mesh - np.asarray(point), axis=-1)
    inside = dist <= 0.35 * scene.wavelength
    lift_max = float(lift[inside].max())
    interior = all(0 < index[i] < u_total.shape[i] - 1 for i in range(3))
    centre = start
    mass = density * volume
    frequencies = {}  # small-oscillation frequency of the drop in each axis [Hz], None = unstable
    for axis, name in enumerate('xyz'):
        if not 0 < index[axis] < u_total.shape[axis] - 1:
            frequencies[name] = None
            continue
        before, after = list(index), list(index)
        before[axis] -= 1
        after[axis] += 1
        stiffness = (u_total[tuple(after)] - 2 * u_total[index] + u_total[tuple(before)]) / step ** 2
        frequencies[name] = float(math.sqrt(stiffness / mass) / (2 * math.pi)) if stiffness > 0 else None

    # display slices: rows = vertical axis of the picture
    slices = {'xz': {'p': np.abs(p[:, centre[1], :]).T[::-1],
                     'u': u_total[:, centre[1], :].T[::-1],
                     'f': force_magnitude[:, centre[1], :].T[::-1]},
              'xy': {'p': np.abs(p[:, :, centre[2]]).T[::-1],
                     'u': u_total[:, :, centre[2]].T[::-1],
                     'f': force_magnitude[:, :, centre[2]].T[::-1]}}
    pressure_at_point = float(abs(p[centre]))
    return {
        'trapped': bool(interior and depth > 0),
        'equilibrium': equilibrium.tolist(),
        'offset_mm': (1000 * (equilibrium - np.asarray(point))).tolist(),
        'sag_mm': float(1000 * np.linalg.norm(equilibrium - np.asarray(point))),
        'depth_nj': depth * 1e9,
        'freq_hz': frequencies,
        'weight_un': weight * 1e6,
        'lift_max_un': lift_max * 1e6,
        'safety_factor': lift_max / weight if weight else float('inf'),
        'pressure_at_point_pa': pressure_at_point,
        'pressure_max_pa': float(np.abs(p).max()),
        'radius_over_wavelength': radius / scene.wavelength,
        'grid': {'half_span_mm': 1000 * half_span, 'step_mm': 1000 * step},
        'slices': slices,
    }


def merge_params(pattern):
    """Pattern parameters with defaults filled in and validated."""
    params = dict(DEFAULTS)
    for key in DEFAULTS:
        if key in pattern:
            params[key] = pattern[key]
    gravity = np.asarray(params['gravity'], float)
    if gravity.shape != (3,) or not np.linalg.norm(gravity) > 0:
        raise ValueError('gravity must be a non-zero [x, y, z] direction')
    if not 0.00005 <= float(params['radius']) <= 0.0015:
        raise ValueError('drop radius must be 0.05..1.5 mm')
    if not 10 <= float(params['density']) <= 20000:
        raise ValueError('particle density must be 10..20000 kg/m3')
    if not 100 <= float(params['particle_speed']) <= 6000:
        raise ValueError('particle_speed must be 100..6000 m/s')
    if not 0.1 <= float(params['medium_density']) <= 2000:
        raise ValueError('medium_density must be 0.1..2000 kg/m3')
    if not 0.1 <= float(params['emitter_pressure']) <= 500:
        raise ValueError('emitter pressure must be 0.1..500 Pa')
    params.update(gravity=gravity.tolist(), radius=float(params['radius']),
                  density=float(params['density']), particle_speed=float(params['particle_speed']),
                  medium_density=float(params['medium_density']),
                  emitter_pressure=float(params['emitter_pressure']))
    return params
