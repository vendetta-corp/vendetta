#!/usr/bin/env python3
"""What each sandbox command costs in runtime calls, for the shipped runtimes, here and on a host.

A call can take seconds (`describe` is `podman info`, minutes on a busy host), so a change that adds
one says so here. Beside a copy of the CLI stand the provisioners `podman` and `ssh` as scripts that
write each call down and pass it on to the fake one, behind an owned sshd on 127.0.0.1 for the host.
The core takes them for Podman, so it is Podman's calls that are counted. Then the same with a
`describe` that fails: a sandbox needs no answer to it. No worker, no agent.

Usage: tests/sandbox_calls.py [--print] [--keep]
"""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, reaper  # noqa: E402
from fixtures.boxes import FAKE, Boxes  # noqa: E402
from sandbox_clone_safety import Project  # noqa: E402
from sandboxes import run  # noqa: E402
from sandboxes_ssh import Remote, ssh_tree  # noqa: E402

# A provisioner: each call written down, `describe` failing while the folder says so. What the core
# asks of a host's Podman goes to the fake there.
STAND_IN = '''#!{python} -IS
import json, os, sys
name = os.path.basename(sys.argv[0]).removeprefix('vendetta-provision-')
real = {{'ssh': {ssh!r}}}.get(name, {fake!r})
if sys.argv[1:2] == ['call'] and sys.argv[2].startswith('{{'):
    call = json.loads(sys.argv[2])
    with open({root!r} + '/calls', 'a') as calls:
        calls.write(json.dumps([name, call['method']]) + '\\n')
    if call['method'] == 'describe' and os.path.exists({root!r} + '/describe-fails'):
        print(json.dumps({{'error': 'timed out after 35 s'}}))
        sys.exit(1)
    if name == 'ssh':
        call['settings'].update(runtime='fake', runtime_path={fake!r})
    sys.argv[2] = json.dumps(call)
os.execv(real, [real, *sys.argv[1:]])
'''

# What each command calls: how often is after a `*`, and a host's calls are `ssh.`.
HERE = {
    'add': 'containers create describe endpoint image*2 prepare setup volume*3 volume_create*3',
    'status': 'containers describe endpoint',
    'recreate --stop': 'containers*3 create describe endpoint image prepare remove stop volume*3',
    'stop': 'containers describe endpoint stop',
    'status, stopped': 'containers describe endpoint',
    'recreate': 'containers*3 create describe endpoint image prepare remove volume*3',
    'start': 'containers*2 describe endpoint start',
    'update-all, it runs': 'containers describe endpoint image*2 image_remove images',
    'update-all': 'containers*2 create describe endpoint image*3 image_remove images prepare remove volume*3',
    'update-all, none old': 'containers describe endpoint image*2 images',
    'image refresh': 'containers*2 create describe endpoint image*3 image_remove images prepare remove volume*3',
    'create': 'containers*3 create describe endpoint image prepare volume*3',
}
# One that did not answer is asked again each time the sandbox is looked up.
ASKED_AGAIN = ('update-all, it runs', 'update-all', 'update-all, none old', 'image refresh')
HERE_FAILS = {command: cost.replace('describe', 'describe*3') if command in ASKED_AGAIN else cost
              for command, cost in HERE.items()}
HOST = {
    'add': 'image*3 images save_command ssh.containers ssh.create ssh.endpoint ssh.exec*2 ssh.exec_command*2 '
           'ssh.image*2 ssh.images ssh.load_command ssh.prepare ssh.run_once ssh.setup ssh.volume*4 '
           'ssh.volume_create*4',
    'status': 'ssh.containers ssh.endpoint ssh.exec ssh.image',
    'recreate --stop': 'image ssh.containers*3 ssh.create ssh.endpoint ssh.exec ssh.exec_command ssh.image '
                       'ssh.prepare ssh.remove ssh.run_once ssh.stop ssh.volume*4',
    'stop': 'ssh.containers ssh.endpoint ssh.stop',
    'status, stopped': 'ssh.containers ssh.endpoint ssh.image ssh.run_once ssh.volume',
    'recreate': 'image ssh.containers*3 ssh.create ssh.endpoint ssh.exec ssh.exec_command ssh.image ssh.prepare '
                'ssh.remove ssh.run_once ssh.volume*4',
    'start': 'ssh.containers*2 ssh.endpoint ssh.exec ssh.exec_command ssh.start',
    'update-all, it runs': 'image*2 image_remove images ssh.containers ssh.endpoint ssh.image ssh.image_remove '
                           'ssh.images',
    'update-all': 'image*4 images*2 save_command ssh.containers*2 ssh.create ssh.endpoint ssh.exec '
                  'ssh.exec_command ssh.image*3 ssh.image_remove ssh.images*2 ssh.load_command ssh.prepare '
                  'ssh.remove ssh.run_once ssh.volume*4',
    'update-all, none old': 'image*2 images ssh.containers ssh.endpoint ssh.image ssh.images',
    'image refresh': 'image*4 image_remove images*2 save_command ssh.containers*2 ssh.create ssh.endpoint ssh.exec '
                     'ssh.exec_command ssh.image*3 ssh.image_remove ssh.images*2 ssh.load_command ssh.prepare '
                     'ssh.remove ssh.run_once ssh.volume*4',
    'create': 'image ssh.containers*3 ssh.create ssh.endpoint ssh.exec ssh.exec_command ssh.image ssh.prepare '
              'ssh.run_once ssh.volume*4',
}


class World:
    """One install whose sandboxes are `runtime`'s, here or on the host `lab`; `describe` fails or not."""

    def __init__(self, short, scratch, host, runtime, fails):
        self.host, self.scratch, self.images = host, scratch, 0
        for folder in (short, scratch):
            folder.mkdir()
        self.prefix = f'vendetta-test-{os.getpid()}-{short.name}-'
        runtime_dir = short / 'run'
        runtime_dir.mkdir(mode=0o700)
        self.env = dict(os.environ, VENDETTA_TEST_SKIP_IMAGE_CHECKS='1')
        for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
            self.env.pop(variable, None)
        (scratch / 'gitconfig').write_text('[user]\n\tname = o\n\temail = o@example.com\n')
        self.env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
                        XDG_RUNTIME_DIR=str(runtime_dir), GIT_CONFIG_GLOBAL=str(scratch / 'gitconfig'),
                        GIT_CONFIG_NOSYSTEM='1')
        self.boxes = Boxes('fake', scratch, self.env)
        self.remote = None
        if host:
            # Its sandboxes and images are in a folder of its own.
            far = {}
            self.boxes = Boxes('fake', scratch / 'far', far)
            self.remote = Remote(short / 'remote', dict(far))
            self.boxes.env = dict(self.env, **far)
        # The CLI looks for a provisioner beside itself first.
        programs = scratch / 'bin'
        programs.mkdir()
        os.link(scratch.parent / 'vendetta', programs / 'vendetta')
        stand_in = STAND_IN.format(python=sys.executable, root=str(scratch), fake=str(FAKE),
                                   ssh=str(build.BIN / 'vendetta-provision-ssh'))
        for name in (runtime, 'ssh'):
            (programs / f'vendetta-provision-{name}').write_text(stand_in)
            (programs / f'vendetta-provision-{name}').chmod(0o755)
        self.program = programs / 'vendetta-diff'
        for program in build.BIN.glob('vendetta-*'):
            if os.access(program, os.X_OK) and not (programs / program.name).exists():
                (programs / program.name).symlink_to(program)
        config = scratch / 'config.toml'
        config.write_text(f'''
[sandboxes]
runtime = "{runtime}"
image = "{self.prefix}sandbox"
registry = ""
prefix = "{self.prefix}"
memory = "1g"
checkouts = "{scratch / 'checkouts'}"
''' + (f'''
[hosts.lab]
ssh = "remote"
ssh_config = "{self.remote.config}"
runtime = "{runtime}"
''' if host else ''))
        self.calls = scratch / 'calls'
        if fails:
            (scratch / 'describe-fails').touch()
        self.cli = [str(programs / 'vendetta'), '--config', str(config), 'sandbox']

    def sandbox(self, *words, check=True):
        return run([*self.cli, *words], env=self.env, check=check, timeout=300)

    def cost(self, *words):
        """What `words` calls, as HERE and HOST say it."""
        self.calls.write_text('')
        self.sandbox(*words)
        calls = [json.loads(line) for line in self.calls.read_text().splitlines()]
        counted = Counter(method if name != 'ssh' else f'ssh.{method}' for name, method in calls)
        return ' '.join(method if times == 1 else f'{method}*{times}' for method, times in sorted(counted.items()))

    def new_image(self):
        """An image of another content and tag than any before: one of its programs is another."""
        self.images += 1
        content = (build.BIN / self.program.name).read_bytes()
        self.program.unlink()
        self.program.write_bytes(content + str(self.images).encode())
        self.program.chmod(0o755)
        self.sandbox('image', 'build', '--local', '--claude', f'9.9.{self.images}')

    def costs(self):
        """Each command's cost, one after the other on one sandbox."""
        self.new_image()
        project = Project(self, 'demo', 'lab' if self.host else None)
        name = project.name
        found = {'add': self.cost('project', 'add', '--existing', str(project.repo), *project.where)}
        found['status'] = self.cost('status', name)
        found['recreate --stop'] = self.cost('recreate', name, '--stop')
        found['stop'] = self.cost('stop', name)
        found['status, stopped'] = self.cost('status', name)
        found['recreate'] = self.cost('recreate', name)
        self.sandbox('stop', name)
        found['start'] = self.cost('start', name)
        self.new_image()
        found['update-all, it runs'] = self.cost('update-all')
        self.sandbox('stop', name)
        found['update-all'] = self.cost('update-all')
        found['update-all, none old'] = self.cost('update-all')
        self.new_image()
        self.sandbox('stop', name)
        found['image refresh'] = self.cost('image', 'refresh')
        self.sandbox('remove', name)
        found['create'] = self.cost('create', name)
        assert project.running() and project.inside('cat a.txt') == 'a', name
        return found

    def stop(self):
        for name in self.boxes.containers():
            self.boxes.call('remove', {'name': name, 'force': True})
        if self.remote:
            self.remote.stop()


# Whether the sandboxes are on a host, their runtime, whether its `describe` fails, and what each command costs.
WORLDS = {
    'here': (False, 'podman', False, HERE),
    'here, describe fails': (False, 'podman', True, HERE_FAILS),
    'here, another runtime': (False, 'fake', False, HERE),
    'host': (True, 'podman', False, HOST),
    'host, describe fails': (True, 'podman', True, HOST),
}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--print', action='store_true', help='print what each command calls, checking nothing')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    before = ssh_tree()
    # Unix socket paths are short: the remote and the runtime folder stay in /tmp.
    short = Path(tempfile.mkdtemp(prefix='vt-n-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-ca-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    worlds = {}
    try:
        shutil.copy2(build.BIN / 'vendetta', scratch / 'vendetta')
        for number, (name, (*world, _)) in enumerate(WORLDS.items()):
            worlds[name] = World(short / str(number), scratch / str(number), *world)
        with ThreadPoolExecutor(len(worlds)) as pool:
            found = dict(zip(worlds, pool.map(World.costs, worlds.values())))
        if options.print:
            print(json.dumps(found, indent=4))
            return
        wrong = []
        for name, costs in found.items():
            expected = WORLDS[name][-1]
            assert costs.keys() == expected.keys(), costs.keys() ^ expected.keys()
            other = [f'{name}: {command}\n  calls   {costs[command]}\n  not     {cost}'
                     for command, cost in expected.items() if costs[command] != cost]
            wrong += other
            print(f'{"FAIL" if other else "PASS"} {name}: {len(costs)} commands', flush=True)
        assert not wrong, '\n'.join(['Another number of runtime calls:', *wrong, 'If the change is meant, put the '
                                      '`calls` line into HERE or HOST in this file; else find the extra call.'])
        assert ssh_tree() == before, 'the test changed ~/.ssh'
    finally:
        reaper.end_ssh_masters(short)
        for world in worlds.values():
            world.stop()
        for folder in (short, scratch):
            if options.keep:
                print(f'Kept {folder}')
            else:
                shutil.rmtree(folder, ignore_errors=True)


if __name__ == '__main__':
    main()
