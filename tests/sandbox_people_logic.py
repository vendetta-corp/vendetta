#!/usr/bin/env python3
"""People's sandboxes' logic, on the fake provisioner: no Podman.

Two people, added by the real `vendetta people add` under the test's account
(tests/people.py), whose sandboxes run in `vendetta-provision-fake`
(`VENDETTA_TEST_PEOPLE_RUNTIME`): each gets a Master in their Chats sandbox project
and a sandbox of the same name as the other's. Checked: the Master and a chat, one
Master, never shared; each one's apps plugin; Master off and on; their names and
labels never meet; how many sandboxes; neither's worker acts on the other's
container; her project file is hers to trust; the admin's instructions; Claude
through her own target, counted against it; Claude and Git per project; a removal's
plan counting the work that would be lost, in none of her words; and removal taking
only that person's. tests/sandboxes.py --people keeps what only rootless Podman
shows: people's image, the limits, what a sandbox can reach, and removal keeping
one's state.

Usage: tests/sandbox_people_logic.py [--keep]
"""
import argparse
import contextlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build  # noqa: E402
from fixtures.boxes import FAKE, Boxes  # noqa: E402
import owned_worker  # noqa: E402
import people as people_fixture  # noqa: E402
from sandboxes import RELAY, ROOT, Owner, proxy_fixture, run, wait  # noqa: E402

BINARY = build.BIN / 'vendetta'


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    assert BINARY.is_file() and FAKE.is_file(), f'Build the test binaries first: {BINARY}, {FAKE}'
    pid = os.getpid()
    ana, bo = f'test-a{pid % 100000}', f'test-b{pid % 100000}'
    scratch = Path(tempfile.mkdtemp(prefix='vendetta-people-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    runtime_dir = people_fixture.short_runtime('mxpm-')
    # A silent link closes after 30 s; a live one reads every 5 s, so 12 s is safe here.
    env['VENDETTA_TEST_LINK_SILENCE_MS'] = '12000'
    # The image's Claude, omp, and Codex checks are tests/sandboxes.py's, sandbox_omp.py's, and sandbox_codex_agy.py's.
    env['VENDETTA_TEST_SKIP_IMAGE_CHECKS'] = '1'
    # A file written inside a sandbox wakes no host watch: it is read every 30 s, here 2 s.
    env['VENDETTA_TEST_PROJECT_READ_MS'] = '2000'
    # The admin reads sandboxes' and people's own names, which win over its shared ones, every 15 s.
    # The admin's worker reads its people every 5 s: a person just added links to it after that.
    env['VENDETTA_TEST_PEER_RELOAD_MS'] = '250'
    # The official apps as install.sh puts them, and one app of the admin's own, in the
    # test's marketplace: the data folder stays the user's, where rootless Podman keeps
    # every person's containers.
    shutil.copytree(ROOT / 'marketplace', scratch / 'marketplace/vendetta')
    shutil.copytree(ROOT / 'marketplace/gym-log', scratch / 'marketplace/local/admins-own')
    admins = scratch / 'marketplace/local/admins-own/app.json'
    admins.write_text(admins.read_text().replace('"gym-log"', '"admins-own"'))
    env['VENDETTA_TEST_MARKETPLACE'] = str(scratch / 'marketplace')
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir), GIT_CONFIG_GLOBAL=str(scratch / 'global.gitconfig'))
    (scratch / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (scratch / 'state').chmod(0o700)
    # People's sandboxes run in the fake provisioner, which their workers reach
    # through the admin's environment, as they would its Podman.
    boxes = Boxes('fake', scratch, env)
    env['VENDETTA_TEST_PEOPLE_RUNTIME'] = 'fake'
    tmux_socket = runtime_dir / 'tmux.sock'
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    model, proxy_table = proxy_fixture(scratch)
    config = scratch / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + proxy_table + f'''
[sandboxes]
runtime = "fake"
image = "vendetta-test-{pid}-sandbox"
registry = ""
prefix = "vendetta-test-{pid}-"
memory = "1g"
instructions = "Pull before you start."

[people]
memory = "1g"
cpus = 1.5
pids = 512
sandboxes = 1

[plugins.app]
listen = "127.0.0.1:{people_fixture.free_port()}"
public_url = "wss://test.ts.net:8743/v1"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''')
    stack = contextlib.ExitStack()
    try:
        stack.enter_context(owned_worker.worker(
            BINARY, tmux_socket, config, env, scratch / 'worker.log'))
        owner = Owner(relay_socket)
        people = people_fixture.People(scratch, BINARY, env, config)
        stack.callback(people.stop)
        envs = {}
        # Ana's own relay plugin: the test acts as her owner, as her app does.
        ana_relay = runtime_dir / 'relay-ana.sock'
        ana_extra = (f'\n[plugins.relay]\ncommand = ["{sys.executable}", "{scratch / "relay.py"}"]\n'
                     f'listen = "{ana_relay}"\n')
        for person, shown in ((ana, 'Ana'), (bo, 'Bo')):
            envs[person] = people.add(person, shown, extra=ana_extra if person == ana else '')
        # The first add built people's image, apart from the admin's own.
        assert json.loads((scratch / 'state/vendetta/people/image.json').read_text())['tag']
        assert not (scratch / 'state/vendetta/sandboxes/image.json').exists(), 'the admin\'s image was built'
        print('PASS two people added, each with their Master, on people\'s own image')

        def person(name, *args, check=True, timeout=600):
            result = run([str(BINARY), 'person', name, *args], env=env, check=False, timeout=timeout)
            assert not check or result.returncode == 0, f'{args}: {result.stdout}\n{result.stderr}'
            return result

        # Each one's Master: the agent in their Chats sandbox's Master folder, listed in Chats.
        master_folder = lambda name: people.root(name) / 'state/vendetta/sandboxes/chats/chats/master'
        for name in (ana, bo):
            control = owned_worker.Control(envs[name])
            master = wait(lambda: next((a for a in control.call('list_agents')['agents']
                                        if a.get('sandbox') and a.get('master')), None),
                          f'{name}\'s Master', timeout=180)
            assert master['title'] == 'Master' and master['project'] == 'Chats', master
            control.close()
        # An agent with no project is a chat in her Chats, beside the Master.
        person(ana, 'agent', 'create', '--provider', 'claude', '--name', 'Plan trip')
        control = owned_worker.Control(envs[ana])
        chat = wait(lambda: next((a for a in control.call('list_agents')['agents']
                                  if a.get('sandbox') and a['project'] == 'Chats'
                                  and not a.get('master')), None), 'her chat', timeout=180)
        assert chat['title'] != 'Master', chat
        control.close()
        # One Master, and her Chats goes to nobody else.
        refused = person(ana, 'agent', 'create', '--project', 'chats', '--cwd', str(master_folder(ana)),
                         '--provider', 'claude', check=False)
        assert refused.returncode != 0 and 'already runs in Chats' in refused.stderr, refused.stderr
        refused = person(ana, 'share', 'chats', '--with', bo, check=False)
        assert refused.returncode != 0 and 'is your Chats' in refused.stdout + refused.stderr, refused
        print('PASS the Master and a chat in her Chats, one Master, never shared')

        # Each one's own apps plugin: the official apps, and own apps of their own, never the admin's.
        shipped = len(json.loads((ROOT / 'marketplace/index.json').read_text())['apps'])
        for name in (ana, bo):
            control = owned_worker.Control(envs[name])
            def listed():
                # Until the plugin runs, the call fails: wait for it.
                frame = control.receive(control.send('plugin_call', {
                    'plugin': 'apps', 'action': 'source_list', 'args': {}}), timeout=30)
                return {s['name']: s for s in frame.get('result', {}).get('sources', [])}
            sources = wait(listed, f'{name}\'s apps plugin', timeout=120)
            assert sources['vendetta']['apps'] == shipped and sources['vendetta']['error'] is None, sources
            assert sources['local']['apps'] == 0, sources
            control.close()
        print('PASS each person runs their own apps plugin: the official apps, none of the admin\'s own')

        # Her Master off: her Chats stopped, her config without one.
        config = people.root(ana) / 'config/vendetta/config.toml'
        status = boxes.state
        people.people('update', '--master', 'off', '--', ana)
        assert status(f'vendetta.{ana}.chats') == 'exited', status(f'vendetta.{ana}.chats')
        text = config.read_text()
        assert '[master]\n' in text and '[master.start]' not in text, text
        assert status(f'vendetta.{bo}.chats') == 'running', 'his Master stopped too'
        # Her Chats stays hers; nothing starts in the Master's folder.
        control = owned_worker.Control(envs[ana])
        listed = [p['name'] for p in control.call('sandbox_projects')['projects']]
        assert 'chats' in listed, listed
        control.close()
        refused = person(ana, 'agent', 'create', '--project', 'chats', '--cwd', str(master_folder(ana)),
                         '--provider', 'claude', check=False)
        assert refused.returncode != 0 and 'Your Master is off' in refused.stderr, refused.stderr
        # On again: a Master of hers runs, as after add.
        people.people('update', '--master', 'on', '--', ana)
        assert '[master.start]' in config.read_text(), config.read_text()
        control = owned_worker.Control(envs[ana])
        wait(lambda: any(a.get('sandbox') and a.get('master') and a['title'] == 'Master'
                         for a in control.call('list_agents')['agents']), 'her Master back', timeout=180)
        control.close()
        print('PASS her Master off stops her Chats; on again a Master runs')
        # The same project name for both: their own containers.
        for name in (ana, bo):
            person(name, 'sandbox', 'project', 'add', 'demo', '--new')
        listed = boxes.containers()
        for name in (ana, bo):
            for sandbox in ('chats', 'demo'):
                assert f'vendetta.{name}.{sandbox}' in listed, listed
        for name in (ana, bo):
            labels = boxes.labels(f'vendetta.{name}.demo')
            assert labels['dev.vendetta.person'] == name and labels['dev.vendetta.machine'] == 'demo', labels
        print('PASS one project name, a container of each person\'s own, labelled theirs')

        # Her Chats is no slot of hers: demo is her one.
        refused = person(ana, 'sandbox', 'project', 'add', 'third', '--new', check=False)
        assert refused.returncode != 0 and 'limit:' in refused.stderr, refused.stderr
        print('PASS [people] limits how many sandboxes, Chats aside')

        # Stopping hers leaves his running.
        state = boxes.state
        person(ana, 'sandbox', 'stop', 'demo')
        assert state(f'vendetta.{ana}.demo') == 'exited' and state(f'vendetta.{bo}.demo') == 'running'
        # A container in her sandbox's name but with his labels is never hers to act on.
        bo_instance = labels['dev.vendetta.instance']
        hers_made = boxes.root / 'containers' / f'vendetta.{ana}.demo'
        aside = hers_made.with_name(hers_made.name + '-aside')
        hers_made.rename(aside)
        # Only its record: the worker refuses it by its labels before anything runs.
        hers_made.mkdir()
        made = json.loads((aside / 'made.json').read_text())
        made['spec']['labels'] = [['dev.vendetta.machine', 'demo'], ['dev.vendetta.instance', bo_instance]]
        (hers_made / 'made.json').write_text(json.dumps(made))
        refused = person(ana, 'sandbox', 'start', 'demo', check=False)
        assert refused.returncode != 0 and 'not made by this Vendetta' in refused.stderr, refused.stderr
        assert state(f'vendetta.{ana}.demo') == 'exited', 'she started a container not hers'
        shutil.rmtree(hers_made)
        aside.rename(hers_made)
        started = person(ana, 'sandbox', 'start', 'demo')
        both = lambda: (state(f'vendetta.{ana}.demo'), state(f'vendetta.{bo}.demo'))
        wait(lambda: both() == ('running', 'running'),
             lambda: f'both sandboxes running: {both()} {started.stdout} {started.stderr} '
             f'{boxes.logs(f"vendetta.{ana}.demo")[-3000:]}', timeout=30)
        print('PASS neither\'s worker acts on the other\'s container')

        # Her own sandbox project's vendetta.toml: hers to trust, the admin never asked.
        her = f'vendetta.{ana}.demo'
        clone = run([*boxes.enter(her), 'sh', '-c', 'echo $VENDETTA_PROJECT_DIR']).stdout.strip()
        # Read from her repository's main, never the sandbox's working tree.
        listing = owned_worker.Control(envs[ana])
        her_repo = next(p['repo'] for p in listing.call('sandbox_projects')['projects'] if p['name'] == 'demo')
        listing.close()
        her_file = owned_worker.Committed(her_repo)
        her_file.write_text('[agents.solo]\nprovider = "claude"\nbrief = "SOLO BRIEF"\n')
        folder = str(Path(clone).resolve())
        hers = Owner(ana_relay)
        file_of = lambda control: next((f for f in control.call('project_files')['files']
                                        if f['folder'] == folder), None)
        found = wait(lambda: file_of(hers), 'her project file', timeout=120)
        assert found['state'] == 'untrusted' and found['project'] == 'demo', found
        time.sleep(3)  # sleep-ok: a window in which the untrusted file must not start an agent
        solo = lambda: next((a for a in hers.call('list_agents')['agents']
                             if (a.get('declared') or {}).get('id') == 'solo'), None)
        assert not solo(), 'her untrusted file started an agent'
        assert not file_of(owner), 'the admin was shown her project file'
        hers.call('trust_project', {'folder': folder, 'trusted': True, 'hash': found['hash']})
        started = wait(solo, 'her declared agent in her sandbox', timeout=240)
        assert started['sandbox']['name'] == 'demo', started
        assert not file_of(owner), 'the admin was shown her project file'
        hers.call('trust_project', {'folder': folder, 'trusted': False})
        hers.call('close_agent', {'id': started['id']}, timeout=120)
        her_file.unlink()
        hers.close()
        print('PASS her sandbox project\'s file: untrusted runs nothing, she trusts it, its agent starts in '
              'her sandbox, and the admin is never asked')

        # Her own target's socket, served inside (that nothing else is reachable is a real
        # runtime's: tests/sandboxes.py --people).
        own = people.root(ana) / 'targets/sandboxes/demo'
        wait(lambda: (own / 'claude.sock').exists(), 'her sandbox\'s Claude socket', timeout=60)
        wait(lambda: 'claude.sock' in run([*boxes.enter(f'vendetta.{ana}.demo'), 'ls', '/run/vendetta-link/claude'],
                                          check=False).stdout.split(), 'her own proxy socket inside', timeout=60)
        print('PASS inside her sandbox: her own proxy socket')
        managed = run([*boxes.enter(f'vendetta.{ana}.demo'), 'cat', '/etc/claude-code/CLAUDE.md']).stdout
        assert managed == 'Pull before you start.\n', managed
        assert run([*boxes.enter(f'vendetta.{ana}.chats'), 'test', '-e', '/etc/claude-code/CLAUDE.md'],
                   check=False).returncode != 0, 'her Chats got project instructions'
        print('PASS the admin\'s instructions reach a person\'s project sandbox, not their Chats')

        # Claude's requests count against the target they came on.
        def requests(target_id):
            targets = {t['id']: t for t in owner.call('claude_login')['targets']}
            return (targets.get(target_id) or {}).get('requests', 0)
        before = (requests(f'instance:{ana}/sandbox:demo'), requests(f'instance:{bo}/sandbox:demo'))
        run([*boxes.enter(f'vendetta.{ana}.demo'), 'sh', '-c',
             'claude -p ok --model claude-test >/dev/null 2>&1 || true'], timeout=240)
        wait(lambda: requests(f'instance:{ana}/sandbox:demo') > before[0], 'her request counted', timeout=60)
        assert requests(f'instance:{bo}/sandbox:demo') == before[1], 'counted against him'
        print('PASS Claude reaches the admin\'s proxy through its own target, counted against it')

        # Claude and Git per project: Bo without Claude has none in his Master,
        # one project of his given it has it, and the folders stay mounted.
        bo_demo, bo_master = people.root(bo) / 'targets/sandboxes/demo', people.root(bo) / 'targets/sandboxes/chats'
        own_env = lambda sandbox: run([*boxes.enter(sandbox), 'printenv', 'VENDETTA_CLAUDE_PROXY'],
                                      check=False).stdout.strip()
        assert own_env(f'vendetta.{bo}.demo') != 'own', 'his demo had its own Claude while he has the admin\'s'
        said = owner.call('sharing_set', {'to': f'person:{bo}', 'what': 'claude', 'on': False})
        assert said['on'] is False, said
        owner.call('sharing_set', {'to': f'project:{bo}/demo', 'what': 'claude', 'on': True})
        # Taken from him first, his demo's socket may go with his Master's, until the proxy
        # reads its project given it.
        wait(lambda: not (bo_master / 'claude.sock').exists(), 'his Master\'s Claude socket gone', timeout=30)
        wait(lambda: (bo_demo / 'claude.sock').exists(), 'the project given Claude lost its socket', timeout=30)
        overview = owner.call('people_overview', timeout=90)
        his = next(p for p in overview['people'] if p['name'] == bo)
        assert not any(i['what'] == 'claude' for i in his['sharing']), his['sharing']
        demo_list = his['project_sharing']['demo']
        assert next(i for i in demo_list if i['what'] == 'claude')['sources'] == ['project'], demo_list
        person(bo, 'sandbox', 'recreate', '--stop', 'demo', timeout=600)
        assert own_env(f'vendetta.{bo}.demo') != 'own', 'his demo given Claude made its own'
        person(bo, 'sandbox', 'recreate', '--stop', 'chats', timeout=600)
        assert own_env(f'vendetta.{bo}.chats') == 'own', 'his Master kept the admin\'s Claude'
        mounts = run([*boxes.enter(f'vendetta.{bo}.chats'), 'ls', '-a', '/run/vendetta-claude',
                      '/run/vendetta-git'], check=False)
        assert mounts.returncode == 0, mounts.stderr
        # Taken from the project: its socket goes at once; no Git for him, no git socket.
        owner.call('sharing_set', {'to': f'project:{bo}/demo', 'what': 'claude', 'on': False})
        wait(lambda: not (bo_demo / 'claude.sock').exists(), 'the project\'s Claude socket gone', timeout=30)
        owner.call('sharing_set', {'to': f'person:{bo}', 'what': 'git', 'on': False})
        his = next(p for p in owner.call('people_overview', timeout=90)['people'] if p['name'] == bo)
        assert not any(i['what'] == 'git' for i in his['project_sharing']['demo']), his
        assert (people.root(bo) / 'targets/git/demo').is_dir(), 'his git folder went with Git'
        print('PASS Claude and Git per project: a project of his given Claude while he has none, his Master '
              'without it, taken away at once, and every target folder mounted')

        # What of her work is nowhere else, the admin reads in counts: none of her words.
        def plan(*more):
            said = people.people('remove', '--plan', *more, '--', ana).stdout
            assert 'secret' not in said, said
            plan = json.loads(said)
            about = [line for line in plan['lines'] if line.startswith(('In demo, ', 'Some of demo '))]
            return plan['plan'], about, plan['lines']

        def counted(lines):
            """Of demo's first line, its changes and its commits not pushed."""
            found = [re.search(rf'(\d+) {what}', lines[0]) if lines else None
                     for what in ('changes? not committed', 'commits? not pushed')]
            return [int(one[1]) if one else 0 for one in found]

        her = f'vendetta.{ana}.demo'
        inside = lambda script: run([*boxes.enter(her), 'sh', '-ec', f'cd "$1"; {script}', 'sh', clone])
        before, lines, _ = plan()
        changes, commits = counted(lines)
        commit = 'git -c user.name=a -c user.email=a@x commit -q --allow-empty -m'
        inside(f'git switch -q -c secret-branch; {commit} secret-one; {commit} secret-two; echo x > secret-file; '
               'git worktree add -q --detach /tmp/secret-tree; echo x > /tmp/secret-tree/secret-file')
        now, lines, everything = plan()
        assert counted(lines) == [changes + 1, commits + 2], lines
        alone = 'In demo, 1 change not committed would be lost, with --keep-state too: only its container has them'
        assert lines[1:] == [alone], lines
        assert everything.index('--keep-state keeps all of this') < everything.index(alone), everything
        refused = people.people('remove', '--confirm', ana, '--expect', before, '--', ana, check=False)
        assert refused.returncode != 0 and 'changed' in refused.stderr, refused.stderr
        assert state(her) == 'running' and people.root(ana).exists(), 'removed on a plan that said less'
        # Kept, only what is in no volume goes.
        assert plan('--keep-state')[1] == [alone], plan('--keep-state')
        # Pushed from inside, though never fetched, a commit is not lost.
        inside('git init -q --bare /tmp/secret-forge; git remote add forge /tmp/secret-forge; '
               'git push -q forge secret-branch; git worktree remove --force /tmp/secret-tree')
        assert counted(plan()[1]) == [changes + 1, commits], plan()
        # Stopped, it is read all the same.
        person(ana, 'sandbox', 'stop', 'demo')
        assert counted(plan()[1]) == [changes + 1, commits], plan()
        print('PASS the plan of a removal counts the work that would be lost, in none of her words')

        # Removal takes only that person's (keeping one's state is a real runtime's:
        # tests/sandboxes.py --people).
        people.remove(ana)
        listed = boxes.containers()
        assert not any(n.startswith(f'vendetta.{ana}.') for n in listed), listed
        assert f'vendetta.{bo}.demo' in listed, listed
        assert not any(v.startswith(f'vendetta.{ana}.') for v in boxes.volumes()), boxes.volumes()
        assert not people.root(ana).exists(), 'her folder stayed'
        assert state(f'vendetta.{bo}.demo') == 'running'
        people.remove(bo)
        assert not any(n.startswith(f'vendetta.{bo}.') for n in boxes.containers()), boxes.containers()
        print('PASS removal takes one person\'s sandboxes and volumes')
    finally:
        stack.close()
        model.terminate()
        model.wait()
        boxes.remove('vendetta.')
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    main()
