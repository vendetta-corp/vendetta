#!/usr/bin/env python3
"""A coordinator's `{ secret }` references (#346), on an owned coordinator and an
owned worker with the stand-in password manager (tests/stand_in_secrets.py).

`coordinator.toml`'s `[plugins.ntfy]` names its token as a reference and posts to a
loopback stand-in ntfy server; its `[plugins.webhooks]` hook names its secret as one. Checks: the Master's worker
lists the reference as `coordinator-ntfy`'s, waiting for the owner; nothing is read
before; an agent's `vendetta secret confirm` shows it on a card in its chat, which the
owner confirms there; the coordinator's ntfy then pushes with the value, and its hook
takes a request signed with its secret and refuses another; the worker's
own plugins read none of it; the read is audited as `coordinator-ntfy`'s; and nothing
in either's state or logs holds the value.

Usage: tests/coordinator_secrets.py
"""
import http.client
import json
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import secrets_world  # noqa: E402
import owned_worker  # noqa: E402
from secrets_world import BINARY, sha, wait  # noqa: E402
from secrets_config import Ntfy  # noqa: E402
from fixtures import waiting  # noqa: E402
import stand_in_secrets as fake  # noqa: E402

NTFY_REF = 'test://Personal/ntfy'
HOOK_REF = 'test://Personal/Bank'
PENDING_EXIT = 75


def post(port, token):
    connection = http.client.HTTPConnection('127.0.0.1', port, timeout=15)
    try:
        connection.request('POST', '/hooks/deploy', body=b'{}', headers={'Authorization': f'Bearer {token}'})
        return connection.getresponse().status
    except OSError:
        return None
    finally:
        connection.close()


def main():
    ntfy = Ntfy()
    world = secrets_world.World('coordinator-secrets')
    coordinator = None
    code = 1
    try:
        world.start()
        agent = world.agent('c1', 'alpha')
        root = world.root / 'coordinator'
        env = {**world.env, 'XDG_STATE_HOME': str(root / 'state'), 'XDG_CONFIG_HOME': str(root / 'config'),
               'VENDETTA_NTFY_ALLOW_LOCAL_HTTP': '1', 'VENDETTA_TEST_WEBHOOKS_REREAD_MS': '200'}
        (root / 'config/vendetta').mkdir(parents=True)
        port, hooks_port = waiting.free_port(), waiting.free_port()
        (root / 'config/vendetta/coordinator.toml').write_text(
            f'[coordinator]\nlisten = "127.0.0.1:{port}"\n'
            f'[plugins.ntfy]\nurl = "http://127.0.0.1:{ntfy.port}/owned-topic"\n'
            f'token = {{ secret = "{NTFY_REF}" }}\n'
            f'[plugins.webhooks]\nlisten = "127.0.0.1:{hooks_port}"\n'
            f'[plugins.webhooks.hooks.deploy]\nschedule = "deploy"\nsecret = {{ secret = "{HOOK_REF}" }}\n')
        log = open(world.root / 'coordinator.log', 'ab')
        coordinator = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(env), stdout=log, stderr=log,
                                       stdin=subprocess.DEVNULL)
        invited = wait(lambda: (lambda done: done.returncode == 0 and done)(subprocess.run(
            [str(BINARY), 'coordinator', 'invite'], env=env, capture_output=True, text=True, timeout=30)),
            'the coordinator did not invite', timeout=60)
        joined = subprocess.run([str(BINARY), '--config', str(world.config), 'coordinator', 'join',
                                 f'http://127.0.0.1:{port}', invited.stdout.strip(), '--name', 'w'],
                                env=world.env, capture_output=True, text=True, timeout=60, stdin=subprocess.DEVNULL)
        assert joined.returncode == 0, (joined.stdout, joined.stderr)
        wait(lambda: world.owner('coordinator_status')['state'] == 'linked', 'the worker did not link', timeout=60)

        def named():
            pending = world.owner('secret_policy').get('config_pending') or {}
            return {(ref['plugin'], tuple(ref['path']), ref['reference'], ref['new'])
                    for ref in pending.get('references', [])}

        def waits():
            wanted = {('coordinator-ntfy', ('token',), NTFY_REF, True),
                      ('coordinator-webhooks', ('hooks', 'deploy', 'secret'), HOOK_REF, True)}
            found = wait(lambda: wanted <= named() and named(),
                         lambda: f'the coordinator\'s references never reached the worker: {named()}', timeout=60)
            assert all(plugin.startswith('coordinator-') for plugin, *_ in found), found
            # The coordinator starts its webhooks plugin on its own: wait until it listens.
            status = wait(lambda: post(hooks_port, fake.value(HOOK_REF)), 'the coordinator\'s hook never listened',
                          timeout=60)
            assert status == 503, f'the hook took a secret not confirmed yet: {status}'
            assert not fake.calls(world.vault, 'reveal'), 'a value was read before confirmation'
        world.check("the coordinator's reference waits for the owner on the worker that reads its secrets", waits)

        def card():
            result = agent.cli('confirm', '--wait', '1')
            assert result['code'] == PENDING_EXIT, world.redact(result)
            [asked] = world.requests()
            assert asked['access'] == 'confirm', asked
            titles = [change['title'] for change in asked['confirm']['changes']]
            assert 'coordinator-ntfy · token' in titles, titles
            assert 'coordinator-webhooks · hooks.deploy.secret' in titles, titles
            world.owner('secret_decide', {'request': asked['id'], 'allow': True})
            assert not world.owner('secret_policy').get('config_pending'), 'confirming left it pending'
            result = agent.cli('confirm', '--request', asked['id'])
            assert result['code'] == 0, world.redact(result)
        world.check("an agent's secret confirm shows it on a card in its chat, where the owner confirms it", card)

        def pushes():
            tested = world.owner('test_notification', {})
            delivered = {delivery.get('plugin'): delivery.get('delivered') for delivery in tested['deliveries']}
            assert delivered.get('coordinator-ntfy') is True, world.redact(tested)
            wait(lambda: sha('Bearer ' + fake.value(NTFY_REF)) in ntfy.authorizations(),
                 lambda: f'the coordinator\'s ntfy never pushed with the token: {ntfy.authorizations()}',
                 timeout=60)
            [entry, *_] = [entry for entry in world.audit() if entry['action'] == 'reveal' and entry['outcome'] == 'ok'
                           and entry['actor'].get('name') == 'coordinator-ntfy']
            assert entry['actor'].get('kind') == 'plugin' and entry['actor'].get('path') == ['token'], entry
            assert entry['granted'] == {'by': 'config'}, entry
        world.check("the coordinator's ntfy then pushes with the value, audited as coordinator-ntfy's", pushes)

        def hook():
            wait(lambda: post(hooks_port, fake.value(HOOK_REF)) == 202,
                 'the coordinator\'s hook never took a request signed with its secret', timeout=60)
            assert post(hooks_port, 'a-wrong-secret-of-length') == 401
        world.check("the coordinator's hook takes a request with its confirmed secret and refuses another", hook)

        def nothing_kept():
            assert world.leaks({}) == [], world.leaks({})
            value = fake.value(NTFY_REF).encode()
            held = [str(path) for path in root.rglob('*') if path.is_file() and value in path.read_bytes()]
            log.flush()
            if value in (world.root / 'coordinator.log').read_bytes():
                held.append('coordinator.log')
            assert not held, held
        world.check("no value is kept in the worker's or the coordinator's state or logs", nothing_kept)
        code = world.summary()
    finally:
        if coordinator is not None and coordinator.poll() is None:
            coordinator.terminate()
            coordinator.wait(timeout=60)
        ntfy.server.shutdown()
        world.close()
    sys.exit(code)


if __name__ == '__main__':
    main()
