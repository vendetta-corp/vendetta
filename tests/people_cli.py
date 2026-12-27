#!/usr/bin/env python3
"""`vendetta people` against stand-ins: never sudo, the owner's units, or tailscale.

People live under the test's own account: each is a real Vendetta worker that
the stand-in `systemctl` (tests/stand_in_instances.py) starts from the template
units `people add` writes in the test's own XDG_CONFIG_HOME, in their folder
under the test's state directory. `tailscale` is a stand-in too. Nothing here
needs Podman: the admin's config turns people's Masters off (tests/sandboxes.py
makes them).

`people add` writes a new person's three defaults (Claude, Git, Voice) to the
sharing store, and `remove` takes their entries.

Then the same through an owned worker's methods, as the apps call them: jobs
and their steps, `people_connect` with a pairing code made by the person's own
worker over the link it serves the admin, a host agent's `people_*` calls,
their Master off and on as a titled job, `vendetta people list`, and the job
ending with its worker.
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
import urllib.request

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
            '[plugins.app]\nlisten = "127.0.0.1:8743"\n'
            'public_url = "wss://test.ts.net:8743/v1"\n'
            '[plugins.github]\nclient_id = "Ov23liFixture"\n'
            f'[people]\nmaster = {"true" if master else "false"}\n')
        # Short: native bridges' sockets live under it.
        self.state = Path(tempfile.mkdtemp(prefix='vt-pc-'))
        # Short: link sockets live under it.
        self.runtime = Path(tempfile.mkdtemp(prefix='mxi-'))
        self.xdg_config = base / 'xdg-config'
        self.xdg_config.mkdir()
        self.env = {
            'PATH': os.environ['PATH'],
            'LANG': 'C.UTF-8',
            'HOME': os.environ['HOME'],
            'XDG_STATE_HOME': str(self.state),
            # Their own: units, and `people list` never reaching the owner's worker.
            'XDG_CONFIG_HOME': str(self.xdg_config),
            'XDG_RUNTIME_DIR': str(self.runtime),
            'VENDETTA_INSTANCE_ROOT': str(self.root),
            'VENDETTA_INSTANCE_BIN': str(bin_dir),
        }
        self.registry = self.state / 'vendetta/instances.json'
        self.log = base / 'log.jsonl'

    def people(self):
        return self.state / 'vendetta/people'

    def root_of(self, name):
        return self.people() / name

    def links(self):
        return self.runtime / 'vendetta/links'

    def person_env(self, name):
        """The environment `vendetta person NAME` gives their worker."""
        root = self.root_of(name)
        return dict(self.env, XDG_STATE_HOME=str(root / 'state'),
                    XDG_CONFIG_HOME=str(root / 'config'),
                    XDG_RUNTIME_DIR=str(self.runtime / 'vendetta/people' / name))

    def vendetta(self, *args, env=None, ok=True, timeout=120):
        result = subprocess.run(
            [str(self.binary), *args], env=env or self.env, stdin=subprocess.DEVNULL,
            capture_output=True, text=True, timeout=timeout)
        if ok and result.returncode != 0:
            raise AssertionError(f'{args} failed:\n{result.stdout}\n{result.stderr}')
        if not ok and result.returncode == 0:
            raise AssertionError(f'{args} should fail:\n{result.stdout}')
        return result

    def run(self, *args, ok=True):
        return self.vendetta('--config', str(self.config), 'people', *args, ok=ok)

    def systemctl(self, *args):
        """The stand-in, never the owner's."""
        subprocess.run([str(self.base / 'bin/systemctl'), '--user', *args], env=self.env, check=True, capture_output=True, timeout=60)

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

    def entries(self, person=None):
        """The sharing store's entries, or those naming `person`."""
        path = self.state / 'vendetta/sharing.json'
        entries = json.loads(path.read_text())['entries'] if path.exists() else []
        if person is None:
            return entries
        return [e for e in entries if e['to'] == f'person:{person}' or e['to'].startswith(f'project:{person}/')]

    def stop_workers(self):
        os.environ.update({'VENDETTA_INSTANCE_ROOT': str(self.root),
                           'XDG_CONFIG_HOME': str(self.xdg_config)})
        import importlib
        stand_in = importlib.reload(stand_in_instances)
        stand_in.stop_all()

    def close(self):
        self.stop_workers()
        shutil.rmtree(self.runtime, ignore_errors=True)
        shutil.rmtree(self.state, ignore_errors=True)


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def page(port):
    """What a browser gets at an app endpoint's own address; nothing while it does not answer."""
    try:
        with urllib.request.urlopen(f'http://127.0.0.1:{port}/', timeout=5) as answer:
            return answer.read().decode()
    except OSError:
        return ''


def mode(path):
    return stat.S_IMODE(os.lstat(path).st_mode)


def wait(condition, message, timeout=30):
    deadline = time.monotonic() + timeout
    while not condition():
        check(time.monotonic() < deadline, message)
        time.sleep(0.1)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', default=str(HERE.parent / 'target/itest/vendetta'))
    options = parser.parse_args()
    binary = Path(options.binary).resolve()
    check((binary.parent / 'vendetta-app').exists(), 'build vendetta-app first')
    check((binary.parent / 'vendetta-github').exists(), 'build vendetta-github first')
    with tempfile.TemporaryDirectory(prefix='mx-people-', dir=HERE.parent / 'target') as base:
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
    print('people: ok')


def scenario(fixture):
    port = free_port()

    # A dry run prints the plan with the next free port and changes nothing.
    # No worker here, so no app address to take the host from: it is given.
    refused = fixture.run('add', 'ana', '--dry-run', ok=False)
    check('--tailnet-host' in refused.stderr, refused.stderr)
    plan = fixture.run('add', 'ana', '--dry-run', *HOST).stdout
    check('sudo' not in plan, plan)
    check('systemctl --user enable --now vendetta-person-schedule@ana.service '
          'vendetta-person-notify@ana.service' in plan, plan)
    # Vendetta never runs tailscale; without the plugin nothing serves the port.
    check('tailscale' not in plan, plan)
    check(fixture.actions() == [], 'a dry run changed something')
    check(not fixture.registry.exists(), 'a dry run wrote the registry')
    check(not fixture.people().exists(), 'a dry run made a folder')

    # The admin is never a person; a folder Vendetta did not make is never taken.
    refused = fixture.run('add', ADMIN, *HOST, ok=False)
    check('is you' in refused.stderr, refused.stderr)
    (fixture.people() / 'bob').mkdir(parents=True)
    refused = fixture.run('add', 'bob', *HOST, ok=False)
    check('not a person Vendetta added' in refused.stderr, refused.stderr)
    shutil.rmtree(fixture.people() / 'bob')
    check(fixture.actions() == [], 'refusing ran something')

    # Fail at several steps; each rerun goes on without repeating what is done.
    done = []
    for failing in ('daemon-reload', 'enable --now'):
        fixture.fail_at(failing)
        result = fixture.run('add', 'ana', '--port', str(port), *HOST, ok=False)
        check('Rerun `vendetta people add ana`' in result.stderr, result.stderr)
        ran = fixture.actions()
        if done:
            check(any(done[-1] in command for command in ran), f'{done[-1]} was not retried: {ran}')
        for earlier in done[:-1]:
            check(not any(earlier in command for command in ran), f'{earlier} ran again: {ran}')
        check(fixture.entry('ana')['state'] == 'adding', fixture.entry('ana'))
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
    config_path = root / 'config/vendetta/config.toml'
    check(mode(config_path) == 0o600, oct(mode(config_path)))
    config = config_path.read_text()
    check('name = "ana"' in config and f'admin = "{ADMIN}"' in config, config)
    check(f'listen = "127.0.0.1:{port}"' in config, config)
    check(f'public_url = "wss://test.ts.net:{port}/v1"' in config, config)
    check('prefix = "vendetta.ana."' in config and 'runtime = "podman"' in config, config)
    check('pids = 1024' in config and 'max_projects = 5' in config, config)
    # Without the admin's worker, no plugin declares what people inherit.
    check('client_id' not in config, config)
    check('enabled = false' in config, 'their tmux host is not off')
    units = fixture.xdg_config / 'systemd/user'
    for name in ('vendetta-person-schedule@.service', 'vendetta-person-notify@.service'):
        text = (units / name).read_text()
        check(f'{fixture.binary} person %i' in text and 'KillMode=process' in text, text)
    # Without [people] master, no one has a Master, whatever their switch says.
    check('[master]\n' in config and '[master.start]' not in config, config)
    # What a new person gets: Claude, Git, and Voice, in the sharing store; no
    # file of what they take in their folder, no flags in the registry.
    defaults = [{'to': 'person:ana', 'what': what} for what in ('claude', 'git', 'voice')]
    check(fixture.entries('ana') == defaults, fixture.entries())
    check(mode(fixture.state / 'vendetta/sharing.json') == 0o600, 'the store is not private')
    check(not (root / 'state/vendetta/shared.json').exists(), 'shared.json was written')
    check(not {'claude', 'git', 'services', 'applied'} & set(fixture.entry('ana')), fixture.entry('ana'))
    # Her worker serves the admin on its own socket, private.
    served = fixture.links() / 'ana' / f'{ADMIN}.sock'
    wait(served.exists, f'{served} never came')
    check(mode(fixture.links() / 'ana') == 0o700 and mode(served) == 0o600, 'link modes')
    check(fixture.entry('ana')['state'] == 'ready', fixture.entry('ana'))
    check('uid' not in fixture.entry('ana'), fixture.entry('ana'))

    # Her agents run only in her sandbox projects.
    ana = fixture.person_env('ana')
    refused = fixture.vendetta('agent', 'create', '--cwd', str(root / 'home'), '--provider',
                               'claude', env=ana, ok=False)
    check('contained' in refused.stderr, refused.stderr)
    # Without a Master she has no Chats yet: an agent with no project is refused too.
    refused = fixture.vendetta('agent', 'create', '--provider', 'claude', env=ana, ok=False)
    check('contained' in refused.stderr, refused.stderr)
    refused = fixture.vendetta('person', 'ana', 'sandbox', 'image', 'build', ok=False)
    check('image_unavailable' in refused.stderr, refused.stderr)
    refused = fixture.vendetta('person', 'nobody', 'notify', 'status', ok=False)
    check('not a person Vendetta added' in refused.stderr, refused.stderr)
    # Her pairing code comes from the plugin serving her apps, run as her; her
    # plugins' commands register in her own Vendetta.
    paired = json.loads(fixture.vendetta('person', 'ana', 'pair', '--json').stdout)
    check(paired['qr'].startswith('vendetta://pair?'), paired)
    devices = json.loads(fixture.vendetta('person', 'ana', 'app', 'devices').stdout)
    check(isinstance(devices, (list, dict)), devices)

    # A finished add only shows a new pairing code.
    fixture.run('add', 'ana', '--no-pair', *HOST)
    check(fixture.actions() == [], f'a finished add ran something: {fixture.actions()}')

    # Update: her worker restarts and her sandboxes move; no flag says what she takes.
    refused = fixture.run('update', 'ana', '--git', 'own', ok=False)
    check('--git' in refused.stderr, refused.stderr)
    result = fixture.run('update', 'ana')
    ran = fixture.actions()
    check('systemctl --user restart vendetta-person-schedule@ana.service '
          'vendetta-person-notify@ana.service' in ran, ran)
    check('$ vendetta person ana sandbox image refresh' in result.stdout, result.stdout)
    check('No sandboxes' in result.stdout, result.stdout)
    check(fixture.entries('ana') == defaults, 'an update changed what she gets')
    # Her worker takes the admin's web address as it starts, as an install does before any update: her
    # old links never open the page that says how to run the web app.
    own = fixture.xdg_config / 'vendetta/config.toml'
    own.parent.mkdir(exist_ok=True)
    own.write_text('[plugins.app]\nweb_address = "https://web.test.ts.net"\n')
    fixture.systemctl('restart', 'vendetta-person-notify@ana.service')
    wait(lambda: 'data-app="https://web.test.ts.net/"' in page(fixture.entry('ana')['port']), 'her links lead nowhere')
    own.unlink()
    fixture.actions()
    # Her Master off, then on again: the registry follows, with no sandbox to stop.
    fixture.run('update', 'ana', '--master', 'off')
    check(fixture.entry('ana')['master'] is False, fixture.entry('ana'))
    fixture.run('update', 'ana', '--master', 'on')
    check(fixture.entry('ana')['master'] is True, fixture.entry('ana'))
    # A table the admin added by hand stays; what Vendetta owns comes back.
    config_path.write_text(config_path.read_text().replace('pids = 1024', 'pids = 9')
                           + '\n[plugins.ntfy]\nenabled = false\nurl = "https://ntfy.sh/t"\n')
    fixture.run('update', 'ana')
    config = config_path.read_text()
    check('pids = 1024' in config and 'ntfy.sh/t' in config, config)
    served = fixture.links() / 'ana' / f'{ADMIN}.sock'
    wait(served.exists, 'not back after update')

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
    check(not (fixture.runtime / 'vendetta/people/ana').exists(), 'runtime left behind')
    check(not (fixture.links() / 'ana').exists(), 'link sockets left behind')
    check(fixture.entry('ana') is None, 'registry entry left behind')
    check(fixture.entries('ana') == [], f'her sharing entries stayed: {fixture.entries()}')

    # --keep-state keeps the folder.
    fixture.run('add', 'cat', '--port', str(free_port()), '--no-pair', *HOST)
    fixture.actions()
    fixture.run('remove', 'cat', '--keep-state', '--confirm', 'cat')
    kept = fixture.people() / '.removed' / f'cat-{datetime.date.today():%Y%m%d}'
    check((kept / 'config/vendetta/config.toml').is_file(), 'state not kept')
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
    """Vendetta processes running `people add ... NAME` for a job."""
    found = []
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit():
            continue
        try:
            argv = (entry / 'cmdline').read_bytes().split(b'\0')
        except OSError:
            continue
        if b'people' in argv and b'add' in argv and name.encode() in argv \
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
        check(admin.call('people_overview')['people'] == [], 'people before any')
        # The admin's GitHub plugin declares the client ID people take, and messaging
        # its endpoint, whose host new people's addresses use.
        wait(lambda: admin.call('provider_inherits')['plugins'].get('github') ==
             {'client_id': 'Ov23liFixture'}, 'the GitHub plugin never declared its client_id')
        wait(lambda: admin.call('app_address')['url'] == 'wss://test.ts.net:8743/v1',
             'no app address from the messaging endpoint')

        # A failing step fails the job with its output; running it again finishes it.
        port = free_port()
        fixture.fail_at('enable --now')
        job = admin.call('people_add', {'name': 'ana', 'display_name': 'Ana', 'port': port})['job']
        check(job['kind'] == 'people_add' and job['state'] == 'running' and job['person'] is None, job)
        check(job['steps'][0] == 'record' and 'pair' not in job['steps'], job)
        ended, steps = wait_job(admin, job)
        check(ended['state'] == 'failed' and ended['step'] == 'worker', ended)
        check('injected failure' in ended['error'], ended)
        job = admin.call('people_add', {'name': 'ana', 'display_name': 'Ana', 'port': port})['job']
        ended, _ = wait_job(admin, job)
        check(ended['state'] == 'done', ended)
        their_config = (fixture.root_of('ana') / 'config/vendetta/config.toml').read_text()
        check('client_id = "Ov23liFixture"' in their_config, their_config)
        # Done brings how to connect: her worker linked first.
        first = ended['result']['connect']
        address = f'https://test.ts.net:{port}/'
        check(first and first['url'] == address and len(first['code']) >= 16, ended)
        check(first['qr'] == f'vendetta://pair?url=wss://test.ts.net:{port}/v1&code={first["code"]}', first)
        invite = f'In the Vendetta app on your iPhone, enter test.ts.net:{port} and '
        check(first['invite'] == f'{invite}{first["code"]}.', first)
        check('fallback_url' not in first, first)
        refused = admin.call('people_add', {'name': 'ana'}, error=True)
        check(refused.startswith('exists'), refused)

        # Each side serves the other on its own socket; the socket names the caller.
        ana = owned_worker.Control(fixture.person_env('ana'), name='app')
        row = admin.call('people_overview')['people'][0]
        check(row['status'] == 'online' and row['address'] == {'state': 'live', 'url': address}, row)
        check(row['sharing'][0]['what'] == 'claude' and row['line'].startswith('Claude · Git · Voice'), row)
        check('uid' not in row, row)
        check((fixture.links() / ADMIN / 'ana.sock').exists(), 'the admin does not serve her')
        check((fixture.links() / 'ana' / f'{ADMIN}.sock').exists(), 'she does not serve the admin')
        refused = ana.call('people_add', {'name': 'x'}, error=True)
        check(refused.startswith('admin_only'), refused)
        her_view = ana.call('people_overview')
        check(her_view['me']['name'] == 'ana' and 'everyone' not in her_view, her_view)
        # A caller on her socket that names someone else is nobody.
        with socket.socket(socket.AF_UNIX) as raw:
            raw.connect(str(fixture.links() / ADMIN / 'ana.sock'))
            raw.sendall(json.dumps({'type': 'request', 'id': 1, 'method': 'hello', 'params': {
                'protocol': 1, 'plugin': f'peer:{ADMIN}'}}).encode() + b'\n')
            raw.settimeout(10)
            answered = raw.recv(4096)
            check(answered == b'', f'a misnamed caller got an answer: {answered!r}')

        # A pairing code made by her worker, as her, never by the admin's.
        paired = admin.call('people_connect', {'name': 'ana'})
        check(len(paired['code']) >= 16 and paired['code'] != first['code'] and paired['url'] == address, paired)
        devices = fixture.root_of('ana') / 'state/vendetta/notifications/app-devices.json'
        check(json.loads(devices.read_text()).get('pairing'), 'no pairing in her own state')
        refused = ana.call('people_connect', {'name': ADMIN}, error=True)
        check(refused.startswith('admin_only'), refused)
        shown = fixture.vendetta('--config', str(fixture.config), 'people', 'connect', 'ana').stdout
        check('Code: ' in shown and invite in shown and '▀' in shown, shown)

        # A host agent runs `vendetta people` as the owner does.
        renamed = owned_worker.call_without_terminal(
            fixture.env, 'people_rename', {'name': 'ana', 'display_name': 'Ana B'})
        check(renamed.get('result') == {'name': 'ana', 'display_name': 'Ana B'}, renamed)
        check(fixture.entry('ana')['display_name'] == 'Ana B', fixture.entry('ana'))
        listed = fixture.vendetta('--config', str(fixture.config), 'people', 'list').stdout
        check('Ana B (ana) · online' in listed and 'Claude · Git · Voice' in listed, listed)

        # Update and a share switch, as jobs.
        job = admin.call('people_update', {'name': 'ana'})['job']
        ended, steps = wait_job(admin, job)
        check(ended['state'] == 'done' and ended['target'] == 'ana' and ended['kind'] == 'people_update', ended)
        # Their Master off and on, as titled jobs; off asks first in the apps.
        check('can be resumed' in row['master_off_confirm'], row)
        job = admin.call('people_master', {'name': 'ana', 'on': False})['job']
        check(job['title'] == 'Turning Ana B\'s Master off', job)
        ended, _ = wait_job(admin, job)
        check(ended['state'] == 'done' and fixture.entry('ana')['master'] is False, ended)
        check(admin.call('people_overview')['people'][0]['master'] is False, 'the overview kept her Master')
        ended, _ = wait_job(admin, admin.call('people_master', {'name': 'ana', 'on': True})['job'])
        check(ended['state'] == 'done' and fixture.entry('ana')['master'] is True, ended)
        # No People page or switch of the worker's own any more.
        check(not any(c['plugin'] == 'vendetta' and c['slot'] == 'people'
                      for c in admin.call('ui_contributions')['contributions']), 'a People page stayed')
        fixture.actions()

        # The admin's sandbox commands in her Vendetta, through his worker.
        wait(lambda: admin.call('people_overview')['people'][0]['status'] == 'online', 'not relinked')
        listed = fixture.vendetta('sandbox', 'project', 'list', '--person', 'ana')
        check(json.loads(listed.stdout) == {'projects': [], 'hosts': []}, listed.stdout)
        refused = fixture.vendetta('sandbox', 'project', 'list', '--person', ADMIN,
                                   env=fixture.person_env('ana'), ok=False)
        check('admin_only' in refused.stderr or 'contained' in refused.stderr, refused.stderr)

        # Removal goes only while the plan is the one shown.
        plan = admin.call('people_remove_plan', {'name': 'ana'})
        check(plan['lines'][0].startswith("Ana B's folder goes"), plan)
        stale = plan['plan'].split(':')[0] + ':0000000000000000'
        job = admin.call('people_remove', {'plan': stale})['job']
        ended, _ = wait_job(admin, job)
        check(ended['state'] == 'failed' and 'changed' in ended['error'], ended)
        check(fixture.root_of('ana').exists(), 'removed on a stale plan')
        ana.close()
        job = admin.call('people_remove', {'plan': plan['plan']})['job']
        ended, steps = wait_job(admin, job)
        check(ended['state'] == 'done', ended)
        check(not fixture.root_of('ana').exists(), 'not removed')
        check(fixture.entry('ana') is None, 'registry entry left')
        wait(lambda: not (fixture.links() / ADMIN / 'ana.sock').exists(),
             'the admin still serves a removed person')

        # A job's process ends with its worker.
        (base / 'hang').write_text('enable --now vendetta-person-schedule@zed')
        job = admin.call('people_add', {'name': 'zed', 'port': free_port()})['job']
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
        print(f'people: FAILED: {error}', file=sys.stderr)
        sys.exit(1)
