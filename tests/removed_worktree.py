#!/usr/bin/env python3
"""An agent whose worktree is removed under it keeps its project (docs/dev/projects.md),
through the real app plugin and an owned worker on an owned tmux server. The repository
sits inside another repository, as a projects folder that is one itself: once the
worktree goes, list_agents, list_history, and list_projects keep the agent in its
repository's project, its chat stays in that project's group, and no project or group
appears for the repository above. A chat filed in another project's group, as an older
worker filed it from a removed folder, moves back once its agent is read in its own
project again, and the group made only for it goes. Never touches the owner's agents,
chats, or state."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from fixtures import build, git_env  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import app_transport  # noqa: E402
import owned_worker  # noqa: E402
import teams  # noqa: E402

os.environ.pop('VENDETTA_SESSION_PROFILE', None)
BINARY = build.BIN / 'vendetta'
PLUGIN = BINARY.parent / 'vendetta-app'
QUIET = {'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'}
wait_for = teams.wait_for
# The team stand-in, which also changes its folder to the one a `cd-PID` file names.
FAKE = teams.FAKE.replace('threading.Thread(target=commands, daemon=True).start()', '''\
threading.Thread(target=commands, daemon=True).start()
def moves():
    trigger = temp / ("cd-" + str(pid))
    while True:
        if trigger.exists():
            os.chdir(trigger.read_text())
            trigger.unlink()
        time.sleep(.1)
threading.Thread(target=moves, daemon=True).start()''')


def git(cwd, *args):
    subprocess.run(['git', '-c', 'init.defaultBranch=main', '-c', 'user.name=t', '-c', 'user.email=t@t',
                    *args], cwd=cwd, env={**git_env.clean(), **QUIET}, check=True, capture_output=True)


def main():
    assert BINARY.is_file() and PLUGIN.is_file(), f'Build the test binaries first: {BINARY}, {PLUGIN}'
    with tempfile.TemporaryDirectory(prefix='vt-rw-') as temporary:
        temp = Path(temporary).resolve()
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME',
                         'XDG_RUNTIME_DIR'):
            directory = temp / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        for name in ('VENDETTA_CONFIG', 'TMUX', 'TMUX_PANE'):
            env.pop(name, None)
        hooks = Path(env['XDG_STATE_HOME']) / 'vendetta'
        hooks.mkdir(mode=0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        env['PATH'] = str(bin_dir) + os.pathsep + env['PATH']
        env['TERM'] = 'xterm-256color'
        # The projects folder is a repository; the project's repository is inside it.
        holder = temp / 'projects'
        holder.mkdir()
        git(holder, 'init', '-q')
        git(holder, 'remote', 'add', 'origin', 'https://git.example.dev/team/holder.git')
        repo = holder / 'app'
        repo.mkdir()
        git(repo, 'init', '-q')
        git(repo, 'remote', 'add', 'origin', 'https://git.example.dev/team/app.git')
        git(repo, 'commit', '-q', '--allow-empty', '-m', 'one')
        tree = holder / 'app-wt/toast'
        git(repo, 'worktree', 'add', '-q', '-b', 'toast', str(tree))
        app_id, holder_id = 'git:git.example.dev/team/app', 'git:git.example.dev/team/holder'
        socket = str(temp / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        port = app_transport.free_port()
        config = Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml'
        config.parent.mkdir()
        config.write_text(owned_worker.tmux_table(socket)
                          + f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                          + f'public_url = "wss://example.invalid:{port}/v1"\n')
        log = temp / 'worker.log'
        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'removed-worktree-test')
                pairing = wait_for(lambda: (done := subprocess.run(
                    [str(PLUGIN), 'pair'], env=env, capture_output=True, text=True,
                    timeout=20)).returncode == 0 and done.stdout, 'The app transport did not start', timeout=60)
                code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
                client = app_transport.Client(port)
                client.send({'type': 'pair', 'code': code, 'device_name': 'Removed worktree test'})
                client.until(lambda f: f['type'] == 'paired', 'paired')
                snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
                groups = {group['id']: group for group in snapshot.get('groups', [])}
                topics = {topic['id']: topic for topic in snapshot.get('topics', [])}

                def seen(frame):
                    for event in frame.get('events', [frame]):
                        if event.get('type') == 'group':
                            groups[event['group']['id']] = event['group']
                        elif event.get('type') == 'group_removed':
                            groups.pop(event['id'], None)
                        elif event.get('type') == 'topic':
                            topics[event['topic']['id']] = event['topic']
                    return False

                def until(predicate, what, timeout=60):
                    def check():
                        try:
                            client.until(seen, 'events', timeout=.2)
                        except AssertionError:
                            pass
                        return predicate()
                    return wait_for(check, lambda: f'{what}\n{json.dumps(groups)}\n{json.dumps(topics)}\n'
                                    + log.read_text(errors='replace')[-3000:], timeout=timeout)

                def agent(pane):
                    return next((a for a in rpc.call('list_agents')['agents'] if a['pane'] == pane), None)

                chats = {}

                def chat_of(pane):
                    # Each chat is told apart by the folder its agent started in, then by its id.
                    if pane not in chats:
                        cwd = (agent(pane) or {}).get('cwd')
                        found = next((t for t in topics.values() if cwd and (t.get('checkout') or {}).get('cwd')
                                      == cwd), None)
                        if found:
                            chats[pane] = found['id']
                    return topics.get(chats.get(pane))

                def group_of(project_id):
                    return next((g for g in groups.values() if g.get('project_id') == project_id), None)

                # An agent in the worktree: its chat in the project's group.
                toast = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(tree)}, timeout=90)['pane']
                other = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(repo)}, timeout=90)['pane']
                filed = until(lambda: (lambda c, g: c if c and g and c['group'] == g['id'] else None)(
                    chat_of(toast), group_of(app_id)), 'The worktree agent\'s chat was not in its project')
                app_group = filed['group']
                until(lambda: (chat_of(other) or {}).get('group') == app_group, 'The other chat was not filed')

                # Its worktree removed: everything keeps it in its project.
                git(repo, 'worktree', 'remove', '--force', str(tree))
                removed = f'{tree} (deleted)'
                listed = wait_for(lambda: (lambda a: a if a and a['cwd'] == removed else None)(agent(toast)),
                                  'The removed folder was not listed')
                assert listed['project_id'] == app_id and listed.get('project_name') == 'app', listed
                assert listed['project'] != 'projects', listed
                history = rpc.call('list_history', {'limit': 100})['entries']
                entry = next(e for e in history if e.get('conversation_key') == listed['conversation_key']
                             or e.get('pid') == listed['pid'])
                assert entry['project_id'] == app_id and entry.get('project_name') == 'app', entry
                assert entry['project'] != 'projects', entry
                ids = {p['id'] for p in rpc.call('list_projects')['projects']}
                assert app_id in ids and holder_id not in ids, ids
                # A few scans on, its chat is still in its project's group, and none is made for the holder.
                for _ in range(3):
                    rpc.call('list_agents')
                until(lambda: (chat_of(toast) or {}).get('group') == app_group, 'The chat left its project')
                assert group_of(holder_id) is None, groups
                assert 'projects' not in chat_of(toast)['title'], chat_of(toast)
                print('PASS an agent whose worktree was removed keeps its project in agents, history, projects, '
                      'and its chat\'s group; no project or group appears for the repository above')

                # A chat misfiled in another project's group, as an older worker did: the agent is read
                # in the holder for a while, then in its project again.
                pid = (temp / f'pid-{other}').read_text()
                (temp / f'cd-{pid}').write_text(str(holder))
                misfiled = until(lambda: (lambda c, g: c if c and g and c['group'] == g['id'] else None)(
                    chat_of(other), group_of(holder_id)), 'The chat did not follow its agent to the holder')
                holder_group = misfiled['group']
                (temp / f'cd-{pid}').write_text(str(repo))
                until(lambda: (chat_of(other) or {}).get('group') == app_group and holder_group not in groups,
                      'The misfiled chat did not move back, or its group stayed')
                assert (chat_of(toast) or {}).get('group') == app_group, chat_of(toast)
                print('PASS a chat misfiled in another project\'s group moves back, and the group made '
                      'only for it goes')
                client.close()
                rpc.close()
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10)
    return 0


if __name__ == '__main__':
    sys.exit(main())
