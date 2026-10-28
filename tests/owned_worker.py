"""An owned Muxscope worker for an isolated tmux server and state directory.

The chooser reaches agents, schedules, tasks, and history through the worker's
control socket, so chooser tests run one beside their own tmux server. The
environment must isolate XDG_STATE_HOME, which also names the control socket,
and the config's `[master] socket` must name the owned tmux server.
"""
import contextlib
import os
from pathlib import Path
import subprocess
import time

# An agent Muxscope launched with a profile runs tests with its own launch
# marker; fixture agents inheriting it would need a snapshot the test lacks.
os.environ.pop('MUXSCOPE_SESSION_PROFILE', None)


def control_socket(env):
    """The control socket the core names for `env`'s state directory."""
    value = 0xcbf29ce484222325
    for byte in os.fsencode(str(Path(env['XDG_STATE_HOME']) / 'muxscope')):
        value = ((value ^ byte) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return Path(env['XDG_RUNTIME_DIR']) / 'muxscope/control' / f'{value:016x}.sock'


@contextlib.contextmanager
def worker(binary, socket, config, env, log):
    notify = [str(binary), '--socket', str(socket), '--config', str(config), 'notify']
    with open(log, 'ab') as output:
        process = subprocess.Popen([*notify, 'run'], env=env, stdout=output, stderr=output)
    try:
        deadline = time.time() + 30
        while 'Notification worker running' not in subprocess.run(
                [*notify, 'status'], env=env, capture_output=True, text=True).stdout:
            if process.poll() is not None:
                raise AssertionError('Owned worker exited:\n' + open(log, errors='replace').read()[-4000:])
            if time.time() > deadline:
                raise AssertionError('Owned worker did not start')
            time.sleep(0.1)
        yield process
    finally:
        subprocess.run([*notify, 'stop'], env=env, capture_output=True, timeout=45)
        try:
            process.wait(timeout=30)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
