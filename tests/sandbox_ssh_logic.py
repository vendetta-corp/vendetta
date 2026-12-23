#!/usr/bin/env python3
"""A sandbox on a remote over SSH, on the fake provisioner: SSH, bundles, and the link
without an image runtime.

The remote is this host's own user behind an owned sshd on 127.0.0.1 (tests/sandboxes_ssh.py's
`Remote`), its shell given the test's fake provisioner folder, which this host's sandboxes would
share: the image is already there, so none is copied. The `ssh` provisioner drives
`vendetta-provision-fake` there (`runtime = "fake"`). Checks the sandbox made there with nothing of
this host mounted, the clone made inside from a bundle, instructions copied in and again when they
change, each folder copied into a mount of its own in a parent nothing inside may write to, and
only where what the container holds differs (never at a relink, always in a new container), the
link over SSH, an agent through the Claude proxy, an ssh -t attach pane, git through the git
proxy, a launch by record on that host, a project file trusted by its clone's root, branches in
and out as bundles, the shell over ssh -t, stop and start, remove --purge, the SSH
masters ended, and ~/.ssh untouched. tests/sandboxes_ssh.py keeps the image copy and the update
onto a new image on real Podman.

Usage: tests/sandbox_ssh_logic.py [--keep]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, reaper  # noqa: E402
import git_proxy  # noqa: E402
import owned_worker  # noqa: E402
from sandboxes import GIT_TOKEN, RELAY, Owner, git_fixture, proxy_fixture, run, sandbox_agents, wait  # noqa: E402
from fixtures.boxes import FAKE, Boxes, remove_scratch  # noqa: E402
from sandboxes_ssh import Remote, ssh_tree  # noqa: E402

BINARY = build.BIN / 'vendetta'
# What is copied in or served under /run: in a pod, each a mount.
MOUNTS = [f'/run/vendetta-{name}' for name in ('claude', 'tools', 'git', 'providers', 'link')]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = 'fake'
    assert BINARY.is_file() and FAKE.is_file(), f'Build the test binaries first: {BINARY}, {FAKE}'
    for program in ('bwrap', 'claude', 'sshd'):
        assert shutil.which(program) or Path('/usr/bin', program).exists(), f'{program} is not installed'
    assert BINARY.with_name('vendetta-provision-ssh').is_file(), 'Build the test binaries first'
    before = ssh_tree()
    prefix = f'vendetta-test-{os.getpid()}-'
    name = 'demo'
    container = prefix + name
    # Unix socket paths are short: the remote and the runtime folder stay in /tmp.
    short = Path(tempfile.mkdtemp(prefix='vt-b-', dir='/tmp'))
    scratch = Path(tempfile.mkdtemp(prefix='vt-ms-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    runtime_dir = short / 'run'
    runtime_dir.mkdir(mode=0o700)
    env = dict(os.environ)
    # The image's Claude, omp, and Codex checks are tests/sandboxes.py's, sandbox_omp.py's, and sandbox_codex_agy.py's.
    env['VENDETTA_TEST_SKIP_IMAGE_CHECKS'] = '1'
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    # The owner's own git reaches the stand-in git host's repositories by their https URLs,
    # as a clone for a new container place does before the git proxy takes over inside.
    (scratch / 'global.gitconfig').write_text(
        f'[url "file://{scratch}/forge/"]\n\tinsteadOf = https://{git_proxy.HOST}/\n'
        '[protocol "file"]\n\tallow = always\n')
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), GIT_CONFIG_GLOBAL=str(scratch / 'global.gitconfig'))
    tmux_socket = runtime_dir / 'tmux.sock'
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    repo = scratch / name
    config = scratch / 'config.toml'
    remote = None
    model = None
    # One folder of fake sandboxes for this host and the remote, the same machine:
    # the image built here is already the remote's.
    boxes = Boxes('fake', scratch, env)
    inside = boxes.enter(container)

    def write_config(instructions):
        config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + git_table + f'''
[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"
instructions = "{instructions}"
checkouts = "{scratch / 'checkouts'}"

[hosts.lab]
ssh = "remote"
ssh_config = "{remote.config}"
runtime = "fake"
runtime_path = "{FAKE}"
tags = ["gpu"]

[worker]
tags = ["desk"]

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')

    cli = [str(BINARY), '--config', str(config), 'sandbox']
    try:
        remote = Remote(short / 'remote', {'VENDETTA_PROVISION_FAKE_ROOT': str(boxes.root),
                                              'VENDETTA_PROVISION_FAKE_MOUNTS': ':'.join(MOUNTS)})
        model, proxy_table = proxy_fixture(scratch)
        forge, git_table = git_fixture(scratch)
        write_config('First instructions.')
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build', '--local'], env=env, timeout=900)
        run([*cli, 'project', 'add', '--existing', str(repo), '--host', 'lab'], env=env, timeout=900)
        projects = json.loads((scratch / 'state/vendetta/sandboxes/projects.json').read_text())
        assert projects[name].get('host') == 'lab', projects
        spec = json.loads((boxes.root / 'containers' / container / 'made.json').read_text())['spec']
        assert not spec['binds'] and spec['volumes'], spec
        clone = scratch / 'state/vendetta/sandboxes' / name / name
        assert not clone.exists(), 'the clone was made on this host'
        print('PASS project add --host makes the sandbox on the remote over SSH, nothing of this host mounted')

        boxed = env
        log = run([*inside, 'git', '-C', str(clone), 'log', '--format=%s'], env=boxed).stdout
        assert log.strip() == 'init', log
        instructions = run([*inside, 'cat', '/etc/claude-code/CLAUDE.md'], env=boxed).stdout
        assert 'First instructions.' in instructions, instructions
        print('PASS the clone is made inside from the owner\'s repo, and the instructions copied in')

        run(['tmux', '-S', str(tmux_socket), '-f', '/dev/null', 'new-session', '-d', '-s', 'home', 'sleep 3600'],
            env=env)
        run(['tmux', '-S', str(tmux_socket), 'new-session', '-d', '-s', name, '-x', '160', '-y', '45',
             '-c', str(repo)], env=env)
        # The worker looks for sandboxes behind the image every few seconds here.
        worker_env = dict(env, VENDETTA_TEST_SANDBOX_UPDATE_MS='1000', VENDETTA_TEST_SANDBOX_UPDATE_AGAIN_MS='2000',
                          VENDETTA_TEST_SANDBOX_BUSY_MS='500')
        with owned_worker.worker(BINARY, tmux_socket, config, worker_env, scratch / 'worker.log'):
            control = Owner(relay_socket)

            def listed():
                return next((m for m in control.call('list_sandboxes')['sandboxes'] if m['name'] == name), {})
            wait(lambda: listed().get('state') == 'running', lambda: f'the remote\'s sandbox to link: {listed()}',
                 timeout=60)
            assert listed()['image_current'], listed()
            run([*cli, 'project', 'set', name, '--tags', 'fast,gpu'], env=env)
            wait(lambda: listed().get('tags') == ['gpu', 'fast'], lambda: f'the remote\'s and project\'s tags: {listed()}')
            # The remote's runtime described its sandboxes: what it runs, asked over SSH.
            assert listed()['os'] == 'linux', listed()
            assert control.call('list_sandboxes')['host'] == {'os': 'linux', 'tags': ['desk']}
            print('PASS the worker links the remote\'s sandbox through ssh; its image reads current, '
                  'its os the remote\'s, its tags the remote\'s and its project\'s, and the host its own')

            # An agent in it, its Claude through the Claude proxy over the link.
            control.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
            agent = wait(lambda: next((a for a in sandbox_agents(control) if a['state'] == 'idle'), None),
                         'the remote\'s agent to idle', timeout=180)
            cursor = control.call('read_agent_messages', {'id': agent['id']})['cursor']
            control.call('send_message', {'id': agent['id'], 'text': 'hello remote'})

            def replied():
                read = control.call('read_agent_messages', {'id': agent['id'], 'cursor': cursor})
                return any('SYNTHETIC REPLY' in m.get('text', '') for m in read['messages'])
            wait(replied, 'the remote\'s agent\'s reply', timeout=120)
            served = (scratch / 'model.log').read_text()
            assert 'auth-prefix Bearer sk-ant-' in served, served[-2000:]
            print('PASS an agent on the remote answers through the Claude proxy, carried by the link')

            # The chooser's Enter: the host's attach pane is ssh -t into the remote's tmux.
            focus = control.call('focus_sandbox_agent', {'process_key': agent['process_key']}, timeout=60)
            pane_pid = run(['tmux', '-S', str(tmux_socket), 'display-message', '-p', '-t', focus['host_pane'],
                            '#{pane_pid}'], env=env).stdout.strip()
            argv = Path(f'/proc/{pane_pid}/cmdline').read_bytes().decode().split('\0')
            # The wrapper that outlives a stop, around the runtime's ssh -t attach.
            assert argv[1:4] == ['sandbox', 'attach-pane', name] and argv[4] == '--', argv
            argv = argv[5:]
            assert argv[0] == 'ssh' and '-t' in argv and container in argv and 'attach-session' in argv, argv
            wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'list-clients'], env=boxed,
                             check=False).stdout.strip(), 'the attach pane\'s client in the remote\'s tmux', timeout=20)
            print('PASS focusing the agent opens an ssh -t attach pane on the remote\'s tmux, no extra steps')

            # Git through the git proxy, over the link: a project whose origin it serves.
            bare = git_proxy.forge['root'] / 'owner/gitdemo.git'
            quiet = {**env, 'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'}
            run(['git', 'init', '-q', '--bare', '-b', 'main', str(bare)], env=quiet)
            second = scratch / 'gitdemo'
            run(['git', 'clone', '-q', str(repo), str(second)], env=quiet)
            run(['git', '-C', str(second), 'push', '-q', str(bare), 'HEAD:refs/heads/main'], env=quiet)
            origin = f'https://{git_proxy.HOST}/owner/gitdemo.git'
            # Written with user info, which stays in the repository here.
            written = origin.replace('https://', 'https://owner:SYNTHETIC-remote-password@')
            run(['git', '-C', str(second), 'remote', 'set-url', 'origin', written], env=quiet)
            run([*cli, 'project', 'add', '--existing', str(second), '--host', 'lab'], env=env, timeout=600)
            git_container = prefix + 'gitdemo'
            git_clone = scratch / 'state/vendetta/sandboxes/gitdemo/gitdemo'
            git_inside = boxes.enter(git_container)
            assert run([*git_inside, 'git', '-C', str(git_clone), 'config', 'remote.origin.url'],
                       env=boxed).stdout.strip() == origin
            wait(lambda: run([*git_inside, 'ls', '/run/vendetta-link/git'], env=boxed, check=False).stdout.split()
                 == ['git.sock'], 'the link to serve git.sock in the remote\'s sandbox', timeout=30)
            as_agent = ['git', '-C', str(git_clone), '-c', 'user.name=a', '-c', 'user.email=a@x']
            run([*git_inside, *as_agent, 'commit', '-q', '--allow-empty', '-m', 'from the remote'], env=boxed)
            pushed = run([*git_inside, *as_agent, 'push', '-q', 'origin', 'HEAD:refs/heads/from-remote'], env=boxed,
                         check=False)
            assert pushed.returncode == 0, (pushed.stdout, pushed.stderr, git_proxy.seen[-3:])
            assert run(['git', '-C', str(bare), 'log', '-1', '--format=%s', 'from-remote'],
                       env=quiet).stdout.strip() == 'from the remote'
            assert GIT_TOKEN not in run([*git_inside, 'env'], env=boxed).stdout + pushed.stderr
            # Its record is made once its link reports the clone, its checkout there: the sandbox's own
            # project, by its id, its origin kept.
            git_id = wait(lambda: next((p['id'] for p in control.call('list_projects')['projects']
                                        if p['name'] == 'gitdemo'), None), 'the sandbox project\'s record',
                          timeout=60)
            assert git_id.startswith('local:gitdemo:'), git_id

            def record_of(id):
                return next((p for p in control.call('list_projects')['projects'] if p['id'] == id), None)
            wait(lambda: (lambda r: r and any(c['place'] == 'gitdemo' for c in r['checkouts']))(record_of(git_id)),
                 lambda: f'gitdemo\'s record, its checkout on its sandbox: {control.call("list_projects")}',
                 timeout=60)
            run([*cli, 'remove', 'gitdemo', '--purge', '--force'], env=env, timeout=300)
            # No longer a sandbox project either, as `sandbox project remove` leaves it.
            listed_projects = scratch / 'state/vendetta/sandboxes/projects.json'
            kept = json.loads(listed_projects.read_text())
            kept.pop('gitdemo')
            listed_projects.write_text(json.dumps(kept))
            print('PASS git in the remote\'s sandbox pushes through the git proxy over the link; its token never there')

            # Its record outlives its sandbox: a launch by it makes the project's own container again, on
            # the remote it names, cloned from its origin, and starts there.
            gitdemo = wait(lambda: (lambda r: r if r and not any(c['place'] == 'gitdemo' for c in r['checkouts'])
                                    else None)(record_of(git_id)),
                           lambda: f'the removed sandbox\'s record, its checkout gone: {record_of(git_id)}: '
                                   f'{control.call("list_projects")["projects"]}',
                           timeout=30)
            choice = next(p for p in gitdemo['places'] if p['place'] == 'gitdemo')
            assert choice['clonable'] and choice.get('hosts') == ['lab'], gitdemo['places']
            launch = {'provider': 'claude', 'project_id': git_id, 'place': 'gitdemo'}
            refused = control.call('create_agent', {**launch, 'host': 'nowhere'}, error=True)
            assert refused.startswith('place_unknown'), refused
            checked = control.call('create_agent', {**launch, 'host': 'lab', 'check_only': True})
            assert checked['clone'] == {'url': f'https://{git_proxy.HOST}/owner/gitdemo', 'host': 'lab'}, checked
            try:
                job = control.call('create_agent', {**launch, 'host': 'lab'}, timeout=60)['job']['id']

                def finished():
                    found = next((j for j in control.call('jobs')['jobs'] if j['id'] == job), None)
                    return found if found and found['state'] != 'running' else None
                done = wait(finished, 'the sandbox project job', timeout=900)
                assert done['state'] == 'done', done
                projects = json.loads((scratch / 'state/vendetta/sandboxes/projects.json').read_text())
                assert projects['gitdemo'].get('host') == 'lab', projects
                spec = json.loads((boxes.root / 'containers' / git_container / 'made.json').read_text())['spec']
                assert not spec['binds'], 'the new container place mounts this host\'s folders'
                made = run([*git_inside, 'git', '-C', str(git_clone), 'config', 'remote.origin.url'],
                           env=boxed).stdout.strip()
                assert made.removesuffix('.git') == f'https://{git_proxy.HOST}/owner/gitdemo', made
                wait(lambda: (lambda r: r and any(c['place'] == 'gitdemo' for c in r['checkouts']))(record_of(git_id)),
                     lambda: f'the new sandbox to report its checkout: {record_of(git_id)}', timeout=120)
                receipt = control.call('create_agent', {'provider': 'claude', 'project_id': git_id}, timeout=240)
                assert receipt['sandbox']['name'] == 'gitdemo', receipt
            except BaseException:
                run([*cli, 'remove', 'gitdemo', '--purge', '--force'], env=env, timeout=300, check=False)
                raise
            # It stays, the remote's other sandbox while the update below makes this one again.
            forge.shutdown()
            print('PASS a launch by record on its own container place, with host, makes the container on that host '
                  'from its origin as a job and starts there; a remote not configured is refused')

            write_config('Second instructions.')
            wait(lambda: 'Second instructions.' in run([*inside, 'cat', '/etc/claude-code/CLAUDE.md'],
                                                     env=boxed, check=False).stdout,
                 'changed instructions to reach the remote', timeout=30)
            print('PASS changed instructions are copied to the running remote\'s sandbox')

            # A skill picked for the project reaches the remote as files: the copy follows the
            # skill's link into the shared store and copies what it points at.
            notes = scratch / 'notes-repo'
            (notes / 'skills/remote-notes').mkdir(parents=True)
            (notes / 'skills/remote-notes/SKILL.md').write_text(
                '---\nname: remote-notes\ndescription: Notes for remotes\n---\nbody\n')
            for words in (['init', '-q', '-b', 'main'], ['add', '.'],
                          ['-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q', '-m', 'one']):
                run(['git', '-C', str(notes), *words])
            source = f'{notes}//skills'

            decider = owned_worker.Control(worker_env)

            def installed():
                # The tools plugin starts with the worker, a moment after its socket.
                try:
                    reviewed = decider.call('skill_review', {'source': source}, timeout=120)
                    decider.call('skill_install', {'source': source, 'commit': reviewed['commit'],
                                                   'names': ['remote-notes']}, timeout=120)
                    return True
                except AssertionError as error:
                    last.append(str(error))
                    return False
            last = []
            wait(installed, lambda: f'the skill never installed: {last[-1:]}', timeout=60, every=2)

            def picked():
                try:
                    decider.call('sharing_set', {'to': f'project:{name}', 'what': 'skill:remote-notes', 'on': True})
                    return True
                except AssertionError:
                    return False
            wait(picked, 'the installed skill never became shareable', timeout=30)
            skill = '/run/vendetta-tools/shared/skills/remote-notes/SKILL.md'
            wait(lambda: 'Notes for remotes' in run([*inside, 'cat', skill], env=boxed, check=False).stdout,
                 'the picked skill to reach the remote\'s sandbox', timeout=60)
            print('PASS a skill picked for a remote project reaches the remote as files, its link followed')
            assert run([*inside, 'sh', '-c', 'touch /run/x'], env=boxed, check=False).returncode != 0, '/run is writable'

            # A relink copies nothing: its reporter says what is there. A change copies its folder alone.
            def reporters():
                return run([*inside, 'pgrep', '-f', 'vendetta sandbox-report'], env=boxed, check=False).stdout.split()

            def file_id():
                return run([*inside, 'stat', '-c', '%i %Z', skill], env=boxed, check=False).stdout.strip()
            first, old = file_id(), reporters()
            run([*inside, 'kill', *old], env=boxed)
            wait(lambda: reporters() and not set(reporters()) & set(old) and listed().get('state') == 'running',
                 lambda: f'a new link: {listed()}', timeout=60)
            write_config('Third instructions.')
            wait(lambda: 'Third instructions.' in run([*inside, 'cat', '/etc/claude-code/CLAUDE.md'],
                                                    env=boxed, check=False).stdout,
                 'instructions changed after the relink to reach the remote', timeout=30)
            assert first and file_id() == first, (first, file_id())
            # A container started anew under the worker has lost them, and gets them again.
            for method in ('stop', 'start'):
                answer = json.loads(run([str(FAKE), 'call', json.dumps({
                    'method': method, 'params': {'name': container}, 'program': None, 'deadline_ms': 30000})],
                    env={**env, **remote.env}).stdout)
                assert 'ok' in answer, answer
            wait(lambda: file_id() not in ('', first), 'the skill in the container started anew', timeout=60)
            wait(lambda: listed().get('state') == 'running', lambda: f'its link: {listed()}', timeout=60)
            print('PASS the copied folders are mounts written from inside, copied again only where they differ')

            # Its vendetta.toml, read from the repository here, is trusted by its clone's root,
            # a path on the remote that is no folder here.
            (repo / 'vendetta.toml').write_text('[defaults]\nidle_stop = true\n')
            run(['git', '-C', str(repo), 'add', 'vendetta.toml'])
            run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q', '-m', 'file'])
            root = str(scratch / 'state/vendetta/sandboxes' / name / name)
            assert not Path(root).is_dir(), root

            def file_listed():
                return next((f for f in control.call('project_files')['files'] if f['folder'] == root), None)
            found = wait(file_listed, lambda: f'the remote project\'s file: {control.call("project_files")}', timeout=60)
            assert found['state'] == 'untrusted', found
            control.call('trust_project', {'folder': root, 'trusted': True, 'hash': found['hash']})
            wait(lambda: (file_listed() or {}).get('state') == 'trusted', lambda: f'trusted: {file_listed()}', timeout=30)
            control.call('trust_project', {'folder': root, 'trusted': False})
            print('PASS a remote project\'s vendetta.toml is trusted by its clone\'s root, no folder here')

            # A branch of the owner's goes in; one made inside comes out.
            run(['git', '-C', str(repo), 'checkout', '-q', '-b', 'feature'])
            run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
                 '--allow-empty', '-m', 'feature'])
            run([*cli, 'update', name, 'feature'], env=env)
            sent = run([*inside, 'git', '-C', str(clone), 'rev-parse', 'refs/remotes/owner/feature'],
                       env=boxed).stdout.strip()
            assert sent == run(['git', '-C', str(repo), 'rev-parse', 'feature']).stdout.strip()
            run([*inside, 'sh', '-c',
                 f'cd {clone} && git checkout -q -b work && git -c user.name=a -c user.email=a@x '
                 'commit -q --allow-empty -m work'], env=boxed)
            status = json.loads(run([*cli, 'status', name, '--json'], env=env).stdout)['sandboxes'][0]
            assert status['unfetched'] == ['work'], status
            run([*cli, 'fetch', name], env=env)
            fetched = run(['git', '-C', str(repo), 'log', '-1', '--format=%s', 'refs/remotes/sandbox/work']).stdout
            assert fetched.strip() == 'work', fetched
            status = json.loads(run([*cli, 'status', name, '--json'], env=env).stdout)['sandboxes'][0]
            assert status['unfetched'] == [], status
            print('PASS update and fetch move branches in and out as bundles over SSH')

            # The sandbox's shell, on a terminal over ssh -t, in an owned tmux server.
            run(['tmux', '-S', str(tmux_socket), 'new-session', '-d', '-s', 'shell', '-x', '120', '-y', '30',
                 ' '.join([*cli, 'shell', name])], env=env)
            pane = lambda: run(['tmux', '-S', str(tmux_socket), 'capture-pane', '-p', '-t', 'shell'], env=env,
                               check=False).stdout
            wait(lambda: '$' in pane(), lambda: f'the sandbox\'s prompt\n{pane()}', timeout=30)
            run(['tmux', '-S', str(tmux_socket), 'send-keys', '-t', 'shell', 'echo "on-$(hostname)"', 'Enter'],
                env=env)
            wait(lambda: f'on-{container}' in pane(), lambda: f'the shell to run inside\n{pane()}', timeout=20)
            run(['tmux', '-S', str(tmux_socket), 'kill-session', '-t', 'shell'], env=env, check=False)
            print('PASS vendetta sandbox shell reaches the remote\'s sandbox on a terminal')

            run([*cli, 'remove', 'gitdemo', '--purge', '--force'], env=env, timeout=300)
            run([*cli, 'stop', name], env=env)
            wait(lambda: listed().get('state') == 'stopped', 'the sandbox to read stopped', timeout=60)
            run([*cli, 'start', name], env=env, timeout=300)
            wait(lambda: listed().get('state') == 'running', 'the sandbox to link again', timeout=60)
            print('PASS stop and start over SSH, and the link comes back')

            run([*inside, 'sh', '-c',
                 f'cd {clone} && git checkout -q -b more && git -c user.name=a -c user.email=a@x '
                 'commit -q --allow-empty -m more'], env=boxed)
            refused = run([*cli, 'remove', name, '--purge'], env=env, check=False)
            assert refused.returncode != 0 and 'more' in refused.stderr, refused.stderr
            run([*cli, 'remove', name, '--purge', '--force'], env=env, timeout=300)
            assert container not in boxes.containers(), boxes.containers()
            assert not [volume for volume in boxes.volumes() if volume.startswith(prefix)], boxes.volumes()
            print('PASS remove --purge keeps unfetched work unless forced, then empties the remote')
        # Its workers are gone; the masters they reached the remote through stay, as ssh keeps
        # them, unless ended: their titles carry no test's token for the runner to find.
        ended, stopped = reaper.end_ssh_masters(short)
        assert ended, 'no SSH master reached the remote'
        assert not stopped, f'SSH masters ssh -O exit did not end: {stopped}'
        print('PASS the SSH masters the workers kept end with the test')
        assert ssh_tree() == before, 'the test changed ~/.ssh'
        print('PASS nothing was written to ~/.ssh')
    finally:
        reaper.end_ssh_masters(short)
        for left in boxes.containers():
            run([str(FAKE), 'call', json.dumps({'method': 'remove', 'params': {'name': left, 'force': True},
                                                'program': None, 'deadline_ms': 30000})], env=env, check=False)
        if remote is not None:
            remote.stop()
        if model is not None:
            model.kill()
        run(['tmux', '-S', str(tmux_socket), 'kill-server'], check=False)
        for folder in (short, scratch):
            if options.keep:
                print(f'Kept {folder}')
            else:
                remove_scratch(folder)



if __name__ == '__main__':
    main()
