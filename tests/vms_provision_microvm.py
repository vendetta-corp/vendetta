#!/usr/bin/env python3
"""The micro VM provisioner on its own: `vendetta-provision-microvm call|host`, end to end
on Cloud Hypervisor (docs/dev/plans/vms.md, track C).

A sandbox: `build_command` (the Dockerfile's `guest` stage), a volume, `run_once` on it in a
throwaway VM, `create` (its base made from the image), `run_once` again in the sandbox holding
the volume (and refused at another path), `exec` and an `exec_command` pipe in it, `containers` and `stats`,
`stop` and `start`, a running one's `remove` refused, then `remove` and `create` again on
the kept base and volume, timed to a shell answering within VENDETTA_TEST_MICROVM_START_MS
(10 s); the volume's file is still there. A host: `host create` from the `host` stage with a
stand-in enrollment, `hosts`, the enrollment code in no process's argv, `exec_command`
as root, `destroy`. A 2 GiB budget refuses a base. Teardown removes every unit, VM,
volume, base, and image it made, and asserts its `[vms] dir` held nothing else.

Skipped, with the reason, without a writable /dev/kvm, cloud-hypervisor-static, passt,
Podman, a systemd user manager, or the sandbox image's binaries (tests/fixtures/sandbox_build.py);
it builds vendetta-guest and vendetta-provision-podman in the Dockerfile's Rust stage the same way.
VENDETTA_TEST_MICROVM_IMAGE and VENDETTA_TEST_MICROVM_HOST_IMAGE name prebuilt images
instead, which it keeps.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, sandbox_build  # noqa: E402

PROVISIONER = build.BIN / 'vendetta-provision-microvm'
# The VM stages' own binaries, beside the sandbox's (`[before] sandbox`).
VM_BINARIES = {'vendetta-guest': 'vendetta-vm', 'vendetta-provision-podman': 'vendetta-provision-podman'}
START_S = int(os.environ.get('VENDETTA_TEST_MICROVM_START_MS', '10000')) / 1000
PREFIX = f'vt-mvm-{os.getpid()}'
CODE = 'ENROLLCODE-' + os.urandom(8).hex()


def skip(reason):
    print(f'SKIP: {reason}')
    sys.exit(0)


def preflight():
    if not os.access('/dev/kvm', os.R_OK | os.W_OK):
        skip('no writable /dev/kvm')
    for program in ('cloud-hypervisor-static', 'ch-remote-static', 'passt', 'podman', 'systemctl'):
        if not shutil.which(program):
            skip(f'{program} is not installed')
    if subprocess.run(['systemctl', '--user', 'show-environment'], capture_output=True).returncode:
        skip('no systemd user manager')
    if not PROVISIONER.is_file():
        sys.exit(f'Build the test binaries first ({build.BUILD}): {PROVISIONER}')


class Provisioner:
    def __init__(self, root, budget='14G'):
        self.dir = root / 'vms'
        self.settings = {'dir': str(self.dir), 'budget': budget, 'min_free': '8G', 'images': 'podman'}

    def _run(self, verb, method, params=None, deadline=300):
        request = {'method': method, 'deadline_ms': int(deadline * 1000), 'settings': self.settings}
        if params is not None:
            request['params'] = params
        if verb == 'call':
            request['program'] = None
        ran = subprocess.run([str(PROVISIONER), verb, json.dumps(request)], capture_output=True,
                             text=True, timeout=deadline + 30)
        answer = json.loads(ran.stdout)
        return answer

    def call(self, method, params=None, deadline=300):
        answer = self._run('call', method, params, deadline)
        assert 'ok' in answer, f'{method}: {answer}'
        return answer['ok']

    def host(self, method, params=None, deadline=300):
        answer = self._run('host', method, params, deadline)
        assert 'ok' in answer, f'host {method}: {answer}'
        return answer['ok']

    def refused(self, verb, method, params=None):
        answer = self._run(verb, method, params)
        assert 'error' in answer, f'{method} was not refused: {answer}'
        return answer['error']


def vm_binaries():
    """vendetta-guest and vendetta-provision-podman, built in the Dockerfile's Rust stage as the
    sandbox's binaries are (tests/fixtures/sandbox_build.py)."""
    target = sandbox_build.TARGET
    cargo_home = target / 'cargo-home'
    cargo_home.mkdir(parents=True, exist_ok=True)
    packages = [arg for name, package in VM_BINARIES.items() for arg in ('-p', package, '--bin', name)]
    subprocess.run([
        'podman', 'run', '--rm',
        '-v', f'{build.ROOT}:/src:ro', '-v', f'{target}:/target', '-v', f'{cargo_home}:/cargo',
        '-e', 'CARGO_TARGET_DIR=/target', '-e', 'CARGO_HOME=/cargo',
        '-e', 'PATH=/usr/local/cargo/bin:/usr/bin:/bin',
        '-w', '/src', sandbox_build.base(),
        'cargo', 'build', '--profile', 'itest', '--locked', *packages,
    ], check=True)
    return {name: target / 'itest' / name for name in VM_BINARIES}


def context(scratch):
    """The build context the core's `image build --local` gives, with the VM stages' binaries."""
    missing = [name for name in sandbox_build.IMAGE_BINARIES
               if not (sandbox_build.SANDBOX_BIN / name).is_file()]
    if missing:
        skip(f'{", ".join(missing)} not built for the image: python3 tests/fixtures/sandbox_build.py')
    dockerfile = (build.ROOT / 'integrations/sandbox/Dockerfile').read_text()
    if ' AS guest' not in dockerfile or ' AS host' not in dockerfile:
        skip('integrations/sandbox/Dockerfile has no guest and host stages')
    folder = scratch / 'context'
    (folder / 'integrations/sandbox').mkdir(parents=True)
    shutil.copy(build.ROOT / 'integrations/sandbox/Dockerfile', folder / 'Dockerfile')
    shutil.copy(build.ROOT / 'integrations/sandbox/entrypoint.sh', folder / 'integrations/sandbox/entrypoint.sh')
    for name in sandbox_build.IMAGE_BINARIES:
        shutil.copy(sandbox_build.SANDBOX_BIN / name, folder / name)
    for name, path in vm_binaries().items():
        shutil.copy(path, folder / name)
    return folder


class Images:
    """The guest image (the provisioner's `build_command`) and, when the host part asks,
    the host image from the same context."""

    def __init__(self, provisioner, scratch):
        self.provisioner, self.scratch, self.made, self.argv = provisioner, scratch, [], None

    def guest(self):
        named = os.environ.get('VENDETTA_TEST_MICROVM_IMAGE')
        if named:
            return named
        folder = context(self.scratch)
        tag = f'localhost/{PREFIX}-guest:test'
        argv = self.provisioner.call('build_command', {'tag': tag, 'context': str(folder),
                                                       'args': [['BINARIES', 'context']]})['argv']
        assert argv[argv.index('build') + 1:argv.index('build') + 3] == ['--target', 'guest'], argv
        self.made.append(tag)
        subprocess.run(argv, check=True, timeout=900)
        self.argv = argv
        return tag

    def host(self):
        named = os.environ.get('VENDETTA_TEST_MICROVM_HOST_IMAGE')
        if named:
            return named
        assert self.argv, 'the guest image is built first'
        tag = f'localhost/{PREFIX}-host:test'
        argv = list(self.argv)
        argv[argv.index('guest')] = 'host'
        argv[argv.index(self.made[0])] = tag
        self.made.append(tag)
        subprocess.run(argv, check=True, timeout=900)
        return tag


def units():
    """This test's micro VM units the user manager knows of."""
    listed = subprocess.run(['systemctl', '--user', 'list-units', '--all', '--plain', '--no-legend',
                             f'vendetta-microvm@{PREFIX}-*'], capture_output=True, text=True).stdout
    return [line.split()[0] for line in listed.splitlines() if line.strip()]


def processes_with(text):
    found = []
    for pid in os.listdir('/proc'):
        if not pid.isdigit():
            continue
        try:
            if text.encode() in Path('/proc', pid, 'cmdline').read_bytes():
                found.append(pid)
        except OSError:
            pass
    return found


def sandbox(provisioner, image):
    name, volume = f'{PREFIX}-sand', f'{PREFIX}-claude'
    spec = {
        'name': name, 'image': image, 'labels': [['vendetta.test', PREFIX]], 'memory': '1g',
        'cpus': 2.0, 'pids': 512, 'volumes': [{'volume': volume, 'path': '/home/agent/.claude'}],
        'binds': [], 'env': [['VENDETTA_TEST_ENV', 'here']], 'workdir': '/home/agent',
    }
    described = provisioner.call('describe')
    assert described['no_binds'] is True and described['vm']['available'], described
    provisioner.call('volume_create', {'name': volume, 'labels': [['vendetta.test', PREFIX]]})
    assert provisioner.call('volume', {'name': volume}) == {'labels': {'vendetta.test': PREFIX}}
    # run_once with a volume: no VM has it, so a throwaway one, removed after.
    mounted = [{'volume': volume, 'path': '/home/agent/.claude'}]
    once = {'image': image, 'entrypoint': 'sh', 'binds': [], 'volumes': mounted, 'network': False,
            'user': None}
    ran = provisioner.call('run_once', {**once, 'args': ['-c', 'id -un; echo first > ~/.claude/once']})
    assert ran['code'] == 0 and ran['stdout'].strip() == 'agent', ran
    assert not units(), units()
    kept = [path for path in (provisioner.dir / 'disks').rglob('*') if path.name != '.making']
    assert not kept, kept
    provisioner.call('create', {'spec': spec})
    # Now the running sandbox holds it: the run goes there and sees the first one's file.
    ran = provisioner.call('run_once', {**once, 'args': ['-c', 'cat ~/.claude/once; hostname']})
    assert ran['stdout'].split() == ['first', name], ran
    elsewhere = {**once, 'volumes': [{'volume': volume, 'path': '/mnt'}], 'args': ['-c', 'true']}
    assert 'mounted elsewhere' in provisioner.refused('call', 'run_once', elsewhere)

    ran = provisioner.call('exec', {'name': name, 'workdir': None, 'command': ['id', '-un']})
    assert ran['code'] == 0 and ran['stdout'].strip() == 'agent', ran
    ran = provisioner.call('exec', {'name': name, 'user': 'root', 'workdir': None,
                                    'command': ['sh', '-c', 'hostname; exit 7']})
    assert ran['code'] == 7 and ran['stdout'].strip() == name, ran
    ran = provisioner.call('exec', {'name': name, 'workdir': None,
                                    'command': ['sh', '-c', 'echo kept > ~/.claude/mark']})
    assert ran['code'] == 0, ran
    # The link's pipe: binary-safe stdin to stdout.
    argv = provisioner.call('exec_command', {'name': name, 'workdir': None, 'command': ['cat'],
                                             'terminal': None})['argv']
    blob = bytes(range(256)) * 512
    piped = subprocess.run(argv, input=blob, capture_output=True, timeout=30)
    assert piped.returncode == 0 and piped.stdout == blob, (piped.returncode, piped.stderr[-300:])
    pane = provisioner.call('exec_command', {'name': name, 'workdir': None, 'command': ['bash'],
                                             'terminal': {'env': [['VENDETTA_PANE', 'p1']]}})['argv']
    assert name in pane and 'VENDETTA_PANE=p1' in pane, pane

    containers = provisioner.call('containers', {'names': [name, f'{PREFIX}-none']})
    assert list(containers) == [name] and containers[name]['status'] == 'running', containers
    assert containers[name]['labels'] == {'vendetta.test': PREFIX}, containers
    stats = provisioner.call('stats', {'running': [name], 'sized': [name]})[name]
    assert stats['memory_limit'] == 1 << 30 and stats['memory'] > 0 and stats['disk'] > 0, stats
    assert 'cpu' in stats, stats

    provisioner.call('stop', {'name': name})
    assert provisioner.call('containers', {'names': [name]})[name]['status'] == 'stopped'
    provisioner.call('start', {'name': name})
    assert provisioner.call('containers', {'names': [name]})[name]['status'] == 'running'
    assert 'running' in provisioner.refused('call', 'remove', {'name': name, 'force': False})
    provisioner.call('stop', {'name': name})
    provisioner.call('remove', {'name': name, 'force': False})
    assert provisioner.call('containers', {'names': [name]}) == {}

    # A recreate on the kept base and volume: a shell answers within START_S.
    started = time.monotonic()
    provisioner.call('create', {'spec': spec})
    ran = provisioner.call('exec', {'name': name, 'workdir': None, 'command': ['cat', '/home/agent/.claude/mark']})
    took = time.monotonic() - started
    assert ran['stdout'].strip() == 'kept', ran
    assert took < START_S, f'create to a shell took {took:.1f} s (limit {START_S} s)'
    print(f'create to a shell: {took:.2f} s')
    provisioner.call('remove', {'name': name, 'force': True})
    assert not any(f'@{name}.' in unit for unit in units()), units()
    provisioner.call('volume_remove', {'name': volume})
    assert provisioner.call('volume', {'name': volume}) is None


def host(provisioner, image):
    name = f'{PREFIX}-lab'
    described = provisioner.host('describe')
    assert described['kinds'] == ['microvm'] and described['support']['available'], described
    assert described['budget']['total'] == 14 << 30, described
    provisioner.host('create', {'spec': {
        'name': name, 'image': image, 'cpus': 2, 'memory': '2g', 'disk': '8G',
        'config': '[claude]\nlogin = "coordinator"\n[sandboxes]\nruntime = "none"\n',
        'enroll': {'url': 'http://127.0.0.1:9', 'code': CODE, 'worker_name': name, 'tags': ['test']},
    }})
    assert not processes_with(CODE), 'the enrollment code is in an argv'
    hosts = provisioner.host('hosts')
    assert hosts[name]['status'] == 'running' and hosts[name]['memory'] == 2 << 30, hosts
    assert hosts[name]['disk'] == 8 << 30 and hosts[name]['disk_used'] > 0, hosts
    argv = provisioner.host('exec_command', {'name': name, 'command': ['sh', '-c', 'id -un; hostname; mountpoint -q /home && echo home'],
                                             'terminal': None})['argv']
    shown = subprocess.run(argv, capture_output=True, text=True, timeout=30)
    assert shown.stdout.split() == ['root', name, 'home'], (shown.stdout, shown.stderr)
    provisioner.host('stop', {'name': name})
    assert provisioner.host('hosts')[name]['status'] == 'stopped'
    provisioner.host('destroy', {'name': name})
    assert name not in provisioner.host('hosts')


def budget(scratch, image):
    small = Provisioner(scratch / 'small', budget='2G')
    error = small.refused('call', 'create', {'spec': {
        'name': f'{PREFIX}-small', 'image': image, 'labels': [], 'memory': '1g', 'cpus': None,
        'pids': None, 'volumes': [], 'binds': [], 'env': [], 'workdir': '/home/agent'}})
    assert error.startswith('vm_disk_budget') and '2 GiB' in error, error
    assert not any(small.dir.rglob('*.img')) and not any(small.dir.rglob('*.raw')), list(small.dir.rglob('*'))
    shutil.rmtree(small.dir)


def teardown(provisioner, made):
    for unit in units():
        name = unit.removeprefix('vendetta-microvm@').removesuffix('.service')
        print(f'teardown: a VM left behind: {name}')
        subprocess.run([str(PROVISIONER), 'host', json.dumps({
            'method': 'destroy', 'params': {'name': name}, 'deadline_ms': 60000,
            'settings': provisioner.settings})], capture_output=True)
        subprocess.run([str(PROVISIONER), 'call', json.dumps({
            'method': 'remove', 'params': {'name': name, 'force': True}, 'program': None,
            'deadline_ms': 60000, 'settings': provisioner.settings})], capture_output=True)
    for image in made:
        subprocess.run(['podman', 'image', 'rm', '--force', image], capture_output=True)
    left = []
    if provisioner.dir.exists():
        # Where VMs are made and removed: it stays, empty.
        aside = provisioner.dir / 'disks/.making'
        if aside.exists() and not any(aside.iterdir()):
            aside.rmdir()
        for folder in ('disks', 'volumes'):
            left += [str(path) for path in (provisioner.dir / folder).glob('*')]
        # Bases are pruned by the core (`vendetta vm prune`); the test removes its own.
        shutil.rmtree(provisioner.dir / 'bases', ignore_errors=True)
        (provisioner.dir / 'vms.lock').unlink(missing_ok=True)
        for folder in ('disks', 'volumes'):
            if (provisioner.dir / folder).exists() and not any((provisioner.dir / folder).iterdir()):
                (provisioner.dir / folder).rmdir()
        left += [str(path) for path in provisioner.dir.rglob('*')]
        shutil.rmtree(provisioner.dir, ignore_errors=True)
    return left, units()


def main():
    preflight()
    scratch = Path(tempfile.mkdtemp(prefix='vt-mvm-', dir='/tmp'))
    provisioner = Provisioner(scratch)
    images = Images(provisioner, scratch)
    failed = None
    try:
        guest = images.guest()
        budget(scratch, guest)
        sandbox(provisioner, guest)
        host(provisioner, images.host())
    except BaseException as error:  # noqa: BLE001: reported after teardown
        failed = error
    finally:
        left, units_left = teardown(provisioner, images.made)
        shutil.rmtree(scratch, ignore_errors=True)
    if failed:
        raise failed
    assert not units_left, f'units left: {units_left}'
    assert not left, f'the VM folder kept: {left}'
    print('OK')


if __name__ == '__main__':
    main()
