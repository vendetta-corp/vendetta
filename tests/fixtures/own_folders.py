"""Runs an integration check with folders of its own: tests/slot --integration wraps each check.

    python3 tests/fixtures/own_folders.py [--real] CMD...

The check gets its own XDG_STATE_HOME, XDG_CONFIG_HOME, XDG_DATA_HOME and XDG_RUNTIME_DIR
under a fresh temporary folder, so no worker, socket, or lock it starts lands among the
user's. Its runtime folder links every entry of the real one but Vendetta's own (`vendetta`,
`vendetta-slots`), so the desktop (Wayland, Hyprland, PipeWire, the session bus) is reached
as before. `--real` keeps the real folders: rootless Podman's run root is the real runtime
folder, its config and images under the real XDG_CONFIG_HOME and XDG_DATA_HOME, and it
refuses another.

Either way, the check fails when it leaves anything new in the real runtime folder's
`vendetta`: a check running beside it with `--real` may be what left it.
"""

import os
import shutil
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

FOLDERS = ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_DATA_HOME')


def real_runtime():
    return Path(os.environ.get('XDG_RUNTIME_DIR') or f'/run/user/{os.getuid()}')


def listing(folder):
    """Every path under `folder`, relative to it."""
    found = set()
    for parent, directories, files in os.walk(folder):
        for name in directories + files:
            found.add(os.path.relpath(os.path.join(parent, name), folder))
    return found


def own(real):
    """A fresh root with the check's folders, and the environment naming them. The runtime
    folder's path stays short: sockets under it (Hyprland's) must fit in 108 bytes."""
    root = Path(tempfile.mkdtemp(prefix='vt-', dir='/tmp' if os.path.isdir('/tmp') else None))
    env = dict(os.environ)
    for name in FOLDERS:
        folder = root / name.split('_')[1].lower()
        folder.mkdir(mode=0o700)
        env[name] = str(folder)
    runtime = root / 'r'
    runtime.mkdir(mode=0o700)
    if real.is_dir():
        for entry in os.listdir(real):
            if not entry.startswith('vendetta'):
                (runtime / entry).symlink_to(real / entry)
    env['XDG_RUNTIME_DIR'] = str(runtime)
    # The slot locks stay shared with every other checkout.
    env.setdefault('VENDETTA_SLOT_LOCKS', str(real / 'vendetta-slots'))
    return root, env


def main(argv):
    keep = argv[:1] == ['--real']
    command = argv[1:] if keep else argv
    if not command:
        raise SystemExit(__doc__)
    real = real_runtime()
    watched = real / 'vendetta'
    before = listing(watched)
    root, env = (None, dict(os.environ)) if keep else own(real)
    child = subprocess.Popen(command, env=env)
    for name in ('SIGINT', 'SIGTERM', 'SIGHUP'):
        signal.signal(getattr(signal, name), lambda number, _: child.send_signal(number))
    code = child.wait()
    if root is not None:
        shutil.rmtree(root, ignore_errors=True)
    left = sorted(path for path in listing(watched) - before if (watched / path).exists())
    if left:
        shown = '\n  '.join(str(watched / path) for path in left[:20])
        more = f'\n  ... and {len(left) - 20} more' if len(left) > 20 else ''
        print(f'FAIL {" ".join(command)} left {len(left)} new paths in the real runtime folder '
              f'(or a check beside it with real folders did):\n  {shown}{more}', file=sys.stderr)
        return code or 1
    return code


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
