#!/usr/bin/env python3
"""`muxscope instance` against stand-ins: never a real user, sudo, or tailscale.

The stand-ins (tests/stand_in_instances.py) log every command and act on a
fake root under the test's own folder; the owner's installed artifacts are a
fixture folder, and the instance's worker is a loopback HTTP fixture.

Then the same through an owned worker's methods, as the apps call them: jobs
and their steps, the `sudo_password` refusal, and a pairing code made by a
fixture instance's worker over the link (`MUXSCOPE_PEER_TEST`).
"""
import argparse
import contextlib
import datetime
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import owned_worker  # noqa: E402


def free_port():
    with socket.socket() as probe:
        probe.bind(('127.0.0.1', 0))
        return probe.getsockname()[1]


class Fixture:
    def __init__(self, base, binary):
        self.base = base
        self.root = base / 'root'
        self.source = base / 'source'
        bin_dir = base / 'bin'
        for folder in ('etc', 'home', 'tmp', 'var/tmp', 'proc'):
            (self.root / folder).mkdir(parents=True)
        (self.root / 'etc/passwd').write_text(
            'root:x:0:0::/root:/bin/bash\nbob:x:60010:60010::/home/bob:/bin/bash\n'
            f'owner:x:{os.getuid()}:{os.getgid()}::/home/owner:/bin/bash\n')
        (self.root / 'etc/group').write_text('root:x:0:\nbob:x:60010:\ndocker:x:958:owner\n')
        (self.root / 'etc/subuid').write_text('owner:100000:65536\n')
        (self.root / 'etc/subgid').write_text('owner:100000:65536\n')
        bin_dir.mkdir()
        for program in ('sudo', 'tailscale'):
            (bin_dir / program).symlink_to(HERE / 'stand_in_instances.py')
        installed = self.source / 'bin'
        installed.mkdir(parents=True)
        shutil.copy(binary, installed / 'muxscope')
        (installed / 'muxscope-messaging').write_text('messaging 1\n')
        (installed / 'muxscope-host-tmux').write_text('host 1\n')
        (installed / 'muxscope-github').write_text('github 1\n')
        web = self.source / 'share/muxscope/web'
        web.mkdir(parents=True)
        (web / 'index.html').write_text('<!doctype html>\n')
        claude = self.source / 'share/claude/versions/2.1.318'
        claude.parent.mkdir(parents=True)
        claude.write_text("#!/bin/sh\necho '2.1.318 (Claude Code)'\n")
        claude.chmod(0o755)
        (installed / 'claude').symlink_to(claude)
        self.config = base / 'config.toml'
        self.config.write_text(
            '[plugins.messaging.app]\nlisten = "127.0.0.1:8743"\n'
            'public_url = "wss://test.ts.net:8743/v1"\n'
            '[plugins.github]\nclient_id = "Ov23liFixture"\n')
        state = base / 'state'
        state.mkdir(mode=0o700)
        self.env = {
            'PATH': os.environ['PATH'],
            'LANG': 'C.UTF-8',
            'HOME': os.environ['HOME'],
            'XDG_STATE_HOME': str(state),
            # Its own, so `instance list` never reaches the owner's worker.
            'XDG_RUNTIME_DIR': str(base / 'run'),
            'MUXSCOPE_INSTANCE_ROOT': str(self.root),
            'MUXSCOPE_INSTANCE_BIN': str(bin_dir),
            'MUXSCOPE_INSTANCE_SOURCE': str(self.source),
        }
        self.binary = binary
        self.registry = state / 'muxscope/instances.json'
        self.log = base / 'log.jsonl'

    def run(self, *args, ok=True):
        result = subprocess.run(
            [str(self.binary), '--config', str(self.config), 'instance', *args],
            env=self.env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=120)
        if ok and result.returncode != 0:
            raise AssertionError(f'{args} failed:\n{result.stdout}\n{result.stderr}')
        if not ok and result.returncode == 0:
            raise AssertionError(f'{args} should fail:\n{result.stdout}')
        return result

    def commands(self):
        """The logged commands since the last call, as strings."""
        if not self.log.exists():
            return []
        text = self.log.read_text()
        self.log.unlink()
        return [' '.join(json.loads(line)) for line in text.splitlines()]

    def actions(self):
        """Logged commands that change something (reads left out)."""
        reads = ('sudo cat ', 'sudo -v', 'sudo -n true', 'sudo test ', 'tailscale serve status', 'sudo du ',
                 'sudo systemctl --user -M ana@ is-active', 'sudo systemctl --user -M cat@ is-active',
                 'sudo systemctl --user -M dan@ is-active')
        return [c for c in self.commands() if not c.startswith(reads)]

    def fail_at(self, text):
        (self.base / 'fail').write_text(text)

    def entry(self, name):
        registry = json.loads(self.registry.read_text()) if self.registry.exists() else {}
        return next((i for i in registry.get('instances', []) if i['name'] == name), None)

    def listed(self):
        return {row['name']: row for row in json.loads(self.run('list', '--json').stdout)}

    def stop_workers(self):
        for pid in self.base.glob('worker-*.pid'):
            try:
                os.kill(int(pid.read_text()), 15)
            except ProcessLookupError:
                pass


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--binary', default=str(HERE.parent / 'target/debug/muxscope'))
    options = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix='mx-instances-', dir=HERE.parent / 'target') as base:
        fixture = Fixture(Path(base), Path(options.binary).resolve())
        try:
            scenario(fixture)
            fixture.stop_workers()
            worker_scenario(fixture)
        finally:
            fixture.stop_workers()
    print('instances: ok')


def scenario(fixture):
    port = free_port()

    # A dry run prints the plan with the next free port and changes nothing.
    plan = fixture.run('add', 'ana', '--dry-run').stdout
    check('sudo useradd --create-home --user-group --shell /bin/bash ana' in plan, plan)
    check('sudo tailscale serve --bg --https=8744 http://127.0.0.1:8744' in plan, plan)
    check(fixture.actions() == [], 'a dry run changed something')
    check(not fixture.registry.exists(), 'a dry run wrote the registry')

    # The owner's own user is never an instance.
    refused = fixture.run('add', 'owner', ok=False)
    check('is you' in refused.stderr, refused.stderr)

    # A user Muxscope did not add is never adopted.
    refused = fixture.run('add', 'bob', ok=False)
    check('not an instance Muxscope added' in refused.stderr, refused.stderr)
    check(fixture.actions() == [], 'refusing bob ran something')

    # Fail at several steps; each rerun goes on without repeating what is done.
    # The failed command is retried; the ones that succeeded before it never run again.
    done = []
    for failing in ('enable-linger', 'instance setup', 'instance share', 'enable --now', 'serve --bg'):
        fixture.fail_at(failing)
        result = fixture.run('add', 'ana', '--port', str(port), ok=False)
        check('Rerun `muxscope instance add ana`' in result.stderr, result.stderr)
        ran = fixture.actions()
        if done:
            check(any(done[-1] in command for command in ran), f'{done[-1]} was not retried: {ran}')
        for earlier in ['useradd', *done[:-1]] if done else []:
            check(not any(earlier in command for command in ran), f'{earlier} ran again: {ran}')
        check(fixture.entry('ana')['state'] == 'adding', fixture.entry('ana'))
        check(fixture.listed()['ana']['state'].startswith('incomplete: '), fixture.listed())
        done.append(failing)
    check(fixture.entry('ana')['failed_step'] == 'serve', fixture.entry('ana'))
    result = fixture.run('add', 'ana')
    ran = fixture.actions()
    check(ran[0] == f'sudo tailscale serve --bg --https={port} http://127.0.0.1:{port}', ran)
    check('Pairing code: TEST1-CODE2' in result.stdout, result.stdout)
    check(not any('useradd' in command for command in ran), ran)

    home = fixture.root / 'home/ana'
    check((home.stat().st_mode & 0o777) == 0o700, 'home is not 0700')
    for binary in ('muxscope', 'muxscope-messaging', 'muxscope-host-tmux', 'muxscope-github'):
        check((home / '.local/bin' / binary).is_file(), binary)
    check(os.readlink(home / '.local/bin/claude').endswith('/share/claude/versions/2.1.318'),
          'claude link')
    config = (home / '.config/muxscope/config.toml').read_text()
    check(f'listen = "127.0.0.1:{port}"' in config, config)
    check(f'public_url = "wss://test.ts.net:{port}/v1"' in config, config)
    check('[machines]\nruntime = "podman"\n' in config, config)
    # Their own GitHub, through the admin's OAuth App.
    check('[plugins.github]\nclient_id = "Ov23liFixture"\n' in config, config)
    unit = (home / '.config/systemd/user/muxscope-schedule.service').read_text()
    check('KillMode=process' in unit, unit)
    notify = (home / '.config/systemd/user/muxscope-notify.service').read_text()
    check('KillMode=process' in notify and 'notify run' in notify, notify)
    check((home / '.claude/skills/muxscope/hooks/bridge.js').is_file(), 'Mod not installed')
    check('ana:' in (fixture.root / 'etc/subuid').read_text(), 'no subuid range')
    check(not (home / '.local/.muxscope-incoming').exists(), 'incoming left behind')
    # The admin's Claude proxy: its folder for the instance, and the socket mode's variables.
    proxy = fixture.root / 'var/lib/muxscope-claude/ana'
    check(proxy.is_dir() and (proxy.stat().st_mode & 0o7777) == 0o2750, 'no Claude proxy folder')
    variables = (home / '.config/environment.d/60-muxscope-claude.conf').read_text()
    check('ANTHROPIC_UNIX_SOCKET=/var/lib/muxscope-claude/ana/host/claude.sock' in variables
          and 'CLAUDE_CODE_OAUTH_TOKEN=ssh-placeholder' in variables
          and 'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1' in variables, variables)
    check(not (home / '.claude/.credentials.json').exists(), 'a credentials file stayed')
    # The admin's git proxy: their git config includes its gitconfig, once.
    include = 'path = /var/lib/muxscope-claude/ana/host/gitconfig'
    gitconfig = lambda: (home / '.gitconfig').read_text() if (home / '.gitconfig').exists() else ''
    check(gitconfig().count(include) == 1, gitconfig())
    everything = {'claude': 'proxy', 'git': 'proxy', 'voice': 'proxy'}
    check(fixture.entry('ana')['applied'] == everything, fixture.entry('ana'))
    # Voice: the marker their worker reads, in their state folder.
    shared = lambda: json.loads((home / '.local/state/muxscope/shared.json').read_text())
    check(shared() == everything, shared())
    providers = {p['id']: p for p in fixture.listed()['ana']['providers']}
    check(set(providers) == {'claude-login', 'git-proxy', 'voice'}
          and all(p['origin'] == 'admin' and p['state']['status'] == 'shared'
                  and p['actions'] == ['unshare'] for p in providers.values()), providers)
    check('yours: claude-login, git-proxy, voice; their own: nothing' in fixture.run('list').stdout,
          fixture.run('list').stdout)

    listed = fixture.listed()['ana']
    check(listed['state'] == 'ready' and listed['endpoint'] == 'up', listed)
    check(listed['version'].endswith('current)'), listed)

    # A finished add only shows a new pairing code.
    fixture.run('add', 'ana', '--no-pair')
    check(fixture.actions() == [], 'a finished add ran something')

    # Update: current is skipped; a new owner build is copied and restarted.
    result = fixture.run('update')
    check('ana is current' in result.stdout, result.stdout)
    check(fixture.actions() == [], 'a current update ran something')
    # Their own git login, then the admin's again: the include goes, then comes back once.
    (home / '.gitconfig').write_text(gitconfig() + '[user]\n\tname = Ana\n')
    fixture.run('update', 'ana', '--git', 'own', '--voice', 'own')
    ran = fixture.actions()
    check(any('instance share' in command and command.endswith('--git own --voice own')
              for command in ran), ran)
    check(include not in gitconfig() and 'name = Ana' in gitconfig(), gitconfig())
    check(fixture.entry('ana')['applied'] == {**everything, 'git': 'own', 'voice': 'own'},
          fixture.entry('ana'))
    check(shared()['voice'] == 'own', shared())
    check('their own: git-proxy, voice' in fixture.run('list').stdout, fixture.run('list').stdout)
    check('ana is current' in fixture.run('update').stdout, 'own was set up again')
    check(fixture.actions() == [], 'a current update ran something')
    # A choice not yet set up shows as due, then the next update sets it up.
    registry = json.loads(fixture.registry.read_text())
    registry['instances'][0]['voice'] = 'proxy'
    fixture.registry.write_text(json.dumps(registry))
    voice = next(p for p in fixture.listed()['ana']['providers'] if p['id'] == 'voice')
    check(voice['state']['status'] == 'shared' and voice['actions'] == ['unshare']
          and voice['state'].get('detail') in ('Pending update', 'Not set up on your side'), voice)
    check('voice (at the next update)' in fixture.run('list').stdout, fixture.run('list').stdout)
    fixture.run('update', 'ana')
    check(shared()['voice'] == 'proxy', shared())
    # A registry from before the git proxy: the next update sets it up.
    registry = json.loads(fixture.registry.read_text())
    for entry in registry['instances']:
        for key in ('claude', 'git', 'voice', 'applied'):
            entry.pop(key, None)
    fixture.registry.write_text(json.dumps(registry))
    fixture.run('update', 'ana')
    check(gitconfig().count(include) == 1, gitconfig())
    check(fixture.entry('ana')['applied'] == everything, fixture.entry('ana'))
    fixture.run('update', 'ana')
    check(gitconfig().count(include) == 1, f'the include was added twice: {gitconfig()}')
    (fixture.source / 'bin/muxscope-messaging').write_text('messaging 2\n')
    check(fixture.listed()['ana']['version'].endswith('behind'), fixture.listed())
    fixture.run('update', 'ana')
    ran = fixture.actions()
    check('sudo systemctl --user -M ana@ restart muxscope-schedule.service muxscope-notify.service'
          in ran, ran)
    check(not any('share/claude' in command for command in ran), f'claude copied again: {ran}')
    check(any(command.endswith('/muxscope machine image refresh') for command in ran), ran)
    # Their host Claude's first run asks nothing: onboarding, and the
    # bypass warning their profile's --dangerously-skip-permissions shows.
    claude = json.loads((home / '.claude.json').read_text())
    check(claude.get('hasCompletedOnboarding') is True and 'theme' in claude, claude)
    settings = json.loads((home / '.claude/settings.json').read_text())
    check(settings.get('skipDangerousModePermissionPrompt') is True, settings)
    check((home / '.local/bin/muxscope-messaging').read_text() == 'messaging 2\n', 'not updated')
    check((home / '.config/muxscope/config.toml').read_text() == config, 'config rewritten')
    check(fixture.listed()['ana']['version'].endswith('current)'), fixture.listed())

    # Remove needs a terminal or --confirm, then takes everything listed.
    refused = fixture.run('remove', 'ana', ok=False)
    check('needs a terminal' in refused.stderr, refused.stderr)
    plan = fixture.run('remove', 'ana', '--dry-run').stdout
    check(f'sudo tailscale serve --https={port} off' in plan, plan)
    check(fixture.actions() == [], 'a dry remove changed something')
    (fixture.root / 'tmp/tmux-ana').mkdir()
    result = fixture.run('remove', 'ana', '--confirm', 'ana')
    check('/tmp/tmux-ana' in result.stdout, result.stdout)
    ran = fixture.actions()
    check(ran[0] == f'sudo tailscale serve --https={port} off', ran)
    check('sudo userdel --remove ana' in ran, ran)
    check(not home.exists(), 'home left behind')
    check('ana' not in (fixture.root / 'etc/passwd').read_text(), 'user left behind')
    check('ana' not in (fixture.root / 'etc/subuid').read_text(), 'subuid left behind')
    check(not (fixture.root / 'tmp/tmux-ana').exists(), 'tmp left behind')
    check(not (fixture.root / 'var/lib/muxscope-claude/ana').exists(), 'Claude proxy folder left behind')
    check(fixture.entry('ana') is None, 'registry entry left behind')
    check(json.loads((fixture.base / 'serve.json').read_text())['Web'] == {}, 'serve left')
    fixture.stop_workers()  # the stand-in's processes are not in the fake /proc

    # A gone user's uid that someone else now has is never acted on.
    fixture.run('add', 'dan', '--port', str(port), '--no-pair')
    fixture.actions()
    fixture.stop_workers()
    passwd = fixture.root / 'etc/passwd'
    passwd.write_text(passwd.read_text().replace('dan:x:', 'eve:x:'))
    (fixture.root / 'tmp/tmux-dan').mkdir()
    refused = fixture.run('remove', 'dan', '--confirm', 'dan', ok=False)
    check('now belongs to eve' in refused.stderr, refused.stderr)
    ran = fixture.actions()
    check(not any(word in command for command in ran for word in ('pkill', 'rm ', 'userdel')),
          f'acted on a reused uid: {ran}')
    check((fixture.root / 'tmp/tmux-dan').exists(), 'deleted a reused uid\'s file')

    # Without ranges from useradd, add gives one; --keep-home archives as root.
    (fixture.base / 'no-subids').touch()
    fixture.run('add', 'cat', '--port', str(free_port()), '--no-pair')
    ran = fixture.actions()
    check(any(command.startswith('sudo usermod --add-subuids') for command in ran), ran)
    fixture.run('remove', 'cat', '--keep-home', '--confirm', 'cat')
    archive = f'/home/cat.removed-{datetime.date.today():%Y%m%d}'
    ran = fixture.actions()
    check(f'sudo chown -R root:root {archive}' in ran, ran)
    check('sudo userdel cat' in ran, ran)
    check((fixture.root / archive.lstrip('/') / '.config/muxscope/config.toml').is_file(),
          'home not kept')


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
    runtime = Path(tempfile.mkdtemp(prefix='mxi-'))
    pid = os.getpid()
    people = [{'name': 'georgi', 'display_name': 'Georgi', 'admin': True,
               'socket': f'muxscope-test-peer-{pid}-georgi'},
              {'name': 'ana', 'display_name': 'Ana', 'socket': f'muxscope-test-peer-{pid}-ana'}]
    stack = contextlib.ExitStack()
    try:
        envs = {}
        for person in ('georgi', 'ana'):
            home = base / f'worker-{person}'
            (home / 'state/muxscope').mkdir(parents=True, mode=0o700)
            (home / 'state').chmod(0o700)
            env = dict(fixture.env, XDG_STATE_HOME=str(home / 'state'),
                       XDG_CONFIG_HOME=str(home / 'config'),
                       XDG_RUNTIME_DIR=str(runtime / person),
                       MUXSCOPE_PEER_TEST=json.dumps({'me': person, 'people': people}))
            (runtime / person).mkdir(mode=0o700)
            port = free_port()
            config = home / 'config.toml'
            config.write_text(f'[plugins.messaging.app]\nlisten = "127.0.0.1:{port}"\n'
                              f'public_url = "wss://test.ts.net:{port}/v1"\n')
            stack.enter_context(owned_worker.worker(
                fixture.binary, runtime / person / 'no-tmux.sock', config, env, home / 'worker.log'))
            envs[person] = env
        georgi = owned_worker.Control(envs['georgi'], name='app')
        ana = owned_worker.Control(envs['ana'], name='app')
        registry = base / 'worker-georgi/state/muxscope/instances.json'
        fixture.commands()

        check(georgi.call('instances')['instances'] == [], 'instances before any')
        refused = ana.call('instances', error=True)
        check(refused.startswith('admin_only'), refused)

        # sudo that asks for a password refuses before anything runs.
        (base / 'sudo-password').touch()
        refused = georgi.call('instance_add', {'name': 'ana'}, error=True)
        check(refused.startswith('sudo_password'), refused)
        check(fixture.actions() == [], 'a refused add ran something')
        check(not registry.exists(), 'a refused add wrote the registry')
        (base / 'sudo-password').unlink()

        # A failing step fails the job with its output; running it again finishes it.
        port = free_port()
        fixture.fail_at('enable-linger')
        job = georgi.call('instance_add', {'name': 'ana', 'display_name': 'Ana', 'port': port})['job']
        check(job['kind'] == 'instance_add' and job['state'] == 'running', job)
        check(job['steps'][0] == 'record' and 'pair' not in job['steps'], job)
        ended, steps = wait_job(georgi, job)
        check(ended['state'] == 'failed' and ended['step'] == 'linger', ended)
        check('injected failure' in ended['error'], ended)
        check('linger' in steps, steps)
        job = georgi.call('instance_add', {'name': 'ana', 'display_name': 'Ana', 'port': port})['job']
        ended, _ = wait_job(georgi, job)
        check(ended['state'] == 'done', ended)
        check(ended['result']['web_url'] == f'https://test.ts.net:{port}/', ended)
        # Done brings her first code: her worker linked first, so the apps never
        # see her unreachable right after adding her.
        first = ended['result']['pairing']
        check(first and len(first['code']) >= 16 and first['qr'].startswith('muxscope://pair?'), ended)
        check(georgi.call('instances')['instances'][0]['link'] == 'linked', 'not linked once done')
        entry = next(i for i in json.loads(registry.read_text())['instances'] if i['name'] == 'ana')
        check(entry['state'] == 'ready' and entry['display_name'] == 'Ana', entry)
        refused = georgi.call('instance_add', {'name': 'ana'}, error=True)
        check(refused.startswith('exists'), refused)
        fixture.actions()

        # The registry with each person's link and projects, read over it.
        deadline = time.monotonic() + 30
        while True:
            row = georgi.call('instances')['instances'][0]
            if row['link'] == 'linked':
                break
            check(time.monotonic() < deadline, f'ana never linked: {row}')
            time.sleep(0.2)
        check(row['name'] == 'ana' and row['display_name'] == 'Ana', row)
        check(row['state'] == 'ready' and row['endpoint_up'] and row['current'], row)
        check(isinstance(row['projects'], list), row)

        # A pairing code made by her worker, as her, never by the admin's.
        paired = georgi.call('instance_pair', {'name': 'ana'})
        check(len(paired['code']) >= 16 and paired['qr'].startswith('muxscope://pair?'), paired)
        check(paired['expires_ms'] > time.time() * 1000, paired)
        pairing = json.loads(
            (base / 'worker-ana/state/muxscope/notifications/app-devices.json').read_text())
        check(pairing.get('pairing'), 'no pairing in her own state')
        refused = ana.call('instance_pair', {'name': 'georgi'}, error=True)
        check(refused.startswith('admin_only'), refused)

        georgi.call('instance_rename', {'name': 'ana', 'display_name': 'Ana B'})
        entry = next(i for i in json.loads(registry.read_text())['instances'] if i['name'] == 'ana')
        check(entry['display_name'] == 'Ana B', entry)

        # Update: a new owner build is copied as a job.
        (fixture.source / 'bin/muxscope-messaging').write_text('messaging 3\n')
        job = georgi.call('instance_update', {'name': 'ana'})['job']
        ended, _ = wait_job(georgi, job)
        check(ended['state'] == 'done' and ended['target'] == 'ana', ended)
        check((fixture.root / 'home/ana/.local/bin/muxscope-messaging').read_text()
              == 'messaging 3\n', 'not updated')
        fixture.actions()

        # Removal goes only while the plan is the one shown.
        plan = georgi.call('instance_remove_plan', {'name': 'ana'})
        check(plan['lines'][0].startswith("Ana B's home goes"), plan)
        (fixture.root / 'tmp/tmux-ana').mkdir(exist_ok=True)
        job = georgi.call('instance_remove', {'plan': plan['plan']})['job']
        ended, _ = wait_job(georgi, job)
        check(ended['state'] == 'failed' and 'changed' in ended['error'], ended)
        check(not any('userdel' in command for command in fixture.actions()), 'removed on a stale plan')
        plan = georgi.call('instance_remove_plan', {'name': 'ana'})
        check(any('/tmp/tmux-ana' in line for line in plan['lines']), plan)
        job = georgi.call('instance_remove', {'plan': plan['plan']})['job']
        ended, steps = wait_job(georgi, job)
        check(ended['state'] == 'done', ended)
        check('sudo userdel --remove ana' in fixture.actions(), 'not removed')
        check(json.loads(registry.read_text())['instances'] == [], 'registry entry left')
        # The admin's machine commands in her Muxscope, through his worker.
        listed = subprocess.run(
            [str(fixture.binary), 'machine', 'project', 'list', '--instance', 'ana'],
            env=envs['georgi'], capture_output=True, text=True, timeout=60)
        check(listed.returncode == 0 and json.loads(listed.stdout) == {'projects': []},
              listed.stdout + listed.stderr)
        refused = subprocess.run(
            [str(fixture.binary), 'machine', 'project', 'list', '--instance', 'georgi'],
            env=envs['ana'], capture_output=True, text=True, timeout=60)
        check(refused.returncode != 0 and 'admin_only' in refused.stderr, refused.stderr)

        # A job's process ends with its worker.
        (base / 'hang').write_text('enable-linger zed')
        job = georgi.call('instance_add', {'name': 'zed', 'port': free_port()})['job']
        deadline = time.monotonic() + 60
        while next(j for j in georgi.call('jobs')['jobs'] if j['id'] == job['id'])['step'] != 'linger':
            check(time.monotonic() < deadline, 'the job never reached linger')
            time.sleep(0.1)
        georgi.close()
        ana.close()
        running = job_processes('zed')
        check(running, 'no process runs the job')
        stack.close()
        deadline = time.monotonic() + 15
        while any(alive(pid) for pid in running):
            check(time.monotonic() < deadline, f'the job outlived its worker: {running}')
            time.sleep(0.1)
    finally:
        stack.close()
        (base / 'hang').unlink(missing_ok=True)
        subprocess.run(['pkill', '-f', f'{base}/bin/sudo .*enable-linger zed'],
                       check=False)
        shutil.rmtree(runtime, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'instances: FAILED: {error}', file=sys.stderr)
        sys.exit(1)
