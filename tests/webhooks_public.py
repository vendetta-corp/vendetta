#!/usr/bin/env python3
"""Webhooks' public path: an owned worker runs the real vendetta-webhooks and
vendetta-tailscale plugins, Tailscale the stand-in (tests/stand_in_instances.py).

Checks: with `webhooks` in the Tailscale plugin's `public`, its `/hooks` is
published with Funnel while it runs, and unpublished once it is turned off.
No network.

Usage, after cargo build --profile itest --locked: tests/webhooks_public.py
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402,F401  (own terminal; stops this test's processes)
from app_transport import wait_for  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures.waiting import free_port  # noqa: E402

HERE = Path(__file__).resolve().parent
BINARY = build.BIN / 'vendetta'
WEBHOOKS = BINARY.parent / 'vendetta-webhooks'
TAILSCALE = BINARY.parent / 'vendetta-tailscale'


def main():
    assert BINARY.exists() and WEBHOOKS.exists() and TAILSCALE.exists(), \
        'Build first: cargo build --profile itest --locked'
    with tempfile.TemporaryDirectory(prefix='vt-wp-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'VENDETTA')) or key == 'VENDETTA_TEST_HARNESS_HOME'}
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        # The stand-in keeps its node in this test's folder.
        (root / 'bin').mkdir()
        for program in ('tailscale', 'curl'):
            (root / 'bin' / program).symlink_to(HERE / 'stand_in_instances.py')
        env['VENDETTA_INSTANCE_ROOT'] = str(root / 'instances')
        env['OWNED_HOOK'] = 'owned-hook-secret-0123456789'
        listen = free_port()
        tmux = root / 'tmux.sock'
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        common = (f'[plugins.terminal-tmux]\nsocket = "{tmux}"\n'
                  f'[plugins.tailscale]\ncommand = ["{TAILSCALE}"]\ntailscale = ["{root}/bin/tailscale"]\n'
                  f'curl = "{root}/bin/curl"\npublic = ["webhooks"]\n')
        config.write_text(common + f'[plugins.webhooks]\ncommand = ["{WEBHOOKS}"]\nlisten = "127.0.0.1:{listen}"\n'
                          '[plugins.webhooks.hooks.owned]\nschedule = "owned"\nsecret = { env = "OWNED_HOOK" }\n')
        command = [str(BINARY), '--socket', str(tmux), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(command + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)

        def funnels():
            path = root / 'log.jsonl'
            lines = path.read_text().splitlines() if path.exists() else []
            return [line for line in map(json.loads, lines) if line[:2] == ['tailscale', 'funnel'] and '/hooks' in line]

        try:
            published = ['tailscale', 'funnel', '--bg', '--https=8443', '--set-path', '/hooks',
                         f'http://127.0.0.1:{listen}/hooks']
            wait_for(lambda: published in funnels(), 'its path published with Funnel', timeout=60)
            print('PASS its path is published with Funnel while it runs')
            config.write_text(common)
            wait_for(lambda: any(line[-1] == 'off' for line in funnels()),
                     'its path unpublished once it is off', timeout=60)
            print('PASS turned off, its path is unpublished')
        except BaseException:
            log.flush()
            print((root / 'worker.log').read_text()[-4000:], funnels())
            raise
        finally:
            subprocess.run(command + ['stop'], env=env, capture_output=True, timeout=30)
            try:
                worker.wait(timeout=30)
            except subprocess.TimeoutExpired:
                worker.kill()
                worker.wait()


if __name__ == '__main__':
    main()
