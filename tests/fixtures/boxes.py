"""The sandboxes' runtime as a test reaches into it: the fake provisioner
(plugins/provision-fake, the default) or a real Docker or Podman.

`Boxes(runtime, scratch, env)` points the fake at its own folder in `scratch`
through `env`, which the worker and CLI then run with."""
import json
import os
from pathlib import Path
import shutil
import subprocess

from fixtures import build

FAKE = build.BIN / 'vendetta-provision-fake'
ROOT_VARIABLE = 'VENDETTA_PROVISION_FAKE_ROOT'


def _run(argv, env=None):
    return subprocess.run(argv, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True,
                          timeout=120)


class Boxes:
    def __init__(self, runtime, scratch, env):
        self.runtime = runtime
        self.fake = runtime == 'fake'
        self.env = env
        self.root = Path(scratch) / 'fake'
        if self.fake:
            assert FAKE.is_file(), f'Build the test binaries first: {FAKE}'
            env[ROOT_VARIABLE] = str(self.root)

    def enter(self, container, root=False):
        """A command's prefix inside `container`, as `docker exec -i` is."""
        if self.fake:
            return [str(FAKE), 'enter', str(self.root), container, *(['--root'] if root else []), '--']
        return [self.runtime, 'exec', '-i', *(['--user', 'root'] if root else []), container]

    def links(self, container):
        """This host's processes running `container`'s reporter: its link's exec (fake only)."""
        assert self.fake
        head = [str(FAKE), 'enter', str(self.root), container]
        found = []
        for entry in Path('/proc').iterdir():
            try:
                argv = (entry / 'cmdline').read_bytes().decode(errors='replace').split('\0')
            except OSError:
                continue
            if argv[:4] == head and 'sandbox-report' in argv:
                found.append(int(entry.name))
        return found

    def containers(self):
        if self.fake:
            folder = self.root / 'containers'
            return sorted(path.name for path in folder.iterdir()) if folder.exists() else []
        return _run([self.runtime, 'ps', '-a', '--format', '{{.Names}}']).stdout.split()

    def volumes(self):
        if self.fake:
            folder = self.root / 'volumes'
            return sorted(path.name for path in folder.iterdir()) if folder.exists() else []
        return _run([self.runtime, 'volume', 'ls', '--format', '{{.Name}}']).stdout.split()

    def call(self, method, params):
        """One fake provisioner call, as the worker makes it."""
        assert self.fake
        answer = _run([str(FAKE), 'call', json.dumps({'method': method, 'params': params, 'program': None,
                                                       'deadline_ms': 30000})], env=self.env)
        return json.loads(answer.stdout or '{}')

    def state(self, container):
        """`running`, `exited`, `paused`, or '' for none (the fake says `paused` for any busy)."""
        if self.fake:
            found = (self.call('containers', {'names': [container]}).get('ok') or {}).get(container)
            if found is None:
                return ''
            return {'running': 'running', 'busy': 'paused'}.get(found['status'], 'exited')
        return _run([self.runtime, 'inspect', container, '--format', '{{.State.Status}}']).stdout.strip()

    def logs(self, container):
        """Its output's end, as `docker logs` gives it."""
        if self.fake:
            # A live container's, else the one kept once it was removed.
            for path in (self.root / 'containers' / container / 'log', self.root / 'logs' / container):
                if path.exists():
                    return path.read_text(errors='replace')[-8000:]
            return ''
        logged = _run([self.runtime, 'logs', '--tail', '60', container])
        return logged.stdout + logged.stderr

    def pause(self, container):
        argv = [str(FAKE), 'pause', str(self.root), container] if self.fake else [self.runtime, 'pause', container]
        assert _run(argv, self.env).returncode == 0, f'{container} did not pause'

    def unpause(self, container):
        _run([str(FAKE), 'unpause', str(self.root), container] if self.fake else [self.runtime, 'unpause', container],
             self.env)

    def labels(self, container):
        if self.fake:
            return ((self.call('containers', {'names': [container]}).get('ok') or {}).get(container) or {}).get(
                'labels', {})
        return json.loads(_run([self.runtime, 'inspect', container, '--format', '{{json .Config.Labels}}']).stdout)

    def remove(self, prefix, tag=None):
        """Everything of the test's: containers and volumes named with `prefix`, and its image."""
        for name in self.containers():
            if name.startswith(prefix):
                if self.fake:
                    self.call('remove', {'name': name, 'force': True})
                else:
                    _run([self.runtime, 'rm', '--force', name])
        if not self.fake:
            for volume in self.volumes():
                if volume.startswith(prefix):
                    _run([self.runtime, 'volume', 'rm', volume])
            if tag:
                _run([self.runtime, 'image', 'rm', tag])


def host_binary(runtime, real):
    """The `vendetta` a test runs: this build's on the fake, which runs on this host;
    the image's (tests/fixtures/sandbox_build.py) on a real runtime."""
    return build.BIN / 'vendetta' if runtime == 'fake' else real


def remove_scratch(folder):
    """Removes a test's own scratch `folder`: a worker's tool store in it is read-only."""
    for path, _, _ in os.walk(folder):
        os.chmod(path, 0o700)
    shutil.rmtree(folder, ignore_errors=True)


def runtime_choice(parser):
    """`--runtime`: the fake unless a real one is asked for."""
    parser.add_argument('--runtime', choices=['fake', 'docker', 'podman'], default='fake')

