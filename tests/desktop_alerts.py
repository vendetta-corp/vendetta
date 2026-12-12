#!/usr/bin/env python3
"""Desktop alerts: an owned worker supervises the real vendetta-desktop-alerts
plugin with a stand-in notify-send first on PATH. A test alert is shown with its
title and escaped body, a notifier that fails or hangs makes `vendetta notify
test` fail after three bounded attempts and leaves no child running, a
restarted plugin replays nothing, one with no notifier is not running, and the
old `[notifications] desktop` key is refused.

Run after the itest build: python3 tests/desktop_alerts.py [--binary PATH].
Never shows a real notification or uses a user's worker, tmux server, or desktop.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

WAIT = int(os.environ.get('VENDETTA_TEST_DESKTOP_ALERTS_MS', '30000')) / 1000
# Each attempt's limit: 3 s, here 1.5 s (a loaded python3 fake still starts well within it),
# so a hung notifier costs the test 4.5 s, not 9.
ATTEMPT_MS = 1500

FAKE = '''#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path
here = Path(os.environ['FAKE_NOTIFY_DIR'])
with open(here / 'calls.jsonl', 'a') as calls:
    calls.write(json.dumps({'pid': os.getpid(), 'args': sys.argv[1:]}) + '\\n')
mode = (here / 'mode').read_text().strip()
if mode == 'hang':
    time.sleep(60)
sys.exit(0 if mode == 'ok' else 1)
'''


def wait_for(predicate, message, timeout=WAIT):
    deadline = time.monotonic() + timeout
    while not predicate():
        assert time.monotonic() < deadline, message
        time.sleep(.05)


def alive(pid):
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    stat = Path(f'/proc/{pid}/stat').read_text(errors='replace')
    return stat.rsplit(')', 1)[1].split()[0] != 'Z'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    args = parser.parse_args()
    binary = args.binary.resolve()
    assert binary.is_file() and (binary.parent / 'vendetta-desktop-alerts').is_file(), \
        'Build the test binaries first'
    with tempfile.TemporaryDirectory(prefix='vt-da-') as temporary:
        temp = Path(temporary)
        for name in ('state', 'runtime', 'config', 'fake'):
            (temp / name).mkdir(mode=0o700)
        (temp / 'state/vendetta').mkdir(mode=0o700)
        fake = temp / 'fake'
        (fake / 'notify-send').write_text(FAKE)
        (fake / 'notify-send').chmod(0o755)
        (fake / 'mode').write_text('ok')
        calls_file = fake / 'calls.jsonl'
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE', 'DBUS_SESSION_BUS_ADDRESS')}
        env.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'),
                   XDG_CONFIG_HOME=str(temp / 'config'), FAKE_NOTIFY_DIR=str(fake),
                   PATH=f'{fake}:{os.environ["PATH"]}', VENDETTA_TEST_NOTIFY_ATTEMPT_MS=str(ATTEMPT_MS))
        config = temp / 'config.toml'
        config.write_text('[plugins.desktop-alerts]\n')
        log = temp / 'worker.log'
        socket = temp / 'no-tmux/default'
        notify = [str(binary), '--socket', str(socket), '--config', str(config), 'notify']

        def calls():
            if not calls_file.exists():
                return []
            return [json.loads(line) for line in calls_file.read_text().splitlines()]

        def status(environment=env):
            return subprocess.run([*notify, 'status'], env=environment, capture_output=True,
                                  text=True).stdout

        def test(environment=env):
            return subprocess.run([*notify, 'test'], env=environment, capture_output=True,
                                  text=True, timeout=90)

        with owned_worker.worker(binary, socket, config, env, log):
            wait_for(lambda: 'desktop-alerts=running' in status(), f'The plugin never ran: {status()}')
            sent = test()
            assert sent.returncode == 0, (sent.stdout, sent.stderr)
            [call] = calls()
            assert call['args'] == ['--app-name=vendetta', '--expire-time=10000', '--',
                                    'Vendetta · Test notification',
                                    'Notification delivery is working.'], call
            print('PASS a test alert reaches notify-send with its title and body')

            (fake / 'mode').write_text('fail')
            before = len(calls())
            failed = test()
            assert failed.returncode != 0, (failed.stdout, failed.stderr)
            assert 'Notification test failed for desktop-alerts' in failed.stderr, failed.stderr
            assert len(calls()) == before + 3, f'three attempts, not {len(calls()) - before}'
            print('PASS a failing notifier fails notify test after three attempts')

            (fake / 'mode').write_text('hang')
            before = len(calls())
            started = time.monotonic()
            failed = test()
            elapsed = time.monotonic() - started
            assert failed.returncode != 0 and 'desktop-alerts' in failed.stderr, failed.stderr
            hung = calls()[before:]
            assert len(hung) == 3, hung
            assert elapsed < 3 * ATTEMPT_MS / 1000 + 6, f'attempts are {ATTEMPT_MS} ms each, took {elapsed:.1f} s'
            wait_for(lambda: not any(alive(call['pid']) for call in hung),
                     'a hung notifier outlived its attempt')
            print('PASS a hung notifier is killed after its time per attempt')

            # Restarting the plugin shows nothing that was due before it started.
            (fake / 'mode').write_text('ok')
            [old] = plugins(temp)
            os.kill(int(old), 15)
            wait_for(lambda: plugins(temp) not in ([], [old]) and 'desktop-alerts=running' in status(),
                     f'The plugin never came back: {status()}', timeout=2 * WAIT)
            before = len(calls())
            sent = test()
            assert sent.returncode == 0, (sent.stdout, sent.stderr)
            assert len(calls()) == before + 1, 'an old alert was replayed after a restart'
            print('PASS a restarted plugin replays nothing and shows the next alert')

        # With no notifier on PATH the plugin is not running, and notify test says so.
        bare = dict(env, PATH=os.pathsep.join(
            part for part in os.environ['PATH'].split(os.pathsep)
            if not (Path(part) / 'notify-send').exists()))
        with owned_worker.worker(binary, socket, config, bare, log):
            wait_for(lambda: 'Notification worker running' in status(bare), status(bare))
            failed = test(bare)
            assert failed.returncode != 0 and 'desktop-alerts' in failed.stderr, failed.stderr
            print('PASS with no notify-send the plugin is not running and notify test fails')
        logged = log.read_text(errors='replace')
        assert 'Desktop alerts need notify-send on PATH' in logged, logged[-2000:]
        assert 'vendetta-desktop-alerts: notify-send failed' in logged, logged[-2000:]

        # The old key is gone: the config is refused until it is edited.
        config.write_text('[notifications]\ndesktop = true\n')
        refused = test()
        assert refused.returncode != 0 and 'desktop' in refused.stderr, refused.stderr
        print('PASS [notifications] desktop is refused')
    print('PASS desktop alerts')


def plugins(temp):
    """The plugin processes the owned worker runs, by their state directory."""
    found = []
    for pid in subprocess.run(['pgrep', '-f', 'vendetta-desktop-alerts'], capture_output=True,
                              text=True).stdout.split():
        try:
            if Path(f'/proc/{pid}/exe').resolve().name == 'vendetta-desktop-alerts' \
                    and str(temp).encode() in Path(f'/proc/{pid}/environ').read_bytes():
                found.append(pid)
        except OSError:
            pass
    return found


if __name__ == '__main__':
    main()
