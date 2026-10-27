#!/usr/bin/env python3
"""Exercise native scheduling CLI/MCP on owned state and an absent tmux socket.

Run after the integration build: python3 tests/tmux_schedule_mcp.py --binary PATH.
No user agents, provider launches, model requests, or live schedules are used.
The only dispatch targets a nonexistent gemini conversation (launch unsupported).
"""
import argparse
import fcntl
from datetime import datetime, timedelta, timezone
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

import tmux_mcp


TOOLS = {
    'list_schedules', 'create_schedule', 'update_schedule', 'delete_schedule',
    'enable_schedule', 'disable_schedule', 'run_schedule', 'schedule_history',
    'scheduler_status', 'start_scheduler', 'stop_scheduler',
}


def atomic_state(path, value):
    temporary = path.with_suffix('.fixture')
    temporary.write_text(json.dumps(value))
    temporary.chmod(0o600)
    temporary.replace(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    args = parser.parse_args()
    tmux_mcp.BINARY = args.binary.resolve()
    assert tmux_mcp.BINARY.is_file(), tmux_mcp.BINARY
    with tempfile.TemporaryDirectory(prefix='muxscope-schedule-mcp-') as temporary:
        root = Path(temporary).resolve()
        project = root / 'project with spaces'
        project.mkdir()
        socket = str(root / 'absent.sock')
        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE'):
            env.pop(key, None)
        for key, name in [('XDG_STATE_HOME', 'state'), ('XDG_DATA_HOME', 'data'),
                          ('XDG_CONFIG_HOME', 'config'), ('XDG_CACHE_HOME', 'cache')]:
            (root / name).mkdir()
            env[key] = str(root / name)
        cli = [str(tmux_mcp.BINARY), '--socket', socket, 'schedule']
        state_dir = root / 'state/muxscope/schedules'
        state_file = state_dir / 'state.json'
        rpc = None

        def command(*arguments, success=True):
            result = subprocess.run(cli + list(arguments), env=env, capture_output=True,
                                    text=True, timeout=15)
            assert (result.returncode == 0) == success, (arguments, result.stdout, result.stderr)
            if success:
                return json.loads(result.stdout)
            assert not result.stdout, result.stdout
            return result.stderr

        def call(name, arguments=None, success=True):
            response = rpc.request('tools/call', {'name': name, 'arguments': arguments or {}})
            assert response.get('isError') is (not success), response
            if not success:
                return response['content'][0]['text']
            result = json.loads(response['content'][0]['text'])
            assert response['structuredContent'] == result, response
            assert isinstance(result, dict), 'MCP structuredContent must be an object'
            array_field = {'list_schedules': 'schedules', 'schedule_history': 'history',
                           'run_schedule': 'outcomes'}.get(name)
            if array_field:
                assert set(result) == {array_field}, result
                return result[array_field]
            return result

        def record():
            records = call('list_schedules')
            assert len(records) == 1, records
            return records[0]

        def unchanged_on_error(name, values):
            before = state_file.read_bytes()
            call(name, values, success=False)
            assert state_file.read_bytes() == before, (name, values)

        def config_cli(operation, config):
            arguments = [operation]
            for key, value in config.items():
                flag = '--' + key.replace('_', '-')
                if isinstance(value, bool):
                    if value:
                        arguments.append(flag)
                else:
                    arguments.extend([flag, str(value)])
            return command(*arguments)

        with (root / 'mcp.stderr').open('wb') as stderr:
            try:
                rpc = tmux_mcp.Rpc(socket, env, stderr, lambda: None)
                # Lifecycle: no controls may execute before initialization.
                response = rpc.receive(rpc.send('tools/call', {'name': 'start_scheduler'}))
                assert response['error']['code'] == -32000, response
                rpc.initialize()
                definitions = {tool['name']: tool for tool in rpc.request('tools/list')['tools']}
                assert TOOLS <= definitions.keys(), TOOLS - definitions.keys()
                for name in TOOLS:
                    definition = definitions[name]
                    assert definition['inputSchema']['additionalProperties'] is False
                    assert set(definition['annotations']) == {
                        'readOnlyHint', 'destructiveHint', 'idempotentHint', 'openWorldHint'}
                    if name in {'create_schedule', 'update_schedule', 'enable_schedule', 'run_schedule'}:
                        assert definition['annotations']['idempotentHint'] is False
                assert call('list_schedules') == []
                assert call('schedule_history') == []
                assert call('scheduler_status')['running'] is False
                assert call('stop_scheduler') == {'running': False}

                config = dict(id='owned-job', cron='0 0 29 2 *', provider='gemini',
                              session_id='owned-absent-conversation', cwd=str(project),
                              tmux_session='owned-placement', prompt='Never delivered: owned fixture')
                created = call('create_schedule', config)
                assert created == {**config, 'session_file': None, 'enabled': True}
                assert call('scheduler_status')['running'] is False  # no implicit start
                original = record()
                assert original['recovery_needed'] is False
                assert original['last_claimed_minute'] is None
                assert command('list') == [original]

                # Strict argument types, unknown fields, target modes and failure atomicity.
                invalid = [dict(cron='60 * * * *'), dict(new=True), dict(provider='shell'),
                           dict(session_id='agent-123-456-7'), dict(tmux_session='tmux-session-123-456-7'),
                           dict(cwd=str(root / 'missing')), dict(prompt=' '), dict(prompt='x\x1b'),
                           dict(new='true'), dict(session_file=None), dict(extra='unexpected'),
                           dict(cron='@daily'), dict(prompt='x' * 65537)]
                for changes in invalid:
                    unchanged_on_error('update_schedule', {**config, **changes})
                unchanged_on_error('create_schedule', config)
                unchanged_on_error('update_schedule', {**config, 'id': 'not-found'})
                unchanged_on_error('delete_schedule', {'id': 'not-found'})
                unchanged_on_error('schedule_history', {'id': ''})
                unchanged_on_error('create_schedule', {**config, 'id': 'x' * 257})
                for name in TOOLS:
                    unchanged_on_error(name, {'unexpected': True})
                missing_mode = {key: value for key, value in config.items() if key != 'session_id'}
                unchanged_on_error('update_schedule', missing_mode)
                unchanged_on_error('update_schedule', {**missing_mode, 'new': True})  # gemini cannot launch

                # Shared CLI/API update is full replacement, not enable or a new record.
                disabled = call('disable_schedule', {'id': config['id']})
                assert disabled['schedule']['enabled'] is False
                config = {**config, 'cron': '*/15 9-17 * * 1-5', 'tmux_session': 'selected-durable-name',
                          'prompt': 'Edited owned prompt'}
                updated = config_cli('update', config)
                assert updated == {**config, 'session_file': None, 'enabled': False}
                after = record()
                assert {key: value for key, value in after.items() if key != 'schedule'} == {
                    key: value for key, value in original.items() if key != 'schedule'}

                # Manual disabled dispatch fails before startup: gemini has no resume/new launcher.
                assert call('run_schedule', {'id': config['id']}) == [{'id': config['id'], 'status': 'failed'}]
                failed = record()
                assert failed['recovery_needed'] is True and failed['schedule']['enabled'] is False
                history = call('schedule_history', {'id': config['id']})
                assert len(history) == 1 and history[0]['status'] == 'failed'
                assert history[0]['receipt'] is None and history[0]['finished_ms'] is not None
                assert command('history', '--id', config['id']) == history
                unchanged_on_error('enable_schedule', {'id': config['id']})
                assert call('run_schedule', {'id': config['id']}) == [{'id': config['id'], 'status': 'blocked_uncertain'}]
                assert call('schedule_history') == history

                # Seed a crash claim in owned state. Target edits must not release the old
                # conversation's cross-schedule recovery block; cron/prompt edits preserve it.
                state = json.loads(state_file.read_text())
                state['records'][0]['last_claimed_minute'] = int(time.time() // 60) - 1
                state['records'][0]['last_outcome']['status'] = 'uncertain'
                state['history'][0]['status'] = 'uncertain'
                state['history'][0]['finished_ms'] = None
                atomic_state(state_file, state)
                recovery = record()
                history = call('schedule_history')
                for changes in [dict(session_id='another-owned-absent-conversation'),
                                dict(provider='aider'), dict(cwd=str(root)),
                                dict(tmux_session='different-placement'),
                                dict(session_file=str(root / 'transcript.jsonl'))]:
                    unchanged_on_error('update_schedule', {**config, **changes})
                peer = {**config, 'id': 'same-conversation'}
                call('create_schedule', peer)
                assert call('run_schedule', {'id': peer['id']}) == [
                    {'id': peer['id'], 'status': 'blocked_uncertain'}]
                call('delete_schedule', {'id': peer['id']})
                config = {**config, 'prompt': 'Edited while recovery remains blocked'}
                call('update_schedule', config)
                assert {key: value for key, value in record().items() if key != 'schedule'} == {
                    key: value for key, value in recovery.items() if key != 'schedule'}
                assert call('schedule_history') == history
                unchanged_on_error('enable_schedule', {'id': config['id']})
                assert call('run_schedule', {'id': config['id']})[0]['status'] == 'blocked_uncertain'

                # Saved-state status must not wait on an active dispatch's flock.
                with (state_dir / 'state.lock').open('r+b') as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX)
                    response = rpc.receive(rpc.send('tools/call', {'name': 'scheduler_status'}), timeout=2)
                    schedules = response['result']['structuredContent']['schedules']
                    # Status adds when each schedule next runs and its cron in words.
                    assert [{key: value for key, value in schedule.items()
                             if key not in ('next_run', 'description')}
                            for schedule in schedules] == [record_from_disk(state_file)]
                    assert schedules[0]['next_run'] is None, schedules  # disabled
                    assert 'description' in schedules[0], schedules
                    fcntl.flock(lock, fcntl.LOCK_UN)

                # A corrupt atomic snapshot is rejected, never overwritten or repaired implicitly.
                saved = state_file.read_bytes()
                for invalid_state in [b'{', json.dumps({'records': [recovery, recovery]}).encode()]:
                    state_file.write_bytes(invalid_state)
                    call('scheduler_status', success=False)
                    assert state_file.read_bytes() == invalid_state
                    state_file.write_bytes(saved)
                state_file.chmod(0o644)
                call('scheduler_status', success=False)
                state_file.chmod(0o600)
                state_file.unlink()
                os.mkfifo(state_file, 0o600)
                response = rpc.receive(rpc.send('tools/call', {'name': 'scheduler_status'}), timeout=2)
                assert response['result']['isError'] is True, response
                state_file.unlink()
                state_file.write_bytes(saved)
                state_file.chmod(0o600)

                before_enable = int(time.time() // 60)
                enabled = call('enable_schedule', {'id': config['id'], 'acknowledge_uncertain': True})
                assert enabled['schedule']['enabled'] is True and enabled['recovery_needed'] is False
                assert before_enable <= enabled['last_claimed_minute'] <= int(time.time() // 60)
                assert call('schedule_history') == history  # acknowledgement never replays
                call('disable_schedule', {'id': config['id']})
                # A concurrent status probe briefly owns worker.lock but is not a worker.
                with (state_dir / 'worker.lock').open('r+b') as probe:
                    fcntl.flock(probe, fcntl.LOCK_EX)
                    request_id = rpc.send('tools/call', {'name': 'start_scheduler'})
                    time.sleep(0.1)
                    fcntl.flock(probe, fcntl.LOCK_UN)
                response = rpc.receive(request_id, timeout=15)
                started = response['result']['structuredContent']
                assert started['running'] is True and started['pid'] > 0, response
                assert call('start_scheduler')['running'] is True
                assert call('scheduler_status')['running'] is True
                rpc.close()
                rpc = tmux_mcp.Rpc(socket, env, stderr, lambda: None)
                rpc.initialize()
                assert call('scheduler_status')['running'] is True  # detached worker survives EOF
                assert call('schedule_history') == history
                assert call('stop_scheduler') == {'running': False}
                assert call('stop_scheduler') == {'running': False}
                assert call('schedule_history') == history
                assert call('delete_schedule', {'id': config['id']}) == {'removed': config['id']}
                assert call('list_schedules') == []
                assert call('schedule_history', {'id': config['id']}) == history
                assert call('schedule_history', {'id': 'not-found'}) == []

                # Explicit new mode is persisted as no durable conversation ID; never dispatch it.
                fresh = {**missing_mode, 'id': 'x' * 256, 'provider': 'omp', 'new': True,
                         'prompt': 'x' * 65536}
                created = call('create_schedule', fresh)
                assert created['session_id'] is None and created['session_file'] is None
                assert created['prompt'] == fresh['prompt']
                assert call('scheduler_status')['running'] is False
                call('delete_schedule', {'id': fresh['id']})

                # One-time dates share CLI/MCP validation, normalized absolute time,
                # and durable no-replay history. The absent Gemini target is never launched.
                future = (datetime.now(timezone.utc) + timedelta(days=1)).replace(microsecond=0)
                once = {key: value for key, value in config.items() if key != 'cron'}
                once.update(id='owned-once', at=future.astimezone(
                    timezone(timedelta(hours=5, minutes=30))).isoformat())
                status = call('scheduler_status')
                assert datetime.fromisoformat(status['now']).utcoffset() == timedelta(0)
                assert datetime.fromisoformat(status['local_now']).tzinfo is not None
                created = call('create_schedule', once)
                assert datetime.fromisoformat(created['at']) == future
                assert created.get('cron') is None
                for at in (future.replace(tzinfo=None).isoformat(),
                           future.isoformat().replace('+00:00', '-00:00'),
                           'tomorrow morning', '2026-02-30T09:00:00Z',
                           (future + timedelta(microseconds=1)).isoformat(),
                           (datetime.now(timezone.utc) - timedelta(days=1)).replace(microsecond=0).isoformat()):
                    unchanged_on_error('update_schedule', {**once, 'at': at})
                unchanged_on_error('update_schedule', {**once, 'cron': '* * * * *'})
                unchanged_on_error('update_schedule', {key: value for key, value in once.items() if key != 'at'})
                # Full replacement can switch timing kinds without losing record history.
                config_cli('update', {**config, 'id': once['id']})
                assert record()['schedule']['cron'] == config['cron']
                due = datetime.fromtimestamp(int(time.time()) + 3, timezone.utc)
                once['at'] = due.isoformat()
                config_cli('update', once)
                assert datetime.fromisoformat(record()['schedule']['at']) == due
                assert call('start_scheduler')['running']
                deadline = time.monotonic() + 15
                while True:
                    events = call('schedule_history', {'id': once['id']})
                    if events and events[0]['finished_ms'] is not None:
                        break
                    assert time.monotonic() < deadline, 'One-time MCP schedule did not execute'
                    time.sleep(.05)
                assert len(events) == 1 and events[0]['status'] == 'failed', events
                assert events[0]['started_ms'] >= int(due.timestamp()) * 1000
                assert datetime.fromisoformat(events[0]['scheduled_at']) == due
                assert events[0]['scheduled_minute'] is None
                consumed = record()
                assert consumed['schedule']['enabled'] is False and consumed['recovery_needed'] is True
                assert datetime.fromisoformat(consumed['last_claimed_at']) == due
                assert call('run_schedule', {'id': once['id']})[0]['status'] == 'blocked_uncertain'
                assert call('schedule_history', {'id': once['id']}) == events
                settled = call('enable_schedule', {'id': once['id'], 'acknowledge_uncertain': True})
                assert settled['schedule']['enabled'] is False and settled['recovery_needed'] is False
                assert call('schedule_history', {'id': once['id']}) == events
                call('stop_scheduler')
                call('start_scheduler')
                command('tick')
                call('stop_scheduler')
                assert call('schedule_history', {'id': once['id']}) == events
                call('delete_schedule', {'id': once['id']})
                assert call('schedule_history', {'id': once['id']}) == events
                print('PASS: one-time CLI/MCP date validation, clock context, timing edits, due dispatch and no replay')
                assert not Path(socket).exists(), 'Smoke unexpectedly launched a tmux server'
                print('PASS: scheduling MCP lifecycle, shared CLI update, strict arguments, failure atomicity, '
                      'recovery/no replay, nonblocking saved status and owned start/stop')
            finally:
                if rpc is not None:
                    rpc.close()
                # Owned socket/state only; never signal providers or unrelated workers.
                command('stop')


def record_from_disk(path):
    return json.loads(path.read_text())['records'][0]


if __name__ == '__main__':
    main()
