"""Scene -> phase pattern -> simulated acoustic field for the DAL-OBC arrays.

Physics follows upstream SonicSurface.py: piston emitters (9 mm aperture by default, spec 'aperture') facing
their own layout normal (A: +y, B: -y when opposed), propagator exp(+jkd) * directivity / d, emitter phase code p = angle*32/2pi.
Firmware delays an emitter's 50 % square wave by p of 32 slots, so a code of p
contributes exp(+j*2*pi*p/32); a focus therefore needs p = (-d/lambda) mod 1.
The model uses only the 40 kHz fundamental of each square wave.
"""
import json
import math
import struct
import zlib

import numpy as np

from obc_array import N_CHANNELS, load_layout
from obc_calibration import drive_codes

PHASE_DIVS = 32
OFF_CODE = 32
APERTURE = 0.009  # m, upstream piston model


class Scene:
    def __init__(self, spec, correction_steps=None):
        self.spec = spec
        self.name = spec.get('name', 'scene')
        self.wavelength = float(spec.get('wavelength', 0.00865))
        self.aperture = float(spec.get('aperture', APERTURE))  # piston diameter [m]
        if not 0.001 <= self.aperture <= 0.02:
            raise ValueError('aperture must be 1..20 mm')
        self.emitter_pressure = (spec.get('transducer') or {}).get('emitter_pressure')
        self.positions, self.normals, self.placeholder_layout = load_layout(spec.get('layout'))
        self.k = 2 * math.pi / self.wavelength
        self.correction_steps = correction_steps

    def drive_codes(self, codes):
        return drive_codes(codes, self.correction_steps)

    @classmethod
    def load(cls, path):
        with open(path) as handle:
            return cls(json.load(handle))

    # ----- physics -------------------------------------------------------
    def propagators(self, points):
        """Complex [128, n_points] emitter->point transfer (piston model)."""
        points = np.atleast_2d(np.asarray(points, dtype=float))
        diff = points[None, :, :] - self.positions[:, None, :]
        dist = np.linalg.norm(diff, axis=2)
        cos_angle = np.clip(np.einsum('ipk,ik->ip', diff, self.normals) / dist, -1.0, 1.0)
        sin_angle = np.sqrt(1.0 - cos_angle ** 2)
        directivity = np.sinc(0.5 * self.aperture * self.k * sin_angle / math.pi)
        return directivity / dist * np.exp(1j * self.k * dist)

    def field(self, codes, points):
        """Complex pressure at points for 128 integer codes (32 = off)."""
        codes = np.asarray(codes)
        physical_codes = codes if self.correction_steps is None else codes - self.correction_steps
        emitters = np.where(codes >= OFF_CODE, 0.0,
                            np.exp(2j * np.pi * physical_codes / PHASE_DIVS))
        return emitters @ self.propagators(points)

    def ideal_field(self, points):
        """Perfectly coherent sum: the upper bound for any phase pattern."""
        return np.abs(self.propagators(points)).sum(axis=0)

    # ----- pattern generators (radians, NaN = off) ----------------------
    def focus_phases(self, point):
        dist = np.linalg.norm(self.positions - np.asarray(point, float), axis=1)
        wavelengths = dist / self.wavelength
        return 2 * np.pi * (np.ceil(wavelengths) - wavelengths)

    def vortex_phases(self, point, charge=1, rotation=0.0, discrete=False):
        phases = self.focus_phases(point)
        diffs = self.positions - self.positions.mean(axis=0)
        offsets = np.arctan2(diffs[:, 0], diffs[:, 2]) * charge + rotation
        if discrete:
            offsets -= offsets % np.pi
        return phases + offsets

    def twin_phases(self, point, angle_deg=90.0):
        """Focus with a pi phase split across a line through the array centre."""
        phases = self.focus_phases(point)
        angle = math.radians(float(angle_deg))
        for start in (0, 64):
            xy = self.positions[start:start + 64, (0, 2)]
            centre = xy.mean(axis=0)
            side = (xy[:, 0] - centre[0]) * math.cos(angle) + (xy[:, 1] - centre[1]) * math.sin(angle)
            phases[start:start + 64] += np.where(side >= 0, math.pi, 0.0)
        return phases

    def multifocus_phases(self, points, iters=20):
        """Iterative back-propagation (upstream multiFocusIBP); optional 4th col = amp."""
        points = np.asarray(points, float)
        amps = points[:, 3] if points.shape[1] == 4 else np.ones(len(points))
        points = points[:, :3]
        props = self.propagators(points)
        back = np.conjugate(props).T
        emitters = np.ones((1, N_CHANNELS), dtype=complex)
        for _ in range(iters):
            at_points = emitters @ props
            at_points /= np.abs(at_points)
            at_points *= amps
            emitters = at_points @ back
            emitters /= np.abs(emitters)
        return np.angle(emitters).squeeze()

    def phases(self):
        """Phases [rad] (NaN = off) for the scene's 'pattern' entry."""
        pattern = self.spec['pattern']
        kind = pattern['type']
        if kind == 'off':
            return np.full(N_CHANNELS, np.nan)
        if kind == 'zero':
            return np.zeros(N_CHANNELS)
        if kind == 'manual':
            codes = np.asarray(pattern['codes'], dtype=int)
            if codes.shape != (N_CHANNELS,) or np.any((codes < 0) | (codes > OFF_CODE)):
                raise ValueError('manual pattern needs 128 codes in 0..32')
            return np.where(codes == OFF_CODE, np.nan, codes * 2 * np.pi / PHASE_DIVS)
        if kind == 'focus':
            return self.focus_phases(pattern['point'])
        if kind == 'twin':
            return self.twin_phases(pattern['point'], pattern.get('angle_deg', 90))
        if kind == 'vortex':
            return self.vortex_phases(pattern['point'], pattern.get('charge', 1),
                                      pattern.get('rotation', 0.0),
                                      pattern.get('discrete', False))
        if kind == 'multifocus':
            return self.multifocus_phases(pattern['points'], pattern.get('iters', 20))
        if kind == 'trap':  # exact multiples of 2*pi/32, so quantize() returns the codes unchanged
            from obc_trap import trap_codes
            codes, _, _ = trap_codes(self, pattern['point'], pattern.get('offset_code', 'auto'))
            if self.correction_steps is not None:
                codes = np.where(codes >= OFF_CODE, OFF_CODE,
                                 (codes - self.correction_steps) % PHASE_DIVS)
            return np.where(codes >= OFF_CODE, np.nan, codes * 2 * np.pi / PHASE_DIVS)
        raise ValueError(f'Unknown pattern type {kind!r}')

    def targets(self):
        pattern = self.spec['pattern']
        if pattern['type'] in ('focus', 'vortex', 'twin'):
            return np.array([pattern['point']], float)
        if pattern['type'] == 'multifocus':
            return np.asarray(pattern['points'], float)[:, :3]
        return np.empty((0, 3))

    def codes(self):
        return self.drive_codes(quantize(self.phases()))


def quantize(phases):
    """Radians (NaN = off) -> integer codes 0..31, 32 for off (rounds to nearest)."""
    phases = np.asarray(phases, dtype=float)
    off = np.isnan(phases)
    codes = np.rint(np.nan_to_num(phases) % (2 * np.pi) * PHASE_DIVS / (2 * np.pi))
    codes = codes.astype(int) % PHASE_DIVS
    codes[off] = OFF_CODE
    return codes


# ----- field maps and reporting -----------------------------------------
def field_map_complex(scene, codes, plane, center, span=0.08, size=96):
    """Complex field on a plane through `center`."""
    a = np.linspace(-span / 2, span / 2, size)
    if plane == 'xz':
        grid_a, grid_b = np.meshgrid(center[0] + a, center[2] + a)
        pts = np.stack([grid_a, np.full_like(grid_a, center[1]), grid_b], axis=-1)
    elif plane == 'xy':
        y_lo = scene.positions[:, 1].min() + 0.005
        y_hi = scene.positions[:, 1].max() - 0.005 if np.ptp(scene.positions[:, 1]) > 0.02 \
            else center[1] + span / 2
        ys = np.linspace(max(y_lo, center[1] - span / 2), min(y_hi, center[1] + span / 2), size)
        grid_a, grid_b = np.meshgrid(center[0] + a, ys)
        pts = np.stack([grid_a, grid_b, np.full_like(grid_a, center[2])], axis=-1)
    else:
        raise ValueError("plane must be 'xz' or 'xy'")
    return scene.field(codes, pts.reshape(-1, 3)).reshape(size, size), pts


def field_map(scene, codes, plane, center, span=0.08, size=96):
    """|p| on a plane through `center`: 'xz' or 'xy'."""
    values, points = field_map_complex(scene, codes, plane, center, span, size)
    return np.abs(values), points


def write_png(path, gray, scale=4):
    """Write a [0,1] heatmap as an RGB PNG (pure numpy/zlib, no plotting library)."""
    g = np.clip(gray, 0, 1)
    rgb = np.stack([255 * np.clip(2 * g - 0.5, 0, 1),
                    255 * np.clip(2 - 4 * np.abs(g - 0.5), 0, 1) * 0.9,
                    255 * np.clip(1.2 - 2 * g, 0, 1)], axis=-1).astype(np.uint8)
    rgb = np.repeat(np.repeat(rgb, scale, axis=0), scale, axis=1)
    rows = b''.join(b'\x00' + row.tobytes() for row in rgb)

    def chunk(tag, data):
        body = tag + data
        return struct.pack('>I', len(data)) + body + struct.pack('>I', zlib.crc32(body))

    height, width = rgb.shape[:2]
    png = b''.join((b'\x89PNG\r\n\x1a\n',
                    chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0)),
                    chunk(b'IDAT', zlib.compress(rows, 6)), chunk(b'IEND', b'')))
    if hasattr(path, 'write'):  # file object (the web app encodes in memory)
        path.write(png)
    else:
        with open(path, 'wb') as handle:
            handle.write(png)


def report(scene, codes):
    """Metrics for a code vector: per-target efficiency and focus-position error."""
    result = {'channels_on': int((np.asarray(codes) < OFF_CODE).sum()),
              'placeholder_layout': scene.placeholder_layout, 'targets': []}
    targets = scene.targets()
    if len(targets):
        measured = np.abs(scene.field(codes, targets))
        ideal = scene.ideal_field(targets)
        for point, value, bound in zip(targets, measured, ideal):
            map_, pts = field_map(scene, codes, 'xz', point, span=0.04, size=81)
            row, col = np.unravel_index(map_.argmax(), map_.shape)
            peak = pts[row, col]
            result['targets'].append({
                'point': [float(v) for v in point],
                'pressure': float(value),
                'coherence_efficiency': float(value / bound) if bound else 0.0,
                'xz_peak_offset_mm': float(1000 * np.hypot(peak[0] - point[0],
                                                            peak[2] - point[2]))})
    return result
