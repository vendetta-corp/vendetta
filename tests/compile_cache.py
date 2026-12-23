#!/usr/bin/env python3
"""A compile cache that stopped answering holds no build.

A stand-in `sccache` takes the real one's place: its server takes connections and answers them
until it is told to hang, its client waits for the answer, as sccache's does. tests/slot gives a
build the cache while its server answers, and builds without it, saying so in one line, when it
does not; so does a compile whose server goes away under it. The unit tests/slot installs beside
the server's (vendetta-sccache-watch.service) kills a server that does not answer and starts it anew.

Run: python3 tests/compile_cache.py
"""

import os
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LINE = 'tests/slot: the compile cache (sccache) does not answer; building without it'

# PORT is the server's; HANG, a file: the number of clients the server leaves without an answer.
# ASKED gets a line per answer. The client reports with no server too, as sccache's does.
SCCACHE = f'''#!{sys.executable}
import os, signal, socket, sys
port, hang = int(os.environ['PORT']), os.environ['HANG']
if os.environ.get('SCCACHE_START_SERVER'):
    # The clean-up after a check spares what is called so: it ends itself if the test cannot.
    signal.alarm(120)
    if os.path.exists('/proc/self/comm'):
        with open('/proc/self/comm', 'w') as comm:
            comm.write('sccache')
    listener = socket.create_server(('127.0.0.1', port))
    held = []
    while True:
        client, _ = listener.accept()
        if os.path.exists(hang):
            held.append(client)
            with open(hang) as file:
                left = int(file.read()) - 1
            if left:
                with open(hang + '.new', 'w') as file:
                    file.write(str(left))
                os.replace(hang + '.new', hang)
            else:
                os.unlink(hang)
            continue
        with open(os.environ['ASKED'], 'a') as asked:
            asked.write('asked\\n')
        client.sendall(b'{{"stats": 1}}')
        client.close()
if sys.argv[1] == '--start-server':
    sys.exit(2)
try:
    client = socket.create_connection(('127.0.0.1', port))
except ConnectionRefusedError:
    print('{{"stats": 0}}')
else:
    print(client.recv(100).decode())
'''


def script(path, text):
    path.write_text(text)
    path.chmod(0o755)
    return path


def until(what, ready, seconds=30):
    deadline = time.monotonic() + seconds
    while not ready():
        assert time.monotonic() < deadline, f'not in {seconds} s: {what}'
        time.sleep(0.02)


def answers(port):
    try:
        socket.create_connection(('127.0.0.1', port), timeout=1).close()
        return True
    except OSError:
        return False


def slot(env):
    """The cache tests/slot gives a build, what it said, and how long it took."""
    started = time.monotonic()
    done = subprocess.run([str(ROOT / 'tests/slot'), 'sh', '-c', 'echo "$VENDETTA_SCCACHE|$RUSTC_WRAPPER"'],
                          cwd=env['HOME'], env=env, capture_output=True, text=True, timeout=60)
    assert done.returncode == 0, done
    cache, wrapper = done.stdout.strip().split('|')
    assert wrapper == str(ROOT / 'tests/fixtures/rustc-wrapper'), done.stdout
    return cache, done.stderr.splitlines(), time.monotonic() - started


def check_slot(env, sccache, hang):
    with subprocess.Popen([str(sccache)], env={**env, 'SCCACHE_START_SERVER': '1'}) as server:
        try:
            until('the stand-in serves', lambda: answers(int(env['PORT'])))
            cache, said, _ = slot(env)
            assert (cache, said) == (str(sccache), []), (cache, said)
            hang.write_text('1000')
            cache, said, took = slot(env)
            assert (cache, said) == ('', [f'{LINE}; if it stays so, end it: '
                                          f'kill -KILL $(lsof -ti tcp:{env["PORT"]} -sTCP:LISTEN)']), (cache, said)
            assert 4 < took < 30, took
        finally:
            server.kill()
            hang.unlink(missing_ok=True)
    print('PASS tests/slot builds with a cache that answers, without one that hangs, and says so')


def check_wrapper(env, temp):
    """A compile whose cache fails under it is rustc's own; rustc's failure is passed on once."""
    rustc = script(temp / 'rustc', '#!/bin/sh\necho "rustc $*"\n')
    failed = ('cache\nrustc --crate-name dep', 'rustc-wrapper: the compile cache failed; compiling without it')
    for code, out, err in ((0, 'cache', ''), (1, 'cache', ''), (101, 'cache', ''),
                           *((code, *failed) for code in (2, 253, 254))):
        cache = script(temp / 'cache', f'#!/bin/sh\necho cache\nexit {code}\n')
        done = subprocess.run([str(ROOT / 'tests/fixtures/rustc-wrapper'), str(rustc), '--crate-name', 'dep'],
                              env={**env, 'VENDETTA_SCCACHE': str(cache)}, capture_output=True, text=True, timeout=30)
        assert (done.stdout.strip(), done.stderr.strip()) == (out, err), done
        assert done.returncode == (0 if err else code), done
    # The unit's server is away: sccache is not asked, as it would start one of the build's own.
    done = subprocess.run([str(ROOT / 'tests/fixtures/rustc-wrapper'), str(rustc), 'dep'], capture_output=True,
                          text=True, timeout=30, env={**env, 'VENDETTA_SCCACHE': str(cache),
                                                      'VENDETTA_SCCACHE_PORT': env['PORT']})
    assert (done.returncode, done.stdout, done.stderr) == (0, 'rustc dep\n', ''), done
    print('PASS a compile whose cache goes away is compiled by rustc itself')


def check_watch(env, temp, hang):
    """The watching unit's own command line, as systemd would run it, asking sooner than each minute."""
    tools, called = temp / 'tools', temp / 'called'
    tools.mkdir()
    script(tools / 'systemctl', f'#!/bin/sh\necho "$*" >> {called}\n')
    env = {**env, 'PATH': f'{tools}:{env["PATH"]}'}
    config = temp / 'config'
    subprocess.run([str(ROOT / 'tests/slot'), 'true'], cwd=temp, capture_output=True, timeout=60, check=True, env={
        **{name: value for name, value in env.items() if name not in ('SCCACHE_SERVER_PORT', 'VENDETTA_SLICE')},
        'XDG_CONFIG_HOME': str(config), 'VENDETTA_IN_SLICE': '1'})
    assert '--user restart vendetta-sccache-watch.service' in called.read_text().splitlines(), called.read_text()
    unit = (config / 'systemd/user/vendetta-sccache-watch.service').read_text().splitlines()
    command = dict(line.split('=', 1) for line in unit if '=' in line)['ExecStart']
    for real, ours in (('sleep 60', 'sleep 0.1'), ('timeout 10', 'timeout 1'), (':4226 ', f':{env["PORT"]} ')):
        assert command.count(real) == 1, command
        command = command.replace(real, ours)
    asked = Path(env['ASKED'])
    asked.unlink(missing_ok=True)
    called.unlink()
    with subprocess.Popen([env['SCCACHE'], '--serve'], env={**env, 'SCCACHE_START_SERVER': '1'}) as server:
        watch = subprocess.Popen([word.replace('$$', '$') for word in shlex.split(command)], env=env,
                                 start_new_session=True)
        try:
            until('the watch asks', lambda: asked.exists())
            # Two asks in a row without an answer, as on a busy machine, end nothing.
            hang.write_text('2')
            until('the server hung twice', lambda: not hang.exists())
            before = len(asked.read_text().split())
            until('the watch asks on', lambda: len(asked.read_text().split()) > before + 2)
            assert server.poll() is None and not called.exists(), server.returncode
            hang.write_text('1000')
            assert server.wait(timeout=60) == -signal.SIGKILL, server.returncode
            until('the unit starts anew', called.exists)
            assert called.read_text() == '--user restart vendetta-sccache.service\n', called.read_text()
        finally:
            os.killpg(watch.pid, signal.SIGKILL)
            watch.wait()
            server.kill()
            hang.unlink(missing_ok=True)
    print('PASS the watch keeps a server that answers, or misses two asks, and ends one that hangs')


def main():
    temp = Path(tempfile.mkdtemp(prefix='vt-cache-'))
    try:
        tools = temp / 'bin'
        tools.mkdir()
        sccache = script(tools / 'sccache', SCCACHE)
        with socket.create_server(('127.0.0.1', 0)) as free:
            port = free.getsockname()[1]
        hang = temp / 'hang'
        env = {**os.environ, 'PATH': f'{tools}:{os.environ["PATH"]}', 'HOME': str(temp), 'VENDETTA_SLICE': '0',
               'VENDETTA_SLOT_LOCKS': str(temp / 'locks'), 'PORT': str(port), 'SCCACHE_SERVER_PORT': str(port),
               'SCCACHE': str(sccache), 'HANG': str(hang), 'ASKED': str(temp / 'asked')}
        for name in ('RUSTC_WRAPPER', 'VENDETTA_SCCACHE', 'VENDETTA_SLOT_HELD', 'VENDETTA_PORTABLE', 'OUT_DIR',
                     'VENDETTA_SCCACHE_PORT'):
            env.pop(name, None)
        check_slot(env, sccache, hang)
        check_wrapper(env, temp)
        if sys.platform.startswith('linux'):
            check_watch(env, temp, hang)
    finally:
        shutil.rmtree(temp, ignore_errors=True)
    return 0


if __name__ == '__main__':
    sys.exit(main())
