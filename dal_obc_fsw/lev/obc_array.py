"""Transducer layout for the two DAL-OBC 8x8 arrays (128 channels).

Index convention: position i is in *LS designator order* -- array A LS1..LS64
then array B LS1..LS64 -- the order accepted by obc_protocol.encode_ls_phases.

Geometry (default 'opposed'): the two arrays face each other. Array A lies in the
plane y = 0 and radiates toward +y; array B lies in the plane y = separation and
radiates toward -y. Each emitter has a unit normal (the direction it radiates).
The old side-by-side layout is still available as type 'grid' (both face +y).

The default layout uses the TA8 LS designator map at 10.5 mm pitch with the arrays
60 mm apart (transducer face to face). Array B is mounted face down with both
signal connectors on the same side. The observed opposed pairs (B LS64 faces
A LS6; B LS36 faces A LS26) require z to change sign and x to stay the same.
The pitch and separation remain adjustable nominal dimensions.
"""
import json

import numpy as np

N_CHANNELS = 128
PLACEHOLDER_PITCH = 0.0105  # m, emitter pitch (matches upstream SonicSurface)
DEFAULT_SEPARATION = 0.06   # m between the two transducer faces (supplied)
# defaults offered by the web page (UI units); the boards are 75 mm apart and the
# 7.0 mm tall housings (datasheet) leave 75 - 2 x 7.0 = 61 mm between faces
DEFAULT_GEOMETRY = {'separation_mm': 60.0, 'pitch_mm': 10.5, 'board_distance_mm': 75.0,
                    'housing_height_mm': 7.0, 'b_transform': 'flip_z'}

# TA8_index_map.png, LS labels read left to right, top to bottom. The green
# numbers on that drawing are the simulation phase indices, not LS designators.
LS_GRID = (
    (36, 40, 44, 48, 52, 56, 60, 64),
    (35, 39, 43, 47, 51, 55, 59, 63),
    (33, 37, 41, 45, 49, 53, 57, 61),
    (34, 38, 42, 46, 50, 54, 58, 62),
    (28, 32, 20, 24, 12, 16, 4, 8),
    (27, 31, 19, 23, 11, 15, 3, 7),
    (25, 29, 17, 21, 9, 13, 1, 5),
    (26, 30, 18, 22, 10, 14, 2, 6),
)


def grid_layout(pitch=PLACEHOLDER_PITCH, array_gap=None):
    """Two row-major 8x8 grids side by side along x, centred on the origin."""
    gap = pitch if array_gap is None else array_gap
    width = 7 * pitch
    positions = []
    for array in range(2):
        x0 = array * (width + gap)
        for ls in range(64):
            row, col = divmod(ls, 8)
            positions.append((x0 + col * pitch, 0.0, row * pitch))
    positions = np.array(positions, dtype=float)
    positions -= (positions.max(axis=0) + positions.min(axis=0)) / 2
    positions[:, 1] = 0.0
    return positions


def _array_a(pitch):
    pts = np.zeros((64, 3), dtype=float)
    for row, labels in enumerate(LS_GRID):
        for col, ls in enumerate(labels):
            pts[ls - 1] = ((col - 3.5) * pitch, 0.0, (row - 3.5) * pitch)
    return pts


def opposed_layout(pitch=PLACEHOLDER_PITCH, separation=DEFAULT_SEPARATION,
                   b_transform='flip_z', offset=(0.0, 0.0)):
    """Array A at y=0 facing +y; array B at y=separation facing -y.

    b_transform decides which A position each B channel sits opposite:
    'mirror' (same x, z), 'flip_x', 'flip_z' or 'rot180' (x and z negated).
    offset = (dx, dz) shifts B sideways relative to A.
    """
    a = _array_a(pitch)
    b = a.copy()
    if b_transform in ('flip_x', 'rot180'):
        b[:, 0] = -b[:, 0]
    if b_transform in ('flip_z', 'rot180'):
        b[:, 2] = -b[:, 2]
    if b_transform not in ('mirror', 'flip_x', 'flip_z', 'rot180'):
        raise ValueError(f'Unknown b_transform {b_transform!r}')
    b[:, 0] += offset[0]
    b[:, 2] += offset[1]
    b[:, 1] = separation
    normals = np.zeros((N_CHANNELS, 3))
    normals[:64, 1] = 1.0
    normals[64:, 1] = -1.0
    return np.vstack([a, b]), normals


def load_layout(spec):
    """Return (positions[128,3], normals[128,3], is_placeholder) from a scene 'layout'.

    Layouts: omitted/'opposed' (default placeholder), 'grid' (side by side, both
    facing +y), {'file': path} or {'positions': [...], 'normals': [...]} for measured
    data. Normals default to +y when a file/inline layout gives none.
    """
    spec = spec or {'type': 'opposed'}
    normals = None
    if 'positions' in spec:  # inline list, e.g. exported by the 3D viewer
        positions = np.array(spec['positions'], dtype=float).reshape(-1, 3)
        if 'normals' in spec:
            normals = np.array(spec['normals'], dtype=float).reshape(-1, 3)
        placeholder = bool(spec.get('placeholder', False))
    elif 'file' in spec:
        with open(spec['file']) as handle:
            data = json.load(handle)
        if isinstance(data, dict):
            positions = np.array(data['positions'], dtype=float).reshape(-1, 3)
            if 'normals' in data:
                normals = np.array(data['normals'], dtype=float).reshape(-1, 3)
        else:
            positions = np.array(data, dtype=float).reshape(-1, 3)
        placeholder = False
    elif spec.get('type', 'opposed') == 'opposed':
        positions, normals = opposed_layout(
            spec.get('pitch', PLACEHOLDER_PITCH),
            spec.get('separation', DEFAULT_SEPARATION),
            spec.get('b_transform', 'flip_z'), tuple(spec.get('offset', (0.0, 0.0))))
        placeholder = True
    elif spec['type'] == 'grid':
        positions = grid_layout(spec.get('pitch', PLACEHOLDER_PITCH),
                                spec.get('array_gap'))
        placeholder = True
    else:
        raise ValueError(f"Unknown layout type {spec.get('type')!r}")
    if positions.shape != (N_CHANNELS, 3):
        raise ValueError(f'Layout must have {N_CHANNELS} xyz positions, '
                         f'got {positions.shape}')
    if normals is None:
        normals = np.tile([0.0, 1.0, 0.0], (N_CHANNELS, 1))
    if normals.shape != (N_CHANNELS, 3) or not np.all(np.linalg.norm(normals, axis=1) > 0):
        raise ValueError('Layout normals must be 128 non-zero xyz vectors')
    normals = normals / np.linalg.norm(normals, axis=1, keepdims=True)
    return positions, normals, placeholder
