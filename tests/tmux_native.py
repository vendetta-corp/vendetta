#!/usr/bin/env python3
"""Native Agents-tab smoke with real OMP and owned loopback model traffic.

Run: python3 tests/tmux_native.py --binary target/release/muxscope --omp /path/to/omp
No provider credentials, Telegram, production sockets, or synthetic output proof.
"""
import argparse
import fcntl
import http.server
import json
import os
from pathlib import Path
import pty
import select
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time

import tmux_mcp

ROOT = Path(__file__).resolve().parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=tmux_mcp.BINARY)
    parser.add_argument('--omp', default=shutil.which('omp'))
    args = parser.parse_args()
    assert args.omp, 'Install OMP or pass --omp /path/to/omp'
    tmux_mcp.BINARY = args.binary.resolve()
    omp = str(Path(args.omp).resolve())
    requests, errors = [], []
    long_reply = '\n'.join(f'OWNED_OMP_SCROLL_{number:03d} real model response line.' for number in range(180))

    class Model(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_POST(self):
            try:
                assert self.path == '/v1/chat/completions', self.path
                request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
                requests.append(request)
                reply = long_reply if len(requests) == 1 else f'OWNED_BACKGROUND_REPLY_{len(requests)}'
                self.send_response(200)
                self.send_header('Content-Type', 'text/event-stream')
                self.end_headers()
                for line in reply.splitlines(keepends=True):
                    chunk = {'id': 'owned-native', 'object': 'chat.completion.chunk', 'created': 1,
                             'model': 'fixture', 'choices': [{'index': 0, 'delta': {'content': line},
                                                            'finish_reason': None}]}
                    self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                    self.wfile.flush()
                    time.sleep(.01)
                chunk['choices'] = [{'index': 0, 'delta': {}, 'finish_reason': 'stop'}]
                self.wfile.write(('data: ' + json.dumps(chunk) + '\n\ndata: [DONE]\n\n').encode())
                self.wfile.flush()
            except Exception as error:
                errors.append(repr(error))
                raise

    with tempfile.TemporaryDirectory(prefix='muxscope-native-') as temporary:
        root = Path(temporary)
        for name in ('agent', 'project', 'state', 'data', 'cache', 'config', 'sessions', 'bin'):
            (root / name).mkdir()
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        (root / 'agent/config.yml').write_text('startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (root / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': f'http://127.0.0.1:{server.server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{'id': 'fixture', 'name': 'Owned native fixture',
                'reasoning': False, 'input': ['text'],
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 8192}]}}}))
        command = [omp, '--session-dir', str(root / 'sessions'), '--no-extensions', '--no-skills',
                   '--no-rules', '--no-lsp', '--no-title', '--tools', 'read', '--thinking', 'off',
                   '--system-prompt', 'Owned loopback fixture.', '-e', str(ROOT / 'integrations/omp.ts'),
                   '--provider', 'openai', '--model', 'fixture']
        launch_log = root / 'launches.jsonl'
        wrapper = root / 'bin/omp'
        wrapper.write_text(f'#!{sys.executable}\nimport json, os, sys\n'
            f'with open({str(launch_log)!r}, "a") as file:\n'
            '    file.write(json.dumps({"pid": os.getpid(), "argv": sys.argv[1:], '
            '"literal": os.environ.get("OWNED_LITERAL"), "removed": os.environ.get("OWNED_REMOVED"), '
            '"wayland": os.environ.get("WAYLAND_DISPLAY"), '
            '"pane": os.environ["TMUX_PANE"], "tmux": os.environ["TMUX"]}) + "\\n")\n'
            f'os.execv({omp!r}, {command!r} + sys.argv[1:])\n')
        wrapper.chmod(0o700)
        real_tmux = shutil.which('tmux')
        assert real_tmux
        (root / 'bin/tmux').write_text('#!/bin/sh\nexec ' + shlex.join([real_tmux, '-f', '/dev/null']) + ' "$@"\n')
        (root / 'bin/tmux').chmod(0o700)
        env = dict(os.environ)
        for name in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE', 'MUXSCOPE_SESSION_PROFILE',
                     'OWNED_LITERAL', 'OWNED_REMOVED'):
            env.pop(name, None)
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), XDG_STATE_HOME=str(root / 'state'),
                   XDG_DATA_HOME=str(root / 'data'), XDG_CACHE_HOME=str(root / 'cache'),
                   XDG_CONFIG_HOME=str(root / 'config'), TERM='xterm-256color',
                   PATH=str(root / 'bin') + os.pathsep + env['PATH'])
        config = root / 'chooser.toml'
        config.write_text('view = "all"\nicons = "text"\nexpand = "panes"\nrefresh_ms = 250\n'
                          'confirm_jumps = true\n[preview]\nenabled = false\n')
        socket = str(root / 'tmux.sock')
        prefix = [str(root / 'bin/tmux'), '-S', socket]
        clients = []
        client_output = {}
        rpc = None

        def tmux(*arguments):
            return subprocess.check_output(prefix + list(arguments), env=env, text=True, timeout=10).strip()

        def drain():
            for process, master, slave in clients:
                while select.select([master], [], [], 0)[0]:
                    try:
                        chunk = os.read(master, 65536)
                        if not chunk:
                            break
                        client_output[master].extend(chunk)
                        del client_output[master][:-262144]
                    except OSError:
                        break

        def wait(predicate, description, timeout=40):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline:
                drain()
                assert not errors, errors
                value = predicate()
                if value:
                    return value
                time.sleep(.05)
            raise AssertionError(description)

        def attach(project):
            master, slave = pty.openpty()
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 140, 0, 0))
            def terminal():
                os.setsid()
                fcntl.ioctl(0, termios.TIOCSCTTY, 0)
            process = subprocess.Popen(prefix + ['attach-session', '-t', '=' + project],
                                       env=env, stdin=slave, stdout=slave, stderr=slave,
                                       preexec_fn=terminal)
            clients.append((process, master, slave))
            client_output[master] = bytearray()
            tty = os.ttyname(slave)
            wait(lambda: tty in tmux('list-clients', '-F', '#{client_name}').splitlines(), 'Client did not attach')
            return tty, master

        def location(client):
            rows = tmux('list-clients', '-F',
                        '#{client_name}\x1f#{client_session}:#{window_id}.#{pane_id}:#{window_zoomed_flag}')
            return next(row.split('\x1f', 1)[1] for row in rows.splitlines()
                        if row.split('\x1f', 1)[0] == client)

        def call(name, arguments=None):
            result = rpc.request('tools/call', {'name': name, 'arguments': arguments or {}})
            assert not result.get('isError'), result
            return result['structuredContent']

        def ready(receipt):
            return next((a for a in call('list_agents')['agents']
                         if f'{a["tmux_session_id"]}:{a["window"]}.{a["pane"]}' == receipt['target']
                         and a['server_key'] == receipt['server_key']
                         and a['state'] in ('idle', 'input') and a.get('session_id')), None)

        def launch():
            receipt = call('create_agent', {'provider': 'omp', 'project': 'native-project',
                                           'cwd': str(root / 'project')})
            assert tmux_mcp.physical_tmux(receipt)[-1] == socket
            assert receipt['tmux_session_id'] == project_session
            assert tmux('display-message', '-p', '-t', receipt['pane'],
                        '#{session_name}:#{window_index}') == 'native-project:0'
            owner = tmux('show-options', '-wqv', '-t', receipt['pane'], '@muxscope_agents')
            metadata = json.loads(tmux('show-options', '-pqv', '-t', receipt['pane'], '@muxscope_launch'))
            assert owner.startswith('v1-') and metadata['owner'] == owner, metadata
            agent = wait(lambda: ready(receipt), 'Real managed OMP did not become ready')
            assert metadata['pid'] == agent['pid'] and metadata['start'] == tmux_mcp.process_start(agent['pid'])
            return receipt, agent

        def capture(pane, history=False):
            return tmux('capture-pane', '-p', *(['-S', '-'] if history else []), '-t', pane)

        def open_agent(receipt, client):
            # Search is the production chooser path; native pane IDs disambiguate agents.
            tmux('respawn-pane', '-k', '-t', chooser, str(tmux_mcp.BINARY), '--socket', socket,
                 '--client', client, '--config', str(config))
            # Agent rows show their titles; the search below matches the exact pane ID.
            wait(lambda: 'MUXSCOPE' in capture(chooser) and 'native-project' in capture(chooser),
                 'Chooser did not discover the target native project:\n' + capture(chooser))
            tmux('send-keys', '-t', chooser, '/')
            tmux('send-keys', '-t', chooser, '-l', '--', receipt['pane'])
            tmux('send-keys', '-t', chooser, 'Enter', 'End', 'Enter')
            expected = f'native-project:{receipt["window"]}.{receipt["pane"]}'
            wait(lambda: location(client).rsplit(':', 1)[0] == expected,
                 'Chooser failed exact native open: ' + expected + '\n' + capture(chooser))
            assert (tmux('display-message', '-p', '-t', receipt['pane'], '#{window_zoomed_flag}') == '1'
                    or len(tmux('list-panes', '-t', receipt['window'], '-F', '#{pane_id}').splitlines()) == 1), \
                'Selected multi-pane agent was not zoomed'
            assert tmux('display-message', '-p', '-t', receipt['pane'], '#{pane_pid}') == str(
                json.loads(tmux('show-options', '-pqv', '-t', receipt['pane'], '@muxscope_launch'))['pid'])

        def topology(receipts):
            assert set(tmux('list-sessions', '-F', '#{session_name}').splitlines()) == {
                'native-project', 'chooser-home'}
            windows = tmux('list-windows', '-t', '=native-project', '-F', '#{window_id}').splitlines()
            assert set(windows) == {user_window, editor_window, receipts[0]['window']}, windows
            assert tmux('show-options', '-wqv', '-t', user_window, '@muxscope_agents') == ''
            assert tmux('display-message', '-p', '-t', user_pane, '#{pane_pid}') == user_pid
            assert tmux('display-message', '-p', '-t', editor_pane, '#{pane_pid}') == editor_pid
            assert tmux('display-message', '-p', '-t', user_window, '#{window_name}') == 'Agents'
            assert tmux('display-message', '-p', '-t', user_window, '#{window_index}') != '0'
            assert not tmux('show-options', '-qv', '-t', project_session, '@muxscope_storage')
            assert not tmux('list-windows', '-a', '-f', '#{!=:#{@muxscope_projection},}', '-F', '#{window_id}')
            assert set(tmux('list-clients', '-F', '#{client_name}').splitlines()) == {client, other}
            for receipt in receipts:
                assert tmux('display-message', '-p', '-t', receipt['pane'],
                            '#{session_name}:#{window_index}:#{window_name}') == 'native-project:0:Agents'
                assert tmux('display-message', '-p', '-t', receipt['pane'], '#{pane_start_command}').find('attach-session') == -1

        try:
            user_pane = tmux('new-session', '-d', '-s', 'native-project', '-n', 'Agents',
                             '-x', '140', '-y', '40', '-P', '-F', '#{pane_id}', '/bin/sleep', '600')
            project_session, user_window, user_pid = tmux('display-message', '-p', '-t', user_pane,
                '#{session_id}\t#{window_id}\t#{pane_pid}').split('\t')
            assert tmux('display-message', '-p', '-t', user_pane, '#{window_index}') == '0'
            editor_pane = tmux('new-window', '-d', '-t', '=native-project:', '-n', 'editor',
                               '-P', '-F', '#{pane_id}', '/bin/sleep', '600')
            editor_window, editor_pid = tmux('display-message', '-p', '-t', editor_pane,
                                            '#{window_id}\t#{pane_pid}').split('\t')
            tmux('set-option', '-g', 'mouse', 'on')
            tmux('set-option', '-g', 'history-limit', '10000')
            tmux('set-option', '-g', 'prefix', 'C-b')
            tmux('set-hook', '-g', 'client-session-changed[7]', 'set-option -g @owned-user-hook yes')
            user_hook = tmux('show-hooks', '-g', 'client-session-changed[7]')
            chooser = tmux('new-session', '-d', '-s', 'chooser-home', '-n', 'chooser', '-x', '140', '-y', '40',
                           '-P', '-F', '#{pane_id}', '/bin/sleep', '600')
            tmux('set-option', '-p', '-t', chooser, 'remain-on-exit', 'on')
            client, client_fd = attach('native-project')
            other, _ = attach('chooser-home')
            initial = location(client), location(other)
            literal = 'session-specific \' quote\nline two = $(not-executed) #{pane_id}'
            tmux('set-environment', '-g', 'OWNED_LITERAL', 'global value must not win')
            tmux('set-environment', '-t', project_session, 'OWNED_LITERAL', literal)
            tmux('set-environment', '-g', 'OWNED_REMOVED', 'remove before second')
            # A display-less attach (SSH from a phone) removes the session's display;
            # agents still run on this desktop and keep its clipboard.
            tmux('set-environment', '-g', 'WAYLAND_DISPLAY', 'owned-wayland')
            tmux('set-environment', '-t', project_session, '-r', 'WAYLAND_DISPLAY')
            with (root / 'mcp.log').open('wb') as log:
                rpc = tmux_mcp.Rpc(socket, env, log, drain, config)
                rpc.initialize()
                first, agent = launch()
                assert (location(client), location(other)) == initial, 'Background create stole client focus'
                launched = [json.loads(line) for line in launch_log.read_text().splitlines()]
                assert launched[0]['literal'] == literal and launched[0]['removed'] == 'remove before second'
                assert launched[0]['wayland'] == 'owned-wayland', 'Launch lost the desktop display'
                open_agent(first, client)
                selected = location(client), location(other)
                tmux('set-environment', '-gu', 'OWNED_REMOVED')
                second, background = launch()
                assert first['window'] == second['window'] and first['pane'] != second['pane']
                assert location(client).rsplit(':', 1)[0] == selected[0].rsplit(':', 1)[0] and location(other) == selected[1], \
                    'Background split stole selection'
                assert tmux('display-message', '-p', '-t', first['pane'], '#{window_zoomed_flag}') == '1', \
                    'Background split exposed panes instead of preserving the selected fullscreen agent'
                launched = [json.loads(line) for line in launch_log.read_text().splitlines()]
                assert launched[1]['literal'] == literal and launched[1]['removed'] is None
                for receipt in (first, second):
                    start_command = tmux('display-message', '-p', '-t', receipt['pane'], '#{pane_start_command}')
                    assert 'not-executed' not in start_command and 'global value must not win' not in start_command, \
                        'Captured environment leaked into pane_start_command'
                assert tmux('show-environment', '-t', project_session, 'OWNED_LITERAL') == 'OWNED_LITERAL=' + literal
                assert tmux('show-environment', '-g', 'OWNED_LITERAL') == 'OWNED_LITERAL=global value must not win'
                assert tmux('show-options', '-gqv', 'mouse') == 'on'
                assert tmux('show-options', '-gqv', 'prefix') == 'C-b'
                assert int(tmux('display-message', '-p', '-t', first['pane'], '#{history_limit}')) >= 10000
                topology([first, second])
                wait(lambda: call('read_agent', {'id': agent['id'], 'check_input': True}).get('input_ready'),
                     'Real OMP input bridge not ready')
                prompt = 'Render the owned long scrolling response once.'
                assert call('send_message', {'id': agent['id'], 'text': prompt})['submitted']
                wait(lambda: len(requests) == 1 and 'OWNED_OMP_SCROLL_179' in capture(first['pane'], history=True),
                     'Real OMP did not render its loopback response')
                wait(lambda: ready(first), 'OMP did not finish its long response')
                user = next(message['content'] for message in reversed(requests[0]['messages']) if message['role'] == 'user')
                assert prompt in (user if isinstance(user, str) else json.dumps(user)), user
                first_pid, first_start = agent['pid'], tmux_mcp.process_start(agent['pid'])
                oldest = 'OWNED_OMP_SCROLL_000'
                assert oldest not in capture(first['pane']), 'Long response did not overflow the visible terminal'
                # Real xterm wheel input enters normal tmux copy-mode or the provider's own scroll UI.
                bottom_screen = capture(first['pane'])
                os.write(client_fd, b'\x1b[<64;20;10M' * 8)
                def wheel_scrolled():
                    if tmux('display-message', '-p', '-t', first['pane'], '#{pane_in_mode}') == '1':
                        return int(tmux('display-message', '-p', '-t', first['pane'], '#{scroll_position}') or '0') > 0
                    screen = capture(first['pane'])
                    return screen != bottom_screen and 'OWNED_OMP_SCROLL_' in screen and 'OWNED_OMP_SCROLL_179' not in screen
                wait(wheel_scrolled, 'Normal wheel input did not scroll real OMP output')
                wheel_mode = tmux('display-message', '-p', '-t', first['pane'], '#{pane_in_mode}')
                print('OMP wheel surface:', 'tmux copy-mode' if wheel_mode == '1' else 'provider fullscreen UI')
                if wheel_mode == '1':
                    tmux('send-keys', '-t', first['pane'], '-X', 'cancel')
                # Independent terminal-history proof: provider-internal scrolling alone is not enough.
                history = tmux('capture-pane', '-p', '-S', '-', '-E', '-1', '-t', first['pane'])
                assert int(tmux('display-message', '-p', '-t', first['pane'], '#{history_size}')) > 0, \
                    'Real OMP has no terminal scrollback; fullscreen provider scroll is not sufficient'
                assert oldest in history, ('Real OMP output is absent from native terminal history; '
                    'provider fullscreen scrolling is not terminal scrollback', history)
                drain()
                client_output[client_fd].clear()
                os.write(client_fd, b'\x02[')
                wait(lambda: tmux('display-message', '-p', '-t', first['pane'], '#{pane_in_mode}') == '1',
                     'Normal tmux prefix/copy-mode is unavailable')
                tmux('send-keys', '-t', first['pane'], '-X', 'history-top')
                # Startup text can precede output; search through copy-mode, not a synthetic print.
                tmux('send-keys', '-t', first['pane'], '-X', 'search-forward', oldest)
                # Observe fresh output on the attached terminal, not the application's
                # base screen (capture-pane may return that even during copy-mode).
                wait(lambda: oldest.encode() in client_output[client_fd],
                     'Copy-mode did not render oldest real OMP output to the attached client', timeout=5)
                assert int(tmux('display-message', '-p', '-t', first['pane'], '#{scroll_position}') or '0') > 0
                tmux('send-keys', '-t', first['pane'], '-X', 'cancel')
                open_agent(second, client)
                open_agent(first, client)
                assert tmux_mcp.process_start(first_pid) == first_start, 'Switching restarted OMP'
                assert oldest in tmux('capture-pane', '-p', '-S', '-', '-E', '-1', '-t', first['pane']), \
                    'Agent switching discarded native scrollback'
                tmux('switch-client', '-c', other, '-t', '=native-project')
                open_agent(second, client)
                assert location(other) == location(client), 'Same-session clients must share native active pane and zoom'
                tmux('switch-client', '-c', other, '-t', '=chooser-home')
                open_agent(first, client)
                focus = location(client), location(other)
                assert call('send_message', {'id': background['id'], 'text': 'Owned background continuation.'})['submitted']
                wait(lambda: len(requests) == 2 and 'OWNED_BACKGROUND_REPLY_2' in capture(second['pane'], history=True),
                     'Background OMP stopped when unselected')
                assert (location(client), location(other)) == focus, 'Background output stole focus'
                tmux('switch-client', '-c', client, '-t', '=chooser-home')
                topology([first, second])
                open_agent(first, client)
                assert oldest in capture(first['pane'], history=True)
                assert tmux('show-hooks', '-g', 'client-session-changed[7]') == user_hook
                assert call('close_agent', {'id': background['id']})['terminated']
                assert call('close_agent', {'id': agent['id']})['terminated']
                wait(lambda: not call('list_agents')['agents'], 'Final exit left a ghost managed agent')
                archived = wait(lambda: next((entry for entry in call('list_history')['entries']
                    if entry['session_id'] == agent['session_id'] and entry['exited']), None),
                    'Final exit did not retain resumable history')
                assert set(tmux('list-sessions', '-F', '#{session_name}').splitlines()) == {'native-project', 'chooser-home'}
                assert set(tmux('list-windows', '-t', '=native-project', '-F', '#{window_id}').splitlines()) == {user_window, editor_window}, \
                    'Final agent exit left a dead Agents tab'
                resumed = call('resume_agent', {'id': archived['id']})
                restored = wait(lambda: ready(resumed), 'Final agent could not resume')
                resumed = {**resumed, **{key: restored[key] for key in ('pane', 'window', 'tmux_session_id')}}
                assert restored['session_id'] == agent['session_id'] and restored['pid'] != first_pid
                assert resumed['window'] != first['window'] and resumed['tmux_session_id'] == project_session
                open_agent(resumed, client)
                assert call('send_message', {'id': restored['id'], 'text': 'Owned native resumed continuation.'})['submitted']
                wait(lambda: len(requests) == 3 and 'OWNED_BACKGROUND_REPLY_3' in capture(resumed['pane'], history=True),
                     'Resumed OMP did not continue its actual conversation')
                assert oldest in json.dumps(requests[2]['messages']), 'Resume lost the real model transcript'
                topology([resumed])
                rpc.close()
                rpc = None
                print('PASS native index0 Agents, named-window collision, environment, exact zoomed switching, '
                      'real OMP mouse/copy-mode history, background execution, explicit shared multi-client selection, '
                      'ordinary tabs, stable PID, pinned tabs without projections, final exit and resume')
        finally:
            if rpc is not None and rpc.process.poll() is None:
                rpc.process.terminate()
                rpc.process.wait(timeout=5)
            for process, master, slave in clients:
                if process.poll() is None:
                    subprocess.run(prefix + ['detach-client', '-t', os.ttyname(slave)], env=env, capture_output=True)
                    process.wait(timeout=5)
                os.close(master)
                os.close(slave)
            tmux_mcp.cleanup_servers(socket, env)
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)


if __name__ == '__main__':
    main()
