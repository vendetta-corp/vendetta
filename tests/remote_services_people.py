#!/usr/bin/env python3
"""Service calls from the admin into a person's worker (`service_call` `at:
{person}`), on owned workers and stand-ins only.

The admin (the test's login name) runs an owned worker with a relay plugin.
Ana is a person added by the real `vendetta people add` (tests/people.py),
with a relay of her own and tests/remote_services.py's scripted plugin, which
serves `remote-echo`. Checks: the admin's call of `admin` answers as ana's
worker on behalf of `admin`; `echo`, for the host alone, is refused; an unknown
person is refused; and ana calls no other person's services.

Usage: tests/remote_services_people.py
"""
import contextlib
import os
from pathlib import Path
import shutil
import sys
import tempfile
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from machines import RELAY, Owner, run, wait  # noqa: E402
from people import People, short_runtime  # noqa: E402
from remote_services import PLUGIN  # noqa: E402

BINARY = build.BIN / 'vendetta'


def main():
    assert BINARY.is_file(), f'Build the test binaries first: {BINARY}'
    scratch = Path(tempfile.mkdtemp(prefix='vendetta-remote-people-'))
    env = {key: value for key, value in os.environ.items()
           if key not in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG')}
    runtime_dir = short_runtime('mxr-')
    home = scratch / 'admin'
    env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir))
    (home / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (home / 'state').chmod(0o700)
    admin_config = scratch / 'admin.toml'
    env['VENDETTA_CONFIG'] = str(admin_config)
    tmux = runtime_dir / 'tmux.sock'
    relays = {'admin': runtime_dir / 'relay.sock', 'ana': runtime_dir / 'ana-relay.sock'}
    (scratch / 'relay.py').write_text(RELAY)
    plugin, plugin_log = scratch / 'remote-echo.py', scratch / 'remote-echo.log'
    plugin.write_text(PLUGIN)
    relay = lambda person: f'''
[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relays[person]}"
'''
    admin_config.write_text(owned_worker.tmux_table(tmux) + relay('admin') + '\n[people]\nmaster = false\n')
    people = People(scratch, BINARY, env, admin_config)
    admin_worker = contextlib.ExitStack()
    try:
        run(['tmux', '-S', str(tmux), '-f', '/dev/null', 'new-session', '-d', '-s', 'admin',
             '-x', '120', '-y', '40', '-c', str(scratch)], env=env)
        people.add('ana', 'Ana', extra=relay('ana') + f'''
[plugins.remote-echo]
command = ["{sys.executable}", "{plugin}", "{plugin_log}"]
''')
        wait(lambda: plugin_log.exists() and 'ready null' in plugin_log.read_text(),
             lambda: f'ana\'s plugin to start: {plugin_log.read_text() if plugin_log.exists() else ""}')
        admin_worker.enter_context(owned_worker.worker(BINARY, tmux, admin_config, env, scratch / 'admin.log'))
        admin, ana = Owner(relays['admin']), Owner(relays['ana'])
        wait(lambda: any(p['name'] == 'ana' and p['state'] == 'linked' for p in admin.call('people')['people']),
             'the admin linked to ana', timeout=60)

        def call(through, method, at):
            frame = through.receive(through.send('service_call', {
                'service': 'remote-echo', 'method': method, 'args': {'n': 1}, 'at': at}), 60)
            return {'error': frame['error']} if frame.get('error') is not None else frame['result']

        answered = call(admin, 'admin', {'person': 'ana'})
        assert answered == {'args': {'n': 1}, 'caller': {'kind': 'worker', 'on_behalf': 'admin'}}, answered
        print('PASS the admin calls a person\'s service, which sees her worker on behalf of admin')

        refused = call(admin, 'echo', {'person': 'ana'})['error']
        assert refused.startswith('service_refused') and 'from the admin' in refused, refused
        unknown = call(admin, 'admin', {'person': 'nobody'})['error']
        assert unknown.startswith('person_unknown'), unknown
        print('PASS a method for the host alone and an unknown person are refused')

        sideways = call(ana, 'admin', {'person': 'ana'})['error']
        assert sideways.startswith('service_refused') and 'only the admin' in sideways, sideways
        print('PASS a person calls no other person\'s services')
        admin.close()
        ana.close()
    finally:
        people.stop()
        admin_worker.close()
        run(['tmux', '-S', str(tmux), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        shutil.rmtree(scratch, ignore_errors=True)
    print('remote_services_people: ok')


if __name__ == '__main__':
    main()
