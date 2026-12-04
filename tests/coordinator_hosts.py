#!/usr/bin/env python3
"""Hosts a worker makes, on the coordinator's side, owned processes only: an
owned coordinator and owned workers, fixture values only. A worker asks an
invite for its own host only, over its link; the host joining with it is
marked the worker's, listed and removed by it alone; the host makes no hosts,
is sealed no synced credential, and holds no lease."""
import contextlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile

import owned_worker
import coordinator as base
from coordinator_credentials import Link, sync
from fixtures import waiting  # noqa: E402

BINARY = base.BINARY


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    value = 'fixture-credential-' + secrets.token_hex(12)
    with tempfile.TemporaryDirectory(prefix='vt-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)
        environ = {k: v for k, v in os.environ.items() if k not in ('TMUX', 'TMUX_PANE')}

        def environment(name):
            env = {**environ, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'), 'VENDETTA_TEST_COORDINATOR_POLL_MS': '200'}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        (temp / 'coordinator/config/vendetta/coordinator.toml').write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        log = open(temp / 'coordinator.log', 'ab')
        process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=coordinator_env, stdout=log, stderr=log)
        stack.callback(lambda: (process.terminate(), process.wait(timeout=30)))
        control = base.Coordinator(coordinator_env, 'hosts-test')
        url = f'http://127.0.0.1:{port}'

        def invite():
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            assert invited.returncode == 0, invited
            return invited.stdout.strip()

        def start(name, code, run=True):
            """A joined worker; without `run`, only enrolled, so this test's raw
            links as it never race its own."""
            env = environment(name)
            config = temp / name / 'worker.toml'
            config.write_text(f'icons = "text"\n[plugins.terminal-tmux]\nsocket = {str(temp / name / "tmux.sock")!r}\n')
            worker = dict(env=env, config=config, name=name)
            if run:
                worker['process'] = stack.enter_context(owned_worker.worker(
                    BINARY, str(temp / name / 'tmux.sock'), config, env, temp / f'{name}.log'))
                worker['control'] = owned_worker.Control(env, f'test-{name}')
            # The host asks for another name: its invite's wins.
            joined = base.cli(env, config, 'coordinator', 'join', url, code, '--name', 'other' if name == 'lab' else name)
            assert joined.returncode == 0, joined
            enrolled = json.loads((temp / name / 'state/vendetta/coordinator/enrollment.json').read_text())
            worker['id'], worker['token'] = enrolled['worker_id'], enrolled['token']
            if run:
                waiting.wait(lambda: worker['control'].call('coordinator_status')['state'] == 'linked',
                             f'{name} did not link', 30)
            return worker

        a = start('a', invite(), run=False)
        b = start('b', invite())
        c = start('c', invite(), run=False)
        build = base.build_of(b['env'])

        class Calls:
            """A worker's link calls, each on a link of its own: an idle raw link
            answers no pings, so it is never kept."""

            def __init__(self, worker):
                self.worker = worker

            def call(self, method, params):
                link = Link(port, self.worker['id'], self.worker['token'], build)
                try:
                    return link.call(method, params)
                finally:
                    link.close()

        link_a = Calls(a)

        # A worker asks an invite for its own host only.
        other = link_a.call('coordinator_invite_for', {'name': 'lab', 'provisioned_by': c['id']})
        assert 'error' in other and 'own host' in other['error'], other
        invited = link_a.call('coordinator_invite_for', {'name': 'lab', 'provisioned_by': a['id']})
        code = invited['result']['code']
        assert code and code not in (temp / 'coordinator.log').read_text(errors='replace')
        # Only a worker's link serves it, never the coordinator's own socket.
        control.call('coordinator_invite_for', {'name': 'x', 'provisioned_by': a['id']}, error=True)
        print('PASS a worker gets an invite for its own host only, over its link')

        # The host joins with it, under the name asked, and is A's.
        lab = start('lab', code, run=False)
        listing = link_a.call('coordinator_provisioned', {})['result']['workers']
        assert [(w['id'], w['name']) for w in listing] == [(lab['id'], 'lab')], listing
        link_c = Calls(c)
        assert link_c.call('coordinator_provisioned', {})['result']['workers'] == []
        refused = link_c.call('coordinator_remove_provisioned', {'id': lab['id']})
        assert 'error' in refused, refused
        print('PASS the host joins as lab, listed by A, not C, and only A may remove it')

        # Contained: it makes no hosts, holds no lease, and is sealed no credential.
        link_lab = Calls(lab)
        nested = link_lab.call('coordinator_invite_for', {'name': 'deeper', 'provisioned_by': lab['id']})
        assert nested.get('error', '').startswith('provisioned_host'), nested
        lease = link_lab.call('lease_acquire', {'job': 'forges'})
        assert lease['result']['holder'] != lab['id'], lease
        added = waiting.wait(lambda: (lambda done: done if done.returncode == 0 else None)(
            sync(b, 'add', 'fixture', stdin=value + '\n')), 'A could not sync the credential', 60)
        stored_path = temp / 'coordinator/state/vendetta-coordinator/credentials/fixture.json'
        stored = waiting.wait(lambda: json.loads(stored_path.read_text()) if stored_path.exists() else None,
                              'the credential was not synced', 30)
        assert lab['id'] not in stored['keys'], stored
        listed = json.loads(sync(b, 'list', '--json').stdout)['credentials'][0]
        assert lab['id'] not in listed['pending'], listed
        rewrapped = dict(stored, version=stored['version'] + 1,
                         keys={**stored['keys'], lab['id']: next(iter(stored['keys'].values()))})
        put = link_a.call('credential_put', {'credential': rewrapped})
        assert put.get('error', '').startswith('provisioned_host'), put
        assert json.loads(stored_path.read_text()) == stored
        assert not (temp / 'lab/state/vendetta/coordinator/credentials/fixture.json').exists()
        print('PASS lab makes no hosts, holds no lease, and is never sealed or approved a credential')

        # A removes it.
        removed = link_a.call('coordinator_remove_provisioned', {'id': lab['id']})
        assert removed.get('result') == {}, removed
        assert link_a.call('coordinator_provisioned', {})['result']['workers'] == []
        print('PASS A removes the host it made')


if __name__ == '__main__':
    sys.exit(main())
