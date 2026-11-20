#!/usr/bin/env python3
"""Exercise cron and one-time scheduling with real owned OMP and loopback traffic.

Run after the integrated owner build: python3 tests/tmux_schedule.py --binary PATH.
Requires tmux and OMP. Never waits for a real cron minute (the scheduler's unit tests own
cron timing); never changes HOME or
CODEX_HOME, contacts a real model, or targets an existing tmux server. Trust and
question prompts are not synthesized: this fixture cannot safely trigger those
native provider states.
"""
import argparse
import concurrent.futures
import http.server
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import select
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import uuid

import tmux_control
from tmux_omp_submit import wait_for
from fixtures import omp_extension  # noqa: E402


ROOT = Path(__file__).resolve().parents[1]


def user_texts(request):
    content = next(message['content'] for message in reversed(request['messages'])
                   if message['role'] == 'user')
    return [content] if isinstance(content, str) else [
        block['text'] for block in content if block.get('type') == 'text']


def conversation_key(provider, session):
    return f'vendetta:conversation:v1/{len(provider)}:{provider}/{len(session)}:{session}'


def reuse_schedule(schedule, call, agents, ready, received, transcript, assert_native_arguments,
                   assert_managed, pane_set, project, earlier, named):
    """One `--reuse` schedule's runs: a new agent, the same one live, the same
    one resumed after it exited, and a new one once its transcript is gone; then
    switched away and back it takes that newest one again, and `--reuse-from`
    takes the `named` conversation. Returns how many runs it recorded."""
    prompt = 'Owned same-agent occurrence.'
    target = ['--id', 'reuse', '--provider', 'omp', '--cwd', str(project),
              '--tmux-session', 'owned-reuse', '--prompt', prompt, '--cron', '* * * * *']
    schedule('add', *target, '--reuse')

    def run(count):
        outcome = schedule('run-now', '--id', 'reuse')
        assert outcome == [{'id': 'reuse', 'status': 'succeeded'}], (outcome, schedule('history', '--id', 'reuse'))
        received(prompt, count)

    def row():
        return next(row for row in schedule('list') if row['schedule']['id'] == 'reuse')

    def started(excluded):
        return wait_for(lambda: next((item for item in agents()
                                      if item['provider'] == 'omp' and item['session_id']
                                      and item['session_id'] not in excluded
                                      and item['project'] == 'owned-reuse'
                                      and item['state'] in ('idle', 'input')), None),
                        'Reuse did not start a ready agent')

    def stop(agent):
        assert call('close_agent', {'id': agent['id']})['terminated']
        wait_for(lambda: not Path(f'/proc/{agent["pid"]}').exists(), 'Reused OMP did not exit')

    assert row()['schedule']['reuse'] is True and 'conversation' not in row()
    run(1)
    first = started(earlier)
    assert_native_arguments(first, [])
    assert_managed(first, 'owned-reuse')
    remembered = row()['conversation']
    assert remembered['provider'] == 'omp' and remembered['session_id'] == first['session_id']
    assert remembered['conversation_key'] == first['conversation_key'], (remembered, first)
    assert 'session_id' not in row()['schedule'] or row()['schedule']['session_id'] is None

    panes = pane_set()
    run(2)
    live = wait_for(lambda: ready(first['session_id']), 'Reused live OMP did not finish')
    assert (live['pid'], live['pane']) == (first['pid'], first['pane']), 'Live reuse moved the agent'
    assert pane_set() == panes, 'Live reuse started another agent'

    session_file = wait_for(lambda: transcript(first['session_id']), 'Reused session not persisted')
    stop(live)
    run(3)
    resumed = wait_for(lambda: ready(first['session_id']), 'Reused conversation did not resume')
    assert resumed['pid'] != first['pid'] and resumed['project'] == 'owned-reuse', resumed
    assert_native_arguments(resumed, ['--resume', str(session_file)])
    assert row()['conversation'] == remembered

    stop(resumed)
    session_file.unlink()
    run(4)
    replacement = started(earlier | {first['session_id']})
    assert row()['conversation']['session_id'] == replacement['session_id']
    history = schedule('history', '--id', 'reuse')
    assert [record['receipt']['action'] for record in history] == ['new', 'live', 'resumed', 'new']
    assert [record['session_id'] for record in history] == [
        None, first['session_id'], first['session_id'], first['session_id']]
    assert history[-1]['receipt']['replaced'] == {
        'session_id': first['session_id'], 'reason': 'missing'}, history[-1]
    assert history[-1]['receipt']['session_id'] == replacement['session_id']

    # Switched away and back, it takes the newest agent its runs started.
    schedule('update', *target, '--new')
    assert 'conversation' not in row()
    switched = schedule('update', *target, '--reuse')
    assert switched['conversation']['session_id'] == replacement['session_id'], switched
    run(5)
    again = wait_for(lambda: ready(replacement['session_id']), 'Seeded agent did not finish')
    assert again['pid'] == replacement['pid'], 'Seeding started another agent'

    # --reuse-from takes a conversation it never started, by its key.
    switched = schedule('update', *target, '--reuse-from', conversation_key('omp', named))
    assert switched['reuse'] is True and switched['conversation']['session_id'] == named, switched
    refused = subprocess.run(schedule.cli + ['update', *target, '--reuse-from',
                                             conversation_key('omp', first['session_id'])],
                             env=schedule.env, capture_output=True, text=True, timeout=60)
    assert refused.returncode != 0 and 'cannot be reused' in refused.stderr, refused
    assert row()['conversation']['session_id'] == named
    run(6)
    history = schedule('history', '--id', 'reuse')
    assert history[-1]['receipt']['session_id'] == named, history[-1]
    assert [record['receipt']['action'] for record in history[4:]] == ['live', 'live'], history
    stop(replacement)
    schedule('remove', '--id', 'reuse')
    return len(history)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--omp', default=shutil.which('omp'))
    parser.add_argument('--binary', type=Path, default=tmux_control.BINARY)
    args = parser.parse_args()
    assert args.omp, 'Install OMP or pass --omp /path/to/omp'
    real_omp = Path(args.omp).resolve()
    assert real_omp.is_file(), real_omp
    tmux_control.BINARY = args.binary.resolve()
    assert tmux_control.BINARY.is_file(), 'Build the integrated binary before running this smoke'
    requests = []
    errors = []
    lock = threading.Lock()
    held = threading.Event()
    release = threading.Event()
    held_prompt = 'Owned cron held response ' + uuid.uuid4().hex

    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            try:
                assert self.path == '/v1/chat/completions', self.path
                request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
                request['_owned_received_at'] = time.time()
                with lock:
                    requests.append(request)
                    number = len(requests)
                    request['_owned_number'] = number
                if held_prompt in user_texts(request):
                    held.set()
                    assert release.wait(45), 'Running schedule fixture was not released'
                self.send_response(200)
                self.send_header('Content-Type', 'text/event-stream')
                self.end_headers()
                reply = f'OWNED_CRON_CONFIRMED_{number}'
                for delta, finish in [({'role': 'assistant', 'content': reply}, None), ({}, 'stop')]:
                    chunk = {'id': 'owned-cron', 'object': 'chat.completion.chunk', 'created': 1,
                             'model': 'fixture', 'choices': [{'index': 0, 'delta': delta,
                                                            'finish_reason': finish}]}
                    self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                    self.wfile.flush()
                self.wfile.write(b'data: [DONE]\n\n')
                self.wfile.flush()
            except Exception as error:
                with lock:
                    errors.append(repr(error))

    with tempfile.TemporaryDirectory(prefix='vendetta-cron-') as temporary:
        directory = Path(temporary)
        for name in ('agent', 'project', 'state', 'data', 'cache', 'config', 'sessions', 'bin'):
            (directory / name).mkdir()
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        (directory / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (directory / 'agent/models.yml').write_text(json.dumps({'providers': {'vendetta-smoke': {
            'baseUrl': f'http://127.0.0.1:{server.server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{
                'id': 'fixture', 'name': 'Owned cron fixture', 'reasoning': False, 'input': ['text'],
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 8192,
            }],
        }}}))
        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE'):
            env.pop(key, None)
        env.update(PI_CODING_AGENT_DIR=str(directory / 'agent'),
                   XDG_STATE_HOME=str(directory / 'state'), XDG_DATA_HOME=str(directory / 'data'),
                   XDG_CACHE_HOME=str(directory / 'cache'), XDG_CONFIG_HOME=str(directory / 'config'),
                   TERM='xterm-256color', PATH=str(directory / 'bin') + os.pathsep + env['PATH'])
        # Keep this scheduling fixture's explicit native write policy; the
        # default approval behavior is exercised by the permission smoke.
        config = directory / 'vendetta.toml'
        config.write_text('[harnesses.omp]\nargs = []\n')
        # Native dispatch invokes `omp`; pin every owned launch to the same local
        # model, extension and session directory while preserving resume arguments.
        fixed = [str(real_omp), '--session-dir', str(directory / 'sessions'),
                 '--no-extensions', '--no-skills', '--no-rules', '--no-lsp', '--no-title',
                 '--tools', 'read', '--thinking', 'off', '--approval-mode', 'write',
                 '--system-prompt', 'Owned loopback cron fixture.',
                 '-e', omp_extension.path(),
                 '--provider', 'vendetta-smoke', '--model', 'fixture']
        wrapper = directory / 'bin/omp'
        launch_log = directory / 'launches.jsonl'
        wrapper.write_text(
            f'#!{sys.executable}\n'
            'import json, os, sys\n'
            f'with open({str(launch_log)!r}, "a") as log:\n'
            '    log.write(json.dumps(dict(pid=os.getpid(), argv=sys.argv[1:], '
            'cwd=os.getcwd())) + "\\n")\n'
            f'fixed = {fixed!r}\n'
            'os.execv(fixed[0], fixed + sys.argv[1:])\n')
        wrapper.chmod(0o755)
        socket = str(directory / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        cli = [str(tmux_control.BINARY), '--socket', socket, '--config', str(config), 'schedule']
        rpc = None
        foreground = None

        def schedule(*arguments, success=True):
            result = subprocess.run(cli + list(arguments), env=env, text=True,
                                    capture_output=True, timeout=60)
            if success:
                assert result.returncode == 0, (arguments, result.stdout, result.stderr)
                return json.loads(result.stdout)
            return result
        schedule.cli, schedule.env = cli, env

        def call(name, arguments=None):
            return rpc.call(name, arguments)

        def agents():
            return call('list_agents')['agents']

        def ready(session_id):
            return next((item for item in agents() if item['provider'] == 'omp'
                         and item['session_id'] == session_id
                         and item['state'] in ('idle', 'input')), None)

        def add(identifier, prompt, session_id=None, session_file=None, target='owned-placement', at=None):
            arguments = ['add', '--id', identifier, '--provider', 'omp',
                         '--cwd', str(directory / 'project'), '--tmux-session', target,
                         '--prompt', prompt]
            arguments += ['--at', at] if at else ['--cron', '* * * * *']
            arguments += ['--session-id', session_id] if session_id else ['--new']
            if session_file:
                arguments += ['--session-file', str(session_file)]
            result = schedule(*arguments)
            persisted = next(row['schedule'] for row in schedule('list')
                             if row['schedule']['id'] == identifier)
            assert persisted['tmux_session'] == target, persisted
            return result

        def dispatch(identifier):
            result = schedule('run-now', '--id', identifier)
            assert result == [{'id': identifier, 'status': 'succeeded'}], result

        def received(prompt, count, running=False):
            def matching():
                with lock:
                    assert not errors, errors
                    matches = [request for request in requests if any(
                        text == prompt or (running and text.endswith('\n' + prompt))
                        for text in user_texts(request))]
                assert len(matches) <= count, f'Duplicate model submission: {prompt!r}'
                return matches if len(matches) == count else None
            return wait_for(matching, f'Schedule prompt not delivered: {prompt!r}', timeout=45)

        def pane_set():
            return set(subprocess.check_output(tmux + ['list-panes', '-a', '-F', '#{pane_id}'],
                                               env=env, text=True).splitlines())

        def pane_location(pane, transport=None):
            return subprocess.check_output((transport or tmux) + [
                'display-message', '-p', '-t', pane,
                '#{socket_path}\t#{session_id}\t#{session_name}\t#{session_attached}'],
                env=env, text=True).strip().split('\t')

        def assert_managed(agent, project):
            transport = tmux_control.physical_tmux(agent)
            actual_socket, session, name, attached = pane_location(agent['pane'], transport)
            assert actual_socket == transport[-1] == socket and name == project, agent
            assert attached == '0', (name, attached)
            assert agent['project'] == project, agent
            owner = subprocess.check_output(transport + [
                'show-options', '-wqv', '-t', agent['pane'], '@vendetta_agents'],
                env=env, text=True).strip()
            metadata = json.loads(subprocess.check_output(transport + [
                'show-options', '-pqv', '-t', agent['pane'], '@vendetta_launch'],
                env=env, text=True))
            assert owner.startswith('v1-') and metadata['owner'] == owner, metadata
            assert metadata['project'] == project, metadata
            pid = subprocess.check_output(transport + [
                'display-message', '-p', '-t', agent['pane'], '#{pane_pid}'],
                env=env, text=True).strip()
            assert metadata['pid'] == int(pid), metadata
            start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
            assert metadata['start'] == start, metadata
            return actual_socket

        def assert_native_arguments(agent, arguments):
            launches = [json.loads(line) for line in launch_log.read_text().splitlines()]
            launch = next(item for item in launches if item['pid'] == agent['pid'])
            assert launch['argv'] == arguments, launch
            assert launch['cwd'] == str(directory / 'project'), launch

        def assert_receipt(identifier, agent):
            records = schedule('history', '--id', identifier)
            receipt = next(record['receipt'] for record in records
                           if record['receipt']['session_id'] == agent['session_id'])
            target = subprocess.check_output(tmux_control.physical_tmux(agent) + [
                'display-message', '-p', '-t', agent['pane'],
                '#{session_id}:#{window_id}.#{pane_id}'], env=env, text=True).strip()
            assert receipt['target'] == target, receipt
            assert receipt['server_key'] == agent['server_key'], receipt
            assert receipt['tmux_session'] == agent['project'], receipt

        def transcript(session_id):
            for path in (directory / 'sessions').rglob('*.jsonl'):
                with path.open() as source:
                    header = json.loads(source.readline())
                    if header.get('type') == 'title':
                        header = json.loads(source.readline())
                if header.get('id') == session_id:
                    return path
            return None

        def remove(identifier):
            schedule('remove', '--id', identifier)
            assert all(row['schedule']['id'] != identifier for row in schedule('list'))

        try:
            subprocess.run(tmux + ['new-session', '-d', '-s', 'owned-live', '-x', '140', '-y', '40',
                                   str(wrapper), '--cwd', str(directory / 'project')],
                           env=env, check=True)
            rpc = tmux_control.Worker(socket, env, config=config)
            original = wait_for(lambda: next((item for item in agents()
                                              if item['provider'] == 'omp'
                                              and item['session_id']
                                              and item['state'] in ('idle', 'input')), None),
                                'Owned OMP did not become ready')
            session_id = original['session_id']
            original_location = pane_location(original['pane'])
            assert original_location[2] == 'owned-live', original_location
            literal = 'Owned cron literal #{pane_id}; $(false) "quotes" \\ λ\nSecond exact line.'
            before = pane_set()
            add('live', literal, session_id, target='must-not-be-created')
            dispatch('live')
            received(literal, 1)
            current = wait_for(lambda: ready(session_id), 'Live OMP did not finish')
            assert (current['pid'], current['pane']) == (original['pid'], original['pane'])
            assert pane_set() == before, 'Live identity was moved or duplicated'
            assert pane_location(current['pane']) == original_location, 'Manual agent was moved'
            assert_receipt('live', current)
            remove('live')
            print('PASS existing live durable identity wins placement; literal model input once')

            call('send_message', {'id': current['id'], 'text': held_prompt})
            assert held.wait(15), 'Owned held request did not begin'
            wait_for(lambda: any(item['session_id'] == session_id and item['state'] == 'running'
                                 for item in agents()), 'Owned OMP did not report running')
            queued = 'Owned scheduled running input #{pane_id}; λ\nQueued second line.'
            add('running', queued, session_id)
            dispatch('running')
            release.set()
            received(queued, 1, running=True)
            current = wait_for(lambda: ready(session_id), 'Queued scheduled input did not finish')
            assert current['pane'] == original['pane'] and pane_set() == before
            assert pane_location(current['pane']) == original_location, 'Running manual agent was moved'
            assert_receipt('running', current)
            remove('running')
            print('PASS real running OMP consumes scheduled input once via native queue')

            session_file = wait_for(lambda: transcript(session_id), 'Owned session was not persisted')
            assert call('close_agent', {'id': current['id']})['terminated']
            wait_for(lambda: not Path(f'/proc/{current["pid"]}').exists(), 'Owned OMP did not exit')
            subprocess.run(tmux + ['new-session', '-d', '-s', 'owned-placement'], env=env, check=True)
            placement = pane_set()
            placement_windows = subprocess.check_output(
                tmux + ['list-windows', '-t', '=owned-placement', '-F', '#{window_id}'],
                env=env, text=True).splitlines()
            placement_processes = subprocess.check_output(
                tmux + ['list-panes', '-s', '-t', '=owned-placement', '-F', '#{pane_id} #{pane_pid}'],
                env=env, text=True).splitlines()
            resume_prompt = 'Owned stopped exact identity resume.'
            add('resume', resume_prompt, session_id, session_file)
            dispatch('resume')
            received(resume_prompt, 1)
            resumed = wait_for(lambda: ready(session_id), 'Exact stopped session did not resume')
            assert resumed['project'] == 'owned-placement', resumed
            native_socket = assert_managed(resumed, 'owned-placement')
            assert_receipt('resume', resumed)
            assert resumed['pid'] != current['pid'], 'Resume reused dead process identity'
            assert_native_arguments(resumed, ['--resume', str(session_file)])
            assert pane_set() == placement | {resumed['pane']}, 'Resume changed unrelated native panes'
            assert tmux_control.physical_tmux(resumed)[-1] == socket, 'Resume escaped the native server'
            assert set(placement_windows) < set(subprocess.check_output(
                tmux + ['list-windows', '-t', '=owned-placement', '-F', '#{window_id}'],
                env=env, text=True).splitlines())
            assert set(placement_processes) < set(subprocess.check_output(
                tmux + ['list-panes', '-s', '-t', '=owned-placement', '-F', '#{pane_id} #{pane_pid}'],
                env=env, text=True).splitlines())
            remove('resume')
            print('PASS stopped exact session resumes in native Agents tab preserving ordinary windows')

            missing = str(uuid.uuid4())
            add('missing', 'Must never reach a model.', missing,
                directory / 'sessions/not-present.jsonl', target='must-not-be-created')
            before = pane_set()
            with lock:
                request_count = len(requests)
            failed = schedule('run-now', '--id', 'missing', success=False)
            if failed.returncode == 0:
                assert json.loads(failed.stdout) == [{'id': 'missing', 'status': 'failed'}], failed.stdout
            assert pane_set() == before, 'Unavailable resume created a replacement agent'
            with lock:
                assert len(requests) == request_count, 'Unavailable resume sent model traffic'
            assert not any(item['session_id'] == missing for item in agents())
            remove('missing')
            print('PASS unavailable exact resume fails closed without creating an agent')

            fresh_prompt = 'Owned always-new occurrence.'
            add('fresh', fresh_prompt, target='owned-fresh')
            fresh_ids = []
            for occurrence in (1, 2):
                prior_ids = {item['session_id'] for item in agents()}
                dispatch('fresh')
                received(fresh_prompt, occurrence)
                fresh = wait_for(lambda: next((item for item in agents()
                                               if item['session_id'] not in prior_ids
                                               and item['project'] == 'owned-fresh'
                                               and item['state'] in ('idle', 'input')), None),
                                 'New mode did not produce a fresh ready session')
                assert_native_arguments(fresh, [])
                assert assert_managed(fresh, 'owned-fresh') == native_socket
                assert_receipt('fresh', fresh)
                assert subprocess.run(tmux + ['has-session', '-t', '=owned-fresh'],
                                      env=env, capture_output=True).returncode == 0, \
                    'New managed launch did not create its native project session'
                fresh_ids.append(fresh['session_id'])
            assert len(set(fresh_ids)) == 2 and session_id not in fresh_ids
            remove('fresh')
            print('PASS new mode creates distinct durable sessions each occurrence in native Agents tab')

            reuse_runs = reuse_schedule(schedule, call, agents, ready, received, transcript,
                                        assert_native_arguments, assert_managed, pane_set,
                                        directory / 'project', set(fresh_ids) | {session_id},
                                        session_id)
            print('PASS reuse mode starts one agent, prompts it live, resumes it, replaces it once gone')

            # Removing a stopped project must recreate that real project
            # and its owned Agents tab on the next exact resume.
            assert call('close_agent', {'id': resumed['id']})['terminated']
            wait_for(lambda: not Path(f'/proc/{resumed["pid"]}').exists(), 'Resumed OMP did not exit')
            subprocess.run(tmux + ['kill-session', '-t', '=owned-placement'], env=env, check=True)
            recreate_prompt = 'Owned recreate missing tmux session.'
            add('recreate', recreate_prompt, session_id, session_file)
            dispatch('recreate')
            received(recreate_prompt, 1)
            recreated = wait_for(lambda: ready(session_id), 'Exact conversation did not resume')
            assert recreated['project'] == 'owned-placement'
            assert_native_arguments(recreated, ['--resume', str(session_file)])
            assert assert_managed(recreated, 'owned-placement') == native_socket
            assert_receipt('recreate', recreated)
            assert subprocess.run(tmux + ['has-session', '-t', '=owned-placement'],
                                  env=env, capture_output=True).returncode == 0, \
                'Resume did not recreate its native project session'
            remove('recreate')
            print('PASS exact resume recreates its native project session')

            # tmux retains its socket inode after normal server shutdown.
            # Socket existence must not be mistaken for a running server.
            subprocess.run(tmux + ['new-session', '-d', '-s', 'owned-server-keeper'],
                           env=env, check=True)
            server_pid = int(subprocess.check_output(
                tmux + ['display-message', '-p', '#{pid}'], env=env, text=True))
            server_fd = os.pidfd_open(server_pid)
            try:
                for owned in agents():
                    assert call('close_agent', {'id': owned['id']})['terminated']
                subprocess.run(tmux + ['kill-server'], env=env, check=True)
                assert select.select([server_fd], [], [], 10)[0], 'Owned tmux server did not exit'
            finally:
                os.close(server_fd)
            server_prompt = 'Owned exact resume after tmux server shutdown.'
            add('server-recreate', server_prompt, session_id, session_file)
            dispatch('server-recreate')
            received(server_prompt, 1)
            recreated = wait_for(lambda: ready(session_id), 'Stopped tmux server was not recreated')
            assert recreated['project'] == 'owned-placement'
            assert_native_arguments(recreated, ['--resume', str(session_file)])
            assert_managed(recreated, 'owned-placement')
            assert_receipt('server-recreate', recreated)
            remove('server-recreate')
            print('PASS exact resume recreates stopped tmux server with stale socket inode')

            assert schedule('list') == [], 'Unexpected persisted smoke schedules'
            assert not schedule('status')['running']
            # Prove foreground lifecycle independently without a due schedule.
            with (directory / 'worker.log').open('wb') as worker_errors:
                foreground = subprocess.Popen(cli + ['run'], env=env, stdout=worker_errors,
                                              stderr=subprocess.STDOUT)
                wait_for(lambda: schedule('status')['running'], 'Foreground worker did not start')
                schedule('stop')
                assert foreground.wait(timeout=10) == 0
                foreground = None
            assert not schedule('status')['running']
            # Make the detached worker launch, not merely send to a live
            # process, so dropping its selected config cannot pass silently.
            assert call('close_agent', {'id': recreated['id']})['terminated']
            wait_for(lambda: not Path(f'/proc/{recreated["pid"]}').exists(),
                     'Owned OMP did not exit before detached-worker restore')
            # A one-off a few seconds ahead: no real cron minute to wait for. Cron's own
            # timing and claims are the scheduler's unit tests (src/scheduling/tests.rs).
            clock_at = datetime.fromtimestamp(int(time.time()) + 4, timezone.utc)
            cron_prompt = 'Owned detached worker occurrence ' + uuid.uuid4().hex
            add('clock', cron_prompt, session_id, session_file, at=clock_at.isoformat(timespec='seconds'))
            assert schedule('start')['running']
            wait_for(lambda: schedule('status')['running'], 'Detached worker did not start')
            received(cron_prompt, 1)
            clock_agent = wait_for(lambda: ready(session_id), 'The detached worker\'s restore did not finish')
            assert clock_agent['pid'] != recreated['pid'], 'The detached worker reused a dead process'
            assert_native_arguments(clock_agent, ['--resume', str(session_file)])
            assert_managed(clock_agent, 'owned-placement')
            assert_receipt('clock', clock_agent)
            # Worker, multiple independent ticks and restart all share the same
            # durable claim: no replay of this already-observed occurrence.
            with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
                list(pool.map(lambda _: schedule('tick'), range(4)))
            schedule('stop')
            assert not schedule('status')['running']
            assert schedule('start')['running']
            time.sleep(2)
            schedule('stop')
            received(cron_prompt, 1)
            row = next(row for row in schedule('list') if row['schedule']['id'] == 'clock')
            assert datetime.fromisoformat(row['last_claimed_at']) == clock_at, row
            assert row['last_outcome']['status'] == 'succeeded', row
            remove('clock')
            print('PASS the detached worker restores a stopped agent; concurrent ticks and worker restart do not replay')

            # Exact-second one-offs use the same real provider and worker.
            # Create through the worker in an explicit local offset, then prove the
            # model sees the prompt no earlier than that absolute instant.
            wait_for(lambda: ready(session_id), 'OMP not ready for one-time prompt')
            one_at = datetime.fromtimestamp(int(time.time()) + 3, timezone(timedelta(hours=3)))
            once_prompt = 'Owned one-time todo nudge.'
            call('create_schedule', {
                'id': 'once', 'at': one_at.isoformat(timespec='seconds'),
                'provider': 'omp', 'session_id': session_id,
                'cwd': str(directory / 'project'), 'tmux_session': 'owned-placement',
                'prompt': once_prompt,
            })
            assert schedule('start')['running']
            once_request = received(once_prompt, 1)[0]
            assert once_request['_owned_received_at'] >= one_at.timestamp(), 'One-off fired early'
            current = wait_for(lambda: ready(session_id), 'One-time reply did not finish')
            wait_for(lambda: f'OWNED_CRON_CONFIRMED_{once_request["_owned_number"]}' in
                     subprocess.check_output(tmux_control.physical_tmux(current) + ['capture-pane', '-p', '-t', current['pane']],
                                             env=env, text=True),
                     'One-time nudge reply was not rendered')
            schedule('stop')
            once_record = next(row for row in schedule('list') if row['schedule']['id'] == 'once')
            assert once_record['schedule']['enabled'] is False
            assert datetime.fromisoformat(once_record['last_claimed_at']) == one_at
            assert once_record['schedule']['tmux_session'] == 'owned-placement'
            assert once_record['last_outcome']['status'] == 'succeeded'
            once_history = schedule('history', '--id', 'once')
            assert datetime.fromisoformat(once_history[0]['scheduled_at']) == one_at
            assert schedule('enable', '--id', 'once', success=False).returncode != 0
            schedule('run-now', '--id', 'once', success=False)
            with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
                list(pool.map(lambda _: schedule('tick'), range(4)))
            assert schedule('start')['running']
            schedule('stop')
            assert schedule('history', '--id', 'once') == once_history
            received(once_prompt, 1)
            remove('once')
            print('PASS one-time worker todo: offset-aware exact time, rendered reply, completed once across restart')

            # An unclaimed one-off becomes overdue while the worker is down;
            # unlike cron, it is delivered once on the next worker start.
            late_at = datetime.fromtimestamp(int(time.time()) + 2, timezone.utc)
            late_prompt = 'Owned overdue todo nudge.'
            add('overdue', late_prompt, session_id, at=late_at.isoformat(timespec='seconds'))
            wait_for(lambda: time.time() >= late_at.timestamp() + 1,
                     'Owned one-off did not become overdue')
            assert schedule('start')['running']
            received(late_prompt, 1)
            wait_for(lambda: ready(session_id), 'Overdue nudge did not finish')
            schedule('stop')
            late_history = schedule('history', '--id', 'overdue')
            assert len(late_history) == 1 and late_history[0]['status'] == 'succeeded'
            assert datetime.fromisoformat(late_history[0]['scheduled_at']) == late_at
            assert schedule('start')['running']
            schedule('tick')
            schedule('stop')
            assert schedule('history', '--id', 'overdue') == late_history
            received(late_prompt, 1)
            remove('overdue')
            print('PASS overdue one-time CLI todo: one delivery after downtime, no replay on restart')

            # All schedules were removed, and the worker restarted twice.
            # History must retain actual durable identities, not connection handles.
            histories = {identifier: schedule('history', '--id', identifier)
                         for identifier in ('live', 'running', 'resume', 'missing',
                                            'fresh', 'recreate', 'server-recreate', 'clock', 'once', 'overdue')}
            for identifier, records in histories.items():
                assert len(records) == (2 if identifier == 'fresh' else 1), (identifier, records)
                for record in records:
                    assert record['id'] == identifier and record['provider'] == 'omp', record
                    assert record['occurrence'], record
                    assert record['finished_ms'] >= record['started_ms'] > 0, record
                    assert record['status'] == ('failed' if identifier == 'missing' else 'succeeded'), record
                    if identifier != 'clock':
                        assert record['scheduled_minute'] is None, record
                    if identifier not in ('missing', 'fresh'):
                        assert record['session_id'] == session_id, record
                        assert record['receipt']['session_id'] == session_id, record
                        assert record['receipt']['provider'] == 'omp', record
                    if identifier != 'missing':
                        receipt = record['receipt']
                        if identifier in ('live', 'running'):
                            assert receipt['placement'] == 'existing_live_agent', receipt
                        else:
                            assert receipt['tmux_session'] == (
                                'owned-fresh' if identifier == 'fresh' else 'owned-placement'), receipt
                            assert receipt['target'].startswith('$'), receipt
                            assert receipt['target'].split(':', 1)[0] != receipt['tmux_session'], receipt
                            assert receipt['placement'] == (
                                'existing_live_agent' if identifier in ('once', 'overdue') else 'managed'), receipt
            assert histories['missing'][0]['error'], histories['missing']
            assert histories['missing'][0]['session_id'] == missing
            assert {record['receipt']['session_id'] for record in histories['fresh']} == set(fresh_ids)
            assert all(record['session_id'] is None for record in histories['fresh'])
            assert histories['live'][0]['receipt']['tmux_session'] == 'owned-live'
            assert histories['resume'][0]['receipt']['tmux_session'] == 'owned-placement'
            assert datetime.fromisoformat(histories['clock'][0]['scheduled_at']) == clock_at
            assert len(schedule('history')) == sum(map(len, histories.values())) + reuse_runs
            print('PASS durable history preserves success, failure and fresh identities after removal/restart')
            print('SKIP native trust/question gating: loopback OMP fixture has no safe native trigger')
            with lock:
                assert not errors, errors
            rpc.close()
            rpc = None
        finally:
            release.set()
            # Only isolated state/socket is addressed, including failure cleanup.
            try:
                subprocess.run(cli + ['stop'], env=env, capture_output=True, timeout=15)
            finally:
                try:
                    if foreground is not None and foreground.poll() is None:
                        foreground.terminate()
                        foreground.wait(timeout=10)
                    if rpc is not None:
                        rpc.close()
                finally:
                    tmux_control.cleanup_servers(socket, env)
                    server.shutdown()
                    server.server_close()
                    thread.join(timeout=5)


if __name__ == '__main__':
    main()
