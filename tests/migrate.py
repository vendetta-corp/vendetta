#!/usr/bin/env python3
"""`vendetta migrate` on a fixture install from before sandboxes: an owner's config
with every old table, their state, a sandbox project's repository with fetched
`refs/remotes/machine/*`, a person, and a coordinator.

Checks: `--dry-run` prints the plan and changes nothing; a run moves the configs
(every other byte kept, a `.before-sandboxes` copy), the state folders, the stores'
ids, fields, and paths, and the git refs, keeping the agent key tag and the image's
tag; a second run changes nothing; the same for `--coordinator`.

Usage, after cargo build --profile itest --locked: tests/migrate.py
"""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build  # noqa: E402

BINARY = build.BIN / 'vendetta'
KEY = 'vendetta:machine:v1/4:shop/37:vendetta:conversation:v1/6:claude/3:abc'

OWNER = '''# The owner's worker
icons = "auto"

[launch]
terminal = ["kitty", "--single-instance"]  # the window
host = "kitty"

[machines]
instructions = """
[not a table]
Be careful.
"""
memory = "4g"

[machines.boxes.lab]
ssh = "me@lab"   # the lab
tags = ["gpu"]

[people]
machines = 3

[plugins.host-tmux]
socket = "/tmp/tmux-1000/default"

[plugins.host-tmux.keys]
chooser = "alt+s"

[plugins.host-kitty]

[plugins.shortcuts.keys]
"host-kitty:open-2" = "alt+2"
"vendetta:chooser" = "alt+s"

[[plugins.forges.hosts]]
kind = "forgejo"
host = "git.example.dev"
'''

OWNER_AFTER = '''# The owner's worker
icons = "auto"

[launch]
window = ["kitty", "--single-instance"]  # the window
terminal = "kitty"

[sandboxes]
instructions = """
[not a table]
Be careful.
"""
memory = "4g"

[hosts.lab]
ssh = "me@lab"   # the lab
tags = ["gpu"]

[people]
sandboxes = 3

[plugins.terminal-tmux]
socket = "/tmp/tmux-1000/default"

[plugins.terminal-tmux.keys]
chooser = "alt+s"

[plugins.terminal-kitty]

[plugins.shortcuts.keys]
"terminal-kitty:open-2" = "alt+2"
"vendetta:chooser" = "alt+s"

[[plugins.forges.hosts]]
kind = "forgejo"
host = "git.example.dev"
'''

COORDINATOR = '[plugins.claude-proxy]\n'


def check(condition, message):
    if not condition:
        raise AssertionError(message)


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def write_json(path, value, pretty=True):
    write(path, json.dumps(value, indent=2 if pretty else None) + '\n')


def snapshot(root):
    """Every file and folder under `root`, with its bytes' hash."""
    seen = {}
    for path in sorted(root.rglob('*')):
        rel = str(path.relative_to(root))
        if path.is_symlink():
            seen[rel] = 'link'
        elif path.is_dir():
            seen[rel] = 'dir'
        else:
            seen[rel] = hashlib.sha256(path.read_bytes()).hexdigest()
    return seen


def run(env, *args):
    done = subprocess.run([str(BINARY), 'migrate', *args], env=env, capture_output=True, text=True, timeout=60)
    check(done.returncode == 0, f'migrate {args} failed:\n{done.stdout}\n{done.stderr}')
    return done.stdout


def git(*args):
    return subprocess.run(['git', *args], capture_output=True, text=True, check=True).stdout.strip()


def fixture(root):
    config = root / 'config/vendetta'
    state = root / 'state/vendetta'
    write(config / 'config.toml', OWNER)
    write(config / 'coordinator.toml', COORDINATOR)
    # A sandbox project of an existing repository, its branches fetched.
    repo = root / 'projects/web'
    repo.mkdir(parents=True)
    quiet = dict(os.environ, GIT_AUTHOR_NAME='t', GIT_AUTHOR_EMAIL='t@t', GIT_COMMITTER_NAME='t',
                 GIT_COMMITTER_EMAIL='t@t')
    subprocess.run(['git', 'init', '-q', '-b', 'main', str(repo)], check=True, env=quiet)
    subprocess.run(['git', '-C', str(repo), 'commit', '-q', '--allow-empty', '-m', 'one'], check=True, env=quiet)
    head = git('-C', str(repo), 'rev-parse', 'HEAD')
    for branch in ('main', 'feature/x'):
        git('-C', str(repo), 'update-ref', f'refs/remotes/machine/{branch}', head)
    machines = state / 'machines'
    write_json(machines / 'projects.json', {
        'web': {'repo': str(repo), 'origin': 'existing', 'created_ms': 1, 'box': 'lab'},
        'shop': {'repo': str(machines / 'shop/shop'), 'origin': 'new', 'created_ms': 2},
    })
    write_json(machines / 'boxes.json', {'lab': {'tag': 'vendetta-machine:abc', 'id': 'sha256:1'}})
    write_json(machines / 'image.json', {'tag': 'vendetta-machine:abc', 'id': 'sha256:1'})
    (machines / 'shop/shop').mkdir(parents=True)
    (machines / 'shop/claude').mkdir(parents=True)
    write(state / 'machine-photos/one.jpg', 'jpg')
    write_json(state / 'claude-proxy.json', {'last_used_ms': {'machine:shop': 1, 'instance:ana/machine:pi': 2, 'host': 3}},
               pretty=False)
    write_json(state / 'schedules/state.json', {'schedules': [
        {'id': 's1', 'config': {'placement': {'project_id': 'git:x', 'box': 'lab'}},
         'last': {'machine': {'name': 'shop', 'state': 'running'}, 'process_key': KEY}}]})
    write_json(state / 'history/one.json', {'server': 'vendetta-machine:shop', 'conversation_key': KEY,
                                            'state': 'waiting_machine'})
    # A person, with sandboxes of their own.
    ana = state / 'people/ana'
    write(ana / 'config/vendetta/config.toml',
          f'[person]\nname = "ana"\nroot = "{ana}"\n\n[machines]\nruntime = "podman"\nprefix = "vendetta.ana."\n')
    write_json(ana / 'state/vendetta/machines/projects.json',
               {'pi': {'repo': str(ana / 'state/vendetta/machines/pi/pi'), 'origin': 'new', 'created_ms': 3}})
    (ana / 'targets/machines/pi').mkdir(parents=True)
    write_json(ana / 'state/vendetta/coordinator/proxies.json', {'targets': [{'id': 'machine:pi',
                                                                             'dir': str(ana / 'targets/machines/pi')}]})
    # A coordinator on this host.
    coordinator = root / 'state/vendetta-coordinator'
    write_json(coordinator / 'projects.json', {'records': [
        {'checkout': '/home/x/.local/state/vendetta/machines/home/home', 'state': 'waiting_machine', 'key': KEY}]})
    write_json(coordinator / 'plugins/vendetta/claude-proxy.json',
               {'last_used_ms': {'worker:ab12/instance:ana/machine:pi': 1}})
    return config, state, repo, head, coordinator


def main():
    check(BINARY.exists(), f'Build first: {build.BUILD}')
    with tempfile.TemporaryDirectory(prefix='vendetta-migrate-') as temp:
        root = Path(temp)
        config, state, repo, head, coordinator = fixture(root)
        env = dict(os.environ, XDG_CONFIG_HOME=str(root / 'config'), XDG_STATE_HOME=str(root / 'state'))
        for name in ('VENDETTA_STATE_DIR', 'VENDETTA_CONFIG'):
            env.pop(name, None)

        before = snapshot(root)
        plan = run(env, '--dry-run')
        check(snapshot(root) == before, f'the dry run changed files:\n{plan}')
        for said in ('would change', '[machines] → [sandboxes]', 'would move', 'would rewrite',
                     'refs/remotes/machine/* → refs/remotes/sandbox/*', 'Dry run: nothing changed.'):
            check(said in plan, f'the plan does not say {said!r}:\n{plan}')
        print('PASS --dry-run prints the plan and changes nothing')

        said = run(env)
        check((config / 'config.toml').read_text() == OWNER_AFTER, (config / 'config.toml').read_text())
        check((config / 'config.toml.before-sandboxes').read_text() == OWNER, 'no copy of the old config')
        print('PASS the owner\'s config moves onto the new tables and keys, every other byte kept')

        sandboxes = state / 'sandboxes'
        check(not (state / 'machines').exists() and sandboxes.is_dir(), said)
        check((sandboxes / 'shop/claude').is_dir() and (state / 'sandbox-photos/one.jpg').is_file(), said)
        check(not (sandboxes / 'boxes.json').exists() and (sandboxes / 'hosts.json').is_file(), said)
        projects = json.loads((sandboxes / 'projects.json').read_text())
        check(projects['web'] == {'repo': str(repo), 'origin': 'existing', 'created_ms': 1, 'host': 'lab'}, projects)
        check(projects['shop']['repo'] == str(sandboxes / 'shop/shop'), projects)
        check(json.loads((sandboxes / 'image.json').read_text())['tag'] == 'vendetta-machine:abc',
              'the image\'s tag changed: the update would not recreate the sandboxes')
        proxy = json.loads((state / 'claude-proxy.json').read_text())
        check(proxy == {'last_used_ms': {'sandbox:shop': 1, 'instance:ana/sandbox:pi': 2, 'host': 3}}, proxy)
        schedules = json.loads((state / 'schedules/state.json').read_text())['schedules'][0]
        check(schedules['config']['placement'] == {'project_id': 'git:x', 'host': 'lab'}, schedules)
        check(schedules['last']['sandbox'] == {'name': 'shop', 'state': 'running'}, schedules)
        check(schedules['last']['process_key'] == KEY, 'the key tag changed')
        history = json.loads((state / 'history/one.json').read_text())
        check(history == {'server': 'vendetta-sandbox:shop', 'conversation_key': KEY, 'state': 'waiting_place'},
              history)
        print('PASS the owner\'s state moves: folders, hosts.json, projects\' host, ids, fields, paths; '
              'key tags and the image\'s tag stay')

        refs = git('-C', str(repo), 'for-each-ref', '--format=%(refname) %(objectname)')
        check(refs.splitlines() == [f'refs/heads/main {head}', f'refs/remotes/sandbox/feature/x {head}',
                                    f'refs/remotes/sandbox/main {head}'], refs)
        print('PASS the sandbox project\'s refs/remotes/machine/* move to refs/remotes/sandbox/*')

        ana = state / 'people/ana'
        ana_config = (ana / 'config/vendetta/config.toml').read_text()
        check('[sandboxes]\nruntime = "podman"' in ana_config and '[machines]' not in ana_config, ana_config)
        check((ana / 'state/vendetta/sandboxes/projects.json').is_file(), said)
        check((ana / 'targets/sandboxes/pi').is_dir() and not (ana / 'targets/machines').exists(), said)
        ana_projects = json.loads((ana / 'state/vendetta/sandboxes/projects.json').read_text())
        check(ana_projects['pi']['repo'] == str(ana / 'state/vendetta/sandboxes/pi/pi'), ana_projects)
        targets = json.loads((ana / 'state/vendetta/coordinator/proxies.json').read_text())
        check(targets == {'targets': [{'id': 'sandbox:pi', 'dir': str(ana / 'targets/sandboxes/pi')}]}, targets)
        print('PASS a person\'s config, state, and proxy targets move too')

        check((state / 'migrate/sandboxes-v1').is_file() and (state / 'migrate/migrate.log').is_file(), said)
        moved = snapshot(root)
        again = run(env)
        check(snapshot(root) == moved, f'a second run changed files:\n{again}')
        check('would' not in again and 'changed:' not in again and 'moved' not in again, again)
        print('PASS a second run changes nothing')

        before = snapshot(coordinator)
        plan = run(env, '--coordinator', '--dry-run')
        check(snapshot(coordinator) == before and 'would rewrite' in plan, plan)
        run(env, '--coordinator')
        records = json.loads((coordinator / 'projects.json').read_text())['records'][0]
        check(records == {'checkout': '/home/x/.local/state/vendetta/sandboxes/home/home', 'state': 'waiting_place',
                          'key': KEY}, records)
        proxy = json.loads((coordinator / 'plugins/vendetta/claude-proxy.json').read_text())
        check(proxy == {'last_used_ms': {'worker:ab12/instance:ana/sandbox:pi': 1}}, proxy)
        check((config / 'coordinator.toml').read_text() == COORDINATOR, 'coordinator.toml changed')
        moved = snapshot(coordinator)
        run(env, '--coordinator')
        check(snapshot(coordinator) == moved, 'a second coordinator run changed files')
        print('PASS --coordinator moves the coordinator\'s stores once, its dry run first changing nothing')


if __name__ == '__main__':
    main()
