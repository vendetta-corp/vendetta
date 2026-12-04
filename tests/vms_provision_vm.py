#!/usr/bin/env python3
"""`vendetta-provision-vm`, both contracts by direct calls, on libvirt's session and KVM.

In its own `[vms] dir` with a 12 GiB budget and its own image tag: a 2 GiB budget refused
before anything is made; a sandbox created from the test guest image, a command run in it
as its user and as root, binary-safe stdio through `exec_command`'s argv, `containers` and
`stats`, a terminal's size and variables, `run_once` on its volume in a throwaway VM and
then in it while it runs, a file on its volume kept across stop and start, removal refused
while it runs;
then a host created with a stand-in enrollment whose code reaches only its seed disk,
`hosts`, a root command, and `destroy`. Teardown removes every domain of its prefix, the
image, and the bases, and asserts the folder holds nothing but its lock.

Skipped, with the reason, without a writable /dev/kvm, qemu, virsh, passt, Podman, or a
libvirt session.
"""
import fcntl
import json
import os
from pathlib import Path
import pty
import shutil
import struct
import subprocess
import sys
import tempfile
import termios

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build  # noqa: E402

PROVISIONER = build.BIN / 'vendetta-provision-vm'
URI = 'qemu:///session'
PREFIX = f'vendetta-test-{os.getpid()}-vm'
CALL_MS = int(os.environ.get('VENDETTA_TEST_VM_CALL_MS', '300000'))


def skip(reason):
    print(f'SKIP vms_provision_vm: {reason}')
    sys.exit(0)


def run(argv, check=True, **kwargs):
    ran = subprocess.run(argv, capture_output=True, text=True, **kwargs)
    if check and ran.returncode != 0:
        raise AssertionError(f'{argv[:3]} exited {ran.returncode}: {ran.stderr[-2000:]}')
    return ran


def virsh(*args, check=True):
    return run(['virsh', '-c', URI, *args], check=check)


class Provisioner:
    def __init__(self, settings):
        self.settings = settings

    def answer(self, verb, method, params=None, deadline_ms=CALL_MS):
        request = {'method': method, 'deadline_ms': deadline_ms, 'settings': self.settings}
        if params is not None:
            request['params'] = params
        if verb == 'call':
            request['program'] = None
        ran = run([str(PROVISIONER), verb, json.dumps(request)], check=False,
                  timeout=deadline_ms / 1000 + 30)
        return json.loads(ran.stdout)

    def call(self, method, params=None, **kwargs):
        answer = self.answer('call', method, params, **kwargs)
        assert 'ok' in answer, f'{method}: {answer}'
        return answer['ok']

    def host(self, method, params=None, **kwargs):
        answer = self.answer('host', method, params, **kwargs)
        assert 'ok' in answer, f'host {method}: {answer}'
        return answer['ok']

    def refused(self, verb, method, params=None):
        answer = self.answer(verb, method, params)
        assert 'error' in answer, f'{method} was not refused: {answer}'
        return answer['error']


def preflight():
    if not os.access('/dev/kvm', os.R_OK | os.W_OK):
        skip('no writable /dev/kvm')
    for program in ('qemu-system-x86_64', 'virsh', 'passt', 'podman'):
        if not shutil.which(program):
            skip(f'{program} is not installed')
    if virsh('uri', check=False).returncode != 0:
        skip(f'no libvirt session at {URI}')
    if not PROVISIONER.exists():
        skip(f'{PROVISIONER} is not built')


def guest_image(tag):
    """The test guest image, built from this tree's `guest` stage."""
    raise NotImplementedError


def autostarted():
    return virsh('list', '--all', '--autostart', '--name').stdout.split()


def leftovers(root):
    return sorted(str(path.relative_to(root)) for path in root.rglob('*')
                  if path.is_file() and path.name != 'vms.lock')


def main():
    preflight()
    scratch = Path(tempfile.mkdtemp(prefix=f'{PREFIX}-'))
    vms = scratch / 'vms'
    tag = f'localhost/{PREFIX}-guest:test'
    provisioner = Provisioner({'dir': str(vms), 'budget': '12G', 'min_free': '1G'})
    try:
        tight = Provisioner({'dir': str(scratch / 'tight'), 'budget': '2G', 'min_free': '1G'})
        guest_image(tag)
        image_id = provisioner.call('image', {'reference': tag})['id']

        error = tight.refused('call', 'create', {'spec': spec(f'{PREFIX}-tight', tag)})
        assert error.startswith('vm_disk_budget'), error
        assert 'vendetta vm prune' in error, error
        assert not leftovers(scratch / 'tight'), leftovers(scratch / 'tight')
        print('PASS a 2 GiB budget is refused before anything is made')

        sandbox(provisioner, tag, image_id, vms)
        host(provisioner, tag, image_id, vms)

        provisioner.call('image_remove', {'reference': tag})
        tag = None
        assert not leftovers(vms), leftovers(vms)
        print('PASS removing the image prunes its base: the folder is empty')
    finally:
        for name in virsh('list', '--all', '--name', check=False).stdout.split():
            if name.startswith(PREFIX):
                virsh('destroy', name, check=False)
                virsh('undefine', name, check=False)
        if tag:
            run(['podman', 'image', 'rm', '--force', tag], check=False)
        shutil.rmtree(scratch, ignore_errors=True)
    left = [n for n in virsh('list', '--all', '--name', check=False).stdout.split() if n.startswith(PREFIX)]
    assert not left, left
    print('PASS vms_provision_vm')


def spec(name, tag):
    return {
        'name': name, 'image': tag, 'labels': [['vendetta.test', PREFIX]], 'memory': '1g',
        'cpus': 1.5, 'pids': 512,
        'volumes': [{'volume': f'{name}-claude', 'path': '/home/agent/.claude'}],
        'binds': [], 'env': [['VENDETTA_TEST_MARK', 'marked']], 'workdir': '/home/agent',
    }


def run_once(provisioner, tag, script, volumes, user=None):
    params = {'image': tag, 'entrypoint': '/bin/sh', 'args': ['-c', script], 'binds': [],
              'volumes': volumes, 'network': False}
    if user:
        params['user'] = user
    return provisioner.call('run_once', params)


def on_terminal(argv, rows, cols):
    """What `argv` prints on a terminal of `rows` by `cols`, its returns as newlines."""
    leader, follower = pty.openpty()
    fcntl.ioctl(follower, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
    child = subprocess.Popen(argv, stdin=follower, stdout=follower, stderr=follower, close_fds=True)
    os.close(follower)
    out = b''
    while True:
        try:
            chunk = os.read(leader, 4096)
        except OSError:
            break
        if not chunk:
            break
        out += chunk
    os.close(leader)
    assert child.wait(timeout=60) == 0, out
    return out.decode(errors='replace').replace('\r\n', '\n')


def exec_in(provisioner, name, command, user=None):
    params = {'name': name, 'workdir': None, 'command': command}
    if user:
        params['user'] = user
    return provisioner.call('exec', params)


def sandbox(provisioner, tag, image_id, vms):
    name = f'{PREFIX}-box'
    volume = f'{name}-claude'
    provisioner.call('volume_create', {'name': volume, 'labels': [['vendetta.volume', 'claude']]})
    assert provisioner.call('volume', {'name': volume}) == {'labels': {'vendetta.volume': 'claude'}}
    claude = [{'volume': volume, 'path': '/home/agent/.claude'}]
    ran = run_once(provisioner, tag, 'echo once > /home/agent/.claude/once', claude, user='root')
    assert ran['code'] == 0, ran
    assert not [d for d in virsh('list', '--all', '--name').stdout.split() if d.startswith('vendetta-once-')]
    ran = run_once(provisioner, tag, 'echo container', [])
    assert ran['code'] == 0 and ran['stdout'] == 'container\n', ran
    print('PASS run_once: on a volume in a throwaway VM, removed after; without one, a container')

    provisioner.call('create', {'spec': spec(name, tag)})
    assert (vms / 'bases').is_dir() and (vms / 'disks' / name / 'os.qcow2').is_file()
    assert name in autostarted()
    ran = exec_in(provisioner, name, ['sh', '-c', 'cat ~/.claude/once; printenv VENDETTA_TEST_MARK'])
    assert ran['stdout'] == 'once\nmarked\n', ran
    ran = run_once(provisioner, tag, 'cat /home/agent/.claude/once; hostname', claude)
    assert ran['stdout'] == f'once\n{name}\n', ran
    print("PASS create: a base, an OS disk over it, started and marked to restart; the seed's "
          'env; run_once on its volume runs in it while it runs')

    ran = exec_in(provisioner, name, ['id', '-un'])
    assert ran['code'] == 0 and ran['stdout'].strip() == 'agent', ran
    ran = exec_in(provisioner, name, ['id', '-u'], user='root')
    assert ran['stdout'].strip() == '0', ran
    ran = exec_in(provisioner, name, ['sh', '-c', 'echo out; echo err >&2; exit 7'])
    assert (ran['code'], ran['stdout'], ran['stderr']) == (7, 'out\n', 'err\n'), ran
    ran = exec_in(provisioner, name, ['sh', '-c', 'echo kept > ~/.claude/mark && stat -c %U ~/.claude'])
    assert ran['code'] == 0 and ran['stdout'].strip() == 'agent', ran
    print('PASS exec as the image user and as root, exit codes and stderr, the volume mounted')

    argv = provisioner.call('exec_command', {'name': name, 'workdir': None, 'command': ['cat'],
                                             'terminal': None})['argv']
    assert name in argv, argv
    payload = bytes(range(256)) * 512
    piped = subprocess.run(argv, input=payload, capture_output=True, timeout=60)
    assert piped.returncode == 0 and piped.stdout == payload, (piped.returncode, len(piped.stdout), piped.stderr)
    attach = provisioner.call('exec_command', {'name': name, 'workdir': None, 'command': ['bash'],
                                               'terminal': {'env': [['VENDETTA_PANE', 'p1']]}})['argv']
    assert name in attach and any(a.endswith('VENDETTA_PANE=p1') for a in attach), attach
    shell = provisioner.call('exec_command', {
        'name': name, 'workdir': None, 'command': ['sh', '-c', 'tty; echo "$VENDETTA_PANE"; stty size'],
        'terminal': {'env': [['VENDETTA_PANE', 'p1']]}})['argv']
    lines = on_terminal(shell, rows=33, cols=101).splitlines()
    assert lines[0].startswith('/dev/pts/') and lines[1:3] == ['p1', '33 101'], lines
    print("PASS exec_command's argv: 128 KiB of every byte through cat and back")

    found = provisioner.call('containers', {'names': [name, f'{PREFIX}-none']})
    assert list(found) == [name], found
    assert found[name]['status'] == 'running' and found[name]['image'] == image_id, found
    assert found[name]['labels'] == {'vendetta.test': PREFIX}, found
    stats = provisioner.call('stats', {'running': [name], 'sized': [name]})[name]
    assert stats['memory_limit'] == 1 << 30 and stats['memory'] > 0 and stats['cpu'] >= 0, stats
    assert stats['disk'] > 0, stats
    print('PASS containers and stats: running, its image id and labels, CPU, RSS, RAM, disk')

    error = provisioner.refused('call', 'remove', {'name': name, 'force': False})
    assert 'running' in error, error
    error = provisioner.refused('call', 'volume_remove', {'name': volume})
    assert 'in use' in error, error
    for method in ('save_command', 'load_command'):
        params = {'reference': tag} if method == 'save_command' else None
        error = provisioner.refused('call', method, params)
        assert error.startswith('not_supported'), error

    provisioner.call('stop', {'name': name})
    assert provisioner.call('containers', {'names': [name]})[name]['status'] == 'stopped'
    assert name not in autostarted(), 'a stopped sandbox stays off after a reboot'
    provisioner.call('start', {'name': name})
    assert name in autostarted()
    assert provisioner.call('containers', {'names': [name]})[name]['status'] == 'running'
    ran = exec_in(provisioner, name, ['cat', '/home/agent/.claude/mark'])
    assert ran['stdout'] == 'kept\n', ran
    print('PASS stop and start keep the volume; stopped reads as stopped')

    provisioner.call('remove', {'name': name, 'force': True})
    assert provisioner.call('containers', {'names': [name]}) == {}
    assert not (vms / 'disks' / name).exists()
    provisioner.call('volume_remove', {'name': volume})
    assert provisioner.call('volume', {'name': volume}) is None
    print('PASS remove: the domain and its disks gone, then the volume')


def host(provisioner, tag, image_id, vms):
    name = f'{PREFIX}-host'
    code = f'ENROLL-{os.getpid()}-SECRET'
    described = provisioner.host('describe')
    assert described['kinds'] == ['vm'] and described['support']['available'], described
    assert described['budget']['total'] == 12 << 30, described
    provisioner.host('create', {'spec': {
        'name': name, 'image': tag, 'cpus': 1, 'memory': '1g', 'disk': '4G',
        'config': '[claude]\nlogin = "coordinator"\n',
        'enroll': {'url': 'https://coordinator.invalid', 'code': code, 'worker_name': name, 'tags': ['vm']},
    }})
    hosts = provisioner.host('hosts')
    assert list(hosts) == [name], hosts
    info = hosts[name]
    assert info['status'] == 'running' and info['cpus'] == 1 and info['memory'] == 1 << 30, info
    assert info['disk'] == 4 << 30 and info['disk_used'] > 0 and info['image'] == image_id, info
    assert not info['enrolled'], info
    # The code is on the seed disk alone: not in what this provisioner keeps, nor any argv.
    folder = vms / 'disks' / name
    for path in folder.iterdir():
        if path.suffix in ('.json', '.xml', '.log'):
            assert code not in path.read_text(errors='replace'), path
    for proc in Path('/proc').iterdir():
        if proc.name.isdigit():
            try:
                assert code.encode() not in (proc / 'cmdline').read_bytes(), proc
            except OSError:
                pass
    print('PASS host create: listed, sized, not yet enrolled; the code only on its seed')

    argv = provisioner.host('exec_command', {'name': name, 'command': ['id', '-u'], 'terminal': None})['argv']
    assert subprocess.run(argv, capture_output=True, text=True, timeout=60).stdout.strip() == '0'
    provisioner.host('stop', {'name': name})
    assert provisioner.host('hosts')[name]['status'] == 'stopped'
    provisioner.host('destroy', {'name': name})
    assert provisioner.host('hosts') == {}
    assert not folder.exists()
    print('PASS host: a root shell, stop, destroy')


if __name__ == '__main__':
    main()
