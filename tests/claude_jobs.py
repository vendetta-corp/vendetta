#!/usr/bin/env python3
"""What a real Claude Code still runs in the background, against a stand-in model, once in a
terminal and once without one, with a temporary folder of its own (`CLAUDE_CODE_TMPDIR`):

- One turn starts a command and three watchers, then works on in the foreground: all four are listed,
  the foreground command is not. Claude stops one watcher for its much output: it leaves the list, and
  the count on the agent agrees.
- In a terminal, the Mod's helper is killed meanwhile: the one after it lists the same three.
- One watcher ends while the turn goes on: it leaves the list, and asked for, it ended.
- The others' output is read from Claude's own temporary folder.
- The turn is aborted, and in a terminal Claude reloads the changed Mod: the command and the other
  watcher stay listed and the agent reads running, also as another turn ends; each leaves the list
  as it ends, and the agent then reads idle.

Run after the itest build, through `tests/slot --integration`: python3 tests/claude_jobs.py"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import anthropic_model, build, claude_mod, git_env, tmux_end  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

PROGRAMS = ('vendetta', 'vendetta-harness-claude', 'vendetta-terminal-tmux')
KEY = 'sk-ant-api03-' + 'x' * 80
PROMPT = 'SYNTHETIC JOBS PROMPT for the owned fixture'
GATES = ('command', 'watcher', 'brief', 'noisy', 'foreground')


def until(gate):
    """Waits for the test to open `gate`, two minutes at most."""
    return f'for i in $(seq 1200); do [ -e owned-{gate} ] && break; sleep 0.1; done'


# Claude runs these one after another in the one turn. It stops a watcher only once that has printed too much
# for 30 seconds on end: the noisy one prints for a minute at least, on any computer.
CALLS = [
    ('toolu_command', 'Bash', {'command': f'echo command-said; {until("command")}',
                               'description': 'Owned command', 'run_in_background': True}),
    ('toolu_watcher', 'Monitor', {'command': f'echo watcher-said; {until("watcher")}',
                                  'description': 'Owned watcher', 'timeout_ms': 300000, 'persistent': True}),
    ('toolu_brief', 'Monitor', {'command': until('brief'),
                                'description': 'Owned brief watcher', 'timeout_ms': 300000, 'persistent': True}),
    ('toolu_noisy', 'Monitor', {'command': 'for i in $(seq 6000); do echo "noise $i"; sleep 0.01; done; ' + until('noisy'),
                                'description': 'Owned noisy watcher', 'timeout_ms': 300000, 'persistent': True}),
    ('toolu_foreground', 'Bash', {'command': until('foreground'), 'description': 'Owned foreground',
                                  'timeout': 300000}),
]


def reply(text, _request):
    if PROMPT not in text:
        return 'ok'
    for call in CALLS:
        if call[0] not in text:
            return anthropic_model.tool(*call)
    return 'SYNTHETIC REPLY'


def check(headless):
    root = Path(tempfile.mkdtemp(prefix='vcj-')).resolve()
    (root / 'bin').mkdir()
    for name in PROGRAMS:
        shutil.copy2(build.BIN / name, root / 'bin' / name)
    binary, harness = (root / 'bin' / name for name in PROGRAMS[:2])
    server = anthropic_model.serve(reply)
    socket = str(root / 'tmux.sock')
    kept = []
    try:
        with contextlib.ExitStack() as stack:
            config, project, own = root / 'claude-config', root / 'project', root / 'own tmp'
            config.mkdir()
            own.mkdir()
            subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean())
            (config / '.claude.json').write_text(json.dumps({
                'hasCompletedOnboarding': True, 'theme': 'dark', 'bypassPermissionsModeAccepted': True,
                'projects': {str(project): {'hasTrustDialogAccepted': True}},
                'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
            (config / 'settings.json').write_text(json.dumps({
                'permissions': {'allow': ['Bash', 'Monitor']},
                'hooks': {'Stop': [{'hooks': [{'type': 'command', 'command': 'touch owned-stopped'}]}]}}))
            worker_config = root / 'config.toml'
            worker_config.write_text(owned_worker.tmux_table(socket) + '\n[plugins.harness-claude]\n')
            (root / 'run').mkdir(mode=0o700)
            env = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'VENDETTA_AGENT', 'VENDETTA_CHAT',
                                          'VENDETTA_SESSION'))}
            env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                       CLAUDE_CODE_TMPDIR=str(own), XDG_STATE_HOME=str(root / 'state'),
                       VENDETTA_CONFIG=str(worker_config), DISABLE_AUTOUPDATER='1',
                       CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
            if sys.platform == 'darwin':
                env['XDG_RUNTIME_DIR'] = str(root / 'run')
            owned_worker.own_data(env)
            owned_worker.own_harness_home(env)
            subprocess.run([str(harness), 'install'], check=True, env=env, capture_output=True)

            def tmux(*args):
                return subprocess.run(['tmux', '-f', '/dev/null', '-S', socket, *args],
                                      capture_output=True, text=True, env=env).stdout

            if not headless:
                tmux('new-session', '-d', '-s', 'jobs', '-x', '160', '-y', '45', '-c', str(project),
                     'claude', '--permission-mode', 'default')
            log = root / 'worker.log'
            stack.enter_context(owned_worker.worker(binary, socket, worker_config, env, log))
            rpc = owned_worker.Control(env, 'claude-jobs-test')
            stack.callback(rpc.close)

            def agent(state=None):
                return next((one for one in rpc.call('list_agents')['agents']
                             if one['provider'] == 'claude' and state in (None, one['state'])), None)

            # The list may hold no agent for a moment: these two answer None then.
            def jobs(job=None):
                one = agent()
                return one and rpc.call('read_agent_jobs', {'conversation_key': one['conversation_key'],
                                                            **({'job': job} if job else {})})

            def doing():
                one = agent()
                if not one:
                    return None
                told = rpc.call('read_agent_progress', {'id': one['id'], 'from_turn_start': True})
                return [call for call in told['tools'] if not call.get('done')]

            def now():
                screen = '' if headless else tmux('capture-pane', '-p', '-t', 'jobs')
                return f'{agent()}\n{jobs()}\n{doing()}\n{screen}\n{log.read_text(errors="replace")[-3000:]}'

            def listed(*names, running=True, timeout=30):
                """The list holds just `names`, and the agent says as many and is working."""
                def holds():
                    told, one = jobs(), agent()
                    if not told or not one:
                        return None
                    count = one.get('running_jobs', 0)
                    # Claude may list a job a moment before its transcript has the title.
                    return (sorted(job.get('title') or '' for job in told['jobs']) == sorted(names)
                            and not told.get('untold') and count == len(names)
                            and (one['state'] == 'running') == running) and told
                return wait(holds, lambda: f'Not just {names}: {now()}', timeout=timeout)['jobs']

            def stopped_by_claude(job):
                """Claude's transcript says that it stopped the watcher `job`."""
                return any('[Monitor stopped' in line and job in line
                           for path in (config / 'projects').rglob('*.jsonl')
                           for line in path.read_text(errors='replace').splitlines())

            def helpers():
                return {int(path.name[:-5].split('-')[4])
                        for path in owned_worker.native_records(env).glob('claude-native-*.json')}

            if headless:
                created = subprocess.run(
                    [str(binary), '--config', str(worker_config), 'agent', 'create', '--provider', 'claude',
                     '--headless', '--name', 'Owned jobs', '--cwd', str(project), '--project', 'jobs'],
                    env=env, capture_output=True, text=True)
                assert created.returncode == 0, f'{created}\n{now()}'
            one = wait(lambda: agent('idle'), now, timeout=60)
            kept.append(one['pid'])
            sent = rpc.call('send_message', {'id': one['id'], 'text': PROMPT})
            assert sent.get('submitted') is True, sent

            every = ('Owned command', 'Owned watcher', 'Owned brief watcher')
            noisy = 'Owned noisy watcher'
            started = {job['title']: job['id'] for job in listed(*every, noisy, timeout=90)}
            wait(lambda: 'owned-foreground' in json.dumps(doing()), now)
            wait(lambda: stopped_by_claude(started[noisy]),
                 lambda: f'Claude did not stop the noisy watcher: {now()}', timeout=90)
            listed(*every)
            print('PASS a turn\'s command and watchers are listed, its foreground command and a watcher '
                  'Claude stopped are not', flush=True)

            if not headless:
                # What tells of them starts anew in the turn, knowing nothing of it.
                before = helpers()
                for helper in before:
                    os.kill(helper, signal.SIGKILL)
                wait(lambda: helpers() - before, lambda: f'No helper replaced the killed one: {now()}', timeout=60)
                listed(*every)
                assert doing(), now()
                print('PASS the same are listed by a helper started in the turn', flush=True)

            (project / 'owned-brief').touch()
            listed(*every[:2])
            ended = jobs(started['Owned brief watcher'])['open']
            assert ended.get('ended') is True, ended
            assert not (project / 'owned-foreground').exists() and agent()['state'] == 'running', now()
            print('PASS a watcher that ends in the turn leaves the list', flush=True)

            for name, said in (('Owned command', 'command-said'), ('Owned watcher', 'watcher-said')):
                told = wait(lambda: (lambda o: o if said in (o.get('output') or '') else None)(
                    (jobs(started[name]) or {}).get('open') or {}), lambda: f'{name}: {jobs(started[name])}')
                assert not told.get('ended'), told
            assert list(own.glob('claude-*/*/*/tasks/*.output')), sorted(own.rglob('*'))
            print('PASS their output is read from Claude\'s own temporary folder', flush=True)

            before = helpers()
            if not headless:
                # Claude reloads a changed Mod as the turn ends.
                for script in claude_mod.modules(config).glob('*.js'):
                    with script.open('a') as mod:
                        mod.write('\n// A deploy changed the Mod.\n')
            stopped = rpc.call('interrupt_agent', {'id': agent()['id']})
            assert stopped.get('interrupt_sent') is True, stopped
            wait(lambda: doing() == [], now)
            if not headless:
                wait(lambda: helpers() - before, lambda: f'Claude did not reload the Mod: {now()}', timeout=60)
            listed(*every[:2])
            for name in every[:2]:
                assert not jobs(started[name])['open'].get('ended'), now()
            print('PASS both outlive the aborted turn, and the agent reads running', flush=True)

            # A turn that ends names both; a watcher it left out would be over.
            sent = rpc.call('send_message', {'id': agent()['id'], 'text': 'SYNTHETIC SECOND PROMPT'})
            assert sent.get('submitted') is True, sent
            wait((project / 'owned-stopped').exists, now)
            listed(*every[:2])
            (project / 'owned-command').touch()
            listed('Owned watcher')
            print('PASS a watcher the next turn leaves running stays listed as it ends', flush=True)
            (project / 'owned-watcher').touch()
            listed(running=False)
            for name in every[:2]:
                assert jobs(started[name])['open'].get('ended') is True, now()
            print('PASS each leaves the list as it ends, and the agent reads idle', flush=True)
    finally:
        if (root / 'project').is_dir():
            for gate in GATES:
                (root / 'project' / f'owned-{gate}').touch()
        for pid in kept:
            with contextlib.suppress(ProcessLookupError):
                os.kill(pid, signal.SIGTERM)
        tmux_end.kill_server(['tmux', '-S', socket])
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        sys.exit()
    for how in sys.argv[1:] or ('terminal', 'headless'):
        print(f'Claude: {how}', flush=True)
        try:
            check(how == 'headless')
        except AssertionError as error:
            print(f'FAIL {error}', file=sys.stderr)
            sys.exit(1)
