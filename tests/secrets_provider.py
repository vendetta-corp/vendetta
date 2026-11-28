#!/usr/bin/env python3
"""The stand-in password manager (tests/stand_in_secrets.py) keeps the
provider contract, on an owned worker, so the secrets tests can trust it.

Two copies run: `fake-secrets` (scheme `test`) as the tests use it, and
`open-secrets` (scheme `open`, `--open`) that this test calls directly.
Checks: the worker lists `secrets-test` for itself alone and refuses anyone
else; services wait for `hold`; `status`, `search`, `describe`, `reveal`, and
`save` answer as docs/protocol.md "Secrets" says, with its error codes; the
`state` file locks it and signs it out; and its call log holds no value.

Usage: tests/secrets_provider.py
"""
import os
from pathlib import Path
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import stand_in_secrets as fake  # noqa: E402
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
GITHUB = 'vt-fixture-github-Q7rX2mPz9LwK4nB8'


def main():
    assert BINARY.exists(), f'Build first: {build.BUILD}'
    root = Path(tempfile.mkdtemp(prefix='vendetta-secrets-provider-'))
    try:
        for name in ('state', 'run'):
            (root / name).mkdir(mode=0o700)
        closed, opened = root / 'closed', root / 'open'
        closed.mkdir()
        (closed / 'hold').write_text('')
        config = root / 'config.toml'
        config.write_text(fake.table(closed) + fake.table(opened, plugin='open-secrets', scheme='open',
                                                            open=True))
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('TMUX', 'VENDETTA', 'PROTON_PASS')) and key != 'DBUS_SESSION_BUS_ADDRESS'}
        env.update(XDG_STATE_HOME=str(root / 'state'), XDG_RUNTIME_DIR=str(root / 'run'),
                   VENDETTA_CONFIG=str(config))
        log = root / 'worker.log'
        with owned_worker.worker(BINARY, root / 'tmux.sock', config, env, log):
            control = owned_worker.Control(env, 'secrets-provider-test')
            waiting.wait(lambda: (opened / 'ready').exists(),
                         lambda: f'The open stand-in did not start:\n{log.read_text()[-2000:]}')
            # Other plugins' services (claude-shared) are not this test's.
            names = [service['name'] for service in control.call('services')['services']
                     if service['name'].startswith('secrets-')]
            assert names == ['secrets-open'], names
            (closed / 'hold').unlink()
            waiting.wait(lambda: (closed / 'ready').exists(), 'The held stand-in did not start')
            services = {service['name']: service for service in control.call('services')['services']}
            test = services['secrets-test']
            assert test['plugin'] == 'fake-secrets', test
            assert {method['name']: method['callers'] for method in test['methods']} == {
                name: [] for name in ('status', 'search', 'describe', 'reveal', 'save')}, test
            refused = control.call('service_call', {'service': 'secrets-test', 'method': 'status'}, error=True)
            assert 'service_refused' in refused, refused
            print('PASS the worker lists secrets-test for itself alone, once `hold` is gone')

            def call(method, args=None, error=False):
                return control.call('service_call', {'service': 'secrets-open', 'method': method,
                                                     'args': args or {}}, error=error)

            status = call('status')
            assert status['name'] == 'Fixture Vault' and status['state'] == 'ready', status
            assert {vault['name'] for vault in status['vaults']} == {'Agents', 'Personal', 'Shared', 'Twin'}
            assert not next(vault for vault in status['vaults'] if vault['name'] == 'Shared')['writable']
            found = call('search', {'query': 'github', 'limit': 10})['items']
            assert [item['title'] for item in found] == ['GitHub PAT'], found
            assert found[0] == {'id': 'i-github', 'vault': {'id': 'v-agents', 'name': 'Agents'},
                                'title': 'GitHub PAT', 'kind': 'login', 'fields': ['password'],
                                'username': 'fixture-bot', 'urls': ['https://github.com']}, found
            assert call('search', {'query': 'example.invalid', 'vaults': ['v-shared'], 'limit': 10})[
                'items'][0]['title'] == 'Team wiki'
            assert len(call('search', {'query': '', 'limit': 3})['items']) == 3
            assert call('search', {'query': 'bank', 'vaults': ['v-agents'], 'limit': 10})['items'] == []
            assert call('search', {'query': '', 'vaults': [], 'limit': 10})['items'] == [], \
                'no vaults searched every vault'
            print('PASS status lists the vaults, and search matches titles, usernames, and URLs, '
                  'in the vaults named, metadata only')

            described = call('describe', {'reference': 'open://Agents/GitHub PAT'})
            assert described['field'] == 'password' and described['item']['id'] == 'i-github', described
            assert call('describe', {'reference': 'open://v-agents/i-npm/token'})['item']['title'] == 'npm'
            assert call('describe', {'reference': 'open://Agents/CI%2FCD'})['item']['id'] == 'i-slash'
            assert call('describe', {'reference': 'open://v-twin-1/Token'})['item']['id'] == 'i-twin'
            for reference, code in (('open://Agents/Duplicate', 'secrets_ambiguous'),
                                    ('open://Twin/Token', 'secrets_ambiguous'),
                                    ('open://Agents/npm', 'secrets_no_field'),
                                    ('open://Agents/Nothing', 'secrets_not_found'),
                                    ('open://Nowhere/npm', 'secrets_not_found'),
                                    ('test://Agents/GitHub PAT', 'secrets_not_found')):
                assert call('describe', {'reference': reference}, error=True).startswith(code), reference
            print('PASS describe resolves names, ids, and %2F, refuses an ambiguous vault or item, '
                  'and names a missing field')

            revealed = call('reveal', {'vault': 'v-agents', 'item': 'i-github', 'field': 'password',
                                       'reason': 'fixture check'})
            assert revealed == {'value': GITHUB}, 'reveal gave another value'
            assert fake.value('test://Agents/GitHub PAT') == GITHUB
            assert call('reveal', {'vault': 'v-agents', 'item': 'i-big', 'field': 'password',
                                   'reason': 'x'}, error=True).startswith('secrets_too_large')
            assert call('reveal', {'vault': 'v-agents', 'item': 'i-npm', 'field': 'password',
                                   'reason': 'x'}, error=True).startswith('secrets_no_field')
            assert call('reveal', {'vault': 'v-personal', 'item': 'i-github', 'field': 'password',
                                   'reason': 'x'}, error=True).startswith('secrets_not_found')
            print('PASS reveal answers the value by ids, and refuses one over 16 KiB')

            minted = 'vt-fixture-minted-Lq3Zr8Tw1Vy6Hc0P'
            saved = call('save', {'vault': 'v-agents', 'title': 'CI token', 'fields': {'password': minted},
                                  'note': 'expires 2027-01-01', 'reason': 'fixture save'})['item']
            assert saved['id'] == 'i-saved-1' and saved['vault']['name'] == 'Agents', saved
            assert call('describe', {'reference': 'open://Agents/CI token'})['item']['id'] == 'i-saved-1'
            assert call('reveal', {'vault': 'v-agents', 'item': 'i-saved-1', 'field': 'password',
                                   'reason': 'x'})['value'] == minted, 'the saved item reads back another value'
            again = call('save', {'vault': 'v-agents', 'title': 'CI token', 'fields': {'password': 'other-x'},
                                  'reason': 'x'})['item']
            assert again['id'] == 'i-saved-2', again
            assert call('save', {'vault': 'v-shared', 'title': 't', 'fields': {'password': 'p-x'},
                                 'reason': 'x'}, error=True).startswith('secrets_read_only')
            assert call('save', {'vault': 'v-agents', 'title': 't', 'fields': {'password': 'y' * 17000},
                                 'reason': 'x'}, error=True).startswith('secrets_too_large')
            print('PASS save makes a new item each time, read back by name, and refuses a read-only vault '
                  'or a value over 16 KiB')

            for state, code in (('locked', 'secrets_locked'), ('signed_out', 'secrets_signed_out'),
                                ('error', 'secrets_failed')):
                fake.set_state(opened, state)
                status = call('status')
                assert status['state'] == state and status['vaults'] == [], status
                assert call('search', {'query': 'x', 'limit': 1}, error=True).startswith(code), state
            fake.set_state(opened, 'ready')
            assert call('status')['state'] == 'ready'
            print('PASS the state file locks it, signs it out, and fails it, and status says so')

            reveals = fake.calls(opened, 'reveal')
            assert reveals[0]['args']['reason'] == 'fixture check' and reveals[0]['caller'] == {'kind': 'any'}
            saves = fake.calls(opened, 'save')
            assert saves[0]['args']['fields']['password']['bytes'] == len(minted), saves
            secrets = {**fake.values(), 'minted': minted}
            assert fake.leaks([opened / 'calls.jsonl', root / 'state', log], secrets) == [], \
                fake.leaks([opened / 'calls.jsonl', root / 'state', log], secrets)
            control.close()
            print('PASS its call log names reasons and callers, never a value')
    finally:
        if os.environ.get('SECRETS_KEEP'):
            print('kept', root)
        else:
            shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
