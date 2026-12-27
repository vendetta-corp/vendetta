"""Run an ignored chat plugin or router test as the supervised plugin of an owned worker.

The plugin can only act through the worker's control socket, so these smokes
start a real `vendetta notify run` that finds the test where the Telegram plugin's
binary is installed: beside its own. Everything stays on the caller's owned tmux
socket and state directories.
"""
import atexit
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import signal
import subprocess
import tempfile
import time

import tmux_control

ROOT = Path(__file__).resolve().parents[1]
MARK = '# --- owned plugin smoke ---'
END = '# --- end owned plugin smoke ---'


def test_binary(explicit, test):
    """The Telegram plugin's or chat router's unit-test executable that lists `test`."""
    if explicit:
        return explicit.resolve()
    # Cargo keeps test executables in target/debug/deps, or since 1.100 in each package's
    # target/debug/build/<package>/<hash>/out.
    debug = ROOT / 'target/debug'
    candidates = sorted([*debug.glob('deps/vendetta_telegram-*'), *debug.glob('deps/vendetta_chat_router-*'),
                         *debug.glob('build/vendetta-telegram/*/out/vendetta_telegram-*'),
                         *debug.glob('build/vendetta-chat-router/*/out/vendetta_chat_router-*')],
                        key=lambda path: path.stat().st_mtime_ns, reverse=True)
    for path in candidates:
        if path.suffix or not os.access(path, os.X_OK):
            continue
        listing = subprocess.run([str(path), '--list'], capture_output=True, text=True, timeout=15)
        if listing.returncode == 0 and f'{test}: test' in listing.stdout:
            return path
    raise AssertionError('Run cargo test -p vendetta-telegram -p vendetta-chat-router --lib --locked --no-run first, or pass --test-binary')


def children(pid):
    found = []
    for task in Path(f'/proc/{pid}/task').glob('*/children'):
        try:
            found.extend(int(child) for child in task.read_text().split())
        except OSError:
            pass
    return found


def installed(binary, command):
    """The path of a `vendetta` like `binary` whose `vendetta-telegram`, beside it, runs `command`.
    A table's `command` would name another program, which doesn't speak for the owner."""
    binary = Path(binary).resolve()
    # Beside the binary, where a hard link can be: a worker looks beside the file it runs, so a
    # symbolic link would lead it back. It stays until the test ends, for the agents started from it.
    folder = Path(tempfile.mkdtemp(prefix='smoke-', dir=binary.parent))
    atexit.register(shutil.rmtree, folder, ignore_errors=True)
    os.link(binary, folder / 'vendetta')
    for program in binary.parent.glob('vendetta-*'):
        if not program.suffix and program.name != 'vendetta-telegram':
            (folder / program.name).symlink_to(program)
    plugin = folder / 'vendetta-telegram'
    plugin.write_text(f'#!/bin/sh\nexec {shlex.join(command)}\n')
    plugin.chmod(0o755)
    return folder / 'vendetta'


class Smoke:
    """A worker supervising one smoke test; quacks like the Popen it replaces."""

    def __init__(self, *, binary, root, env, socket, unit_binary, test, log, extra_env=None):
        config = self.config = root / 'config/vendetta/config.toml'
        config.parent.mkdir(parents=True, exist_ok=True)
        base = re.sub(re.escape(MARK) + r'.*?' + re.escape(END) + r'\n', '',
                      config.read_text() if config.exists() else '', flags=re.S)
        if not re.search(r'^\[plugins\.terminal-tmux\]', base, re.M):
            base += f'\n[plugins.terminal-tmux]\nsocket = {json.dumps(socket)}\n'
        command = [str(unit_binary), '--exact', test, '--ignored', '--nocapture']
        config.write_text(base + f'{MARK}\n[plugins.telegram]\n{END}\n')
        runtime = root / 'runtime'
        runtime.mkdir(mode=0o700, exist_ok=True)
        self.binary = str(installed(binary, command))
        # The unit-test executable it runs as a plugin uses these folders, not its own.
        self.env = {**env, **(extra_env or {}), 'XDG_RUNTIME_DIR': str(runtime), 'VENDETTA_TEST_DIRS': 'inherit'}
        log.flush()
        self.path = log.name
        self.offset = log.tell()
        self.test = test
        self.plugin = None
        self.finished = None
        # This worker serves the tmux host while it runs.
        self.restore = tmux_control.yield_tmux_terminal(self.env)
        self.worker = subprocess.Popen(
            [self.binary, '--socket', socket, 'notify', 'run'], env=self.env, cwd=ROOT,
            stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
        self.returncode = None

    @property
    def pid(self):
        """The supervised plugin: the worker's child that runs this test."""
        if self.plugin is None:
            for child in children(self.worker.pid):
                try:
                    arguments = Path(f'/proc/{child}/cmdline').read_bytes().split(b'\0')
                except OSError:
                    continue
                if self.test.encode() in arguments:
                    self.plugin = child
        return self.plugin

    def output(self):
        with open(self.path) as log:
            log.seek(self.offset)
            return log.read()

    def poll(self):
        """None while the worker and its test run; the test's verdict afterwards."""
        if self.finished is None:
            code = self.worker.poll()
            output = self.output()
            if code is not None:
                self.finished = code or 1
            elif 'test result: ok. 1 passed' in output:
                self.finished = 0
            elif 'test result: FAILED' in output or "panicked at" in output:
                self.finished = 1
        if self.finished is not None:
            self.returncode = self.finished
        return self.finished

    def stop(self):
        if self.worker.poll() is None:
            stopped = subprocess.run([self.binary, 'notify', 'stop'], env=self.env, cwd=ROOT,
                                     capture_output=True, text=True, timeout=45)
            if stopped.returncode != 0:
                for child in children(self.worker.pid):
                    os.kill(child, signal.SIGKILL)
                self.worker.send_signal(signal.SIGTERM)
        self.worker.wait(timeout=45)
        # The worker restored next must not start this smoke's plugin.
        if self.config.exists():
            self.config.write_text(re.sub(re.escape(MARK) + r'.*?' + re.escape(END) + r'\n', '',
                                          self.config.read_text(), flags=re.S))
        if self.restore:
            tmux_control.ensure_tmux_terminal(*self.restore)
            self.restore = None

    def terminate(self):
        self.stop()

    def wait(self, timeout=None):
        deadline = None if timeout is None else time.monotonic() + timeout
        while self.poll() is None:
            if deadline is not None and time.monotonic() > deadline:
                raise subprocess.TimeoutExpired(self.binary, timeout)
            time.sleep(0.05)
        code = self.finished
        self.stop()
        self.returncode = code
        return code
