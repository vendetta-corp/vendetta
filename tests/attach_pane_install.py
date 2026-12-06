#!/usr/bin/env python3
"""A sandbox attach pane picks up an install in place (Forgejo #242): on an owned tmux
server, `vendetta sandbox attach-pane` runs a stand-in attach from a copy of the binary;
replacing that copy makes the pane's process exec the new one, same pid and pane, the
running attach handed over and still its child, reaped when it ends. Replaced again while
it shows its placeholder, it starts no attach. `notify status` names a pane still running
a replaced binary."""

import os
import shutil
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import reaper  # noqa: E402
from fixtures.build import BIN  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
import owned_worker  # noqa: E402

VENDETTA = BIN / 'vendetta'


def exe(pid):
    try:
        return os.readlink(f'/proc/{pid}/exe')
    except OSError:
        return None


def children(pid):
    found = []
    for task in Path(f'/proc/{pid}/task').iterdir():
        found += (task / 'children').read_text().split()
    return [int(child) for child in found]


def install(binary):
    """Replaces `binary` as an install does: a new file renamed over it."""
    fresh = binary.with_name('vendetta.new')
    shutil.copy2(VENDETTA, fresh)
    os.replace(fresh, binary)


def main():
    root = Path(tempfile.mkdtemp(prefix='vendetta-attach-install-'))
    socket = f'vendetta-test-attach-install-{os.getpid()}'
    tmux = ['tmux', '-L', socket, '-f', '/dev/null']
    reaper.start()
    env = os.environ.copy()
    try:
        binary = root / 'bin' / 'vendetta'
        binary.parent.mkdir()
        shutil.copy2(VENDETTA, binary)
        starts = root / 'starts'
        attach = f'echo $$ >> {starts}; exec sleep 600'
        command = [str(binary), 'sandbox', 'attach-pane', 'box', '--', '/bin/sh', '-c', attach]
        subprocess.run(
            [*tmux, 'new-session', '-d', '-s', 'attach', '-x', '120', '-y', '30', *command],
            check=True,
        )

        def pane(field):
            return subprocess.run(
                [*tmux, 'display-message', '-p', '-t', 'attach', field],
                check=True, capture_output=True, text=True,
            ).stdout.strip()

        def screen():
            return subprocess.run(
                [*tmux, 'capture-pane', '-p', '-t', 'attach'],
                check=True, capture_output=True, text=True,
            ).stdout

        pid = int(pane('#{pane_pid}'))
        wait(lambda: starts.exists() and starts.read_text().strip(), 'the attach to start')
        child = int(starts.read_text().split()[0])
        assert exe(pid) == str(binary), exe(pid)

        # An install while the attach runs: the same process runs the new file, the
        # attach still its child.
        install(binary)
        wait(lambda: exe(pid) == str(binary), lambda: f'the pane to run the install: {exe(pid)}')
        assert int(pane('#{pane_pid}')) == pid
        assert pane('#{pane_dead}') == '0'
        assert children(pid) == [child], children(pid)

        # The handed-over attach ends: the new image reaps it and shows the placeholder.
        os.kill(child, signal.SIGTERM)
        wait(lambda: 'Waiting for box.' in screen(), lambda: f'the placeholder: {screen()!r}')
        wait(lambda: not Path(f'/proc/{child}').exists(), 'the attach to be reaped')
        assert starts.read_text().split() == [str(child)]

        # An install while it waits: the new image waits too, starting no attach.
        subprocess.run([*tmux, 'send-keys', '-R', '-t', 'attach'], check=True)
        wait(lambda: 'Waiting for box.' not in screen(), 'the pane to clear')
        install(binary)
        wait(lambda: 'Waiting for box.' in screen(), lambda: f'the placeholder again: {screen()!r}')
        assert exe(pid) == str(binary), exe(pid)
        assert children(pid) == [], children(pid)
        assert starts.read_text().split() == [str(child)]

        # A pane still on a replaced binary (as a build before this one leaves it) is
        # named by `notify status`: a stopped copy, then an install under it.
        os.kill(pid, signal.SIGSTOP)
        try:
            install(binary)
            wait(lambda: exe(pid) == f'{binary} (deleted)', 'the stopped pane to run a replaced file')
            # A worker of this test's folders, whose status it is.
            config = root / 'config.toml'
            config.write_text('')
            with owned_worker.worker(VENDETTA, socket, config, env, root / 'worker.log'):
                status = subprocess.run(
                    [str(VENDETTA), '--config', str(config), 'notify', 'status'],
                    env=env, capture_output=True, text=True,
                ).stdout
            assert f'1 sandbox attach pane (PID {pid}) runs' in status, status
        finally:
            os.kill(pid, signal.SIGCONT)
        wait(lambda: exe(pid) == str(binary), 'the resumed pane to run the install')

        # q closes it.
        subprocess.run([*tmux, 'send-keys', '-t', 'attach', 'q'], check=True)
        wait(lambda: not Path(f'/proc/{pid}').exists(), 'q to close the pane')
        print('ok: the attach pane picks up installs in place')
    finally:
        subprocess.run([*tmux, 'kill-server'], capture_output=True)
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    main()
