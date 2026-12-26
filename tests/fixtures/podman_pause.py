"""What rootless Podman leaves running of a test's own: its pause process, and containers.

Podman run with an `XDG_RUNTIME_DIR` of its own starts a pause process (`catatonit -P`, in a
`podman-pause-*.scope`) and names it in `libpod/tmp/pause.pid` there. Removing the folder leaves the
process running for good, so a test that gives Podman, or the product that runs it, such a folder
stops what it finds there before it removes it."""

import os
from pathlib import Path
import signal

from fixtures import waiting


def found(*runtime_dirs):
    """The pause processes `runtime_dirs` name, still running: this user's `catatonit` only."""
    pids = []
    for folder in runtime_dirs:
        try:
            pid = int((Path(folder) / 'libpod/tmp/pause.pid').read_text().strip())
            process = Path(f'/proc/{pid}')
            if process.stat().st_uid == os.getuid() and (process / 'comm').read_text().strip() == 'catatonit':
                pids.append(pid)
        except (OSError, ValueError):
            continue
    return pids


def stop(pids, timeout=10):
    """Ends `pids`, as `found` named them; fails when one outlives `timeout`."""
    for pid in pids:
        try:
            os.kill(pid, signal.SIGTERM)
        except ProcessLookupError:
            pass

    def running():
        return [pid for pid in pids if Path(f'/proc/{pid}').exists()]
    waiting.wait(lambda: not running(), lambda: f'pause processes outlived SIGTERM: {running()}',
                 timeout=timeout, every=0.05)


def containers(store):
    """{name: PIDs} of the containers still running from the Podman store at `store`, by the monitor
    (`conmon`) each has, whether or not that store still knows them: the monitor, then its container's
    first process."""
    left = {}
    for process in Path('/proc').glob('[0-9]*'):
        try:
            if (process / 'comm').read_text().strip() != 'conmon':
                continue
            words = (process / 'cmdline').read_text().split('\0')
            children = (process / f'task/{process.name}/children').read_text().split()
        except OSError:
            continue
        if any(word.startswith(f'{store}/') for word in words):
            left[words[words.index('-n') + 1]] = [int(process.name), *map(int, children)]
    return left


def outlasting(store, timeout=10):
    """The `containers` of `store` still running after `timeout`: one just removed takes its monitor a moment."""
    try:
        waiting.wait(lambda: not containers(store), 'containers outlast', timeout=timeout, every=0.05)
    except AssertionError:
        return containers(store)
    return {}


def stop_in(*runtime_dirs):
    """Ends the pause processes `runtime_dirs` name."""
    stop(found(*runtime_dirs))
