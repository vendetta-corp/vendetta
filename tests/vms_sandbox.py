#!/usr/bin/env python3
"""A sandbox project in a VM of its own, end to end through the core (docs/sandboxes.md,
"In a VM"; Forgejo #59, #60, #116), on an owned worker and its own `[vms] dir` (12 GiB).

`project add --runtime KIND` builds the guest image here and makes the sandbox in a VM: no
bind of this host's, the clone a volume made inside. Its agent answers through the
Claude proxy, carried by the link over vsock; focusing it opens an attach pane through the
provisioner. `recreate --stop` keeps the clone and the Claude volume. Stopped, its
unfetched branch is still found (#115), so `remove --purge` refuses it without --force;
with it, everything goes, and `vendetta vm prune` leaves the folder empty.

Skipped, with the reason, without a writable /dev/kvm, the KIND's VMM, passt, rootless
Podman, or the sandbox image's binaries (tests/fixtures/sandbox_build.py).

Usage: tests/vms_sandbox.py [--kind vm|microvm]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import build  # noqa: E402
from sandboxes import BINARY, RELAY, Owner, proxy_fixture, run, sandbox_agents, wait  # noqa: E402
import vms_image  # noqa: E402

NEEDS = {
    'vm': ('qemu-system-x86_64', 'virsh', 'passt', 'podman'),
    'microvm': ('cloud-hypervisor-static', 'ch-remote-static', 'passt', 'podman', 'systemctl'),
}


def skip(reason):
    print(f'SKIP: {reason}')
    sys.exit(0)


def preflight(kind):
    if not os.access('/dev/kvm', os.R_OK | os.W_OK):
        skip('no writable /dev/kvm')
    for program in NEEDS[kind]:
        if not shutil.which(program):
            skip(f'{program} is not installed')
    if kind == 'vm' and subprocess.run(['virsh', '-c', 'qemu:///session', 'version'],
                                       capture_output=True).returncode:
        skip('no libvirt session')
    if not BINARY.with_name(f'vendetta-provision-{kind}').is_file():
        sys.exit(f'Build the test binaries first ({build.BUILD})')


def runtime_folder(path):
    """A runtime folder of the test's own, with the user's managers linked in: the micro VM
    provisioner runs each VM as a systemd user service (`systemctl --user` reaches it through
    `systemd/private`), and the full VM's is libvirt's session, whose socket is under
    `libvirt`; without it, virsh would start a session of its own here."""
    path.mkdir(mode=0o700)
    real = Path(os.environ.get('XDG_RUNTIME_DIR') or f'/run/user/{os.getuid()}')
    for name in ('bus', 'systemd', 'libvirt'):
        if (real / name).exists():
            (path / name).symlink_to((real / name).resolve())
    return path


def systemctl_stand_in(folder):
    """The variables that give provision-vm a stand-in `systemctl --user` for its boot unit:
    the test's config folder is not the user manager's, and the real one stays untouched.
    Each call is a line in `systemctl.log`."""
    script = folder / 'systemctl'
    script.write_text('#!/bin/sh\n'
                      f'echo "$*" >> {folder / "systemctl.log"}\n'
                      'case "$*" in *is-enabled*) echo disabled ;; esac\n')
    script.chmod(0o755)
    return {'VENDETTA_TEST_SYSTEMCTL': str(script)}


def libvirt_session(kind):
    """For `vm`, a connection to libvirt's session held for the test's lifetime, from the real
    folders (`--real-dirs`): its daemon exits after two idle minutes, and one the worker started
    again would run in the test's folders and outlive them. None for another kind, or with no
    session to hold."""
    if kind != 'vm' or not shutil.which('virsh') or \
            run(['virsh', '-c', 'qemu:///session', 'uri'], check=False).returncode:
        return None
    return subprocess.Popen(['virsh', '-c', 'qemu:///session', 'event', '--all', '--loop'],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def left_in(*folders):
    """This user's processes whose environment names one of `folders`: what a test left running."""
    marks = [f'={folder}'.encode() for folder in folders]
    left = []
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit() or int(entry.name) == os.getpid():
            continue
        try:
            environment = (entry / 'environ').read_bytes()
            command = (entry / 'cmdline').read_bytes().replace(b'\0', b' ').decode(errors='replace')
        except OSError:
            continue
        if any(mark in environment for mark in marks):
            left.append(f'{entry.name} {command[:120]}')
    return left


def end_session(session):
    if session:
        session.terminate()
        session.wait(timeout=30)


def install(folder):
    """An install as install.sh lays it out, with the VM images' binaries built on the
    image's Debian (tests/vms_image.py): its `vendetta`."""
    return vms_image.install_folder(folder, vms_image.guest_binaries()) / 'vendetta'


class Vms:
    """The KIND's provisioner called directly, as the worker calls it: to look
    inside the VM and to clean up after."""

    def __init__(self, kind, folder, binary=BINARY):
        self.kind = kind
        self.dir = folder
        self.settings = {'dir': str(folder), 'budget': '12G', 'min_free': '8G', 'images': 'podman'}
        self.program = binary.with_name(f'vendetta-provision-{kind}')

    def call(self, method, params=None, deadline=120, check=True):
        request = {'method': method, 'deadline_ms': deadline * 1000, 'settings': self.settings, 'program': None}
        if params is not None:
            request['params'] = params
        ran = subprocess.run([str(self.program), 'call', '-'], input=json.dumps(request),
                             capture_output=True, text=True, timeout=deadline + 30)
        answer = json.loads(ran.stdout or '{}')
        if check:
            assert 'ok' in answer, f'{method}: {answer} {ran.stderr[-1000:]}'
        return answer.get('ok')

    def inside(self, name, *command, user=None):
        """`command`'s stdout in sandbox `name`, as `user` (its image's by default)."""
        output = self.call('exec', {'name': name, 'user': user, 'workdir': None, 'command': list(command)})
        assert output['code'] == 0, output
        return output['stdout']

    def exists(self, name):
        return name in (self.call('containers', {'names': [name]}, check=False) or {})


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--kind', choices=['vm', 'microvm'], default='microvm')
    kind = parser.parse_args().kind
    preflight(kind)
    prefix = f'vt-vms-{os.getpid()}-'
    name = 'demo'
    container = prefix + name
    short = Path(tempfile.mkdtemp(prefix='vtv-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-vms-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    runtime_dir = short / 'run'
    runtime_folder(runtime_dir)
    binary = install(scratch)
    vms = Vms(kind, scratch / 'vms', binary)
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    env.update(systemctl_stand_in(scratch))
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir))
    tmux_socket = runtime_dir / 'tmux.sock'
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    repo = scratch / name
    config = scratch / 'config.toml'
    cli = [str(binary), '--config', str(config)]
    model = None
    # Held for a micro VM too: sandbox runtimes ask libvirt whether a full VM could run.
    session = libvirt_session('vm')
    failed = None
    try:
        model, proxy_table = proxy_fixture(scratch)
        config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[sandboxes]
runtime = "podman"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"
checkouts = "{scratch / 'checkouts'}"

[vms]
dir = "{vms.dir}"
budget = "12G"
min_free = "8G"
images = "podman"
cpus = 2
memory = "2g"
disk = "8G"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        runtimes = json.loads(run([*cli, 'sandbox', 'runtimes'], env=env).stdout)
        listed = {entry['runtime']: entry for entry in runtimes['runtimes']}
        if not listed[kind]['available']:
            skip(f'{kind}: {listed[kind].get("reason")}')

        run([*cli, 'sandbox', 'project', 'add', '--existing', str(repo), '--runtime', kind], env=env, timeout=1800)
        projects = json.loads((scratch / 'state/vendetta/sandboxes/projects.json').read_text())
        assert projects[name]['runtime'] == kind, projects
        assert vms.exists(container), f'no VM {container}'
        built = json.loads((scratch / 'state/vendetta/sandboxes/image-guest.json').read_text())
        assert built['tag'].startswith(f'{prefix}sandbox-guest:'), built
        clone = str(scratch / 'state/vendetta/sandboxes' / name / name)
        assert not Path(clone).exists(), 'the clone was made on this host'
        assert vms.inside(container, 'git', '-C', clone, 'log', '--format=%s').strip() == 'init'
        if kind == 'vm':
            assert 'enable vendetta-vms.service' in (scratch / 'systemctl.log').read_text()
        print(f'PASS project add --runtime {kind} makes the sandbox in a VM: the guest image built here, '
              'the clone made inside, nothing of this host mounted')

        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', 'home', 'sleep 3600'],
            env=env)
        run(['tmux', '-S', str(tmux_socket), 'new-session', '-d', '-s', name, '-x', '160', '-y', '45',
             '-c', str(repo)], env=env)
        with owned_worker.worker(binary, tmux_socket, config, env, scratch / 'worker.log'):
            control = Owner(relay_socket)

            def entry():
                return next((m for m in control.call('list_sandboxes')['sandboxes'] if m['name'] == name), {})
            wait(lambda: entry().get('state') == 'running', lambda: f'the VM sandbox to link: {entry()}', timeout=120)
            assert entry()['runtime'] == kind and entry()['image_current'], entry()

            # The link is up before the sandbox's own terminal is: until then, create_agent is refused (#137).
            def created():
                frame = control.receive(control.send('create_agent', {
                    'project': name, 'provider': 'claude', 'cwd': str(repo)}), 240)
                assert 'tmux terminal is not running' in (frame.get('error') or '') or frame.get('error') is None, frame
                return frame.get('error') is None
            wait(created, 'the sandbox\'s terminal to take create_agent', timeout=60)
            agent = wait(lambda: next((a for a in sandbox_agents(control) if a['state'] == 'idle'), None),
                         lambda: f'the VM sandbox\'s agent to idle: {control.call("list_agents")["agents"]}',
                         timeout=180)
            cursor = control.call('read_agent_messages', {'id': agent['id']})['cursor']
            control.call('send_message', {'id': agent['id'], 'text': 'hello vm'})
            wait(lambda: any('SYNTHETIC REPLY' in m.get('text', '') for m in control.call(
                'read_agent_messages', {'id': agent['id'], 'cursor': cursor})['messages']),
                'the VM sandbox\'s agent\'s reply', timeout=120)
            assert 'auth-prefix Bearer sk-ant-' in (scratch / 'model.log').read_text()
            print('PASS an agent in the VM answers through the Claude proxy, carried by the link')

            focus = control.call('focus_sandbox_agent', {'process_key': agent['process_key']}, timeout=60)
            pane_pid = run(['tmux', '-S', str(tmux_socket), 'display-message', '-p', '-t', focus['host_pane'],
                            '#{pane_pid}'], env=env).stdout.strip()
            argv = Path(f'/proc/{pane_pid}/cmdline').read_bytes().decode().split('\0')
            assert argv[1:4] == ['sandbox', 'attach-pane', name], argv
            assert any(part.endswith(f'vendetta-provision-{kind}') for part in argv[5:]), argv
            wait(lambda: vms.inside(container, 'tmux', '-L', 'vendetta', 'list-clients').strip(),
                 'the attach pane\'s client in the VM\'s tmux', timeout=30)
            print('PASS focusing the agent opens an attach pane into the VM\'s tmux, through its provisioner')

            # Kept across a recreate: the clone's work and the Claude volume.
            vms.inside(container, 'git', '-C', clone, '-c', 'user.name=a', '-c', 'user.email=a@x',
                       'commit', '-q', '--allow-empty', '-m', 'kept')
            vms.inside(container, 'sh', '-c', 'echo kept > "$HOME/.claude/vt-mark"')
            run([*cli, 'sandbox', 'recreate', name, '--stop'], env=env, timeout=900)
            wait(lambda: entry().get('state') == 'running', lambda: f'the recreated sandbox: {entry()}', timeout=180)
            assert vms.inside(container, 'git', '-C', clone, 'log', '-1', '--format=%s').strip() == 'kept'
            assert vms.inside(container, 'sh', '-c', 'cat "$HOME/.claude/vt-mark"').strip() == 'kept'
            print('PASS recreate --stop keeps the clone and the Claude volume')

            # Unfetched work, found while it is stopped (#115).
            vms.inside(container, 'git', '-C', clone, 'checkout', '-q', '-b', 'only-inside')
            vms.inside(container, 'git', '-C', clone, '-c', 'user.name=a', '-c', 'user.email=a@x',
                       'commit', '-q', '--allow-empty', '-m', 'only inside')
            run([*cli, 'sandbox', 'stop', name], env=env, timeout=300)
            wait(lambda: entry().get('state') == 'stopped', lambda: f'the stopped sandbox: {entry()}', timeout=120)
        refused = run([*cli, 'sandbox', 'remove', name, '--purge'], env=env, check=False, timeout=300)
        assert refused.returncode != 0 and 'only-inside' in refused.stdout + refused.stderr, refused
        print('PASS a stopped VM sandbox\'s unfetched branch is found, and remove --purge refuses it')

        run([*cli, 'sandbox', 'remove', name, '--purge', '--force'], env=env, timeout=600)
        assert not vms.exists(container), f'{container} is still there'
        print('PASS remove --purge --force takes the VM and its volumes')
    except BaseException as error:  # noqa: BLE001: reported after teardown
        failed = error
        log = scratch / 'worker.log'
        if log.exists():
            lines = [line for line in log.read_text(errors='replace').splitlines() if 'tap refused' not in line]
            print('worker.log, its end:\n' + '\n'.join(lines[-80:]))
        if vms.exists(container):
            panes = vms.call('exec', {'name': container, 'user': None, 'workdir': None, 'command': [
                'sh', '-c', 'for p in $(tmux -L vendetta list-panes -a -F "#{pane_id}"); do '
                'echo "== $p"; tmux -L vendetta capture-pane -p -t "$p" | tail -30; done']}, check=False)
            print(f'the VM\'s tmux: {panes}')
            for user, script in (
                    ('root', 'systemctl list-units --no-legend "vendetta*"; journalctl --no-pager -n 40 -u "vendetta*"'),
                    (None, 'date +%s%3N; env | grep -E "^(XDG|HOME|VENDETTA)" | grep -v TOKEN; '
                           'find "${XDG_STATE_HOME:-$HOME/.local/state}/vendetta" -maxdepth 3 -name "*native*" '
                           '-exec ls -la {} \\; -exec cat {} \\; ; '
                           'ps -eo pid,ppid,lstart,args | grep -E "claude|harness" | grep -v grep; '
                           'for p in $(pgrep -f vendetta-harness-claude); do readlink /proc/$p/exe; done; '
                           'ls -la "$XDG_STATE_HOME/vendetta/interactive" /run/vendetta-claude /run/vendetta-claude/shared/plugin; '
                           'cat "$XDG_STATE_HOME/vendetta/native-failures.log"; ls -laR /run/vendetta-link; '
                           'curl -sS -m 5 --unix-socket /run/vendetta-link/claude/claude.sock http://localhost/ -o /dev/null '
                           '-w "proxy answered %{http_code}\\n"; ps -eo pid,args | grep -E "sandbox-report|notify run" | grep -v grep; '
                           'ls -la "$CLAUDE_CONFIG_DIR" "$CLAUDE_CONFIG_DIR/debug" 2>&1 | tail -30')):
                seen = vms.call('exec', {'name': container, 'user': user, 'workdir': None,
                                         'command': ['sh', '-c', script]}, check=False)
                print(f'in the VM as {user or "agent"}:\n' + ((seen or {}).get('stdout', '') + (seen or {}).get('stderr', '')
                                                            if seen else str(seen)))
    finally:
        if vms.exists(container):
            print(f'teardown: a VM left behind: {container}')
            vms.call('remove', {'name': container, 'force': True}, check=False)
        images = run(['podman', 'images', '--format', '{{.Repository}}:{{.Tag}}'], check=False).stdout.split()
        for image in images:
            if prefix in image:
                run(['podman', 'image', 'rm', '--force', image], check=False)
        if config.exists():
            run([*cli, 'vm', 'prune'], env=env, check=False, timeout=300)
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], env=env, check=False)
        if model:
            model.terminate()
        end_session(session)
        kept = [str(path) for path in vms.dir.rglob('*')
                if path.is_file() and path.name != 'vms.lock'] if vms.dir.exists() else []
        shutil.rmtree(scratch, ignore_errors=True)
        shutil.rmtree(short, ignore_errors=True)
    if failed:
        raise failed
    assert not kept, f'the VM folder kept: {kept}'
    # A pane's shell may still be ending its hangup from kill-server.
    wait(lambda: not left_in(short, scratch), lambda: f'left running: {left_in(short, scratch)}', timeout=15)
    print('PASS the VM folder ends empty')


if __name__ == '__main__':
    main()
