#!/usr/bin/env python3
"""Proton Pass provider: an owned worker supervises the real vendetta-proton-pass
plugin with stand-ins for pass-cli, secret-tool, and busctl
(plugins/proton-pass/tests/fake.py). It runs, declares `secrets-pass` with
every method the worker's alone, refuses the owner's own calls to it, runs
nothing against pass-cli or the keyring before it is asked, and leaves the
token out of the worker's log.

Run after the itest build: python3 tests/proton_pass.py [--binary PATH].
Never runs the real pass-cli, reads a real keyring, or uses a user's worker.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import owned_worker
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
FAKE = ROOT / 'plugins/proton-pass/tests/fake.py'
TOKEN = 'pst_owned-fixture::fixture-key'
METHODS = ['status', 'search', 'describe', 'reveal', 'save']


def wait_for(predicate, message, timeout=30):
    deadline = time.monotonic() + timeout
    while not predicate():
        assert time.monotonic() < deadline, message
        time.sleep(.05)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    args = parser.parse_args()
    binary = args.binary.resolve()
    assert binary.is_file() and (binary.parent / 'vendetta-proton-pass').is_file(), \
        'Build the test binaries first'
    with tempfile.TemporaryDirectory(prefix='vendetta-proton-pass-') as temporary:
        temp = Path(temporary)
        for name in ('state', 'runtime', 'config', 'fake', 'bin'):
            (temp / name).mkdir(mode=0o700)
        (temp / 'state/vendetta').mkdir(mode=0o700)
        fake_root = temp / 'fake'
        (fake_root / 'fixtures.json').write_text(json.dumps(
            {'token': TOKEN, 'name': 'owned', 'shares': [], 'items': []}))
        (fake_root / 'keyring.json').write_text(json.dumps(
            {'attributes': {'application': 'vendetta', 'credential': 'proton-pass'}, 'token': TOKEN}))
        for tool in ('pass-cli', 'secret-tool', 'busctl'):
            wrapper = temp / 'bin' / tool
            wrapper.write_text(f'#!/bin/sh\nexec {sys.executable} {FAKE} {fake_root} {tool} "$@"\n')
            wrapper.chmod(0o700)
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE') and not key.startswith('PROTON_PASS_')
               and not key.lower().endswith('_proxy')}
        env.update(XDG_STATE_HOME=str(temp / 'state'), XDG_RUNTIME_DIR=str(temp / 'runtime'),
                   XDG_CONFIG_HOME=str(temp / 'config'),
                   PATH=f'{temp / "bin"}:{env.get("PATH", "")}',
                   # A bus no real keyring answers on; only the stand-in busctl reads it.
                   DBUS_SESSION_BUS_ADDRESS=f'unix:path={temp / "no-bus"}')
        config = temp / 'config.toml'
        config.write_text(f'[plugins.proton-pass]\npass_cli = "{temp / "bin/pass-cli"}"\n')
        log = temp / 'worker.log'
        notify = [str(binary), '--socket', str(temp / 'no-tmux/default'), '--config', str(config), 'notify']

        def status():
            return subprocess.run([*notify, 'status'], env=env, capture_output=True, text=True).stdout

        with owned_worker.worker(binary, temp / 'no-tmux/default', config, env, log):
            wait_for(lambda: 'proton-pass=running' in status(), f'The plugin never ran: {status()}')
            control = owned_worker.Control(env)

            def declared():
                services = control.call('services')['services']
                return next((service for service in services if service['name'] == 'secrets-pass'), None)

            wait_for(declared, 'secrets-pass was never declared')
            service = declared()
            assert service['plugin'] == 'proton-pass', service
            assert [method['name'] for method in service['methods']] == METHODS, service
            for method in service['methods']:
                assert method['callers'] == [], method
                assert method['deadline_ms'] == 60000, method
            print('PASS the worker runs it and it declares secrets-pass for the worker alone')

            for method in METHODS:
                error = control.call('service_call', {'service': 'secrets-pass', 'method': method, 'args': {}},
                                     error=True)
                assert error.startswith('service_refused'), error
            print('PASS the owner\'s own calls to it are refused')

            calls = fake_root / 'calls.jsonl'
            assert not calls.exists(), calls.read_text()
            print('PASS nothing ran against pass-cli or the keyring before the worker asked')

        logged = log.read_text(errors='replace')
        assert TOKEN not in logged and 'FAKE-STDERR-SENTINEL' not in logged, logged[-2000:]
        assert not (fake_root / 'violations').exists(), (fake_root / 'violations').read_text()
        print('PASS the worker\'s log holds no token')


if __name__ == '__main__':
    main()
