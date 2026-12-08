"""Board-local calibration profiles and independently saved measurement results."""
import json
import os
import re
import tempfile
from datetime import datetime, timezone
from pathlib import Path

from obc_calibration import validate_profile


class CalibrationStore:
    def __init__(self, root=None):
        self.root = Path(root or os.environ.get('OBC_CALIBRATION_DIR', '/home/bee/fpga'))
        self.active_path = self.root / 'calibration.json'
        self.results = self.root / 'calibration-results'
        self.draft_path = self.results / 'draft.json'

    @staticmethod
    def validate_draft(profile):
        if not isinstance(profile, dict) or profile.get('schema') != 'dal_obc_calibration_v1' or \
                profile.get('order') != 'A_LS1-LS64_B_LS1-LS64':
            raise ValueError('Invalid calibration schema or channel order')
        steps = profile.get('correction_steps')
        if not isinstance(steps, list) or len(steps) != 128 or any(
                v is not None and (type(v) is not int or not 0 <= v < 32) for v in steps):
            raise ValueError('Expected 128 correction values (0..31 or null)')
        if not isinstance(profile.get('board_id'), str) or len(profile['board_id']) > 120:
            raise ValueError('board_id must be a string of at most 120 characters')
        return profile

    @staticmethod
    def _write(path, profile):
        path.parent.mkdir(parents=True, exist_ok=True)
        fd, temp = tempfile.mkstemp(prefix='.cal-', suffix='.json', dir=path.parent)
        try:
            with os.fdopen(fd, 'w', encoding='utf-8') as out:
                json.dump(profile, out, indent=2, ensure_ascii=False)
                out.write('\n')
                out.flush()
                os.fsync(out.fileno())
            os.replace(temp, path)
        finally:
            if os.path.exists(temp):
                os.unlink(temp)

    def active(self):
        try:
            text = self.active_path.read_text(encoding='utf-8')
        except FileNotFoundError:
            return None
        profile = json.loads(text)
        self.validate_draft(profile)
        validate_profile(profile)
        return profile

    def files(self):
        if not self.root.is_dir():
            return []
        return sorted(p.name for p in self.root.iterdir() if p.is_file() and
                      p.suffix.lower() == '.json' and not p.is_symlink())

    def select(self, name):
        if not isinstance(name, str) or name not in self.files():
            raise ValueError('Choose a JSON file from the board calibration folder')
        profile = json.loads((self.root / name).read_text(encoding='utf-8'))
        self.validate_draft(profile)
        validate_profile(profile)
        self._write(self.active_path, profile)
        return profile

    def upload(self, name, profile):
        """Keep a complete browser-uploaded profile for later selection."""
        if not isinstance(name, str) or len(name) > 128 or not name.lower().endswith('.json'):
            raise ValueError('Choose a calibration JSON file')
        self.validate_draft(profile)
        validate_profile(profile)
        stem = re.sub(r'[^A-Za-z0-9_-]+', '_', Path(name.replace('\\', '/')).stem).strip('_') or 'board'
        stamp = datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ')
        stored_name = f'upload-{stem[:48]}-{stamp}-{os.urandom(3).hex()}.json'
        self._write(self.root / stored_name, profile)
        return stored_name

    def draft(self):
        if not self.draft_path.is_file():
            return None
        profile = json.loads(self.draft_path.read_text(encoding='utf-8'))
        return self.validate_draft(profile)

    def save_draft(self, profile):
        self.validate_draft(profile)
        self._write(self.draft_path, profile)

    def finish(self, profile):
        self.save_draft(profile)
        board = re.sub(r'[^A-Za-z0-9_-]+', '_', profile['board_id']).strip('_') or 'board'
        stamp = datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ')
        name = f'calibration-{board[:48]}-{stamp}-{os.urandom(3).hex()}.json'
        self._write(self.results / name, profile)
        return name

    def result(self, name):
        if not isinstance(name, str) or not re.fullmatch(r'(?:draft|calibration-[A-Za-z0-9_-]+)\.json', name):
            raise ValueError('Invalid calibration result name')
        path = self.results / name
        if not path.is_file() or path.is_symlink():
            raise FileNotFoundError(name)
        return path.read_bytes()

    def status(self):
        try:
            active = self.active()
            error = None
        except (OSError, ValueError, TypeError) as exc:
            active, error = str(exc), str(exc)
        try:
            draft = self.draft()
        except (OSError, ValueError, TypeError):
            draft = None
        return {'root': str(self.root), 'active_file': str(self.active_path),
                'results_dir': str(self.results), 'active': active if isinstance(active, dict) else None,
                'error': error, 'files': self.files(), 'draft': draft}
