"""VM bases shared between the end-to-end VM checks (vms_sandbox, vms_host).

A base (an image exported and made an ext4, crates/vm/src/image.rs) takes about half a minute
per image, and each check made the same one in its own `[vms] dir`. `keep(DIR, KIND)` copies the
bases a check made into ~/.cache/vendetta-tests/vm-bases/KIND/, `seed(DIR, KIND)` copies them into
the next check's folder before it starts, both as reflinks (instant, no space; on a filesystem
without them nothing is kept). Only bases whose image still exists (tests/slot's podman keeps
each kind of build's layers, so the next check's build gives the same id) are kept or seeded.
The checks that prove a base is made (vms_provision_*, vms_image) never seed.
VENDETTA_TEST_KEEP_LAYERS=0 turns this off with the layers."""

import os
import shutil
import subprocess
from pathlib import Path

CACHE = Path.home() / '.cache/vendetta-tests/vm-bases'


def _exists(image_id):
    return subprocess.run(['podman', 'image', 'exists', image_id], capture_output=True).returncode == 0


def _copy(source, target):
    target.parent.mkdir(parents=True, exist_ok=True)
    partial = target.with_name(f'.{target.name}.partial')
    shutil.rmtree(partial, ignore_errors=True)
    done = subprocess.run(['cp', '-a', '--reflink=always', str(source), str(partial)], capture_output=True)
    if done.returncode != 0:
        shutil.rmtree(partial, ignore_errors=True)
        return False
    partial.rename(target)
    return True


def seed(folder, kind):
    """Copies the cached `kind` bases whose image still exists into `folder`'s bases/."""
    cached = CACHE / kind
    if not cached.is_dir() or os.environ.get('VENDETTA_TEST_KEEP_LAYERS') == '0':
        return []
    seeded = []
    for base in sorted(cached.iterdir()):
        if base.name.startswith('.') or not (base / 'meta.json').is_file():
            continue
        target = Path(folder) / 'bases' / base.name
        if not target.exists() and _exists(base.name) and _copy(base, target):
            seeded.append(base.name)
    return seeded


def keep(folder, kind):
    """Copies `folder`'s made bases of a still-existing image into the cache as `kind`'s only ones."""
    bases = Path(folder) / 'bases'
    if os.environ.get('VENDETTA_TEST_KEEP_LAYERS') == '0':
        return
    made = [base for base in sorted(bases.iterdir()) if not base.name.startswith('.')
            and (base / 'meta.json').is_file() and _exists(base.name)] if bases.is_dir() else []
    cached = CACHE / kind
    for base in made:
        if not (cached / base.name).exists():
            _copy(base, cached / base.name)
    names = {base.name for base in made}
    if cached.is_dir():
        for old in cached.iterdir():
            if old.name not in names and (old.name.startswith('.') or not _exists(old.name)):
                shutil.rmtree(old, ignore_errors=True)
