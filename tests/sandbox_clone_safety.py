#!/usr/bin/env python3
"""A clone in a sandbox that mounts nothing is never overwritten, and never purged unread.

The sandboxes are the fake provisioner's behind an owned sshd on 127.0.0.1, as
tests/sandbox_ssh_logic.py's, but only the CLI runs: no worker, no agent. The remote's shell makes
chosen calls fail the way a remote does: the runtime cannot run the command (`gone`), the
connection drops before it (`drop`), once it is done (`after`), while it reads (`cut`), or while
it answers (`short`), which neither end is told, its disk has no room for one more container
(`full`), or an agent works on until the call comes (`first`). Each check has a project of its own,
so they run at the same time, all of them, whichever fail.

Usage: tests/sandbox_clone_safety.py [--keep] [CHECK...]
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import contextlib
import fcntl
import json
import os
from pathlib import Path
import shutil
import socket
import sys
import tempfile
import time
import traceback

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, reaper  # noqa: E402
from fixtures.boxes import FAKE, Boxes  # noqa: E402
from sandboxes import run  # noqa: E402
from sandboxes_ssh import Remote, ssh_tree  # noqa: E402

BINARY = build.BIN / 'vendetta'

# The remote's shell: each file in `faults` names one project's calls that fail, `hits` those that did.
SHELL = '''#!{python}
import json, os, subprocess, sys
root = {root!r}
os.environ.update({env!r})
command = os.environ.get('SSH_ORIGINAL_COMMAND', '')
for name in os.listdir(root + '/faults'):
    if name.startswith('.'):
        continue
    try:
        fault = json.load(open(root + '/faults/' + name))
    except FileNotFoundError:
        continue
    gone = fault['stays'] and name in command and os.path.exists(root + '/hits/' + name)
    if not gone and (not all(word in command for word in fault['words'])
                     or any(word in command for word in fault['but'])):
        continue
    with open(root + '/hits/' + name, 'a') as hit:
        hit.write(command + '\\n')
    if fault['how'] == 'full':
        os.environ['VENDETTA_PROVISION_FAKE_FULL'] = '1'
        break
    if fault['how'] == 'first':
        subprocess.run(fault['first'], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, check=True)
        break
    if fault['how'] == 'gone':
        command = command.replace(name, name + '-gone')
        break
    if fault['how'] in ('cut', 'short'):
        # Its input or its output ends early, and it ends as if that were all.
        command = f'head -c 100 | {{command}}' if fault['how'] == 'cut' else f'{{command}} | head -c 100'
        break
    if fault['how'] == 'after' and not gone:
        subprocess.run(['/bin/sh', '-c', command], stdout=subprocess.DEVNULL)
    print('Connection to remote closed by remote host.', file=sys.stderr)
    sys.exit(255)
os.execv('/bin/sh', ['/bin/sh', '-c', command])
'''


COMMIT = 'git -c user.name=a -c user.email=a@example.com commit'


class World:
    def __init__(self, short, scratch):
        self.short, self.scratch = short, scratch
        self.prefix = f'vendetta-test-{os.getpid()}-'
        runtime_dir = short / 'run'
        runtime_dir.mkdir(mode=0o700)
        self.env = dict(os.environ)
        self.env['VENDETTA_TEST_SKIP_IMAGE_CHECKS'] = '1'
        for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
            self.env.pop(variable, None)
        (scratch / 'gitconfig').write_text('[user]\n\tname = o\n\temail = o@example.com\n')
        self.env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
                        XDG_RUNTIME_DIR=str(runtime_dir), GIT_CONFIG_GLOBAL=str(scratch / 'gitconfig'),
                        GIT_CONFIG_NOSYSTEM='1')
        self.boxes = Boxes('fake', scratch, self.env)
        exported = {'VENDETTA_PROVISION_FAKE_ROOT': str(self.boxes.root)}
        self.remote = Remote(short / 'remote', exported)
        for folder in ('faults', 'hits'):
            (self.remote.root / folder).mkdir()
        # The same runtime by another name: a host whose calls about images, which name no
        # sandbox, can fail alone.
        far = short / 'far'
        far.symlink_to(FAKE)
        shell = self.remote.root / 'remote-shell'
        shell.write_text(SHELL.format(python=sys.executable, root=str(self.remote.root), env=self.remote.env))
        config = scratch / 'config.toml'
        config.write_text(f'''
[sandboxes]
runtime = "fake"
image = "{self.prefix}sandbox"
registry = ""
prefix = "{self.prefix}"
memory = "1g"
checkouts = "{scratch / 'checkouts'}"
instructions = "Pull first."

[hosts.lab]
ssh = "remote"
ssh_config = "{self.remote.config}"
runtime = "fake"
runtime_path = "{FAKE}"

[hosts.far]
ssh = "remote"
ssh_config = "{self.remote.config}"
runtime = "fake"
runtime_path = "{far}"
''')
        self.far = str(far)
        self.cli = [str(BINARY), '--config', str(config), 'sandbox']

    def sandbox(self, *words, check=True):
        return run([*self.cli, *words], env=self.env, check=check, timeout=300)

    def refused(self, *words):
        """What the CLI says when it refuses `words`."""
        ran = self.sandbox(*words, check=False)
        assert ran.returncode != 0, f'{words} went ahead: {ran.stdout}'
        return ran.stderr

    def stop(self):
        for name in self.boxes.containers():
            self.boxes.call('remove', {'name': name, 'force': True})
        self.remote.stop()


class Project:
    """A project of its own for one check, on the remote `host`, else here."""

    def __init__(self, world, name, host='lab'):
        self.world, self.name = world, name
        self.container = world.prefix + name
        self.repo = world.scratch / name
        self.clone = world.scratch / 'state/vendetta/sandboxes' / name / name
        self.where = ['--host', host] if host else []
        run(['git', 'init', '-q', '-b', 'main', str(self.repo)], env=world.env)
        (self.repo / 'a.txt').write_text('a\n')
        self.git('add', '.')
        self.git('commit', '-q', '-m', 'init')

    def git(self, *words):
        return run(['git', '-C', str(self.repo), *words], env=self.world.env).stdout.strip()

    def add(self, *words, check=True):
        return self.world.sandbox('project', 'add', '--existing', str(self.repo), *self.where, *words, check=check)

    def inside(self, script, check=True):
        return run([*self.world.boxes.enter(self.container), 'sh', '-c', f'cd {self.clone} && {script}'],
                   env=self.world.env, check=check).stdout.strip()

    def work(self):
        """A commit on a branch, an uncommitted change, and a file git does not know."""
        self.inside(f'git checkout -q -b work && {COMMIT} -q --allow-empty -m work && echo changed > a.txt '
                    '&& echo new > new.txt')

    def assert_work(self):
        kept = self.inside('git log -1 --format=%s; cat a.txt new.txt; ls -A .git/.git 2>/dev/null; '
                           'git status --porcelain | wc -l')
        assert kept.split() == ['work', 'changed', 'new', '2'], f'the clone\'s work is gone: {kept!r}'

    def made(self):
        path = self.world.boxes.root / 'containers' / self.container / 'made.json'
        return json.loads(path.read_text())['spec'] if path.exists() else None

    def running(self):
        return self.world.boxes.state(self.container) == 'running'

    def volumes(self):
        return [volume for volume in self.world.boxes.volumes() if volume.startswith(self.container)]

    def status(self):
        return json.loads(self.world.sandbox('status', self.name, '--json').stdout)['sandboxes'][0]

    def commit(self):
        """All of its uncommitted work on the branch it is on."""
        self.inside(f'git add -A && {COMMIT} -q -m all')

    def refused_purge(self, *said):
        """remove --purge refuses, naming all of `said`, and the plan warns of each too."""
        refused = self.world.refused('remove', self.name, '--purge')
        warnings = ' '.join(self.plan()['warnings'])
        for what in said:
            assert what in refused and what in warnings, (what, refused, warnings)
        assert '--force' in refused, refused

    def assert_gone(self):
        assert self.made() is None and not self.volumes(), (self.made(), self.volumes())

    def plan(self):
        return json.loads(self.world.sandbox('project', 'remove', self.name, '--plan').stdout)

    @contextlib.contextmanager
    def fault(self, how, *words, but=(), named=True, stays=False, first=''):
        """The remote's calls with all of `words` and none of `but` fail as `how` says; those
        about this sandbox, unless not `named`. One that `stays` fails every later call about it.
        `first` is what runs inside before a call that `how` leaves to it."""
        fault, hit = (self.world.remote.root / folder / self.container for folder in ('faults', 'hits'))
        hit.unlink(missing_ok=True)
        words = [*words, self.container] if named else words
        ready = fault.with_name(f'.{fault.name}')
        inside = [*self.world.boxes.enter(self.container), 'sh', '-c', f'cd {self.clone} && {first}']
        ready.write_text(json.dumps({'how': how, 'words': words, 'but': but, 'stays': stays, 'first': inside}))
        ready.rename(fault)
        try:
            yield
        finally:
            fault.unlink()
        assert hit.exists(), f'no call had {words}'


# The way the clone's branches are read, in it or in a throwaway run.
READS = 'for-each-ref'
# A provisioner's calls, which name the command a pipe runs after: its faults leave them out.
CALLS = ['"method":']


def a_started_sandbox_can_be_entered(world):
    """The runtime's start answers once a command can run inside, as every check here relies on."""
    demo = Project(world, 'entered', host=None)
    demo.add()
    for _ in range(5):
        for call in ('stop', 'start'):
            answer = world.boxes.call(call, {'name': demo.container})
            assert 'ok' in answer, answer
        demo.inside('test -L ~/.gitconfig')


def start_keeps_the_clone(world):
    """A start whose look at the clone the runtime cannot run makes no new clone over it."""
    demo = Project(world, 'startkeeps')
    demo.add()
    demo.work()
    for how in ('gone', 'drop'):
        world.sandbox('stop', demo.name)
        with demo.fault(how, '"method":"exec"', but=['"user":"root"']):
            world.sandbox('start', demo.name, check=False)
        world.sandbox('start', demo.name)
        demo.assert_work()


def a_cut_clone_is_finished(world):
    """An add cut off in its clone is finished by the next, with the settings given then."""
    demo = Project(world, 'cutclone')
    with demo.fault('drop', 'git clone', but=CALLS):
        demo.add('--memory', '512m', check=False)
    assert demo.made()['memory'] == '512m', demo.made()
    with demo.fault('cut', 'git clone', but=CALLS):
        cut = demo.add('--memory', '256m', check=False)
    assert demo.made()['memory'] == '256m', demo.made()
    assert 'cut short' in cut.stderr, cut.stderr
    demo.add('--memory', '2g')
    assert demo.made()['memory'] == '2g', f'started as it was: {demo.made()["memory"]}'
    assert demo.inside('git log --format=%s; git status --porcelain') == 'init'
    assert 'already a sandbox project' in demo.add(check=False).stderr


def a_failed_create_leaves_no_container(world):
    """A create the remote does but does not answer for leaves none half made."""
    demo = Project(world, 'cutcreate')
    with demo.fault('after', '"method":"create"'):
        failed = demo.add('--memory', '512m', check=False)
    assert failed.returncode != 0, failed.stdout
    assert demo.made() is None, 'the half-made container stayed'
    assert 'has no container now' in failed.stderr, failed.stderr
    assert 'and clone' not in failed.stderr, f'it speaks of a clone nobody made: {failed.stderr}'
    demo.add('--memory', '2g')
    assert demo.made()['memory'] == '2g', demo.made()


def recreate_has_the_image_first(world):
    """A recreate that cannot have its image leaves the sandbox running."""
    demo = Project(world, 'imagefirst', host='far')
    demo.add()
    demo.work()
    with demo.fault('drop', world.far, '"method":"image"', named=False):
        world.refused('recreate', demo.name, '--stop')
    assert demo.running(), 'the sandbox went before its image was there'
    demo.assert_work()


def a_failed_recreate_is_finished(world):
    """A recreate whose create fails keeps the clone, which counts, and create finishes it."""
    demo = Project(world, 'recreates')
    demo.add()
    demo.work()
    with demo.fault('drop', '"method":"create"'):
        said = world.refused('recreate', demo.name, '--stop')
    assert demo.made() is None, demo.made()
    assert demo.status()['unfetched'] == ['work'], demo.status()
    warnings = ' '.join(demo.plan()['warnings'])
    assert 'work' in warnings and '2 changes' in warnings, warnings
    refused = world.refused('remove', demo.name, '--purge')
    assert 'work' in refused and '--force' in refused, refused
    assert f'vendetta sandbox create {demo.name}' in said, said
    world.sandbox('create', demo.name)
    demo.assert_work()


def unread_is_not_none(world):
    """Branches that could not be read are said so, and need --force."""
    demo = Project(world, 'unread')
    demo.add()
    demo.work()
    for state in ('running', 'stopped'):
        if state == 'stopped':
            world.sandbox('stop', demo.name)
        assert demo.status()['unfetched'] == ['work'], demo.status()
        with demo.fault('drop', READS):
            status = demo.status()
            text = world.sandbox('status', demo.name).stdout
            plan = demo.plan()
            refused = world.refused('remove', demo.name, '--purge')
        assert status['unfetched'] is None and status['unfetched_error'], status
        assert 'branches not read' in text, text
        assert any('could not be read' in warning for warning in plan['warnings']), plan
        assert 'could not be read' in refused and '--force' in refused, refused
        assert demo.volumes(), 'the volumes went'
        # Why it could not be read is not what was agreed to.
        with demo.fault('short', READS):
            again = demo.plan()
        assert again['plan'] == plan['plan'], (again, plan)
    world.sandbox('start', demo.name)
    demo.assert_work()


def a_create_with_no_answer_is_not_called_gone(world):
    """A recreate whose host is gone once it made the container says that is not known."""
    demo = Project(world, 'noanswer')
    demo.add()
    demo.work()
    with demo.fault('after', '"method":"create"', stays=True):
        said = world.refused('recreate', demo.name, '--stop')
    assert demo.made(), 'the fault made no container'
    assert 'has no container now' not in said and 'not known' in said, said
    assert f'vendetta sandbox start {demo.name}' in said, said
    world.sandbox('start', demo.name)
    demo.assert_work()


def a_full_disk_keeps_the_container(world):
    """A recreate where the disk has no room for a container leaves the sandbox running."""
    demo = Project(world, 'fulldisk')
    demo.add()
    demo.work()
    with demo.fault('full'):
        said = world.refused('recreate', demo.name, '--stop')
    assert 'no space left' in said, said
    assert demo.running(), 'the sandbox went before there was room for another'
    demo.assert_work()


def a_purge_takes_only_what_is_elsewhere(world):
    """remove --purge refuses while the sandbox goes on running, for each kind of work."""
    demo = Project(world, 'purges')
    demo.add()
    demo.work()
    demo.refused_purge('2 changes not committed', '1 branch not fetched (work)')
    world.sandbox('fetch', demo.name)
    demo.refused_purge('2 changes not committed')
    demo.commit()
    demo.refused_purge('1 branch not fetched (work)')
    world.sandbox('fetch', demo.name)
    demo.inside('echo more > a.txt && git stash -q')
    demo.refused_purge('1 stash')
    demo.inside(f'git stash drop -q && git checkout -q --detach && {COMMIT} -q --allow-empty -m loose')
    demo.refused_purge('1 commit on no branch')
    demo.inside('git tag backup && git checkout -q work')
    demo.refused_purge('1 commit on no branch')
    demo.inside('git tag -d backup && git init -q lib && git -C lib remote add origin /nowhere && '
                f'(cd lib && {COMMIT} -q --allow-empty -m lib) && git add lib && {COMMIT} -q -m lib')
    world.sandbox('fetch', demo.name)
    demo.refused_purge('1 commit not pushed')
    demo.inside(f'git rm -q --cached lib && rm -rf lib && {COMMIT} -q -m none && echo x > a.txt && '
                '! git -c user.name=a -c user.email=a@example.com rebase -q --autostash --exec false HEAD~1')
    world.sandbox('fetch', demo.name)
    demo.refused_purge('1 rebase or merge not finished')
    demo.inside('git rebase --abort && git checkout -q a.txt && git worktree add -q --detach /tmp/tree && '
                'echo x > /tmp/tree/x')
    demo.refused_purge('1 change not committed')
    assert demo.running(), 'a refused purge stopped it'
    # Stopped, nothing reads what is outside the clone, and what is known is said beside it.
    demo.inside(f'rm /tmp/tree/x && git checkout -q -b more && {COMMIT} -q --allow-empty -m more')
    world.sandbox('stop', demo.name)
    demo.refused_purge('changes in /tmp/tree could not be read', '1 branch not fetched (more)')
    world.sandbox('start', demo.name)
    world.sandbox('fetch', demo.name)
    world.sandbox('remove', demo.name, '--purge')
    demo.assert_gone()


def a_clean_one_is_purged_whatever_its_stop_says(world):
    """A stop that fails yet stops it is one, and the clone reads the same after it."""
    for words in (['recreate', '--stop'], ['remove', '--purge']):
        demo = Project(world, f'stops-{words[0]}')
        demo.add()
        # What only the sandbox's own git ignores counts, running or stopped.
        demo.inside('mkdir -p ~/.config/git && echo mine > ~/.config/git/ignore && touch mine')
        demo.refused_purge('1 change not committed')
        assert demo.running(), 'a refused purge stopped it'
        # A worktree that is gone, as one in /tmp is after a recreate, held nothing.
        demo.inside('rm mine && git worktree add -q --detach /tmp/gone && rm -rf /tmp/gone')
        with demo.fault('after', '"method":"stop"'):
            world.sandbox(words[0], demo.name, *words[1:])
        assert demo.running() if words[0] == 'recreate' else not demo.made()


def work_done_until_it_stops_is_kept(world):
    """A purge and a project's removal read the clone again once it is stopped."""
    for name, why, words in (
            ('purging', '1 branch not fetched (late)', ['remove', 'purging', '--purge']),
            ('removing', 'would lose changed', ['project', 'remove', 'removing', '--confirm', 'removing', '--expect'])):
        demo = Project(world, name)
        demo.add()
        plan = [demo.plan()['plan']] if words[-1] == '--expect' else []
        late = f'git checkout -q -b late && {COMMIT} -q --allow-empty -m late'
        with demo.fault('first', '"method":"stop"', first=late):
            refused = world.refused(*words, *plan)
        assert why in refused and f'{name} is stopped now' in refused, refused
        world.sandbox('start', name)
        assert demo.inside('git log -1 --format=%s late') == 'late'
        if plan:
            again = demo.plan()
            assert 'late' in ' '.join(again['warnings']), again
            plan = [again['plan']]
        else:
            world.sandbox('fetch', name)
        world.sandbox(*words, *plan)
        demo.assert_gone()


def a_fetch_keeps_what_only_it_has(world):
    """A purge and a new clone, which has the same branches again, lose none that was fetched."""
    demo = Project(world, 'refetches')
    demo.add()
    demo.work()
    demo.commit()
    world.sandbox('fetch', demo.name)
    kept = 'sandbox-kept/work-' + demo.git('rev-parse', 'sandbox/work')[:12]
    world.sandbox('remove', demo.name, '--purge')
    said = world.sandbox('create', demo.name).stdout
    assert f'Kept {kept}, fetched from the clone before this one: nothing else has the commits' in said, said
    demo.work()
    assert len(world.sandbox('fetch', demo.name).stdout.splitlines()) == 1
    assert demo.git('log', '-1', '--format=%s', 'sandbox/work') == 'work'
    assert demo.git('log', '-1', '--format=%s', kept) == 'all'
    # Its own clone again: a start moves nothing.
    world.sandbox('stop', demo.name)
    assert 'Kept' not in world.sandbox('start', demo.name).stdout
    assert demo.git('log', '-1', '--format=%s', 'sandbox/work') == 'work'


def words_beside_the_runtimes_say_nothing(world):
    """Four calls at a time over ssh, which warns, as the host's shell does: what is not there is none."""
    folder = world.short / 'words'
    folder.mkdir()
    podman, ssh, log = folder / 'podman', folder / 'ssh', folder / 'ssh.log'
    warning = 'bash: warning: setlocale: LC_ALL: cannot change locale (x): No such file or directory'
    podman.write_text(f'#!/bin/sh\necho "{warning}" >&2\necho "Error: no such volume gone" >&2\nexit 125\n')
    # What ssh says goes through a helper slower than ssh itself, and is kept to see that it said it.
    ssh.write_text(f'#!/bin/bash\nexec 3>&2\n'
                   f'exec {shutil.which("ssh")} "$@" 2> >(sleep 0.2; exec tee -a {log} >&3)\n')
    for program in (podman, ssh):
        program.chmod(0o755)
    settings = {'ssh': 'remote', 'ssh_config': str(world.remote.config), 'runtime': 'podman',
                'runtime_path': str(podman)}
    call = json.dumps({'method': 'volume', 'params': {'name': 'gone'}, 'program': None, 'deadline_ms': 60000,
                       'settings': settings})
    runtime = folder / 'run'
    runtime.mkdir(mode=0o700)
    env = dict(world.env, XDG_RUNTIME_DIR=str(runtime), PATH=f'{folder}:{world.env["PATH"]}')

    def ask(_):
        return run([str(build.BIN / 'vendetta-provision-ssh'), 'call', call], env=env, check=False).stdout.strip()

    def four_find_none():
        log.write_text('')
        with ThreadPoolExecutor(4) as pool:
            answers = list(pool.map(ask, range(4)))
        said = log.read_text()
        assert [json.loads(answer) for answer in answers] == [{'ok': None}] * 4, (answers, said)
        assert said.count(warning) == 4, said
        return said
    # One opens the shared connection; the others go without until it is there.
    four_find_none()
    control = runtime / 'vendetta/ssh'
    [shared] = [path for path in control.iterdir() if path.is_socket()]
    reaper.end_ssh_masters(runtime)
    # Killed, it leaves its socket: while another call opens a new one, ssh says so to each that goes without.
    shared.unlink(missing_ok=True)
    with socket.socket(socket.AF_UNIX) as left:
        left.bind(str(shared))
    opening = os.open(control, os.O_RDONLY)
    try:
        fcntl.flock(opening, fcntl.LOCK_EX)
        said = four_find_none()
    finally:
        os.close(opening)
    refused = [line for line in said.splitlines() if line.startswith('Control socket connect(')]
    assert len(refused) == 4 and all('Connection refused' in line for line in refused), said


def a_cut_fetch_is_an_error(world):
    """Only the clone itself says it has no branches."""
    demo = Project(world, 'fetches')
    demo.add()
    demo.work()
    with demo.fault('drop', 'bundle create --quiet', but=CALLS):
        world.refused('fetch', demo.name)
    with demo.fault('short', 'bundle create --quiet', but=CALLS):
        cut = world.refused('fetch', demo.name)
    assert 'cut short' in cut, cut
    world.sandbox('fetch', demo.name)
    assert demo.git('log', '-1', '--format=%s', 'refs/remotes/sandbox/work') == 'work'
    with demo.fault('drop', 'fetch --quiet', but=CALLS):
        world.refused('update', demo.name, 'main')
    with demo.fault('cut', 'fetch --quiet', but=CALLS):
        cut = world.refused('update', demo.name, 'main')
    assert 'cut short' in cut, cut
    assert not demo.inside('git for-each-ref refs/remotes/owner/'), 'part of an update was used'
    world.sandbox('update', demo.name, 'main')


def a_cut_copy_changes_nothing(world):
    """The instructions copied in stay while newer ones come only in part."""
    demo = Project(world, 'copies')
    demo.add()
    instructions = demo.inside('cat /etc/claude-code/CLAUDE.md')
    assert instructions == 'Pull first.', instructions
    world.sandbox('stop', demo.name)
    with demo.fault('cut', 'tar -x', but=CALLS):
        cut = world.refused('start', demo.name)
    assert 'cut short' in cut, cut
    assert demo.inside('cat /etc/claude-code/CLAUDE.md', check=False) == instructions, 'they went'
    world.sandbox('start', demo.name)
    assert demo.inside('cat /etc/claude-code/CLAUDE.md; ls -d /etc/claude-code*') \
        == f'{instructions}\n/etc/claude-code'


def an_unfinished_project_moves(world):
    """One with nothing made goes where the next add says; one begun does not."""
    demo = Project(world, 'moves')
    with demo.fault('drop', '"method":"volume_create"'):
        demo.add(check=False)
    demo.where = []
    demo.add('--runtime', 'fake')
    assert demo.made()['binds'], 'it was made on the remote'
    begun = Project(world, 'staysthere')
    with begun.fault('drop', 'git clone', but=CALLS):
        begun.add(check=False)
    begun.where = []
    said = begun.add('--runtime', 'fake', check=False)
    assert said.returncode != 0 and 'on the host lab' in said.stderr, said
    # With no place said, it goes on there.
    begun.add()
    assert not begun.made()['binds'], begun.made()


def a_local_sandboxes_changes_count(world):
    """Purging a sandbox of this host, running, stopped or without a container, needs --force for them."""
    demo = Project(world, 'local', host=None)
    demo.add()
    (demo.clone / 'a.txt').write_text('changed\n')
    demo.refused_purge('1 change not committed')
    assert demo.running(), 'a refused purge stopped it'
    world.sandbox('stop', demo.name)
    demo.refused_purge('1 change not committed')
    world.sandbox('remove', demo.name)
    demo.refused_purge('1 change not committed')
    world.sandbox('remove', demo.name, '--purge', '--force')
    assert not demo.clone.exists()
    demo.assert_gone()


def other_repositories_count_as_the_clone_does(world):
    """What agents have beside the clone needs --force too, running, stopped or without a container;
    files in no repository are only named."""
    beside, chat = (f'/home/agent/.local/share/{folder}' for folder in ('projects', 'vendetta/chats/2026-12-01-a'))
    said = ("'s clone/deps/lib, 1 commit not pushed would be lost",
            "'s ~/projects/shop, 1 change not committed and 1 commit not pushed would be lost",
            "'s chats/2026-12-01-a/shop, 2 commits not pushed would be lost")
    files = ("'s ~/projects/notes, 1 file in no repository goes too", "'s chats, 1 file in no repository goes too")

    def named(texts):
        return [text for text in files if text in ' '.join(texts)]
    for host in ('lab', None):
        demo = Project(world, f'beside-{host or "here"}', host)
        demo.add()
        demo.inside(f'mkdir -p {beside}/notes && echo n > {beside}/notes/n && git init -q -b main {beside}/shop && '
                    f'cd {beside}/shop && {COMMIT} -q --allow-empty -m shop && echo x > new && '
                    f'git clone -q {beside}/shop {chat}/shop && echo n > {chat}/n && cd {chat}/shop && '
                    f'{COMMIT} -q --allow-empty -m chat')
        demo.inside('echo deps >> .git/info/exclude && git init -q deps/lib && cd deps/lib && '
                    f'{COMMIT} -q --allow-empty -m lib')
        demo.refused_purge(*said)
        assert demo.running(), 'a refused purge stopped it'
        world.sandbox('stop', demo.name)
        demo.refused_purge(*said)
        world.sandbox('remove', demo.name)
        demo.refused_purge(*said)
        world.sandbox('create', demo.name)
        # Pushed, and a host's remotes have all of it.
        demo.inside(f'git -C {beside}/shop remote add origin https://example.com/shop.git && '
                    f'git -C {chat}/shop remote set-url origin https://example.com/shop.git')
        demo.inside(f'rm -rf deps {beside}/shop/new && git -C {beside}/shop update-ref refs/remotes/origin/main main && '
                    f'git -C {chat}/shop update-ref refs/remotes/origin/main main')
        plan = demo.plan()
        assert named(plan['lines']) == [*files] and not plan['warnings'], plan
        # A file more is no other plan.
        demo.inside(f'echo n > {beside}/notes/n2')
        assert demo.plan()['plan'] == plan['plan']
        demo.inside(f'rm {beside}/notes/n2')
        purged = world.sandbox('remove', demo.name, '--purge').stdout
        assert named([purged]) == [*files], purged
        demo.assert_gone()


CHECKS = [a_started_sandbox_can_be_entered, start_keeps_the_clone, a_cut_clone_is_finished,
          a_failed_create_leaves_no_container,
          recreate_has_the_image_first, a_failed_recreate_is_finished, a_create_with_no_answer_is_not_called_gone,
          a_full_disk_keeps_the_container, unread_is_not_none, a_purge_takes_only_what_is_elsewhere,
          a_clean_one_is_purged_whatever_its_stop_says, work_done_until_it_stops_is_kept,
          a_fetch_keeps_what_only_it_has, a_cut_fetch_is_an_error, a_cut_copy_changes_nothing,
          an_unfinished_project_moves, a_local_sandboxes_changes_count,
          other_repositories_count_as_the_clone_does, words_beside_the_runtimes_say_nothing]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    parser.add_argument('checks', nargs='*', help='only these, by name')
    options = parser.parse_args()
    assert BINARY.is_file() and FAKE.is_file(), f'Build the test binaries first: {BINARY}, {FAKE}'
    for program in ('bwrap', 'sshd'):
        assert shutil.which(program) or Path('/usr/bin', program).exists(), f'{program} is not installed'
    before = ssh_tree()
    # Unix socket paths are short: the remote and the runtime folder stay in /tmp.
    short = Path(tempfile.mkdtemp(prefix='vt-b-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-cs-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    world = None
    try:
        world = World(short, scratch)
        world.sandbox('image', 'build', '--local')
        chosen = [check for check in CHECKS if not options.checks or check.__name__ in options.checks]

        def outcome(check):
            what, started = check.__doc__.strip(), time.monotonic()
            try:
                check(world)
            except Exception:  # noqa: BLE001 - every check runs, whichever fail
                print(f'FAIL {check.__name__}: {what}\n{traceback.format_exc()}', flush=True)
                return check.__name__
            print(f'PASS {what} ({time.monotonic() - started:.1f} s)', flush=True)
            return None
        with ThreadPoolExecutor(max_workers=len(CHECKS)) as pool:
            failed = [name for name in pool.map(outcome, chosen) if name]
        assert ssh_tree() == before, 'the test changed ~/.ssh'
        assert not failed, f'{len(failed)} of {len(chosen)} failed: {", ".join(failed)}'
    finally:
        reaper.end_ssh_masters(short)
        if world is not None:
            world.stop()
        for folder in (short, scratch):
            if options.keep:
                print(f'Kept {folder}')
            else:
                shutil.rmtree(folder, ignore_errors=True)


if __name__ == '__main__':
    main()
