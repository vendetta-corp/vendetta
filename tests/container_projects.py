#!/usr/bin/env python3
"""Container projects through the worker's methods, as the apps make them, on
owned machines only (`vendetta-test-*` containers, volumes, and image).

Checks: names are typed as people like (capitals, spaces) and fold to the
machine's (an existing folder keeps its own name, a new one takes the folded
one), refused only when nothing is left, reserved, or taken; a folder that is not a git repository is refused `not_git` until the
person says to make it one; existing, new, and cloned projects are jobs whose
steps the worker follows, the image built once; a clone URL that would run a
command is refused; removal goes as planned: the container, its volumes and clone,
and the folder of a project Vendetta made; one the person brought only when asked;
the plan first says what work would be lost. Everything it creates is removed by
exact name.

Usage: tests/container_projects.py [--runtime docker|podman] [--keep]
"""
import argparse
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from fixtures import machine_build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import git_env  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = machine_build.MACHINE_BIN / 'vendetta'


def run(command, check=True, **options):
    options.setdefault('timeout', 120)
    # Never git's repository variables: a test's git acts on its own repositories.
    options['env'] = git_env.clean(options.get('env'))
    result = subprocess.run(command, capture_output=True, text=True, **options)
    if check and result.returncode != 0:
        raise AssertionError(f'{command} failed:\n{result.stdout}\n{result.stderr}')
    return result


def wait(predicate, what, timeout=60):
    deadline = time.monotonic() + timeout
    while not predicate():
        assert time.monotonic() < deadline, f'timed out waiting for {what}'
        time.sleep(0.2)


def processes_naming(word):
    """Processes whose command line names `word`, but this test."""
    found = []
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit() or int(entry.name) == os.getpid():
            continue
        try:
            argv = (entry / 'cmdline').read_bytes().split(b'\0')
        except OSError:
            continue
        if any(word.encode() in part for part in argv):
            found.append(int(entry.name))
    return found


def wait_job(control, job, timeout=120):
    seen = []
    deadline = time.monotonic() + timeout
    while True:
        current = next(entry for entry in control.call('jobs')['jobs'] if entry['id'] == job['id'])
        if current.get('step') and (not seen or seen[-1] != current['step']):
            seen.append(current['step'])
        if current['state'] != 'running':
            return current, seen
        assert time.monotonic() < deadline, f'job did not end: {current}'
        time.sleep(0.1)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    assert BINARY.is_file(), f'Build the test binaries first, then python3 tests/fixtures/machine_build.py: {BINARY}'
    assert shutil.which(runtime), f'{runtime} is not installed'
    prefix = f'vendetta-test-{os.getpid()}-'
    scratch = Path(tempfile.mkdtemp(prefix='vendetta-container-projects-',
                                    dir=os.environ.get('VENDETTA_TEST_TMP')))
    # Its folders are found by their git root: none may be above them.
    assert run(['git', '-C', str(scratch), 'rev-parse', '--show-toplevel'],
               check=False).returncode != 0, \
        f'{scratch} is inside a git repository: set VENDETTA_TEST_TMP outside one'
    runtime_dir = Path(tempfile.mkdtemp(prefix='mxc-'))
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir))
    # Podman's restart unit is this user's: a stand-in systemctl keeps it off the owner's.
    stand_ins = scratch / 'bin'
    stand_ins.mkdir()
    (stand_ins / 'systemctl').write_text(
        f'#!/bin/sh\necho "$@" >> {scratch / "systemctl.log"}\n'
        'case "$*" in *is-enabled*) echo disabled; exit 1;; esac\nexit 0\n')
    (stand_ins / 'systemctl').chmod(0o755)
    env['PATH'] = f'{stand_ins}:{env["PATH"]}'
    checkouts = scratch / 'projects'
    # The runtime, through a wrapper whose image build fails while a flag file is there.
    fail_build = scratch / 'fail-build'
    # And whose container create waits while another is there, for a worker cut off mid-create.
    hold_create = scratch / 'hold-create'
    wrapper = stand_ins / 'runtime'
    wrapper.write_text(f'#!/bin/sh\nif [ "$1" = build ] && [ -e {fail_build} ]; then\n'
                       f'  echo "stand-in: the image build failed" >&2; exit 1\nfi\n'
                       f'if [ "$1" = create ]; then while [ -e {hold_create} ]; do sleep 0.2; done; fi\n'
                       f'exec {shutil.which(runtime)} "$@"\n')
    wrapper.chmod(0o755)
    config = scratch / 'config.toml'
    config.write_text(f'''[machines]
runtime = "{runtime}"
runtime_path = "{wrapper}"
image = "{prefix}machine"
registry = ""
prefix = "{prefix}"
memory = "1g"
checkouts = "{checkouts}"
''')
    names = ['retry', 'plain', 'fresh-start', 'origin', 'cut-off']
    tag = None
    base = 'docker.io/library/debian:trixie-slim'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    machines = scratch / 'state/vendetta/machines'
    try:
        with owned_worker.worker(BINARY, runtime_dir / 'no-tmux.sock', config, env,
                                 scratch / 'worker.log'):
            control = owned_worker.Control(env, name='app')

            def listed(name):
                return next((p for p in control.call('container_projects')['projects']
                             if p['name'] == name), None)

            # A failed step leaves nothing that refuses the Retry, which finishes it.
            fail_build.touch()
            request = {'from': {'new': 'retry'}}
            ended, seen = wait_job(control, control.call('container_project_create', request)['job'])
            assert ended['state'] == 'failed' and ended['step'] == 'image', ended
            assert 'image build failed' in ended['error'], ended
            assert listed('retry')['state'] == 'absent', listed('retry')
            # Never finished: its machine actions say so in the apps' words, and it can still go.
            for method, args in (('machine_start', {'name': 'retry'}),
                                 ('machine_recreate', {'name': 'retry', 'stop': True})):
                refused = control.call(method, args, error=True)
                assert refused == 'retry was never finished: finish creating it, or remove it', refused
            plan = control.call('container_project_remove_plan', {'name': 'retry'})
            assert plan['lines'][0].startswith('No container'), plan
            fail_build.unlink()
            # Finish creating: from its own record, as the apps' Retry asks it.
            job = control.call('container_project_finish', {'name': 'retry'})['job']
            ended, seen = wait_job(control, job, timeout=1500)
            assert ended['state'] == 'done', ended
            assert 'image' in seen, seen
            tag = json.loads((machines / 'image.json').read_text())['tag']
            assert run(['git', '-C', str(checkouts / 'retry'), 'log', '--format=%s']).stdout.strip() \
                == 'Start retry'
            plan = control.call('container_project_remove_plan', {'name': 'retry'})
            ended, _ = wait_job(control, control.call('container_project_remove',
                                                      {'plan': plan['plan']})['job'])
            assert ended['state'] == 'done', ended
            print('PASS a create failed at its image step is finished by Retry')

            # A folder that is not a git repository is refused until the person says.
            # Its own name keeps its capitals; its machine's is folded.
            plain = scratch / 'Plain'
            plain.mkdir()
            (plain / 'notes.txt').write_text('milk\n')
            refused = control.call('container_project_create',
                                   {'from': {'existing': str(plain)}}, error=True)
            assert refused.startswith('not_git'), refused
            assert not (plain / '.git').exists(), 'a refused request made a repository'
            assert control.call('container_projects')['projects'] == []
            missing = scratch / 'nowhere'
            refused = control.call('container_project_create', {'from': {'existing': str(missing)}},
                                   error=True)
            assert refused == f'{missing} does not exist', refused
            print('PASS a folder that is not a git repository is refused not_git; a missing one, plainly')

            # As people type it: under the home, from ~.
            home = Path.home()
            typed = f'~/{plain.relative_to(home)}' if plain.is_relative_to(home) else str(plain)
            job = control.call('container_project_create',
                               {'from': {'existing': typed}, 'make_git': True})['job']
            assert job['kind'] == 'project_create' and job['target'] == 'plain', job
            assert job['steps'] == ['config', 'image', 'clone', 'claude', 'create', 'restart', 'ready'], job
            ended, seen = wait_job(control, job, timeout=300)
            assert ended['state'] == 'done', ended
            assert 'create' in seen, seen
            commits = run(['git', '-C', str(plain), 'log', '--format=%s']).stdout.split('\n')
            assert commits[0] == 'Start', commits
            assert run(['git', '-C', str(plain), 'ls-files']).stdout.split() == ['notes.txt']
            assert (machines.stat().st_mode & 0o777) == 0o700, oct(machines.stat().st_mode)
            assert ((machines / 'plain').stat().st_mode & 0o777) == 0o700
            wait(lambda: (listed('plain') or {}).get('state') == 'running', 'plain running')
            entry = listed('plain')
            assert entry['origin'] == 'existing' and entry['repo'] == str(plain), entry
            # Recreating a running machine needs the person's say to stop it, asked in the app's words.
            jobs_before = len(control.call('jobs')['jobs'])
            refused = control.call('machine_recreate', {'name': 'plain'}, error=True)
            assert refused == 'machine_busy: plain is running. Recreating it stops it first, which ends its agents.', \
                refused
            assert len(control.call('jobs')['jobs']) == jobs_before, 'a refused recreate started a job'
            print('PASS recreating a running machine without stop is refused before any job, in the apps\' words')
            assert entry['image_current'] and entry['shares'] == [], entry
            stored = json.loads((machines / 'projects.json').read_text())
            assert stored['plain']['origin'] == 'existing', stored
            restart = (scratch / 'systemctl.log').read_text() if (scratch / 'systemctl.log').exists() else ''
            policy = run([runtime, 'inspect', '--format', '{{.HostConfig.RestartPolicy.Name}}',
                          f'{prefix}plain']).stdout.strip()
            assert policy in ('always', 'unless-stopped'), policy
            if runtime == 'podman':
                # The enable goes to a stand-in, so the owner's user manager is never
                # changed; the real unit it names must exist for it to work.
                assert '--user is-enabled podman-restart.service' in restart, restart
                assert '--user enable podman-restart.service' in restart, restart
                unit = run(['/usr/bin/systemctl', '--user', 'cat', 'podman-restart.service'],
                           check=False)
                assert unit.returncode == 0 and 'restart policy' in unit.stdout.lower(), unit
            else:
                assert restart == '', restart
            print('PASS make_git makes it a repository with one commit, then a running machine')

            # A folder the person brought stays unless they ask; asked, its unpushed work is named.
            asked = control.call('container_project_remove_plan', {'name': 'plain', 'delete_folder': True})
            assert asked['delete_folder'] and asked['folder_optional'], asked
            assert asked['warnings'] == [f"1 commit in {plain} isn't pushed anywhere and will be lost"], asked
            assert f'Your folder {plain}, as you asked' in asked['lines'], asked
            plan = control.call('container_project_remove_plan', {'name': 'plain'})
            assert plan['lines'][0].startswith(f'The container {prefix}plain'), plan
            assert f'Your folder {plain} stays' in plan['lines'] and not plan['warnings'], plan
            ended, seen = wait_job(control, control.call('container_project_remove',
                                                         {'plan': plan['plan']})['job'])
            assert ended['state'] == 'done' and seen[-1] == 'forget', (ended, seen)
            assert run([runtime, 'container', 'inspect', f'{prefix}plain'], check=False).returncode != 0
            for volume in ('claude', 'state', 'tools'):
                assert run([runtime, 'volume', 'inspect', f'{prefix}plain-{volume}'],
                           check=False).returncode != 0, f'purge left the {volume} volume'
            assert (plain / 'notes.txt').exists() and (plain / '.git').exists(), 'the checkout went'
            assert listed('plain') is None
            print('PASS removing a folder the person brought keeps it unless asked; asked, its unpushed work is named')

            # Names: only nothing left, a reserved name, or a taken one is refused.
            for typed, says in (('!!!', 'no letters or digits'),
                                ('Projects.JSON', '“Projects.JSON” becomes projects.json, which is one of')):
                refused = control.call('container_project_create', {'from': {'new': typed}}, error=True)
                assert says in refused, refused
            assert control.call('container_projects')['projects'] == []

            # New: an empty repository with one commit; the image is built once.
            (checkouts / 'taken').mkdir(parents=True)
            refused = control.call('container_project_create', {'from': {'new': 'Taken'}}, error=True)
            assert f'{checkouts / "taken"} already exists' in refused, refused
            job = control.call('container_project_create', {'from': {'new': ' Fresh Start! '}})['job']
            assert job['target'] == 'fresh-start', job
            started = time.monotonic()
            ended, seen = wait_job(control, job, timeout=300)
            assert ended['state'] == 'done', ended
            assert time.monotonic() - started < 120, 'the image was built again'
            assert json.loads((machines / 'image.json').read_text())['tag'] == tag
            fresh = checkouts / 'fresh-start'
            assert run(['git', '-C', str(fresh), 'log', '--format=%s']).stdout.strip() == 'Start fresh-start'
            # Once it has its machine the name is taken, typed either way: nothing runs.
            jobs_before = len(control.call('jobs')['jobs'])
            refused = control.call('container_project_create', {'from': {'new': 'fresh-start'}}, error=True)
            assert refused == 'fresh-start is already a container project', refused
            refused = control.call('container_project_create', {'from': {'new': 'Fresh Start'}}, error=True)
            assert refused == '“Fresh Start” becomes fresh-start, which is already a container project', refused
            assert len(control.call('jobs')['jobs']) == jobs_before, 'a refused create started a job'
            assert listed('fresh-start')['origin'] == 'new'
            # Another folder whose name folds the same is taken, and says by what.
            other = scratch / 'Fresh Start'
            other.mkdir()
            run(['git', 'init', '-q', str(other)])
            refused = control.call('container_project_create', {'from': {'existing': str(other)}},
                                   error=True)
            assert '“Fresh Start” becomes fresh-start, which is already a container project' in refused, \
                refused
            # One Vendetta made goes with its folder, its unpushed work said first.
            plan = control.call('container_project_remove_plan', {'name': 'fresh-start'})
            assert plan['delete_folder'] and not plan['folder_optional'], plan
            assert f'Its folder {fresh}, which Vendetta made' in plan['lines'], plan
            assert f"1 commit in {fresh} isn't pushed anywhere and will be lost" in plan['warnings'], plan
            ended, _ = wait_job(control, control.call('container_project_remove',
                                                      {'plan': plan['plan']})['job'])
            assert ended['state'] == 'done', ended
            assert not fresh.exists(), 'the folder Vendetta made stayed'
            print('PASS a typed name folds; nothing left, reserved, and taken are refused; the image is reused')

            # Clone: a local URL; one that would run a command is refused.
            for url in ('--upload-pack=touch /tmp/x', 'ext::sh -c touch% /tmp/x'):
                refused = control.call('container_project_create', {'from': {'clone': url}},
                                       error=True)
                assert 'Not a URL' in refused, refused
            upstream = scratch / 'origin.git'
            run(['git', 'init', '-q', '--bare', '-b', 'main', str(upstream)])
            work = scratch / 'work'
            run(['git', 'clone', '-q', str(upstream), str(work)])
            run(['git', '-C', str(work), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
                 '--allow-empty', '-m', 'upstream'])
            run(['git', '-C', str(work), 'push', '-q', 'origin', 'main'])
            job = control.call('container_project_create',
                               {'from': {'clone': f'file://{upstream}'}})['job']
            assert job['target'] == 'origin', job
            ended, _ = wait_job(control, job, timeout=300)
            assert ended['state'] == 'done', ended
            cloned = checkouts / 'origin'
            assert run(['git', '-C', str(cloned), 'log', '--format=%s']).stdout.strip() == 'upstream'
            assert listed('origin')['origin'] == 'clone'
            print('PASS a clone is made from its URL; command-running URLs are refused')

            # Removal with work only in the machine: the plan says so, and confirming it removes all.
            wait(lambda: (listed('origin') or {}).get('state') == 'running', 'origin running')
            clone = machines / 'origin/origin'
            inside = [runtime, 'exec', f'{prefix}origin', 'git', '-C', str(clone), '-c', 'user.name=a',
                      '-c', 'user.email=a@x']
            run([*inside, 'switch', '-q', '-c', 'agent/work'])
            run([*inside, 'commit', '-q', '--allow-empty', '-m', 'unfetched'])
            run([runtime, 'exec', f'{prefix}origin', 'sh', '-c', f'echo draft > {clone}/draft.txt'])
            plan = control.call('container_project_remove_plan', {'name': 'origin'})
            # Its clone's folder was pushed upstream; the machine's work was not.
            assert plan['warnings'] == ["In the machine, 1 change not committed and 1 branch not fetched "
                                        "(agent/work) aren't pushed anywhere and will be lost"], plan
            stale = plan['plan'].rsplit(':', 1)[0] + ':0000000000000000'
            # A plan that is not the current one is refused before any job starts.
            refused = control.call('container_project_remove', {'plan': stale}, error=True)
            assert 'plan changed' in refused, refused
            assert listed('origin') is not None and clone.exists(), 'a stale plan removed'
            ended, _ = wait_job(control, control.call('container_project_remove',
                                                      {'plan': plan['plan']})['job'])
            assert ended['state'] == 'done', ended
            assert not clone.exists() and listed('origin') is None
            for volume in ('claude', 'state', 'tools'):
                assert run([runtime, 'volume', 'inspect', f'{prefix}origin-{volume}'],
                           check=False).returncode != 0, f'purge left the {volume} volume'
            assert not cloned.exists(), 'the clone Vendetta made stayed'
            print('PASS removing a clone warns of the machine\'s work, then removes it all, and only as planned')

            listing = json.loads(run([str(BINARY), '--config', str(config), 'machine', 'project',
                                      'list'], env=env).stdout)
            assert listing == {'projects': [], 'boxes': []}, listing
            control.close()

        # A create cut off by the worker's restart, as a deploy does it (QA N1).
        hold_create.touch()
        with owned_worker.worker(BINARY, runtime_dir / 'no-tmux.sock', config, env,
                                 scratch / 'worker.log') as process:
            control = owned_worker.Control(env, name='app')
            job = control.call('container_project_create', {'from': {'new': 'cut-off'}})['job']
            wait(lambda: next(j for j in control.call('jobs')['jobs'] if j['id'] == job['id'])
                 .get('step') == 'create', 'the create to reach its container', timeout=300)
            control.close()
            # Its service ends with every process in it.
            for pid in [process.pid, *processes_naming('cut-off')]:
                with contextlib.suppress(ProcessLookupError):
                    os.kill(pid, signal.SIGKILL)
            process.wait()
        hold_create.unlink()
        with owned_worker.worker(BINARY, runtime_dir / 'no-tmux.sock', config, env,
                                 scratch / 'worker.log'):
            control = owned_worker.Control(env, name='app')

            def listed(name):
                return next((p for p in control.call('container_projects')['projects']
                             if p['name'] == name), None)
            # The new worker finishes it: one job, then a running machine.
            def resumed_job():
                return next((j for j in control.call('jobs')['jobs']
                             if j['kind'] == 'project_create' and j['target'] == 'cut-off'), None)
            wait(resumed_job, 'the cut-off create was not resumed', timeout=60)
            resumed = resumed_job()
            ended, _ = wait_job(control, resumed, timeout=300)
            assert ended['state'] == 'done', ended
            wait(lambda: (listed('cut-off') or {}).get('state') == 'running', 'cut-off running')
            stored = json.loads((machines / 'projects.json').read_text())
            assert 'creating' not in stored['cut-off'], stored
            print('PASS a create cut off by the worker\'s restart is finished by the next worker')
            plan = control.call('container_project_remove_plan', {'name': 'cut-off'})
            ended, _ = wait_job(control, control.call('container_project_remove',
                                                      {'plan': plan['plan']})['job'])
            assert ended['state'] == 'done', ended
            control.close()
    finally:
        for name in names:
            container = prefix + name
            run([runtime, 'rm', '--force', container], check=False)
            for volume in (f'{container}-claude', f'{container}-state', f'{container}-tools'):
                run([runtime, 'volume', 'rm', volume], check=False)
        if tag:
            run([runtime, 'image', 'rm', tag], check=False)
        if not had_base:
            run([runtime, 'image', 'rm', base], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = run([runtime, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        assert not any(name.startswith(prefix) for name in left), f'left behind: {left}'
    print('container_projects: ok')


if __name__ == '__main__':
    main()
