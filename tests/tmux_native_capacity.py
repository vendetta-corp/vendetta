#!/usr/bin/env python3
"""Isolated native placement capacity/failure atomicity; harmless executable, no model traffic.

Run: python3 tests/tmux_native_capacity.py --binary target/release/muxscope
This checks native tmux geometry, not OMP scrolling (see tmux_native.py).
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import tmux_mcp


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=tmux_mcp.BINARY)
    args = parser.parse_args()
    tmux_mcp.BINARY = args.binary.resolve()
    with tempfile.TemporaryDirectory(prefix='muxscope-native-capacity-') as temporary:
        root = Path(temporary)
        (root / 'bin').mkdir()
        launched = root / 'launched.jsonl'
        executable = root / 'bin/codex'
        executable.write_text(f'#!{sys.executable}\nimport json, os, pathlib, time\n'
            'pid = os.getpid()\n'
            'start = pathlib.Path("/proc/self/stat").read_text().rsplit(")", 1)[1].split()[19]\n'
            f'with open({str(launched)!r}, "a") as file:\n'
            '    file.write(json.dumps({"pid": pid, "start": start, "pane": os.environ["TMUX_PANE"], '
            '"literal": os.environ.get("OWNED_CAPACITY_LITERAL"), "unset": os.environ.get("OWNED_CAPACITY_UNSET")}) + "\\n")\n'
            'while True: time.sleep(1)\n')
        executable.chmod(0o700)
        env = dict(os.environ, TERM='xterm-256color', LANG='C', LC_ALL='C',
                   XDG_STATE_HOME=str(root / 'state'), XDG_CONFIG_HOME=str(root / 'config'),
                   PATH=str(root / 'bin') + os.pathsep + os.environ['PATH'])
        env.pop('TMUX', None)
        env.pop('TMUX_PANE', None)
        env.pop('OWNED_CAPACITY_LITERAL', None)
        env.pop('OWNED_CAPACITY_UNSET', None)
        socket = str(root / 'tmux.sock')
        prefix = ['tmux', '-S', socket]
        config = root / 'config.toml'
        config.write_text('')
        rpc = None

        def tmux(*args):
            return subprocess.check_output(prefix + list(args), env=env, text=True, timeout=10).strip()

        def records():
            return [json.loads(line) for line in launched.read_text().splitlines()] if launched.exists() else []

        def wait_count(count):
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                if len(records()) == count:
                    return
                time.sleep(.03)
            raise AssertionError(f'Expected {count} provider execs, got {records()}')

        def create(project, failure=False):
            result = rpc.request('tools/call', {'name': 'create_agent', 'arguments': {
                'provider': 'codex', 'cwd': str(root), 'project': project}})
            if failure:
                assert result.get('isError'), result
                return result
            assert not result.get('isError'), result
            receipt = result['structuredContent']
            assert tmux_mcp.physical_tmux(receipt)[-1] == socket
            assert tmux('display-message', '-p', '-t', receipt['pane'], '#{window_index}') == '0'
            return receipt

        try:
            ordinary = tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'capacity', '-n', 'editor',
                            '-x', '80', '-y', '24', '-P', '-F', '#{pane_id}', '/bin/sleep', '600')
            original = tmux('display-message', '-p', '-t', ordinary, '#{window_id}:#{pane_pid}')
            tmux('new-session', '-d', '-s', 'no-room', '/bin/sleep', '600')
            literal = "OWNED_SECRET_CANARY quoted ' value\nsecond line #{pane_id} $(false)"
            tmux('set-environment', '-g', 'OWNED_CAPACITY_LITERAL', 'global-default')
            tmux('set-environment', '-g', 'OWNED_CAPACITY_UNSET', 'global-present')
            tmux('set-environment', '-t', '=capacity', 'OWNED_CAPACITY_LITERAL', literal)
            tmux('set-environment', '-t', '=no-room', 'OWNED_CAPACITY_LITERAL', 'second-session')
            tmux('set-environment', '-r', '-t', '=no-room', 'OWNED_CAPACITY_UNSET')
            environment_before = tmux('show-environment', '-g')
            sessions_before = {name: tmux('show-environment', '-t', '=' + name)
                               for name in ('capacity', 'no-room')}
            with (root / 'mcp.log').open('wb') as log:
                rpc = tmux_mcp.Rpc(socket, env, log, lambda: None, config)
                rpc.initialize()
                first = create('capacity')
                wait_count(1)
                tmux('set-option', '-w', '-t', first['window'], 'window-size', 'manual')
                tmux('resize-window', '-t', first['window'], '-x', '80', '-y', '24')
                tmux('select-window', '-t', first['window'])
                for count in range(2, 33):
                    receipt = create('capacity')
                    wait_count(count)
                    assert receipt['window'] == first['window']
                    assert tmux('display-message', '-p', '-t', first['window'], '#{pane_id}:#{window_zoomed_flag}') == first['pane'] + ':1', \
                        'Background capacity launch changed selection or exposed split panes'
                    assert tmux('display-message', '-p', '-t', first['window'], '#{window_width}x#{window_height}') == '80x24'
                assert len(tmux('list-panes', '-t', first['window'], '-F', '#{pane_id}').splitlines()) == 32
                assert tmux('display-message', '-p', '-t', ordinary, '#{window_id}:#{pane_pid}') == original
                for record in records():
                    assert tmux_mcp.process_start(record['pid']) == record['start']
                    assert record['literal'] == literal and record['unset'] == 'global-present', record
                    assert 'OWNED_SECRET_CANARY' not in tmux('display-message', '-p', '-t', record['pane'], '#{pane_start_command}'), \
                        'Captured secret environment leaked into pane_start_command'
                    metadata = json.loads(tmux('show-options', '-pqv', '-t', record['pane'], '@muxscope_launch'))
                    assert metadata['pid'] == record['pid'] and metadata['start'] == record['start']
                tiny = create('no-room')
                wait_count(33)
                assert records()[-1]['literal'] == 'second-session' and records()[-1]['unset'] is None, records()[-1]
                assert 'second-session' not in tmux('display-message', '-p', '-t', tiny['pane'], '#{pane_start_command}')
                assert tmux('show-environment', '-g') == environment_before
                assert {name: tmux('show-environment', '-t', '=' + name)
                        for name in ('capacity', 'no-room')} == sessions_before
                tmux('set-option', '-w', '-t', tiny['window'], 'window-size', 'manual')
                tmux('resize-window', '-t', tiny['window'], '-x', '1', '-y', '1')
                assert tmux('display-message', '-p', '-t', tiny['window'], '#{window_width}x#{window_height}') == '1x1'
                before = tmux('list-panes', '-a', '-F', '#{session_id}:#{window_id}.#{pane_id}:#{pane_pid}')
                environment = tmux('show-environment', '-g')
                selected = tmux('display-message', '-p', '-t', first['window'], '#{pane_id}:#{window_zoomed_flag}')
                create('no-room', failure=True)
                assert tmux('list-panes', '-a', '-F', '#{session_id}:#{window_id}.#{pane_id}:#{pane_pid}') == before
                assert tmux('show-environment', '-g') == environment
                assert tmux('display-message', '-p', '-t', first['window'], '#{pane_id}:#{window_zoomed_flag}') == selected
                # A wrongly released gate is observable even if its process starts just after the error.
                time.sleep(.2)
                assert len(records()) == 33, 'Failed no-room launch executed a provider'
                literal_project = 'literal-#{pid};'
                named = create(literal_project)
                another = create(literal_project)
                wait_count(35)
                assert tmux('display-message', '-p', '-t', named['pane'], '#{session_name}') == literal_project
                assert named['tmux_session_id'] == another['tmux_session_id']
                assert named['window'] == another['window'] and named['pane'] != another['pane']
                rpc.close()
                rpc = None
                print('PASS 32 native agents at 80x24, selected fullscreen agent/PID preservation, '
                      'exact launch provenance, secret-safe literal target-session env and unset inheritance, '
                      'no-room failure atomicity and unreleased provider gate')
        finally:
            if rpc is not None and rpc.process.poll() is None:
                rpc.process.terminate()
                rpc.process.wait(timeout=5)
            tmux_mcp.cleanup_servers(socket, env)


if __name__ == '__main__':
    main()
