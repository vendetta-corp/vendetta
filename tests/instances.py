#!/usr/bin/env python3
"""`muxscope instance` against stand-ins: never sudo, the owner's units, or tailscale.

People live under the test's own account: each is a real Muxscope worker that
the stand-in `systemctl` (tests/stand_in_instances.py) starts from the template
units `instance add` writes in the test's own XDG_CONFIG_HOME, in their folder
under the test's state directory. `tailscale` is a stand-in too. Nothing here
needs Podman: the admin's config turns people's Masters off (tests/machines.py
makes them).

Then the same through an owned worker's methods, as the apps call them: jobs
and their steps, a pairing code made by the person's own worker over the link
it serves the admin, and the job ending with its worker.
"""
import argparse
import contextlib
import datetime
import json
import os
from pathlib import Path
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import owned_worker  # noqa: E402
import stand_in_instances  # noqa: E402,F401  (its module is what the links run)

ADMIN = subprocess.run(['id', '-un'], capture_output=True, text=True).stdout.strip()
HOST = ('--tailnet-host', 'test.ts.net')


def free_port():
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        return probe.getsockname()[1]


class Fixture:
    def __init__(self, base, binary, master=False):
        self.base = base
        self.binary = binary
        # Only the stand-ins read it: it names the test's folder (their BASE).
        self.root = base / 'root'
        self.root.mkdir()
        bin_dir = base / 'bin'
        bin_dir.mkdir()
        for program in ('systemctl', 'tailscale'):
            (bin_dir / program).symlink_to(HERE / 'stand_in_instances.py')
        self.config = base / 'config.toml'
        self.config.write_text(
            '[plugins.messaging.app]\nlisten = "127.0.0.1:8743"\n'
            'public_url = "wss://test.ts.net:8743/v1"\n'
            '[plugins.github]\nclient_id = "Ov23liFixture"\n'
            f'[people]\nmaster = {"true" if master else "false"}\n')
        self.state = base / 'state'
        self.state.mkdir(mode=0o700)
        # Short: link sockets live under it.
        self.runtime = Path(tempfile.mkdtemp(prefix='mxi-'))
        self.xdg_config = base / 'xdg-config'
        self.xdg_config.mkdir()
        self.env = {
            'PATH': os.environ['PATH'],
            'LANG': 'C.UTF-8',
            'HOME': os.environ['HOME'],
            'XDG_STATE_HOME': str(self.state),
            # Their own: units, and `instance list` never reaching the owner's worker.
            'XDG_CONFIG_HOME': str(self.xdg_config),
            'XDG_RUNTIME_DIR': str(self.runtime),
            'MUXSCOPE_INSTANCE_ROOT': str(self.root),
            'MUXSCOPE_INSTANCE_BIN': str(bin_dir),
        }
        self.registry = self.state / 'muxscope/instances.json'
        self.log = base / 'log.jsonl'

    def people(self):
        return self.state / 'muxscope/people'

    def root_of(self, name):
        return self.people() / name

    def links(self):
        return self.runtime / 'muxscope/links'

    def person_env(self, name):
        """The environment `muxscope person NAME` gives their worker."""
        root = self.root_of(name)
        return dict(self.env, XDG_STATE_HOME=str(root / 'state'),
                    XDG_CONFIG_HOME=str(root / 'config'),
                    XDG_RUNTIME_DIR=str(self.runtime / 'muxscope/people' / name))

    def muxscope(self, *args, env=None, ok=True, timeout=120):
        result = subprocess.run(
            [str(self.binary), *args], env=env or self.env, stdin=subprocess.DEVNULL,
            capture_output=True, text=True, timeout=timeout)
        if ok and result.returncode != 0:
            raise AssertionError(f'{args} failed:\n{result.stdout}\n{result.stderr}')
        if not ok and result.returncode == 0:
            raise AssertionError(f'{args} should fail:\n{result.stdout}')
        return result

    def run(self, *args, ok=True):
        return self.muxscope('--config', str(self.config), 'instance', *args, ok=ok)

    def commands(self):
        """The logged commands since the last call, as strings."""
        if not self.log.exists():
            return []
        text = self.log.read_text()
        self.log.unlink()
        return [' '.join(json.loads(line)) for line in text.splitlines()]

    def actions(self):
        """Logged commands that change something (reads left out)."""
        reads = ('systemctl --user is-active', 'systemctl --user is-enabled',
                 'tailscale serve status', 'tailscale status')
        return [c for c in self.commands() if not c.startswith(reads)]

    def fail_at(self, text):
        (self.base / 'fail').write_text(text)

    def entry(self, name):
        registry = json.loads(self.registry.read_text()) if self.registry.exists() else {}
        return next((i for i in registry.get('instances', []) if i['name'] == name), None)

    def listed(self):
        return {row['name']: row for row in json.loads(self.run('list', '--json').stdout)}

    def stop_workers(self):
        os.environ.update({'MUXSCOPE_INSTANCE_ROOT': str(self.root),
                           'XDG_CONFIG_HOME': str(self.xdg_config)})
        import importlib
        stand_in = importlib.reload(stand_in_instances)
        stand_in.stop_all()

    def close(self):
        self.stop_workers()
        shutil.rmtree(self.runtime, ignore_errors=True)


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def mode(path):
    return stat.S_IMODE(os.lstat(path).st_mode)


def wait(condition, message, timeout=30):
    deadline = time.monotonic() + timeout
    while not condition():
        check(time.monotonic() < deadline, message)
        time.sleep(0.1)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', default=str(HERE.parent / 'target/debug/muxscope'))
    options = parser.parse_args()
    binary = Path(options.binary).resolve()
    check((binary.parent / 'muxscope-messaging').exists(), 'build muxscope-messaging first')
    check((binary.parent / 'muxscope-github').exists(), 'build muxscope-github first')
    with tempfile.TemporaryDirectory(prefix='mx-instances-', dir=HERE.parent / 'target') as base:
        cli = Path(base) / 'cli'
        cli.mkdir()
        fixture = Fixture(cli, binary)
        try:
            scenario(fixture)
        finally:
            fixture.close()
        apps = Path(base) / 'apps'
        apps.mkdir()
        fixture = Fixture(apps, binary)
        try:
            worker_scenario(fixture)
        finally:
            fixture.close()
    print('instances: ok')


def scenario(fixture):
    port = free_port()

    # A dry run prints the plan with the next free port and changes nothing.
    # No worker here, so no app address to take the host from: it is given.
    refused = fixture.run('add', 'ana', '--dry-run', ok=False)
    check('--tailnet-host' in refused.stderr, refused.stderr)
    plan = fixture.run('add', 'ana', '--dry-run', *HOST).stdout
    check('sudo' not in plan, plan)
    check('systemctl --user enable --now muxscope-person-schedule@ana.service '
          'muxscope-person-notify@ana.service' in plan, plan)
    # Muxscope never runs tailscale; without the plugin nothing serves the port.
    check('tailscale' not in plan, plan)
    check(fixture.actions() == [], 'a dry run changed something')
    check(not fixture.registry.exists(), 'a dry run wrote the registry')
    check(not fixture.people().exists(), 'a dry run made a folder')

    # The admin is never a person; a folder Muxscope did not make is never taken.
    refused = fixture.run('add', ADMIN, *HOST, ok=False)
    check('is you' in refused.stderr, refused.stderr)
    (fixture.people() / 'bob').mkdir(parents=True)
    refused = fixture.run('add', 'bob', *HOST, ok=False)
    check('not a person Muxscope added' in refused.stderr, refused.stderr)
    shutil.rmtree(fixture.people() / 'bob')
    check(fixture.actions() == [], 'refusing ran something')

    # Fail at several steps; each rerun goes on without repeating what is done.
    done = []
    for failing in ('daemon-reload', 'enable --now'):
        fixture.fail_at(failing)
        result = fixture.run('add', 'ana', '--port', str(port), *HOST, ok=False)
        check('Rerun `muxscope instance add ana`' in result.stderr, result.stderr)
        ran = fixture.actions()
        if done:
            check(any(done[-1] in command for command in ran), f'{done[-1]} was not retried: {ran}')
        for earlier in done[:-1]:
            check(not any(earlier in command for command in ran), f'{earlier} ran again: {ran}')
        check(fixture.entry('ana')['state'] == 'adding', fixture.entry('ana'))
        check(fixture.listed()['ana']['state'].startswith('incomplete: '), fixture.listed())
        done.append(failing)
    check(fixture.entry('ana')['failed_step'] == 'worker', fixture.entry('ana'))
    result = fixture.run('add', 'ana')
    ran = fixture.actions()
    check(ran[0].startswith('systemctl --user enable --now'), ran)
    check(not any('daemon-reload' in command or command.startswith('tailscale')
                  for command in ran), ran)
    check('Pairing code:' in result.stdout and 'Server: wss://test.ts.net' in result.stdout,
          result.stdout)
    check(f'Nothing serves their endpoint (127.0.0.1:{port})' in result.stdout, result.stdout)
    check(not any('sudo' in command for command in fixture.commands()), 'sudo ran')

    # Their folder: private, their config the admin's, their units the admin's.
    root = fixture.root_of('ana')
    for folder in (root, root / 'state', root / 'config', root / 'home/projects'):
        check(mode(folder) == 0o700, f'{folder} is {oct(mode(folder))}')
    config_path = root / 'config/muxscope/config.toml'
    check(mode(config_path) == 0o600, oct(mode(config_path)))
    config = config_path.read_text()
    check('name = "ana"' in config and f'admin = "{ADMIN}"' in config, config)
    check(f'listen = "127.0.0.1:{port}"' in config, config)
    check(f'public_url = "wss://test.ts.net:{port}/v1"' in config, config)
    check('prefix = "muxscope.ana."' in config and 'runtime = "podman"' in config, config)
    check('pids = 1024' in config and 'max_projects = 5' in config, config)
    # Without the admin's worker, no plugin declares what people inherit.
    check('client_id' not in config, config)
    check('enabled = false' in config, 'their tmux host is not off')
    units = fixture.xdg_config / 'systemd/user'
    for name in ('muxscope-person-schedule@.service', 'muxscope-person-notify@.service'):
        text = (units / name).read_text()
        check(f'{fixture.binary} person %i' in text and 'KillMode=process' in text, text)
    everything = {'claude': 'proxy', 'git': 'proxy', 'services': 'proxy', 'master': True}
    # Without [people] master, no one has a Master, whatever their switch says.
    check('[master]\nkept = "master"\nproject = ""' in config, config)
    shared = lambda: json.loads((root / 'state/muxscope/shared.json').read_text())
    check(shared() == everything, shared())
    check(fixture.entry('ana')['applied'] == everything, fixture.entry('ana'))
    # Her worker serves the admin on its own socket, private.
    served = fixture.links() / 'ana' / f'{ADMIN}.sock'
    wait(served.exists, f'{served} never came')
    check(mode(fixture.links() / 'ana') == 0o700 and mode(served) == 0o600, 'link modes')
    providers = {p['id']: p for p in fixture.listed()['ana']['providers']}
    check(set(providers) == {'claude-login', 'git-proxy', 'services', 'master'}
          and all(p['origin'] == 'admin' and p['state']['status'] == 'shared'
                  for p in providers.values()), providers)
    # Turning off her Master asks first, in the apps.
    check('not deleted' in providers['master'].get('confirm_off', ''), providers['master'])
    listed = fixture.listed()['ana']
    check(listed['state'] == 'ready' and listed['endpoint'] == 'up'
          and listed['worker'] == 'running', listed)
    check('uid' not in listed, listed)

    # Her agents run only in her container projects.
    ana = fixture.person_env('ana')
    refused = fixture.muxscope('agent', 'create', '--cwd', str(root / 'home'), '--provider',
                               'claude', env=ana, ok=False)
    check('contained' in refused.stderr, refused.stderr)
    refused = fixture.muxscope('person', 'ana', 'machine', 'image', 'build', ok=False)
    check('image_unavailable' in refused.stderr, refused.stderr)
    refused = fixture.muxscope('person', 'nobody', 'notify', 'status', ok=False)
    check('not a person Muxscope added' in refused.stderr, refused.stderr)
    # Her pairing code comes from the plugin serving her apps, run as her; her
    # plugins' commands register in her own Muxscope.
    paired = json.loads(fixture.muxscope('person', 'ana', 'pair', '--json').stdout)
    check(paired['qr'].startswith('muxscope://pair?'), paired)
    devices = json.loads(fixture.muxscope('person', 'ana', 'messaging', 'app', 'devices').stdout)
    check(isinstance(devices, (list, dict)), devices)

    # A finished add only shows a new pairing code.
    fixture.run('add', 'ana', '--no-pair', *HOST)
    check(fixture.actions() == [], f'a finished add ran something: {fixture.actions()}')

    # Update: what she takes changes; her worker restarts and her machines move.
    result = fixture.run('update', 'ana', '--git', 'own', '--services', 'own')
    ran = fixture.actions()
    check('systemctl --user restart muxscope-person-schedule@ana.service '
          'muxscope-person-notify@ana.service' in ran, ran)
    check('$ muxscope person ana machine image refresh' in result.stdout, result.stdout)
    check('No machines' in result.stdout, result.stdout)
    check(shared() == {**everything, 'git': 'own', 'services': 'own'}, shared())
    check('their own: git-proxy, services' in fixture.run('list').stdout, fixture.run('list').stdout)
    # Her Master off, then on again: what her worker reads follows, with no machine to stop.
    fixture.run('update', 'ana', '--master', 'off')
    check(shared()['master'] is False, shared())
    master = {p['id']: p for p in fixture.listed()['ana']['providers']}['master']
    check(master['state']['status'] == 'off' and master['actions'] == ['share'], master)
    fixture.run('update', 'ana', '--master', 'on')
    check(shared()['master'] is True, shared())
    # A table the admin added by hand stays; what Muxscope owns comes back.
    config_path.write_text(config_path.read_text().replace('pids = 1024', 'pids = 9')
                           + '\n[plugins.ntfy]\nenabled = false\nurl = "https://ntfy.sh/t"\n')
    fixture.run('update', 'ana')
    config = config_path.read_text()
    check('pids = 1024' in config and 'ntfy.sh/t' in config, config)
    wait(lambda: fixture.listed()['ana']['endpoint'] == 'up', 'not back after update')

    # Remove needs a terminal or --confirm, then takes everything listed.
    refused = fixture.run('remove', 'ana', ok=False)
    check('needs a terminal' in refused.stderr, refused.stderr)
    fixture.actions()
    plan = fixture.run('remove', 'ana', '--dry-run').stdout
    check('tailscale' not in plan, plan)
    check('systemctl --user disable --now' in plan, plan)
    check(fixture.actions() == [], f'a dry remove changed something: {fixture.actions()}')
    result = fixture.run('remove', 'ana', '--confirm', 'ana')
    check("ana's folder goes" in result.stdout, result.stdout)
    ran = fixture.actions()
    check(not any(c.startswith('tailscale') for c in ran), ran)
    check(any(c.startswith('systemctl --user disable --now') for c in ran), ran)
    check(not root.exists(), 'folder left behind')
    check(not (fixture.runtime / 'muxscope/people/ana').exists(), 'runtime left behind')
    check(not (fixture.links() / 'ana').exists(), 'link sockets left behind')
    check(fixture.entry('ana') is None, 'registry entry left behind')
    check(fixture.listed() == {}, fixture.listed())

    # --keep-state keeps the folder.
    fixture.run('add', 'cat', '--port', str(free_port()), '--no-pair', *HOST)
    fixture.actions()
    fixture.run('remove', 'cat', '--keep-state', '--confirm', 'cat')
    kept = fixture.people() / '.removed' / f'cat-{datetime.date.today():%Y%m%d}'
    check((kept / 'config/muxscope/config.toml').is_file(), 'state not kept')
    check(not fixture.root_of('cat').exists(), 'folder left in place')
    # A kept folder is never in the way of a new person of that name.
    fixture.run('add', 'cat', '--port', str(free_port()), '--no-pair', *HOST)
    fixture.run('remove', 'cat', '--confirm', 'cat')


def wait_job(control, job, timeout=90):
    """The job once it ended, with every step it was seen at."""
    seen = []
    deadline = time.monotonic() + timeout
    while True:
        listed = {entry['id']: entry for entry in control.call('jobs')['jobs']}
        current = listed[job['id']]
        if current.get('step') and (not seen or seen[-1] != current['step']):
            seen.append(current['step'])
        if current['state'] != 'running':
            return current, seen
        check(time.monotonic() < deadline, f'job did not end: {current}')
        time.sleep(0.05)


def job_processes(name):
    """Muxscope processes running `instance add ... NAME` for a job."""
    found = []
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit():
            continue
        try:
            argv = (entry / 'cmdline').read_bytes().split(b'\0')
        except OSError:
            continue
        if b'instance' in argv and b'add' in argv and name.encode() in argv \
                and not any(b'stand_in' in word for word in argv):
            found.append(int(entry.name))
    return found


def alive(pid):
    try:
        state = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[0]
    except OSError:
        return False
    return state != 'Z'


def worker_scenario(fixture):
    """The apps' methods on the admin's worker, and pairing over the link."""
    base = fixture.base
    stack = contextlib.ExitStack()
    try:
        stack.enter_context(owned_worker.worker(
            fixture.binary, fixture.runtime / 'no-tmux.sock', fixture.config, fixture.env,
            base / 'worker.log'))
        admin = owned_worker.Control(fixture.env, name='app')
        fixture.commands()
        check(admin.call('instances')['instances'] == [], 'people before any')
        # The admin's GitHub plugin declares the client ID people take, and messaging
        # its endpoint, whose host new people's addresses use.
        wait(lambda: admin.call('provider_inherits')['plugins'].get('github') ==
             {'client_id': 'Ov23liFixture'}, 'the GitHub plugin never declared its client_id')
        wait(lambda: admin.call('app_address')['url'] == 'wss://test.ts.net:8743/v1',
             'no app address from the messaging endpoint')

        # A failing step fails the job with its output; running it again finishes it.
        port = free_port()
        fixture.fail_at('enable --now')
        job = admin.call('instance_add', {'name': 'ana', 'display_name': 'Ana', 'port': port})['job']
        check(job['kind'] == 'instance_add' and job['state'] == 'running', job)
        check(job['steps'][0] == 'record' and 'pair' not in job['steps'], job)
        ended, steps = wait_job(admin, job)
        check(ended['state'] == 'failed' and ended['step'] == 'worker', ended)
        check('injected failure' in ended['error'], ended)
        job = admin.call('instance_add', {'name': 'ana', 'display_name': 'Ana', 'port': port})['job']
        ended, _ = wait_job(admin, job)
        check(ended['state'] == 'done', ended)
        check(ended['result']['web_url'] == f'https://test.ts.net:{port}/', ended)
        their_config = (fixture.root_of('ana') / 'config/muxscope/config.toml').read_text()
        check('client_id = "Ov23liFixture"' in their_config, their_config)
        # Done brings her first code: her worker linked first.
        first = ended['result']['pairing']
        check(first and len(first['code']) >= 16 and first['qr'].startswith('muxscope://pair?'), ended)
        refused = admin.call('instance_add', {'name': 'ana'}, error=True)
        check(refused.startswith('exists'), refused)

        # Each side serves the other on its own socket; the socket names the caller.
        ana = owned_worker.Control(fixture.person_env('ana'), name='app')
        row = admin.call('instances')['instances'][0]
        check(row['link'] == 'linked' and row['state'] == 'ready' and row['endpoint_up'], row)
        check('uid' not in row, row)
        check((fixture.links() / ADMIN / 'ana.sock').exists(), 'the admin does not serve her')
        check((fixture.links() / 'ana' / f'{ADMIN}.sock').exists(), 'she does not serve the admin')
        refused = ana.call('instances', error=True)
        check(refused.startswith('admin_only'), refused)
        # A caller on her socket that names someone else is nobody.
        with socket.socket(socket.AF_UNIX) as raw:
            raw.connect(str(fixture.links() / ADMIN / 'ana.sock'))
            raw.sendall(json.dumps({'type': 'request', 'id': 1, 'method': 'hello', 'params': {
                'protocol': 1, 'plugin': f'peer:{ADMIN}'}}).encode() + b'\n')
            raw.settimeout(10)
            answered = raw.recv(4096)
            check(answered == b'', f'a misnamed caller got an answer: {answered!r}')

        # A pairing code made by her worker, as her, never by the admin's.
        paired = admin.call('instance_pair', {'name': 'ana'})
        check(len(paired['code']) >= 16 and paired['qr'].startswith('muxscope://pair?'), paired)
        devices = fixture.root_of('ana') / 'state/muxscope/notifications/app-devices.json'
        check(json.loads(devices.read_text()).get('pairing'), 'no pairing in her own state')
        refused = ana.call('instance_pair', {'name': ADMIN}, error=True)
        check(refused.startswith('admin_only'), refused)

        admin.call('instance_rename', {'name': 'ana', 'display_name': 'Ana B'})
        check(fixture.entry('ana')['display_name'] == 'Ana B', fixture.entry('ana'))

        # Update and a share switch, as jobs.
        job = admin.call('instance_update', {'name': 'ana'})['job']
        ended, steps = wait_job(admin, job)
        check(ended['state'] == 'done' and ended['target'] == 'ana', ended)
        # The switch is the worker's People page, as the apps draw it.
        given = next(c for c in admin.call('ui_contributions')['contributions']
                     if c['plugin'] == 'muxscope' and c['slot'] == 'people')
        check(given['inline'] is True and given['on'] == {'page': 'people'}, given)
        page = admin.call('ui_page', {'plugin': 'muxscope', 'page': 'people-ana'})
        rows = page['nodes']
        check(rows['cap:services']['value'] is True and rows['cap:services']['kind'] == 'toggle_row', rows)
        check('not deleted' in rows['cap:master'].get('confirm_off', ''), rows['cap:master'])
        check(admin.call('ui_call', {'plugin': 'muxscope', 'page': 'people-ana', 'node': 'cap:services'}) == {},
              'the switch did not start')
        titled = lambda: next((j for j in admin.call('jobs')['jobs']
                               if j.get('title') == 'Turning Services off for Ana B'), None)
        wait(titled, 'no titled job for the switch')
        job = titled()
        ended, _ = wait_job(admin, job)
        check(ended['state'] == 'done', ended)
        wait(lambda: admin.call('ui_page', {'plugin': 'muxscope', 'page': 'people-ana'})['nodes']
             ['cap:services']['value'] is False, 'the page never showed the switch off')
        check('ui_unknown' in admin.call('ui_call', {'plugin': 'muxscope', 'page': 'people-ana',
                                                     'node': 'takes'}, error=True), 'a caption acted')
        modes = json.loads((fixture.root_of('ana') / 'state/muxscope/shared.json').read_text())
        check(modes['services'] == 'own', modes)
        fixture.actions()

        # The admin's machine commands in her Muxscope, through his worker.
        wait(lambda: admin.call('instances')['instances'][0]['link'] == 'linked', 'not relinked')
        listed = fixture.muxscope('machine', 'project', 'list', '--instance', 'ana')
        check(json.loads(listed.stdout) == {'projects': []}, listed.stdout)
        refused = fixture.muxscope('machine', 'project', 'list', '--instance', ADMIN,
                                   env=fixture.person_env('ana'), ok=False)
        check('admin_only' in refused.stderr or 'contained' in refused.stderr, refused.stderr)

        # Removal goes only while the plan is the one shown.
        plan = admin.call('instance_remove_plan', {'name': 'ana'})
        check(plan['lines'][0].startswith("Ana B's folder goes"), plan)
        stale = plan['plan'].split(':')[0] + ':0000000000000000'
        job = admin.call('instance_remove', {'plan': stale})['job']
        ended, _ = wait_job(admin, job)
        check(ended['state'] == 'failed' and 'changed' in ended['error'], ended)
        check(fixture.root_of('ana').exists(), 'removed on a stale plan')
        ana.close()
        job = admin.call('instance_remove', {'plan': plan['plan']})['job']
        ended, steps = wait_job(admin, job)
        check(ended['state'] == 'done', ended)
        check(not fixture.root_of('ana').exists(), 'not removed')
        check(fixture.entry('ana') is None, 'registry entry left')
        wait(lambda: not (fixture.links() / ADMIN / 'ana.sock').exists(),
             'the admin still serves a removed person')

        # A job's process ends with its worker.
        (base / 'hang').write_text('enable --now muxscope-person-schedule@zed')
        job = admin.call('instance_add', {'name': 'zed', 'port': free_port()})['job']
        wait(lambda: next(j for j in admin.call('jobs')['jobs'] if j['id'] == job['id'])['step']
             == 'worker', 'the job never reached worker', timeout=60)
        admin.close()
        running = job_processes('zed')
        check(running, 'no process runs the job')
        stack.close()
        wait(lambda: not any(alive(pid) for pid in running), 'the job outlived its worker', 15)
    finally:
        stack.close()
        (base / 'hang').unlink(missing_ok=True)
        subprocess.run(['pkill', '-f', f'{base}/bin/systemctl .*zed'], check=False)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'instances: FAILED: {error}', file=sys.stderr)
        sys.exit(1)
