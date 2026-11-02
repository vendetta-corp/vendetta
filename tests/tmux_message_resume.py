#!/usr/bin/env python3
"""Exercise owned topic resume, steering, and General-chat Master startup."""
import argparse
import http.server
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile
import threading
import time

import plugin_smoke
import tmux_mcp

ROOT = Path(__file__).resolve().parents[1]
TEST = 'router::tests::router_resume_owned_control_smoke'


def wait_for(predicate, description, timeout=40):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = predicate()
        if value:
            return value
        time.sleep(.05)
    raise AssertionError(description)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=tmux_mcp.BINARY)
    parser.add_argument('--test-binary', type=Path)
    parser.add_argument('--omp', default=shutil.which('omp'))
    args = parser.parse_args()
    assert args.omp, 'OMP must be installed'
    real_tmux = shutil.which('tmux')
    assert real_tmux, 'tmux must be installed'
    unit_binary = plugin_smoke.test_binary(args.test_binary, TEST)
    tmux_mcp.BINARY = args.binary.resolve()
    requests = []

    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            assert self.path == '/v1/chat/completions', self.path
            requests.append(json.loads(self.rfile.read(int(self.headers['Content-Length']))))
            reply = f'OWNED_RESUME_CONFIRMED_{len(requests)}'
            if len(requests) == 4:
                (root / 'queue-held').write_text('ready')
                wait_for(lambda: (root / 'queue-release').exists(), 'Queue was not submitted', timeout=30)
                assert len(requests) == 4, 'Queue interrupted the held response'
            number = len(requests)
            if number == 6:
                (root / 'progress-held').write_text('ready')
                wait_for(lambda: (root / 'progress-start').exists(), 'Progress baseline was not checked')
            elif number in (7, 8):
                wait_for(lambda: (root / f'progress-release-{number - 6}').exists(),
                         'Commentary was not delivered')
            elif number in (10, 11):
                wait_for(lambda: (root / f'steer-release-{number - 9}').exists(),
                         'Steering commentary was not delivered')
            elif number == 13:
                wait_for(lambda: (root / 'master-progress-release').exists(),
                         'First Master commentary was not delivered')
            self.send_response(200)
            self.send_header('Content-Type', 'text/event-stream')
            self.end_headers()
            deltas = [({'role': 'assistant', 'content': reply}, None), ({}, 'stop')]
            if number == 11:
                deltas[0][0]['reasoning_content'] = 'Owned final reasoning 11.'
            if number in (6, 7, 8, 9, 10, 12):
                deltas = [({'role': 'assistant', 'content': f'Owned commentary {number}.',
                            'reasoning_content': f'Owned reasoning {number}.',
                            'tool_calls': [{'index': 0, 'id': f'owned-read-{number}',
                                            'type': 'function', 'function': {
                                                'name': 'read', 'arguments': json.dumps({
                                                    'path': str(root / 'project/fixture.txt'),
                                                    'i': 'Reading owned smoke input'})}}]}, None),
                          ({}, 'tool_calls')]
            for delta, finish in deltas:
                chunk = {'id': 'owned', 'object': 'chat.completion.chunk', 'created': 1,
                         'model': 'fixture', 'choices': [{'index': 0, 'delta': delta,
                                                         'finish_reason': finish}]}
                self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                self.wfile.flush()
            self.wfile.write(b'data: [DONE]\n\n')
            self.wfile.flush()

    with tempfile.TemporaryDirectory(prefix='muxscope-message-resume-', dir='/tmp') as temporary:
        root = Path(temporary)
        for name in ('agent', 'project', 'master-project', 'state', 'data', 'cache', 'config', 'sessions', 'bin'):
            (root / name).mkdir()
        (root / 'project/fixture.txt').write_text('Owned synthetic commentary fixture.\n')
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        (root / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (root / 'agent/models.yml').write_text(json.dumps({'providers': {'muxscope-smoke': {
            'baseUrl': f'http://127.0.0.1:{server.server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{
                'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text'],
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 8192,
            }],
        }}}))
        omp_command = [args.omp, '--session-dir', str(root / 'sessions'), '--no-extensions',
                       '--no-skills', '--no-rules', '--no-lsp', '--no-title', '--tools', 'read',
                       '--thinking', 'off', '--approval-mode', 'write',
                       '--system-prompt', 'Owned loopback fixture.',
                       '-e', str(ROOT / 'integrations/omp.ts'),
                       '--provider', 'muxscope-smoke', '--model', 'fixture']
        for name, command in [('omp', omp_command), ('tmux', [real_tmux, '-f', '/dev/null'])]:
            wrapper = root / 'bin' / name
            wrapper.write_text('#!/bin/sh\nexec ' + shlex.join(command) + ' "$@"\n')
            wrapper.chmod(0o700)
        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE'):
            env.pop(key, None)
        # The worker of a smoke serves tmux here too, so every process shares its runtime.
        (root / 'runtime').mkdir(mode=0o700, exist_ok=True)
        env.update(XDG_RUNTIME_DIR=str(root / 'runtime'))
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), XDG_STATE_HOME=str(root / 'state'),
                   XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'),
                   XDG_CONFIG_HOME=str(root / 'config'), TERM='xterm-256color',
                   PATH=str(root / 'bin') + os.pathsep + env['PATH'])
        socket = str(root / 'tmux.sock')
        tmux = [str(root / 'bin/tmux'), '-S', socket]
        project = 'muxscope-message-resume'

        def pane_location(pane, transport=None):
            return subprocess.check_output((transport or tmux) + [
                'display-message', '-p', '-t', pane,
                '#{socket_path}\t#{session_id}\t#{session_name}\t#{session_attached}\t#{pane_pid}'],
                env=env, text=True).strip().split('\t')

        def assert_managed(agent, logical_project):
            transport = tmux_mcp.physical_tmux(agent)
            actual_socket, session, name, attached, pid = pane_location(agent['pane'], transport)
            assert actual_socket == transport[-1] == socket and name == logical_project, agent
            assert attached == '0', (name, attached)
            assert agent['project'] == logical_project, agent
            owner = subprocess.check_output(transport + [
                'show-options', '-wqv', '-t', agent['pane'], '@muxscope_agents'],
                env=env, text=True).strip()
            metadata = json.loads(subprocess.check_output(transport + [
                'show-options', '-pqv', '-t', agent['pane'], '@muxscope_launch'],
                env=env, text=True))
            assert owner.startswith('v1-') and metadata['owner'] == owner, metadata
            assert metadata['project'] == logical_project and metadata['pid'] == int(pid), metadata
            start = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]
            assert metadata['start'] == start, metadata
            return actual_socket
        rpc = None
        try:
            subprocess.run(tmux + ['new-session', '-d', '-s', project, '-x', '140', '-y', '40',
                                   '-c', str(root / 'project'), '/bin/sleep', '300'], env=env, check=True)
            hook_fixture = root / 'native_hook.py'
            hook_done = root / 'native_hook.done'
            hook_fixture.write_text(
                'import ctypes, json, os, subprocess, sys\nfrom pathlib import Path\n'
                'ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)\n'
                'subprocess.run([sys.argv[1], "hook", "--provider", "codex"], '
                'input=json.dumps({"session_id":"owned-hook-location","hook_event_name":"SessionStart"}), '
                'text=True, env={**os.environ, "CODEX_THREAD_ID":"owned-hook-location"}, check=True)\n'
                'Path(sys.argv[2]).write_text("done")\n')
            # The hook records its pane through the worker's tmux host.
            tmux_mcp.ensure_tmux_host(socket, env)
            hook_pane = subprocess.check_output(tmux + [
                'new-window', '-d', '-P', '-F', '#{pane_id}', '-t', f'{project}:7',
                '-n', 'hook-fixture', '-c', str(root / 'project'), '--', sys.executable,
                str(hook_fixture), str(tmux_mcp.BINARY), str(hook_done)], env=env, text=True).strip()
            wait_for(hook_done.exists, 'Owned native hook did not finish')
            wait_for(lambda: hook_pane not in subprocess.check_output(
                tmux + ['list-panes', '-a', '-F', '#{pane_id}'], env=env, text=True).splitlines(),
                'Owned hook fixture did not exit')
            records = [entry for path in (root / 'state/muxscope/history').glob('*.json')
                       for entry in json.loads(path.read_text())
                       if entry.get('session_id') == 'owned-hook-location']
            assert len(records) == 1, records
            assert (records[0]['pane'], records[0]['project'], records[0]['tab']) == (
                hook_pane, project, '7: hook-fixture'), records
            print('PASS native hook records its exact inactive pane, not the active window')
            panes = [subprocess.check_output(tmux + [
                'new-window', '-d', '-P', '-F', '#{pane_id}', '-t', f'{project}:{index}',
                '-c', str(root / 'project'), str(root / 'bin/omp')], env=env, text=True).strip()
                for index in (2, 3)]
            with (root / 'mcp.log').open('wb') as errors:
                rpc = tmux_mcp.Rpc(socket, env, errors, lambda: None)
                rpc.initialize()

                def call(name, arguments=None):
                    result = rpc.request('tools/call', {'name': name, 'arguments': arguments or {}})
                    assert not result.get('isError'), result
                    return json.loads(result['content'][0]['text'])

                def ready(pane):
                    return next((a for a in call('list_agents')['agents']
                                 if a['pane'] == pane and a['state'] in ('idle', 'input')), None)

                for index, pane in enumerate(panes, 1):
                    agent = wait_for(lambda: ready(pane), 'Owned OMP did not become ready')
                    assert agent['project'] == project, agent
                    assert pane_location(pane)[2] == project, 'Manual OMP moved out of its project'
                    wait_for(lambda: call('read_agent', {
                        'id': agent['id'], 'lines': 1, 'check_input': True}).get('input_ready'),
                        'Owned OMP input bridge did not become ready')
                    result = call('send_message', {'id': agent['id'],
                                                  'text': f'Seed owned conversation {index}.'})
                    assert result['submitted'], result
                    wait_for(lambda: len(requests) == index, 'Owned seed was not submitted')
                    wait_for(lambda: ready(pane), 'Owned seed did not finish')
                    assert pane_location(pane)[2] == project, 'Messaging moved a live manual agent'
                agents = call('list_agents')['agents']
                identities = [next(a['session_id'] for a in agents if a['pane'] == pane) for pane in panes]
                assert all(identities) and identities[0] != identities[1]
                original = {entry['session_id']: entry['tab'] for entry in call('list_history')['entries']
                            if entry['session_id'] in identities}
                assert original.keys() == set(identities), original
                assert [original[identity].split(':', 1)[0] for identity in identities] == ['2', '3'], original
                prompt = 'Resume only this owned conversation. Literal #{pane_id}; once.'
                smoke_env = {**env, 'MUXSCOPE_RESUME_SMOKE_SOCKET': socket,
                             'MUXSCOPE_RESUME_SMOKE_STATE': str(root / 'router-state.json'),
                             'MUXSCOPE_RESUME_SMOKE_PROMPT': prompt,
                             'MUXSCOPE_RESUME_SMOKE_REPLY': 'OWNED_RESUME_CONFIRMED_3',
                             'MUXSCOPE_RESUME_SMOKE_SESSION_IDS': json.dumps(identities),
                             'MUXSCOPE_RESUME_SMOKE_TARGET_SESSION_ID': identities[0],
                             'MUXSCOPE_RESUME_SMOKE_REBOOT': '1',
                             'MUXSCOPE_MASTER_START_SMOKE': '1'}
                # The test is the messaging plugin of an owned worker on this tmux socket. It
                # has no tmux access, so the driver restarts the owned server when asked.
                with (root / 'smoke.log').open('w+') as smoke_log:
                    smoke = plugin_smoke.Smoke(binary=tmux_mcp.BINARY, root=root, env=smoke_env,
                                               socket=socket, unit_binary=unit_binary, test=TEST,
                                               log=smoke_log)
                    try:
                        deadline = time.monotonic() + 150
                        while smoke.poll() is None:
                            assert time.monotonic() < deadline, 'Resume smoke timed out'
                            if (root / 'kill-tmux-server').exists() and not (root / 'tmux-server-killed').exists():
                                subprocess.run(tmux + ['kill-server'], env=env, check=True)
                                wait_for(lambda: subprocess.run(
                                    tmux + ['list-sessions'], env=env, capture_output=True).returncode != 0,
                                    'Owned tmux server did not shut down')
                                (root / 'tmux-server-killed').write_text('now')
                            time.sleep(.05)
                        result = smoke.wait(timeout=10)
                    finally:
                        smoke.stop()
                    print(smoke.output())
                    assert result == 0, smoke.output()
                wait_for(lambda: len(requests) >= 14, 'Master startup smoke did not finish')
                assert len(requests) == 14, 'An owned prompt or tool turn was replayed'
                user = next(m for m in reversed(requests[2]['messages']) if m['role'] == 'user')
                text = user['content']
                assert (text == prompt if isinstance(text, str) else
                        any(b.get('type') == 'text' and b.get('text') == prompt for b in text)), user
                queued = next(m for m in reversed(requests[4]['messages']) if m['role'] == 'user')['content']
                queued_text = [queued] if isinstance(queued, str) else [
                    block['text'] for block in queued if block.get('type') == 'text']
                assert queued_text == ['Owned Telegram queued follow-up.'], 'Queue became literal command text or steering'
                assert any(m['role'] == 'assistant' and 'OWNED_RESUME_CONFIRMED_4' in str(m['content'])
                           for m in requests[4]['messages']), 'Queue did not wait for the previous response'
                steer = next(m for m in reversed(requests[8]['messages']) if m['role'] == 'user')['content']
                steer_text = [steer] if isinstance(steer, str) else [
                    block['text'] for block in steer if block.get('type') == 'text']
                assert any(text.endswith('Owned Telegram running steer.')
                           and text.count('Owned Telegram running steer.') == 1
                           for text in steer_text), 'Running steer was lost or duplicated'
                all_live = call('list_agents')['agents']
                live = [agent for agent in all_live if agent['project'] == project]
                masters = [agent for agent in all_live if agent['project'] == 'muxscope-owned-master']
                assert len(masters) == 1, masters
                assert len(live) == 1 and live[0]['session_id'] == identities[0], live
                native_socket = assert_managed(live[0], project)
                assert assert_managed(masters[0], 'muxscope-owned-master') == native_socket
                assert masters[0]['tmux_session_id'] != live[0]['tmux_session_id']
                for index, expected in ((11, 'Owned General Master startup prompt.'),
                                        (13, 'Owned General Master reused prompt.')):
                    content = next(m for m in reversed(requests[index]['messages'])
                                   if m['role'] == 'user')['content']
                    texts = [content] if isinstance(content, str) else [
                        block['text'] for block in content if block.get('type') == 'text']
                    assert texts.count(expected) == 1 and sum(text.count(expected) for text in texts) == 1, \
                        'General prompt was changed or duplicated'
                master_cwd = subprocess.check_output(tmux_mcp.physical_tmux(masters[0]) + [
                    'display-message', '-p', '-t', masters[0]['pane'], '#{pane_current_path}'],
                    env=env, text=True).strip()
                assert master_cwd == str(root / 'master-project'), 'Master started in wrong directory'
                master_env = Path(f'/proc/{masters[0]["pid"]}/environ').read_bytes().split(b'\0')
                assert b'MUXSCOPE_MASTER_CWD=' + str(root / 'master-project').encode() in master_env
                wait_for(lambda: 'OWNED_RESUME_CONFIRMED_14' in subprocess.check_output(
                    tmux_mcp.physical_tmux(masters[0]) + ['capture-pane', '-p', '-t', masters[0]['pane']], env=env, text=True),
                    'Master did not render its General-chat reply')
                history = call('list_history')['entries']
                resumed = [entry for entry in history if entry['session_id'] == identities[0]]
                untouched = [entry for entry in history if entry['session_id'] == identities[1]]
                assert len(resumed) == 1 and not resumed[0]['exited'], resumed
                assert len(untouched) == 1 and untouched[0]['exited'], untouched
                assert resumed[0]['project'] == untouched[0]['project'] == project, history
                target = live[0]['pane']
                wait_for(lambda: 'OWNED_RESUME_CONFIRMED_11' in subprocess.check_output(
                    tmux_mcp.physical_tmux(live[0]) + ['capture-pane', '-p', '-t', target], env=env, text=True),
                    'Resumed OMP did not render the real model response')
                assert subprocess.run(tmux + ['has-session', '-t', '=' + project],
                                      env=env, capture_output=True).returncode == 0, \
                    'Topic restore did not recreate its native project session'
                assert subprocess.run(tmux + ['has-session', '-t', '=muxscope-owned-master'],
                                      env=env, capture_output=True).returncode == 0, \
                    'Master startup did not create its native project session'
                print('PASS real topic prompt after server restart: only selected conversation resumed, '
                      'same topic, exact prompt once, native project Agents tab, rendered reply')
                print('PASS real messaging router /queue: native OMP follow-up after completion, exact text once, final reply delivered')
                print('PASS real OMP commentary: no running placeholder, first update creates, second edits, final separate')
                print('PASS real running OMP steer: new reply bubble, subsequent edits target it, final separate')
                print('PASS General-chat Master: starts in configured directory, submits once, reuses live process')
                rpc.close()
                rpc = None
        finally:
            if rpc is not None:
                rpc.close()
            tmux_mcp.cleanup_servers(socket, env)
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)


if __name__ == '__main__':
    main()
