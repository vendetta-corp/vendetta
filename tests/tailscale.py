#!/usr/bin/env python3
"""The Tailscale plugin against stand-ins: never the real tailscale, sudo, or tailnet.

An owned worker supervises the real `vendetta-tailscale` with the stand-in
`tailscale` and `curl` (tests/stand_in_instances.py), whose `approved` file
says which service names answer, and `vendetta people add` adds a person, a
worker under the test's own account that the stand-in `systemctl` runs.
Nothing runs sudo. Checked: the admin's port entry taken over and every
other entry left alone; an instance served by port and by name through the
plugin, never by `vendetta` itself; a name waiting for approval, its address
`fix` in `people_overview` with the steps and the port address meanwhile; the
switch once it
answers (kept in each worker's state, read back through `app_address`, and no
config rewritten); the fallback to the port when it stops answering and on an
untagged node; and removal clearing only the person's entries.
"""
import argparse
import contextlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import owned_worker  # noqa: E402
from people_cli import Fixture, check, free_port  # noqa: E402

OTHERS = {
    'TCP': {'443': {'HTTPS': True}, '6984': {'HTTPS': True}},
    'Web': {
        'arch.test.ts.net:443': {'Handlers': {'/fermata/': {'Path': '/srv/fermata'}}},
        'arch.test.ts.net:6984': {'Handlers': {'/': {'Proxy': 'http://127.0.0.1:5984'}}},
    },
}


def wait(what, ready, timeout=60):
    deadline = time.monotonic() + timeout
    while True:
        value = ready()
        if value:
            return value
        if time.monotonic() > deadline:
            raise AssertionError(f'timed out waiting for {what}')
        time.sleep(0.2)


def target(control, id):
    status = control.call('tailnet')
    if status.get('plugin') != 'running':
        return None
    return next((t for t in status['targets'] if t['id'] == id), None)


def person(fixture, name):
    """`name`'s row in `vendetta people list --json` (the admin's `people_overview`)."""
    listed = json.loads(fixture.run('list', '--json').stdout)
    return next((p for p in listed['people'] if p['name'] == name), None)


def moved(state):
    """Where a worker's app address went, as its state keeps it."""
    path = state / 'vendetta/app-address.json'
    return json.loads(path.read_text())['url'] if path.exists() else None


def scenario(fixture, control, admin_port):
    base = fixture.base
    serve_file = base / 'serve.json'
    admin_config = fixture.config.read_text()

    def serve():
        return json.loads(serve_file.read_text())

    def others_kept():
        now = serve()
        for port, entry in OTHERS['TCP'].items():
            check(now['TCP'].get(port) == entry, f'port {port} changed: {now}')
        for host, entry in OTHERS['Web'].items():
            check(now['Web'].get(host) == entry, f'{host} changed: {now}')

    def sync():
        control.call('expose_sync')

    # The admin's existing port entry is taken over; its name waits.
    admin = wait('the admin target', lambda: (t := target(control, 'admin')) and
                 t.get('state') == 'waiting' and t)
    check(admin['port_state'] == 'served' and admin['service'] == 'svc:vendetta', admin)
    check(admin['host'] == 'vendetta.test.ts.net', admin)
    check(admin['url'] == f'wss://arch.test.ts.net:{admin_port}/v1', admin)
    check(admin['note'].endswith(f'Until then: https://arch.test.ts.net:{admin_port}/'), admin['note'])
    # A Service is defined before its host can be approved (tailscale.com/kb/1552).
    check(admin['note'].startswith('vendetta.test.ts.net is waiting for approval. First define svc:vendetta at '
                                   'https://login.tailscale.com/admin/services (Advertise, then Define a '
                                   'Service: name vendetta, endpoint tcp:443). Then approve arch as its host '
                                   'there, or, once for every name, add the policy snippet'),
          admin['note'])
    # The plugin's steps, the policy among them.
    copy = admin['fix_steps'][-1]['copy']
    check('"svc:vendetta": ["tag:server"]' in copy and '"tcp:443"' in copy, admin)
    others_kept()
    check(serve()['Services']['svc:vendetta']['Web']['vendetta.test.ts.net:443']['Handlers']['/']
          ['Proxy'] == f'http://127.0.0.1:{admin_port}', serve())

    # An instance: served by the plugin, at its port and its name.
    port = free_port()
    fixture.commands()
    fixture.run('add', 'ana', '--port', str(port))
    logged = fixture.commands()
    check(not [c for c in logged if 'sudo' in c], f'sudo ran: {logged}')
    check(f'tailscale serve --bg --https={port} http://127.0.0.1:{port}' in logged, logged)
    check(any(c.startswith('tailscale serve --service=svc:vendetta-ana --https=443') for c in logged),
          logged)
    others_kept()
    port_url = f'wss://arch.test.ts.net:{port}/v1'
    name_url = 'wss://vendetta-ana.test.ts.net/v1'
    check(fixture.entry('ana')['public_url'] == port_url, fixture.entry('ana'))
    config = fixture.root_of('ana') / 'config/vendetta/config.toml'
    check(f'public_url = "{port_url}"' in config.read_text(), config.read_text())
    their_config = config.read_text()
    their_state = fixture.root_of('ana') / 'state'
    check(moved(their_state) is None, 'moved before it answered')
    row = wait('ana to fix', lambda: (r := person(fixture, 'ana')) and r.get('address') and
               r['address']['state'] == 'fix' and r)
    check(row['address']['url'] == 'https://vendetta-ana.test.ts.net/', row)
    fix = row['fix']
    check(fix['title'] == "Fix ana's address" or fix['title'].endswith("'s address"), fix)
    check(f'can use arch.test.ts.net:{port} until then' in fix['note'], fix)
    steps = fix['steps']
    check(steps[0]['url'] == 'https://login.tailscale.com/admin/services/new?name=vendetta-ana', steps)
    policy = steps[-1]['copy']
    check('"svc:vendetta": ["tag:server"]' in policy and '"svc:vendetta-ana": ["tag:server"]' in policy
          and '"dst": ["svc:vendetta", "svc:vendetta-ana"], "ip": ["tcp:443"]' in policy, policy)
    listed = fixture.run('list').stdout
    check('https://vendetta-ana.test.ts.net/ · not live yet' in listed, listed)
    wait('ana linked', lambda: person(fixture, 'ana')['status'] == 'online')
    connect = control.call('people_connect', {'name': 'ana'})
    check(connect.get('fallback_url') == f'https://arch.test.ts.net:{port}/', connect)
    app_row = control.call('people_overview')['people'][0]
    check(app_row['address'] == row['address'] and app_row['fix'] == fix, app_row)

    # Approved: the name answers, and becomes their address; the port stays served.
    (base / 'approved').write_text('vendetta-ana.test.ts.net\n')
    sync()
    wait('ana switched', lambda: moved(their_state) == name_url)
    check(config.read_text() == their_config, 'their config was rewritten')
    check(fixture.entry('ana')['public_url'] == port_url, fixture.entry('ana'))
    # Her worker gives her messaging the new address.
    ana = owned_worker.Control(dict(
        fixture.person_env('ana'),
        XDG_RUNTIME_DIR=str(Path(fixture.env['XDG_RUNTIME_DIR']) / 'vendetta/people/ana')),
        name='app')
    wait('her worker has it', lambda: ana.call('app_address')['url'] == name_url)
    row = wait('ana live', lambda: (r := person(fixture, 'ana'))['address']['state'] == 'live' and r)
    check(row['address']['url'] == 'https://vendetta-ana.test.ts.net/' and not row.get('fix'), row)
    check(serve()['Web'][f'arch.test.ts.net:{port}']['Handlers']['/']['Proxy'] ==
          f'http://127.0.0.1:{port}', 'the port entry went')

    # The admin's name approved too: their own address in use follows.
    (base / 'approved').write_text('vendetta-ana.test.ts.net\nvendetta.test.ts.net\n')
    sync()
    wait('the admin switched',
         lambda: control.call('app_address')['url'] == 'wss://vendetta.test.ts.net/v1')
    check(moved(Path(fixture.env['XDG_STATE_HOME'])) == 'wss://vendetta.test.ts.net/v1',
          'not kept in the admin state')
    check(fixture.config.read_text() == admin_config, 'the admin config was rewritten')
    check(control.call('app_address')['port'] == admin_port, control.call('app_address'))
    check(f'arch.test.ts.net:{admin_port}' in serve()['Web'], 'the admin port entry went')

    # The name stops answering: after three misses, back to the port.
    (base / 'approved').write_text('vendetta.test.ts.net\n')
    sync()
    time.sleep(1)
    check(moved(their_state) == name_url, f'one miss switched back: {moved(their_state)}')
    # Misses count at most once in 5 s, however many passes events bring.
    for _ in range(3):
        time.sleep(5.5)
        sync()
    wait('ana back on the port', lambda: moved(their_state) == port_url, timeout=90)
    check(config.read_text() == their_config, 'their config was rewritten')

    # An untagged node: no names at all, and the port in use.
    (base / 'tags').write_text('')
    sync()
    row = wait('unavailable', lambda: (r := person(fixture, 'ana'))['address']['state'] == 'fix'
               and r['fix']['steps'][0]['label'] == "Its name can't be served" and r)
    detail = row['fix']['steps'][0]['detail']
    check('needs a tagged host' in detail or 'no tag' in detail, row)
    check(fixture.entry('ana')['public_url'] == port_url, fixture.entry('ana'))
    (base / 'tags').write_text('tag:server\n')

    # A port someone else serves is never taken.
    blocked = free_port()
    now = serve()
    now['TCP'][str(blocked)] = {'HTTPS': True}
    now['Web'][f'arch.test.ts.net:{blocked}'] = {'Handlers': {'/': {'Proxy': 'http://127.0.0.1:9'}}}
    serve_file.write_text(json.dumps(now))
    failed = fixture.run('add', 'cat', '--port', str(blocked), ok=False)
    said = failed.stdout + failed.stderr
    check(f'served to http://127.0.0.1:9' in said or f'Port {blocked} is in use' in said, said)

    # This computer's coordinator: served by port and name once its coordinator.toml
    # exists, at its listen port; its entries go with the file, the others stay.
    check(target(control, 'coordinator') is None, 'a coordinator served before coordinator.toml')
    coordinator_port = free_port()
    coordinator_config = Path(fixture.env['XDG_CONFIG_HOME']) / 'vendetta/coordinator.toml'
    coordinator_config.parent.mkdir(parents=True, exist_ok=True)
    coordinator_app = free_port()
    coordinator_config.write_text(f'[coordinator]\nlisten = "127.0.0.1:{coordinator_port}"\n'
                                  f'[plugins.app]\nlisten = "127.0.0.1:{coordinator_app}"\n')
    fixture.commands()
    sync()
    served = wait('the coordinator served', lambda: (t := target(control, 'coordinator'))
                  and t.get('state') == 'waiting' and t)
    check(served['port'] == coordinator_port and served['port_state'] == 'served'
          and served['service'] == 'svc:vendetta-coordinator', served)
    check(served['host'] == 'vendetta-coordinator.test.ts.net', served)
    logged = fixture.commands()
    check(f'tailscale serve --bg --https={coordinator_port} http://127.0.0.1:{coordinator_port}' in logged, logged)
    check(serve()['Services']['svc:vendetta-coordinator']['Web']['vendetta-coordinator.test.ts.net:443']
          ['Handlers']['/']['Proxy'] == f'http://127.0.0.1:{coordinator_port}', serve())
    app = wait('the coordinator\'s app served', lambda: (t := target(control, 'coordinator-app'))
               and t.get('state') == 'waiting' and t)
    check(app['port'] == coordinator_app and app['port_state'] == 'served'
          and app['service'] == 'svc:vendetta-coordinator-app', app)
    others_kept()
    coordinator_config.unlink()
    sync()
    wait('the coordinator gone', lambda: target(control, 'coordinator') is None
         and 'svc:vendetta-coordinator' not in serve().get('Services', {}))
    check(f'arch.test.ts.net:{coordinator_port}' not in serve()['Web']
          and f'arch.test.ts.net:{coordinator_app}' not in serve()['Web']
          and 'svc:vendetta-coordinator-app' not in serve().get('Services', {}), serve())
    check('svc:vendetta' in serve()['Services'], 'the admin name went with the coordinator')
    others_kept()

    # Removal clears only the instance's entries.
    fixture.commands()
    fixture.run('remove', 'ana', '--confirm', 'ana')
    logged = fixture.commands()
    check(not [c for c in logged if 'sudo' in c], f'sudo ran: {logged}')
    now = serve()
    check('svc:vendetta-ana' not in now.get('Services', {}), now)
    check(f'arch.test.ts.net:{port}' not in now['Web'], now)
    check(f'arch.test.ts.net:{admin_port}' in now['Web'] and 'svc:vendetta' in now['Services'], now)
    check(f'arch.test.ts.net:{blocked}' in now['Web'], 'another entry went')
    others_kept()
    # Gone from the plugin's status and from every step it sends.
    status = control.call('tailnet')
    check(not any(t['id'] == 'instance:ana' for t in status['targets']), status)
    check('svc:vendetta-ana' not in json.dumps([t.get('fix_steps') for t in status['targets']]), status)
    owned = json.loads((Path(fixture.env['XDG_STATE_HOME']) / 'vendetta/tailscale/owned.json').read_text())
    check('svc:vendetta-ana' not in owned['services'] and port not in owned['ports'], owned)
    print('tailscale: ok')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', default=str(HERE.parent / 'target/debug/vendetta'))
    options = parser.parse_args()
    binary = Path(options.binary).resolve()
    plugin = binary.parent / 'vendetta-tailscale'
    check(plugin.exists(), f'build {plugin} first')
    check((binary.parent / 'vendetta-app').exists(), 'build vendetta-app first')
    with tempfile.TemporaryDirectory(prefix='mx-tailscale-', dir=HERE.parent / 'target') as base:
        base = Path(base)
        fixture = Fixture(base, binary)
        runtime = Path(tempfile.mkdtemp(prefix='mxt-'))
        try:
            (base / 'bin/curl').symlink_to(HERE / 'stand_in_instances.py')
            (base / 'tags').write_text('tag:server\n')
            admin_port = free_port()
            served = json.loads(json.dumps(OTHERS))
            served['TCP'][str(admin_port)] = {'HTTPS': True}
            served['Web'][f'arch.test.ts.net:{admin_port}'] = {
                'Handlers': {'/': {'Proxy': f'http://127.0.0.1:{admin_port}'}}}
            (base / 'serve.json').write_text(json.dumps(served))
            fixture.config.write_text(
                f'[plugins.app]\nlisten = "127.0.0.1:{admin_port}"\n'
                f'public_url = "wss://arch.test.ts.net:{admin_port}/v1"\n\n'
                '[plugins.tailscale]\n'
                f'command = ["{plugin}"]\n'
                'admin = "vendetta"\n'
                'prefix = "vendetta-"\n'
                'coordinator = "vendetta-coordinator"\n'
                f'tailscale = ["{base}/bin/tailscale"]\n'
                f'curl = "{base}/bin/curl"\n\n'
                '[people]\nmaster = false\n')
            (runtime / 'run').mkdir(mode=0o700)
            fixture.env['XDG_RUNTIME_DIR'] = str(runtime / 'run')
            fixture.env['XDG_CONFIG_HOME'] = str(base / 'xdg-config')
            with contextlib.ExitStack() as stack:
                stack.enter_context(owned_worker.worker(
                    binary, runtime / 'no-tmux.sock', fixture.config, fixture.env,
                    base / 'worker.log'))
                control = owned_worker.Control(fixture.env, name='app')
                try:
                    scenario(fixture, control, admin_port)
                except BaseException:
                    print((base / 'worker.log').read_text(errors='replace')[-6000:], file=sys.stderr)
                    raise
        finally:
            fixture.stop_workers()
            shutil.rmtree(runtime, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'tailscale: FAILED: {error}', file=sys.stderr)
        sys.exit(1)
