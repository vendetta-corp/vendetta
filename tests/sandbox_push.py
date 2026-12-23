#!/usr/bin/env python3
"""A host whose runtime pulls its images: this install's is pushed to its registry, and named by it.

The sandboxes are the fake provisioner's behind an owned sshd on 127.0.0.1, with a folder of its own on
each side: nothing of this host's runtime is there. The remote's says it pulls from a repository, and
refuses every question about an image; a folder stands for the registry. The CLI does the work, then an
owned worker its own: a create as a job, the listing, update-all, past an agent
that a script poses as. tests/sandbox_registry.py pushes with a real runtime to a real registry.

Usage: tests/sandbox_push.py [--keep]
"""
import argparse
import contextlib
import errno
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, reaper  # noqa: E402
from fixtures.boxes import FAKE, Boxes  # noqa: E402
from sandbox_clone_safety import Project  # noqa: E402
import owned_worker  # noqa: E402
from sandboxes import RELAY, Owner, run, wait  # noqa: E402
from sandboxes_ssh import Remote, ssh_tree  # noqa: E402

BINARY = build.BIN / 'vendetta'
REPOSITORY = 'registry.test:5000/me/sandbox'
# What a call about an image, or a copy of one, has in it as it crosses.
ABOUT_IMAGES = re.compile(r'"method":"(image|image_\w+|images|(build|pull|push|save|load)_command)"| load(\s|$)')

# Poses as an agent in the sandbox: its state is the line last read.
AGENT = '''
import ctypes, json, os, pathlib, sys, time
ctypes.CDLL(None).prctl(15, b'omp', 0, 0, 0)
pid = os.getpid()
start = pathlib.Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
state = pathlib.Path(os.environ.get('XDG_STATE_HOME') or os.environ['HOME'] + '/.local/state') / 'vendetta'
state.mkdir(parents=True, exist_ok=True)
for line in sys.stdin:
    said = dict(provider='omp', pid=pid, process_start=start, session_id='pi-posed', state=line.strip(),
                detail='Posed', question_pending=False, updated_ms=int(time.time() * 1000))
    (state / f'{pid}.tmp').write_text(json.dumps(said))
    (state / f'{pid}.tmp').replace(state / f'{pid}.json')
'''


class World:
    """`boxes` is the remote's runtime, which pulls from `repository`; `here` this host's own. Both know
    the registry's folder."""

    def __init__(self, short, scratch, repository=REPOSITORY):
        self.scratch, self.repository = scratch, repository
        self.prefix = f'vendetta-test-{os.getpid()}-'
        self.registry = scratch / 'registry'
        self.registry.mkdir()
        runtime_dir = short / 'run'
        runtime_dir.mkdir(mode=0o700)
        self.env = dict(os.environ, VENDETTA_TEST_SKIP_IMAGE_CHECKS='1')
        for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
            self.env.pop(variable, None)
        (scratch / 'gitconfig').write_text('[user]\n\tname = o\n\temail = o@example.com\n')
        self.env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
                        XDG_RUNTIME_DIR=str(runtime_dir), GIT_CONFIG_GLOBAL=str(scratch / 'gitconfig'),
                        GIT_CONFIG_NOSYSTEM='1', VENDETTA_PROVISION_FAKE_REGISTRY=str(self.registry))
        self.here = Boxes('fake', scratch / 'here', self.env)
        # The remote's way to it, which a test can turn away.
        self.far_registry = scratch / 'far-registry'
        self.far_registry.symlink_to(self.registry)
        far = {'VENDETTA_PROVISION_FAKE_PULLS': repository, 'VENDETTA_PROVISION_FAKE_REGISTRY': str(self.far_registry)}
        self.boxes = Boxes('fake', scratch / 'far', far)
        self.remote = Remote(short / 'remote', far)
        self.boxes.env = dict(self.env, **far)
        self.relay = runtime_dir / 'relay.sock'
        (scratch / 'relay.py').write_text(RELAY)
        self.state = scratch / 'state/vendetta'
        self.config = scratch / 'config.toml'
        self.configure('fake')
        self.cli = [str(BINARY), '--config', str(self.config), 'sandbox']

    def configure(self, runtime):
        """This host's own sandboxes, and so its image, are `runtime`'s."""
        self.config.write_text(f'''
[sandboxes]
runtime = "{runtime}"
image = "{self.prefix}sandbox"
registry = ""
prefix = "{self.prefix}"
memory = "1g"
checkouts = "{self.scratch / 'checkouts'}"

[hosts.lab]
ssh = "remote"
ssh_config = "{self.remote.config}"
runtime = "fake"
runtime_path = "{FAKE}"

[plugins.relay]
command = ["{sys.executable}", "{self.scratch / 'relay.py'}"]
listen = "{self.relay}"
''')

    def sandbox(self, *words, check=True):
        return run([*self.cli, *words], env=self.env, check=check, timeout=300)

    def refused(self, *words):
        """What the CLI says when it refuses `words`."""
        ran = self.sandbox(*words, check=False)
        assert ran.returncode != 0, f'{words} went ahead: {ran.stdout}'
        return ran.stderr

    def image(self):
        """The install's image as its reference in the registry; no name of a push is left on any here."""
        tags = [tag for image in self.here.call('images', None)['ok'] for tag in image['tags']]
        assert all(tag.startswith(self.prefix) for tag in tags), f'a push left its name: {tags}'
        built = json.loads((self.state / 'sandboxes/image.json').read_text())
        return f'{self.repository}:{built["tag"].rsplit(":", 1)[1]}-{built["id"].removeprefix("sha256:")[:12]}'

    def held(self, refuses, alive):
        """The end of the pipe `refuses` that the next push reads from: it waits to be told why it is refused."""
        def reads():
            alive()
            try:
                return os.fdopen(os.open(refuses, os.O_WRONLY | os.O_NONBLOCK), 'w')
            except OSError as error:
                assert error.errno == errno.ENXIO, error
                return None
        return wait(reads, 'the push to begin', timeout=60)

    @contextlib.contextmanager
    def pushing(self, *words):
        """While `words` push: the push goes on once this ends. Yields a list that then has how they ended."""
        refuses = self.registry / 'refuses'
        os.mkfifo(refuses)
        ended = []
        slow = threading.Thread(target=lambda: ended.append(self.sandbox(*words, check=False)))
        slow.start()

        def alive():
            assert slow.is_alive(), ended
        with self.held(refuses, alive):
            yield ended
            assert slow.is_alive(), ended
            # Nothing to tell: it goes on.
            refuses.unlink()
        slow.join(timeout=120)
        assert ended, f'{words} did not end'

    def crossed(self):
        """The commands the remote ran."""
        return (self.remote.root / 'commands').read_text().splitlines()

    def stop(self):
        for name in self.boxes.containers():
            self.boxes.call('remove', {'name': name, 'force': True})
        self.remote.stop()


def an_add_pushes_and_runs_by_reference(world, demo):
    """An add pushes the image, and the sandbox runs what the registry has by its name there."""
    said = demo.add().stdout
    assert f'to {REPOSITORY}' in said, said
    reference = world.image()
    assert demo.made()['image'] == reference, (demo.made(), reference)
    assert demo.inside('cat a.txt') == 'a'
    shown = world.sandbox('status', demo.name).stdout
    assert 'image current' in shown, shown
    assert demo.status()['image_current'] is True, demo.status()


def a_look_starts_nothing(world, demo):
    """A stopped sandbox's branches read as not read, and why; the running one's as they are."""
    demo.work()
    assert demo.status()['unfetched'] == ['work'], demo.status()
    world.sandbox('stop', demo.name)
    before = len(world.crossed())
    status = demo.status()
    assert status['unfetched'] is None and f'sandbox start {demo.name}' in status['unfetched_error'], status
    assert 'branches not read' in world.sandbox('status', demo.name).stdout
    ran = [line for line in world.crossed()[before:] if '"method":"' not in line or '"run' in line]
    assert not ran, f'a status ran something there: {ran}'
    world.sandbox('start', demo.name)
    demo.assert_work()


def a_refused_push_changes_nothing(world, demo):
    """A recreate whose push is refused says what to do, and the sandbox runs on."""
    old = demo.made()['image']
    world.sandbox('image', 'build', '--local', '--claude', '9.9.9')
    refuses = world.registry / 'refuses'
    refuses.write_text('unauthorized: authentication required')
    said = world.refused('recreate', demo.name, '--stop')
    assert 'fake login registry.test:5000' in said, said
    assert demo.running() and demo.made()['image'] == old, demo.made()
    demo.assert_work()
    assert 'image stale' in world.sandbox('status', demo.name).stdout
    assert world.image() != old
    refuses.unlink()


def a_push_holds_nothing(world, demo):
    """While a recreate pushes, the sandbox stops and starts; and the recreate goes by what it finds after."""
    world.sandbox('stop', demo.name)
    old = demo.made()['image']
    with world.pushing('recreate', demo.name) as ended:
        world.sandbox('start', demo.name)
        world.sandbox('stop', demo.name)
        world.sandbox('start', demo.name)
    [ran] = ended
    assert ran.returncode != 0 and 'runs: stop it first' in ran.stderr, ran
    assert demo.running() and demo.made()['image'] == old, demo.made()
    demo.assert_work()


def what_runs_is_read_after_the_push(world, demo):
    """One started while its new image is pushed counts as running, for its agents and for what moves all."""
    world.sandbox('stop', demo.name)
    world.sandbox('image', 'build', '--local', '--claude', '9.9.7')
    with world.pushing('recreate', demo.name, '--stop') as ended:
        world.sandbox('start', demo.name)
    [ran] = ended
    # No worker runs to ask them of, which is said only of one that runs.
    assert ran.returncode == 0 and 'its agents are not resumed' in ran.stdout, ran
    assert demo.made()['image'] == world.image(), demo.made()

    for number, words in ((8, ('update-all',)), (9, ('image', 'refresh'))):
        world.sandbox('stop', demo.name)
        old = demo.made()['image']
        world.sandbox('image', 'build', '--local', '--claude', f'9.9.7{number}')
        with world.pushing(*words) as ended:
            world.sandbox('start', demo.name)
        [ran] = ended
        assert ran.returncode == 0 and f'{demo.name} runs' in ran.stdout, ran
        assert demo.running() and demo.made()['image'] == old, demo.made()
    demo.assert_work()


def nothing_shows_before_the_push(world, demo):
    """Until its image is pushed nothing in a sandbox's folder changes, so it does not read as `updating`."""
    folder = world.state / 'sandboxes' / demo.name
    for number, words in ((1, ('recreate', demo.name, '--stop')), (2, ('update-all',))):
        world.sandbox('stop', demo.name)
        world.sandbox('image', 'build', '--local', '--claude', f'9.9.6{number}')
        before = folder.stat().st_mtime_ns
        with world.pushing(*words) as ended:
            assert folder.stat().st_mtime_ns == before, f'{words} wrote there: {os.listdir(folder)}'
        assert ended[0].returncode == 0 and demo.made()['image'] == world.image(), ended
        assert folder.stat().st_mtime_ns != before, 'making it again wrote nothing there'
    demo.assert_work()


def a_refusal_comes_before_the_push(world, demo):
    """What a command refuses for what is there now, it refuses without a push."""
    for words, why in ((('recreate', demo.name), 'runs: stop it first'), (('create', demo.name), 'already exists')):
        ran = world.sandbox(*words, check=False)
        assert ran.returncode != 0 and why in ran.stderr, ran
        assert 'Pushing' not in ran.stdout, ran


def a_project_removed_during_the_push_stays_gone(world, demo):
    """A project removed while its sandbox's image is pushed leaves nothing, whether a create or an add pushed."""
    gone = Project(world, 'gone')
    add = ('project', 'add', '--existing', str(gone.repo), *gone.where)
    gone.add()
    world.sandbox('remove', gone.name)
    for words in (('create', gone.name), add):
        with world.pushing(*words) as ended:
            world.sandbox('project', 'remove', gone.name, '--confirm', gone.name)
        [ran] = ended
        assert ran.returncode != 0 and gone.name in ran.stderr, ran
        gone.assert_gone()
        assert gone.name not in world.sandbox('project', 'list').stdout
        assert not gone.volumes(), gone.volumes()


def a_name_taken_during_the_push_is_the_others(world, _):
    """An add whose project was removed during its push leaves alone the one added under its name since."""
    first = Project(world, 'twice')
    other = world.scratch / 'other/twice'
    run(['git', 'clone', '-q', str(first.repo), str(other)], env=world.env)
    refuses, said = world.registry / 'refuses', world.scratch / 'twice.log'

    def add(repo, out):
        return subprocess.Popen([*world.cli, 'project', 'add', '--existing', str(repo), *first.where],
                                env=world.env, stdout=out, stderr=out)

    def alive(command):
        assert command.poll() is None, (command.returncode, said.read_text())
    os.mkfifo(refuses)
    with open(world.scratch / 'first.log', 'w') as out, open(said, 'w') as others:
        one = add(first.repo, out)
        with world.held(refuses, lambda: alive(one)):
            world.sandbox('project', 'remove', first.name, '--confirm', first.name)
            two = add(other, others)
            wait(lambda: 'Waiting for another push' in said.read_text(), said.read_text, timeout=60)
            # The first goes on, and the second then waits in a push of its own.
            refuses.unlink()
            os.mkfifo(refuses)
        with world.held(refuses, lambda: alive(two)):
            assert one.wait(timeout=60) != 0
            kept = json.loads((world.state / 'sandboxes/projects.json').read_text())
            kept = kept.get('projects', kept)[first.name]
            assert kept['repo'] == str(other) and kept.get('creating') is True, kept
            refuses.unlink()
        assert two.wait(timeout=120) == 0, said.read_text()
    assert first.made()['image'] == world.image(), first.made()
    world.sandbox('remove', first.name, '--purge')
    world.sandbox('project', 'remove', first.name, '--confirm', first.name)


def two_updates_move_one_sandbox_once(world, demo):
    """Of two updates of one old sandbox the second finds it moved, and does not fail."""
    world.sandbox('stop', demo.name)
    world.sandbox('image', 'build', '--local', '--claude', '9.9.31')
    made = [line for line in world.crossed() if '"method":"create"' in line]
    said = world.scratch / 'second'
    with world.pushing('update-all') as ended, open(said, 'w') as out:
        second = subprocess.Popen([*world.cli, 'update-all'], env=world.env, stdout=out, stderr=out)
        wait(lambda: 'Waiting for another push' in said.read_text(), said.read_text, timeout=60)
    assert ended[0].returncode == 0, ended
    assert second.wait(timeout=120) == 0, said.read_text()
    assert demo.made()['image'] == world.image(), demo.made()
    since = [line for line in world.crossed() if '"method":"create"' in line][len(made):]
    assert len(since) == 1, since
    demo.assert_work()


def an_image_built_during_the_push_is_the_one_it_gets(world, demo):
    """A newer image built while one is pushed is pushed too, and the sandbox gets that."""
    with world.pushing('recreate', demo.name, '--stop') as ended:
        world.sandbox('image', 'build', '--local', '--claude', '9.9.32')
    [ran] = ended
    assert ran.returncode == 0 and ran.stdout.count('Pushing the image') == 2, ran
    assert demo.made()['image'] == world.image(), demo.made()
    demo.assert_work()


def a_push_ends_with_its_command(world, demo):
    """A command that is interrupted or killed takes its push along."""
    def pushes():
        found = []
        for entry in Path('/proc').iterdir():
            try:
                argv = (entry / 'cmdline').read_bytes().decode(errors='replace').split('\0')
            except OSError:
                continue
            if argv[1:3] == ['push', str(world.here.root)]:
                found.append(int(entry.name))
        return found
    old = demo.made_at()
    refuses = world.registry / 'refuses'
    for ends in (signal.SIGINT, signal.SIGKILL):
        os.mkfifo(refuses)
        # A test run in the background is started with the interrupt ignored, and so is what it starts.
        command = subprocess.Popen([*world.cli, 'recreate', demo.name, '--stop'], env=world.env,
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                   preexec_fn=lambda: signal.signal(signal.SIGINT, signal.SIG_DFL))

        def alive():
            assert command.poll() is None, command.returncode
        with world.held(refuses, alive):
            assert pushes(), 'no push is seen'
            command.send_signal(ends)
            command.wait(timeout=30)
            wait(lambda: not pushes(), lambda: f'the push to end with its command: {pushes()}', timeout=30)
        refuses.unlink()
    assert demo.running() and demo.made_at() == old


def a_host_that_cannot_pull_keeps_what_it_has(world, demo):
    """The image is in the registry and the host is turned away: the recreate fails, and the sandbox runs on."""
    old = demo.made()['image']
    world.sandbox('image', 'build', '--local', '--claude', '9.9.33')
    empty = world.scratch / 'empty'
    empty.mkdir()
    world.far_registry.unlink()
    world.far_registry.symlink_to(empty)
    said = world.refused('recreate', demo.name, '--stop')
    assert 'manifest unknown' in said, said
    assert demo.running() and demo.made()['image'] == old, demo.made()
    demo.assert_work()
    world.far_registry.unlink()
    world.far_registry.symlink_to(world.registry)


def a_recreate_moves_to_the_new_one(world, demo):
    """The same recreate once the registry takes it: the new image, the same clone."""
    world.sandbox('recreate', demo.name, '--stop')
    assert demo.made()['image'] == world.image(), demo.made()
    assert demo.status()['image_current'] is True, demo.status()
    demo.assert_work()


def a_worker_creates_lists_and_updates(world, demo):
    """The worker's create job pushes; its listing tells old from current; update-all moves the old one only."""
    second = Project(world, 'bythejob')
    # The worker's own look for old sandboxes stays out of the way: here update-all is asked for.
    env = dict(world.env, VENDETTA_TEST_SANDBOX_UPDATE_MS='3600000')
    with owned_worker.worker(BINARY, world.relay.with_name('none.sock'), world.config, env, world.scratch / 'worker.log'):
        control = Owner(world.relay)

        def ended(job):
            found = next((j for j in control.call('jobs')['jobs'] if j['id'] == job), None)
            return found if found and found['state'] != 'running' else None

        def currency():
            listed = control.call('list_sandboxes')['sandboxes']
            return {box['name']: box['image_current'] for box in listed if box['state'] == 'running'}
        job = control.call('sandbox_project_create', {'from': {'existing': str(second.repo)}, 'host': 'lab'})['job']['id']
        done = wait(lambda: ended(job), 'the create job to end', timeout=120)
        assert done['state'] == 'done', done
        first = world.image()
        assert second.made()['image'] == first, second.made()
        both = {demo.name: True, second.name: True}
        wait(lambda: currency() == both, lambda: f'both to be listed as current: {currency()}', timeout=60)

        world.sandbox('image', 'build', '--local', '--claude', '9.9.10')
        world.sandbox('recreate', demo.name, '--stop')
        newer = world.image()
        assert newer != first and demo.made()['image'] == newer, demo.made()
        one = {demo.name: True, second.name: False}
        wait(lambda: currency() == one, lambda: f'the one on the old image to be listed so: {currency()}', timeout=60)

        kept = demo.made_at()
        world.sandbox('update-all', '--wait')
        assert second.made()['image'] == newer, second.made()
        assert demo.made_at() == kept, 'update-all made the current one again'
        wait(lambda: currency() == both, lambda: f'both to be listed as current again: {currency()}', timeout=60)
        assert second.inside('cat a.txt') == 'a'

        # Stopped when an update of all finds it old, and started while that pushes: it is moved as a running one.
        world.sandbox('stop', second.name)
        world.sandbox('image', 'build', '--local', '--claude', '9.9.12')
        with world.pushing('update-all', '--wait') as ended:
            world.sandbox('start', second.name)
        assert ended[0].returncode == 0, ended
        for project in (demo, second):
            assert project.running() and project.made()['image'] == world.image(), (project.name, project.made())
    demo.assert_work()


def a_busy_agent_holds_back_an_update_after_a_push(world, demo):
    """An agent that began to work during the push is not stopped by the update, which moves it once it is idle."""
    # An update that finds it busy looks no second time.
    env = dict(world.env, VENDETTA_TEST_SANDBOX_UPDATE_MS='3600000', VENDETTA_TEST_SANDBOX_BUSY_WAIT_MS='1')
    world.sandbox('image', 'build', '--local', '--claude', '9.9.13')
    program = run([*world.boxes.enter(demo.container), 'sh', '-c', 'mkdir -p /tmp/posed && cat > /tmp/posed/omp '
                   '&& echo /tmp/posed/omp'], env=world.env, input=AGENT).stdout.strip()
    agent = subprocess.Popen([*world.boxes.enter(demo.container), 'sh', '-c',
                              f'cd {demo.clone} && exec python3 {program}'],
                             env=world.env, stdin=subprocess.PIPE, text=True)
    old = demo.made_at()
    try:
        with owned_worker.worker(BINARY, world.relay.with_name('none.sock'), world.config, env,
                                 world.scratch / 'worker.log'):
            control = Owner(world.relay)

            def listed():
                return [a['state'] for a in control.call('list_agents')['agents']
                        if (a.get('sandbox') or {}).get('name') == demo.name]

            def turns(state):
                agent.stdin.write(state + '\n')
                agent.stdin.flush()
                wait(lambda: listed() == [state], lambda: f'the agent to be listed as {state}: {listed()}', timeout=60)
            turns('idle')
            with world.pushing('update-all', '--wait') as ended:
                turns('running')
            assert ended[0].returncode == 0, ended
            assert demo.running() and demo.made_at() == old and agent.poll() is None, 'its agent was stopped'
            assert listed() == ['running'], listed()
            turns('idle')
            world.sandbox('update-all', '--wait')
            assert demo.made_at() != old and demo.made()['image'] == world.image(), demo.made()
            agent.wait(timeout=30)
    finally:
        agent.kill()
        agent.wait()
    demo.assert_work()


def a_purge_reads_a_stopped_clone(world, demo):
    """remove --purge does start one to read the clone, and refuses for what only it has."""
    demo.commit()
    world.sandbox('stop', demo.name)
    demo.refused_purge('1 branch not fetched (work)')
    world.sandbox('remove', demo.name)
    demo.refused_purge('1 branch not fetched (work)')
    unread = demo.status()['unfetched_error']
    assert f'sandbox create {demo.name} first' in unread, unread
    world.sandbox('create', demo.name)
    world.sandbox('fetch', demo.name)
    world.sandbox('stop', demo.name)
    world.sandbox('remove', demo.name)
    # Nobody pushed this one: the clone is read with what the host has.
    world.sandbox('image', 'build', '--local', '--claude', '9.9.11')
    world.sandbox('remove', demo.name, '--purge')
    demo.assert_gone()


def no_image_was_asked_about(world, _):
    """Nothing of all that asked the remote about an image, or copied one to it."""
    assert any('"method":"create"' in line for line in world.crossed()), 'no call was read'
    asked = [line for line in world.crossed() if ABOUT_IMAGES.search(line)]
    assert not asked, asked


CHECKS = [an_add_pushes_and_runs_by_reference, a_look_starts_nothing, a_refused_push_changes_nothing,
          a_push_holds_nothing, what_runs_is_read_after_the_push, nothing_shows_before_the_push,
          a_refusal_comes_before_the_push, a_project_removed_during_the_push_stays_gone,
          a_name_taken_during_the_push_is_the_others, two_updates_move_one_sandbox_once,
          an_image_built_during_the_push_is_the_one_it_gets, a_push_ends_with_its_command,
          a_host_that_cannot_pull_keeps_what_it_has, a_recreate_moves_to_the_new_one,
          a_worker_creates_lists_and_updates, a_busy_agent_holds_back_an_update_after_a_push,
          a_purge_reads_a_stopped_clone, no_image_was_asked_about]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    assert BINARY.is_file() and FAKE.is_file(), f'Build the test binaries first: {BINARY}, {FAKE}'
    before = ssh_tree()
    # Unix socket paths are short: the remote and the runtime folder stay in /tmp.
    short = Path(tempfile.mkdtemp(prefix='vt-b-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-pu-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    world = None
    try:
        world = World(short, scratch)
        world.sandbox('image', 'build', '--local')
        demo = Project(world, 'pulled')
        for check in CHECKS:
            started = time.monotonic()
            check(world, demo)
            print(f'PASS {check.__doc__.strip()} ({time.monotonic() - started:.1f} s)', flush=True)
        assert ssh_tree() == before, 'the test changed ~/.ssh'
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
