"""VM bases shared between the end-to-end VM checks (vms_sandbox, vms_host).

A base (an image exported and made an ext4, crates/vm/src/image.rs) takes about half a minute
per image, and each check made the same one in its own `[vms] dir`. `keep(DIR, KIND)` copies the
bases a check made into ~/.cache/vendetta-tests/vm-bases/KIND/, `seed(DIR, KIND)` copies them into
the next check's folder before it starts, both as reflinks (instant, no space; on a filesystem
without them nothing is kept). Only bases whose image still exists (tests/slot's podman keeps
each kind of build's layers, so the next check's build gives the same id) are seeded, and only the
base of the image a check built is kept, as its kind's one. A seeded base counts in `[vms] budget`
as its full size (st_blocks), and one whose image the check no longer builds (its sources changed)
stays beside the base made: `seed` returns the bytes it added, which the check adds to its budget.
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


def _allocated(path):
    return sum(entry.stat().st_blocks * 512 for entry in path.rglob('*') if entry.is_file())


def seed(folder, kind):
    """Copies the cached `kind` base whose image still exists into `folder`'s bases/: the bytes
    it added to the folder, for the check's `[vms] budget`."""
    cached = CACHE / kind
    if not cached.is_dir() or os.environ.get('VENDETTA_TEST_KEEP_LAYERS') == '0':
        return 0
    seeded = 0
    for base in sorted(cached.iterdir()):
        if base.name.startswith('.') or not (base / 'meta.json').is_file():
            continue
        target = Path(folder) / 'bases' / base.name
        if not target.exists() and _exists(base.name) and _copy(base, target):
            seeded += _allocated(target)
    return seeded


def budget(gib, seeded):
    """`[vms] budget` of `gib` GiB for what the check makes, beside the bytes `seed` added."""
    return f'{(gib << 30) + seeded}'


def image_ids(prefix):
    """The ids of the images whose name holds `prefix`: what a check built, before it removes them."""
    names = subprocess.run(['podman', 'images', '--format', '{{.Repository}}:{{.Tag}}'],
                           capture_output=True, text=True).stdout.split()
    ids = set()
    for name in names:
        if prefix in name:
            done = subprocess.run(['podman', 'image', 'inspect', '--format', '{{.Id}}', name],
                                  capture_output=True, text=True)
            ids.update(done.stdout.split())
    return ids


def keep(folder, kind, ids):
    """Copies `folder`'s base of an image in `ids` (the check's build), when it still exists, into
    the cache as `kind`'s only one. A check that built nothing leaves the cache as it is."""
    bases = Path(folder) / 'bases'
    if os.environ.get('VENDETTA_TEST_KEEP_LAYERS') == '0':
        return
    made = [base for base in sorted(bases.iterdir()) if base.name in ids
            and (base / 'meta.json').is_file() and _exists(base.name)] if bases.is_dir() else []
    if not made:
        return
    cached = CACHE / kind
    for base in made:
        if not (cached / base.name).exists():
            _copy(base, cached / base.name)
    names = {base.name for base in made}
    for old in cached.iterdir():
        if old.name not in names:
            shutil.rmtree(old, ignore_errors=True)
