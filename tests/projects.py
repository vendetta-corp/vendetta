#!/usr/bin/env python3
"""Projects as records against an owned worker (docs/dev/projects.md): agents in
two worktrees of one repository are one project, each in its own checkout; a
repository of the same folder name elsewhere is another project, named apart;
an agent in no repository is in Chats; list_projects lists them, Chats first;
project_set renames and recolours, announced as `projects`; a launch by record
starts in its checkout, clones the origin first as a job when it has none here,
and is refused before anything starts when it cannot; so does a schedule by
record as it runs. A repository open in a terminal session is a checkout too.
An agent whose worktree is removed under it keeps its project."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

import owned_worker
import teams
import tmux_control
from fixtures import git_env  # noqa: E402

BINARY = tmux_control.BINARY
QUIET = {'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'}


def git(cwd, *args):
    subprocess.run(['git', '-c', 'init.defaultBranch=main', '-c', 'user.name=t', '-c', 'user.email=t@t',
                    *args], cwd=cwd, env={**git_env.clean(), **QUIET}, check=True, capture_output=True)


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-projects-') as temporary:
        temp = Path(temporary).resolve()
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(teams.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        api = temp / 'a/api'
        (api / 'src').mkdir(parents=True)
        git(api, 'init', '-q')
        git(api, 'remote', 'add', 'origin', 'git@git.example.dev:team/api.git')
        git(api, 'commit', '-q', '--allow-empty', '-m', 'one')
        git(api, 'worktree', 'add', '-q', '-b', 'side', str(temp / 'a/api-side'))
        namesake = temp / 'b/api'
        namesake.mkdir(parents=True)
        git(namesake, 'init', '-q')
        git(namesake, 'remote', 'add', 'origin', 'https://github.com/else/api')
        plain = temp / 'plain'
        plain.mkdir()
        # A repository whose origin another clone pushes to.
        upstream = temp / 'upstream.git'
        upstream.mkdir()
        git(upstream, 'init', '-q', '--bare')
        pushed = temp / 'pushed'
        git(temp, 'clone', '-q', str(upstream), str(pushed))
        (pushed / 'vendetta.toml').write_text('[schedules.one]\ncron = "0 9 * * 1"\nprompt = "One"\n')
        git(pushed, 'add', 'vendetta.toml')
        git(pushed, 'commit', '-q', '-m', 'one')
        git(pushed, 'push', '-q', 'origin', 'main')
        elsewhere = temp / 'elsewhere'
        git(temp, 'clone', '-q', str(upstream), str(elsewhere))
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        env.update({'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
                    'XDG_CONFIG_HOME': str(temp / 'config'), 'XDG_DATA_HOME': str(temp / 'data'),
                    'CLAUDE_CONFIG_DIR': str(temp / 'claude'), 'PI_CODING_AGENT_DIR': str(temp / 'omp'),
                    'PATH': str(bin_dir) + os.pathsep + os.environ['PATH'],
                    'VENDETTA_TEST_PROJECT_FETCH_MS': '500', 'VENDETTA_TEST_PROJECT_READ_MS': '500'})
        config = temp / 'config.toml'
        # The project's origin, a bare repository the worker's git reaches by its https URL.
        forge = temp / 'forge/team/tool.git'
        forge.parent.mkdir(parents=True)
        seed = temp / 'seed'
        seed.mkdir()
        git(seed, 'init', '-q')
        git(seed, 'commit', '-q', '--allow-empty', '-m', 'tool')
        subprocess.run(['git', 'clone', '-q', '--bare', str(seed), str(forge)], env={**git_env.clean(), **QUIET},
                       check=True)
        gitconfig = temp / 'gitconfig'
        gitconfig.write_text(f'[url "file://{temp}/forge/"]\n\tinsteadOf = https://git.example.dev/\n'
                             '[protocol "file"]\n\tallow = always\n')
        tool = temp / 'c/tool'
        tool.mkdir(parents=True)
        git(tool, 'init', '-q')
        git(tool, 'remote', 'add', 'origin', 'https://git.example.dev/team/tool.git')
        gone = temp / 'c/gone'
        gone.mkdir(parents=True)
        git(gone, 'init', '-q')
        git(gone, 'remote', 'add', 'origin', 'https://nowhere.invalid/team/gone.git')
        solo = temp / 'c/solo'
        solo.mkdir(parents=True)
        git(solo, 'init', '-q')
        config.write_text(owned_worker.tmux_table(socket) + f'[sandboxes]\ncheckouts = "{temp}/projects"\n')
        env['VENDETTA_CONFIG'] = str(config)
        env['GIT_CONFIG_GLOBAL'] = str(gitconfig)
        env['GIT_CONFIG_NOSYSTEM'] = '1'
        # Its repositories stand for the owner's, not scratch ones: a gone checkout
        # in the temporary folder is forgotten at once (docs/protocol.md).
        (temp / 'tmp').mkdir()
        env['TMPDIR'] = str(temp / 'tmp')
        tmux = ['tmux', '-S', socket]
        log = temp / 'worker.log'
        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'projects-test')
                watcher = owned_worker.Control(env, 'projects-events')
                watcher.call('subscribe', {'topics': ['projects']})
                events = teams.Events(watcher)

                def agents():
                    return {agent['pane']: agent for agent in rpc.call('list_agents')['agents']}

                panes = {}
                for label, cwd, project in [('main', api / 'src', 'api'), ('side', temp / 'a/api-side', 'api'),
                                            ('namesake', namesake, 'api2'), ('plain', plain, 'plain'),
                                            ('pushed', pushed, 'pushed')]:
                    receipt = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(cwd), 'project': project},
                                       timeout=90)
                    panes[label] = receipt['pane']
                listed = teams.wait_for(lambda: (lambda a: a if all(p in a for p in panes.values()) else None)(agents()),
                                        'The agents were not listed')
                main_agent, side_agent = listed[panes['main']], listed[panes['side']]
                api_id = 'git:git.example.dev/team/api'
                assert main_agent['project_id'] == side_agent['project_id'] == api_id, (main_agent, side_agent)
                # Surfaces title a project with its record's name, whatever session or folder an agent is in.
                assert main_agent.get('project_name') == side_agent.get('project_name') == 'api', (main_agent, side_agent)
                assert listed[panes['plain']].get('project_name') == 'Chats', listed[panes['plain']]
                assert main_agent['checkout'] == {'place': 'host', 'path': str(api)}, main_agent['checkout']
                assert side_agent['checkout'] == {'place': 'host', 'path': str(temp / 'a/api-side')}, side_agent
                # Each carries the branch its checkout has out, read from its own HEAD.
                assert main_agent.get('branch') == 'main' and side_agent.get('branch') == 'side', (main_agent, side_agent)
                assert 'branch' not in listed[panes['plain']], listed[panes['plain']]
                assert listed[panes['namesake']]['project_id'] == 'git:github.com/else/api'
                assert listed[panes['plain']]['project_id'] == 'chats', listed[panes['plain']]
                assert 'checkout' not in listed[panes['plain']]
                print('PASS two worktrees are one project, each agent in its own checkout; a namesake is another; '
                      'a folder in no repository is in Chats')
                events.expect('projects')

                # A worktree's agent started by its folder alone opens in its project's session, and
                # the overview (the Live Activity's and dashboard's source) names it by its record.
                receipt = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(temp / 'a/api-side')}, timeout=90)
                assert receipt['project'] == 'api', receipt
                bare = teams.wait_for(lambda: agents().get(receipt['pane']), 'The folder-only agent was not listed')
                assert bare['tmux_session_name'] == 'api', bare
                assert bare['tmux_session_id'] == main_agent['tmux_session_id'], (bare, main_agent)
                # One in a session of another name is still shown in its project.
                outside = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(temp / 'a/api-side'),
                                                    'project': 'api-side-session'}, timeout=90)

                def shown():
                    overview = rpc.call('overview')
                    lanes = [agent for lane in ('attention', 'running', 'ready') for agent in overview[lane]]
                    found = {agent['pane']: agent['project'] for agent in lanes}
                    return found if outside['pane'] in found and receipt['pane'] in found else None
                found = teams.wait_for(shown, 'The overview did not list the worktree agents')
                assert found[outside['pane']] == found[receipt['pane']] == 'api', found
                print('PASS a worktree agent opens in its project session; the overview names agents by record')

                # Its counts are the worker's newest scan's, as the overview's are: they catch up
                # with the agents just started within a scan.
                def counted():
                    listed = rpc.call('list_projects')['projects']
                    return listed if {p['id']: p for p in listed}[api_id]['agents'] == 4 else None
                projects = teams.wait_for(counted, 'list_projects did not count the started agents')
                assert projects[0]['id'] == 'chats' and projects[0]['chats'] is True, projects[0]
                by_id = {project['id']: project for project in projects}
                mine = by_id[api_id]
                assert mine['name'] == 'api' and mine['agents'] == 4, mine
                assert sorted(c['path'] for c in mine['checkouts']) == [str(api), str(temp / 'a/api-side')], mine
                assert mine['places'][0]['place'] == 'host' and mine['places'][0]['checkout'], mine['places']
                assert by_id['git:github.com/else/api']['name'] == 'else/api', by_id
                assert by_id['chats']['agents'] == 1, by_id['chats']
                print('PASS list_projects lists Chats first, each project with its checkouts, agents, and host place')

                # A repository open in a terminal session is a checkout, agents in it or not; where a
                # shell in it wanders is not.
                shell_repo, wander = temp / 'd/shell', temp / 'd/wander'
                for folder, url in ((shell_repo, 'https://git.example.dev/team/shell.git'),
                                    (wander, 'https://git.example.dev/team/wander.git')):
                    folder.mkdir(parents=True)
                    git(folder, 'init', '-q')
                    git(folder, 'remote', 'add', 'origin', url)
                subprocess.run([*tmux, 'new-session', '-d', '-s', 'shell-only', '-c', str(shell_repo)], env=env,
                               check=True)
                subprocess.run([*tmux, 'send-keys', '-t', 'shell-only', f'cd {wander}', 'Enter'], env=env, check=True)
                teams.wait_for(lambda: subprocess.run([*tmux, 'display-message', '-p', '-t', 'shell-only',
                                                       '#{pane_current_path}'], env=env, capture_output=True,
                                                      text=True).stdout.strip() == str(wander),
                               'The shell did not move')
                shell_id = 'git:git.example.dev/team/shell'

                def record_of(id):
                    return next((p for p in rpc.call('list_projects')['projects'] if p['id'] == id), None)
                opened = teams.wait_for(lambda: record_of(shell_id), 'The repository open in a session made no record')
                assert [c['path'] for c in opened['checkouts']] == [str(shell_repo)], opened
                assert opened['agents'] == 0, opened
                ids = {p['id'] for p in rpc.call('list_projects')['projects']}
                assert 'git:git.example.dev/team/wander' not in ids, ids
                subprocess.run([*tmux, 'kill-session', '-t', 'shell-only'], env=env, check=True)
                print('PASS a repository open in a terminal session is a checkout of its project with no agent in it; '
                      'where its shell moves to is not')

                history = rpc.call('list_history', {'limit': 50})['entries']
                assert any(entry.get('project_id') == api_id and entry.get('checkout', {}).get('path') == str(api)
                           and entry.get('branch') == 'main' for entry in history), history
                print('PASS history entries carry their project, checkout, and branch')

                events.drain()
                renamed = rpc.call('project_set', {'id': api_id, 'name': 'service', 'color': 5})
                assert renamed['name'] == 'service', renamed
                events.expect('projects')
                again = {p['id']: p for p in rpc.call('list_projects')['projects']}[api_id]
                assert again['name'] == 'service' and again['color'] == 5, again
                teams.wait_for(lambda: agents()[panes['main']].get('project_name') == 'service' or None,
                               "The agents' project_name did not follow the rename")
                print('PASS agent entries carry their record name, and follow its rename')
                assert 'Another project' in rpc.call('project_set', {'id': 'git:github.com/else/api',
                                                                     'name': 'Service'}, error=True)
                assert rpc.call('project_set', {'id': 'git:nowhere/x', 'name': 'y'}, error=True) \
                    .startswith('project_unknown')
                assert rpc.call('project_set', {'id': api_id, 'default_place': 'lab'}, error=True) \
                    .startswith('place_unknown')
                print('PASS project_set renames and recolours, announced as projects, and refuses clashes and '
                      'unknown ids and places')

                def file_of(folder):
                    files = rpc.call('project_files')['files']
                    return next((f for f in files if f['folder'] == str(folder)), None)
                first = teams.wait_for(lambda: file_of(pushed), 'The pushed file was not listed', timeout=60)
                assert first['branch'] == 'origin/main' and first['schedules'][0]['id'] == 'one', first
                (elsewhere / 'vendetta.toml').write_text('[schedules.two]\ncron = "0 9 * * 1"\nprompt = "Two"\n')
                git(elsewhere, 'add', 'vendetta.toml')
                git(elsewhere, 'commit', '-q', '-m', 'two')
                git(elsewhere, 'push', '-q', 'origin', 'main')
                teams.wait_for(lambda: [s['id'] for s in file_of(pushed)['schedules']] == ['two'],
                               lambda: f'The push from elsewhere was never fetched: {file_of(pushed)}', timeout=30)
                print('PASS the file is read from origin\'s default branch, and a push from elsewhere arrives by '
                      'the periodic fetch')

                # By record: its checkout on the host, in subdir.
                receipt = rpc.call('create_agent', {'provider': 'omp', 'project_id': api_id, 'place': 'host',
                                                    'subdir': 'src'}, timeout=90)
                placed = teams.wait_for(lambda: agents().get(receipt['pane']), 'The agent by record was not listed')
                assert placed['project_id'] == api_id and placed['checkout']['path'] in (str(api), str(temp / 'a/api-side')), placed
                assert receipt['project'] == 'service', receipt
                checked = rpc.call('create_agent', {'provider': 'omp', 'project_id': api_id, 'check_only': True})
                assert checked['place'] == 'host' and checked['checkout'], checked
                print('PASS a launch by record starts in its checkout on its default place, in subdir, '
                      'under its record\'s name; check_only says where')

                # Projects whose checkout here is gone: one clones, one is local-only, one is unreachable.
                ids = {}
                for folder in (tool, gone, solo):
                    receipt = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(folder)}, timeout=90)
                    agent = teams.wait_for(lambda: agents().get(receipt['pane']), 'The agent was not listed')
                    ids[folder.name] = agent['project_id']
                    rpc.call('close_agent', {'id': agent['id']}, timeout=60)
                    subprocess.run(['rm', '-rf', str(folder)], check=True)
                assert ids['tool'] == 'git:git.example.dev/team/tool' and ids['solo'].startswith('local:host:'), ids
                into = str(temp / 'projects/tool')
                checked = rpc.call('create_agent', {'provider': 'omp', 'project_id': ids['tool'], 'check_only': True})
                assert checked['clone'] == {'url': 'https://git.example.dev/team/tool', 'into': into}, checked
                started = rpc.call('create_agent', {'provider': 'omp', 'project_id': ids['tool']}, timeout=60)
                job = started['job']['id']

                def finished():
                    found = next((j for j in rpc.call('jobs')['jobs'] if j['id'] == job), None)
                    return found if found and found['state'] != 'running' else None
                done = teams.wait_for(finished, 'The clone job did not end', timeout=120)
                assert done['state'] == 'done' and done['kind'] == 'project_clone', done
                assert (Path(into) / '.git').is_dir()
                record = {p['id']: p for p in rpc.call('list_projects')['projects']}[ids['tool']]
                assert any(c['path'] == into and c['state'] == 'present' for c in record['checkouts']), record
                receipt = rpc.call('create_agent', {'provider': 'omp', 'project_id': ids['tool']}, timeout=90)
                cloned = teams.wait_for(lambda: agents().get(receipt['pane']), 'The agent in the clone was not listed')
                assert cloned['checkout']['path'] == into, cloned
                print('PASS a launch by record with no checkout here clones its origin as a job, then starts there')

                for args, code in [({'project_id': 'git:nowhere.dev/x'}, 'project_unknown'),
                                   ({'project_id': api_id, 'place': 'lab'}, 'place_unknown'),
                                   ({'project_id': ids['solo']}, 'project_no_checkout'),
                                   ({'project_id': ids['gone']}, 'project_unreachable'),
                                   ({'project_id': api_id, 'subdir': '../out'}, 'subdir')]:
                    refused = rpc.call('create_agent', {'provider': 'omp', **args}, error=True)
                    assert code in refused, (args, refused)
                assert not (temp / 'projects/gone').exists() and not (temp / 'projects/solo').exists()
                refused = rpc.call('create_agent', {'provider': 'omp', 'project_id': ids['solo'], 'check_only': True})
                assert refused['refused'].startswith('project_no_checkout'), refused
                print('PASS a launch it cannot place is refused before anything starts: unknown, no place, '
                      'local-only, unreachable, a subdir outside')

                # Schedules by record: placed as a launch is, as each runs.
                rpc.call('create_schedule', {'id': 'by-record', 'on_demand': True, 'new': True, 'provider': 'omp',
                                             'project_id': api_id, 'subdir': 'src', 'prompt': 'scheduled by record'})
                before = set(agents())
                outcomes = rpc.call('run_schedule', {'id': 'by-record'}, timeout=180)['outcomes']
                assert outcomes and outcomes[0]['status'] == 'succeeded', outcomes
                pane, ran = teams.wait_for(lambda: next(((p, a) for p, a in agents().items() if p not in before), None),
                                           'The scheduled agent was not listed')
                assert ran['project_id'] == api_id, ran
                pid = (temp / f'pid-{pane}').read_text()
                assert os.readlink(f'/proc/{pid}/cwd') in (str(api / 'src'), str(temp / 'a/api-side/src')), pid
                teams.wait_for(lambda: b'scheduled by record' in (temp / f'input-{pane}').read_bytes(),
                               'The scheduled prompt never arrived')
                row = next(r for r in rpc.call('schedule_snapshot')['records'] if r['schedule']['id'] == 'by-record')
                assert row['schedule']['project_id'] == api_id and row['schedule']['subdir'] == 'src', row
                assert not row['schedule'].get('cwd'), row
                rpc.call('create_schedule', {'id': 'nowhere', 'on_demand': True, 'new': True, 'provider': 'omp',
                                             'project_id': ids['gone'], 'prompt': 'never'})
                before = set(agents())
                outcomes = rpc.call('run_schedule', {'id': 'nowhere'}, timeout=120)['outcomes']
                assert outcomes and outcomes[0]['status'] == 'failed', outcomes
                runs = rpc.call('schedule_history', {'id': 'nowhere'})
                runs = runs.get('history', runs) if isinstance(runs, dict) else runs
                assert any('project_unreachable' in (run.get('error') or '') for run in runs), runs
                assert set(agents()) == before
                print('PASS a schedule by record runs in its checkout\'s subdir on its default place, and one it '
                      'cannot place fails before anything starts')

                # An agent whose worktree is removed under it keeps its project, and the repository
                # holding the worktree's parents never becomes one.
                holder = temp / 'holder'
                holder.mkdir()
                git(holder, 'init', '-q')
                git(holder, 'remote', 'add', 'origin', 'https://git.example.dev/team/holder.git')
                tree = holder / 'trees/removed'
                git(api, 'worktree', 'add', '-q', '-b', 'removed', str(tree))
                receipt = rpc.call('create_agent', {'provider': 'omp', 'cwd': str(tree), 'project': 'api'},
                                   timeout=90)
                placed = teams.wait_for(lambda: (lambda a: a if a and a.get('checkout') else None)(
                    agents().get(receipt['pane'])), 'The worktree agent was not listed')
                assert placed['project_id'] == api_id, placed
                git(api, 'worktree', 'remove', '--force', str(tree))
                removed = f'{tree} (deleted)'
                after = teams.wait_for(lambda: (lambda a: a if a and a['cwd'] == removed else None)(
                    agents().get(receipt['pane'])), 'The agent\'s removed folder was not listed')
                # The cwd still reads as Linux names it, so surfaces show it removed.
                assert after['project_id'] == api_id, after
                assert after.get('project_name') == placed.get('project_name'), (placed, after)
                assert after['project'] == placed['project'] != 'holder', (placed, after)
                assert after['checkout'] == {'place': 'host', 'path': str(tree)}, after
                listed_ids = {p['id'] for p in rpc.call('list_projects')['projects']}
                assert 'git:git.example.dev/team/holder' not in listed_ids, listed_ids
                print('PASS an agent whose worktree was removed keeps its project; no parent repository becomes one')
                watcher.close()
                rpc.close()
        finally:
            # Even when a step fails: no tmux server of this test outlives it.
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10)
            tmux_control.cleanup_servers(socket, env)
    return 0


if __name__ == '__main__':
    sys.exit(main())
