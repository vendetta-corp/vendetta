#!/usr/bin/env python3
"""Auto-delete through an owned worker on an owned tmux server, with fixture
conversations whose activity is backdated: keeping and its refusals (an agent
may not keep); the dry run, which lists what a pass would delete and why the
rest stay and deletes nothing, even while auto-delete is off; and, once
enabled, the worker's own pass deleting the eligible conversations as a
confirmed manual deletion does (history entry gone, a deletion request for
each Telegram topic and app chat), leaving conversation files and every kept,
recent, skipped, unincluded, schedule-remembered, Master, and manager
conversation. Never touches the owner's agents, chats, or state."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import teams  # noqa: E402

os.environ.pop('VENDETTA_SESSION_PROFILE', None)
BINARY = build.BIN / 'vendetta'
FIRST_PASS = 1
TUI = BINARY.with_name('vendetta-tui')
BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()
DAY = 24 * 60 * 60 * 1000
HOUR = 60 * 60 * 1000
wait_for = teams.wait_for


def key(kind, *values):
    return 'vendetta:' + kind + ':v1' + ''.join(f'/{len(value.encode())}:{value}' for value in values)


def private(path, value):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    path.write_text(json.dumps(value))
    path.chmod(0o600)


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-a-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        history = hooks / 'history'
        history.mkdir(parents=True)
        hooks.chmod(0o700)
        history.chmod(0o700)
        notifications = hooks / 'notifications'
        notifications.mkdir(mode=0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(teams.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        workdir = temp / 'work'
        workdir.mkdir()
        env = {**os.environ, 'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
               'XDG_CONFIG_HOME': str(temp / 'config'), 'XDG_DATA_HOME': str(temp / 'data'),
               'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
               # The worker's first pass, 20 s after it starts, shortened.
               'VENDETTA_TEST_AUTO_DELETE_FIRST_MS': str(FIRST_PASS * 1000),
               'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']}
        for name in ('TMUX', 'TMUX_PANE'):
            env.pop(name, None)
        tmux = ['tmux', '-S', socket]

        now = int(time.time() * 1000)
        conversation_file = temp / 'sessions' / 'gone-topic.jsonl'
        conversation_file.parent.mkdir()
        conversation_file.write_text('owned conversation sentinel\n')
        # name: (project, stopped this long ago, session)
        fixtures = {
            'gone-topic': ('work', 4 * DAY, 'auto-gone-topic'),
            'gone-plain': ('work-two', 5 * DAY, 'auto-gone-plain'),
            'recent': ('work', 1 * DAY, 'auto-recent'),
            'kept': ('work', 4 * DAY, 'auto-kept'),
            'coach': ('coach', 4 * DAY, 'auto-coach'),
            'home': ('home', 4 * DAY, 'auto-home'),
            'exact': ('work', 4 * DAY, 'sched-exact'),
            'reused': ('work', 4 * DAY, 'sched-reuse'),
            'master': (owned_worker.CHATS, 4 * DAY, 'auto-master'),
            'manager': ('work', 4 * DAY, 'auto-manager'),
            'blocked': ('work', 4 * DAY, 'auto-blocked'),
            'led': ('work', 4 * DAY, 'auto-led'),
        }
        entries = {}
        for index, (name, (project, age, session)) in enumerate(fixtures.items()):
            pid = 4_190_000 + index
            assert not Path(f'/proc/{pid}').exists(), pid
            entries[name] = dict(
                boot=BOOT, server=socket, pane=f'%{9000 + index}', tmux_session='$90', provider='omp',
                pid=pid, process_start='100', session_id=session, state='idle', detail='Session ended',
                activity='stopped', updated_ms=now - age, title=f'Auto {name}', project=project,
                tab='0: agents',
                # The Master: in Chats, in its folder.
                cwd=str(owned_worker.master_directory(env, make=True) if name == 'master' else workdir),
                session_file=str(conversation_file) if name == 'gone-topic' else '')
        private(history / 'fixture.json', list(entries.values()))
        conversation = {name: key('conversation', 'omp', entry['session_id'])
                        for name, entry in entries.items()}
        process = {name: key('process', BOOT, 'omp', str(entry['pid']), '100')
                   for name, entry in entries.items()}
        # Telegram topic 501 and an app chat for one conversation that goes.
        gone = entries['gone-topic']
        private(notifications / 'messaging-telegram-100-200.json', dict(
            platform='telegram', account='100', owner='200', topics=[dict(
                conversation_key=conversation['gone-topic'], process_key=process['gone-topic'],
                destination=dict(channel='200', thread='501'), name='✓ Auto gone-topic',
                deleted=False)]))
        private(notifications / 'messaging-app-native-owner.json', dict(
            platform='app', account='native', owner='owner', topics=[dict(
                conversation_key=conversation['gone-topic'], process_key=process['gone-topic'],
                destination=dict(channel='app', thread='chat-77'), name='Auto gone-topic',
                deleted=False)]))
        # An earlier deletion of one never finished: auto-delete leaves it.
        private(notifications / 'lifecycle' / '1-1-0.json', dict(
            id='1-1-0', entry=entries['blocked'], conversation_key=conversation['blocked'],
            process_key=process['blocked'], topics=[], state='blocked'))
        (notifications / 'lifecycle').chmod(0o700)
        # A manager whose team has a member; the member is a conversation that stays.
        private(hooks / 'teams.json', dict(managers={
            conversation['manager']: dict(members=[conversation['recent']], briefed=True)}))
        # One schedule targets a session exactly; another reuses the one it started.
        schedule = dict(enabled=False, provider='omp', session_file=None, cwd=str(workdir),
                        tmux_session='work', prompt='Check in')
        private(hooks / 'schedules' / 'state.json', dict(history=[], records=[
            dict(schedule=dict(schedule, id='exact-run', session_id='sched-exact'),
                 created_minute=0, last_claimed_minute=None, last_outcome=None),
            dict(schedule=dict(schedule, id='reuse-run', session_id=None, reuse=True),
                 created_minute=0, last_claimed_minute=None, last_outcome=None,
                 conversation=dict(provider='omp', session_id='sched-reuse',
                                   conversation_key=conversation['reused'], since_ms=now - 6 * DAY)),
        ]))
        (hooks / 'schedules').chmod(0o700)

        config = temp / 'worker.toml'

        def configure(enabled, note=''):
            # Telegram with no token and the app with no device: each only says which
            # chats its checkpoints bind.
            config.write_text(owned_worker.tmux_table(socket) + '[plugins.app]\nlisten = "127.0.0.1:0"\npublic_url = "wss://127.0.0.1/v1"\n'
                              + '[plugins.telegram]\nowner_id = 1\n'
                              + 'token = { env = "VENDETTA_TEST_TELEGRAM_TOKEN_UNSET" }\n'
                              + owned_worker.master_start()
                              + f'[auto_delete]\nenabled = {"true" if enabled else "false"}\n'
                              + 'after = "72h"\nprojects = ["^work", "^coach", "^Chats$"]\n'
                              + f'skip_projects = ["^coach$"]\n# {note}\n')

        configure(False)
        log = temp / 'worker.log'

        def requests():
            """Every deletion request but the fixture's blocked one."""
            folder = notifications / 'lifecycle'
            return [request for path in folder.glob('*.json')
                    if (request := json.loads(path.read_text()))['id'] != '1-1-0']

        def cli(*arguments, check=True):
            done = subprocess.run([str(BINARY), 'agent', *arguments], env=env, capture_output=True,
                                  text=True, timeout=60)
            if check:
                assert done.returncode == 0, (arguments, done.stdout, done.stderr)
            return done

        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160',
                        '-y', '40', '-c', str(workdir), str(fake)], env=env, check=True)
        try:
            started = time.monotonic()
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'auto-delete-test')

                def listed():
                    return {entry['conversation_key']: entry
                            for entry in rpc.call('list_history', {'limit': 200})['entries']}

                shown = wait_for(lambda: (lambda found: all(key in found for key in conversation.values())
                                          and found)(listed()), 'The fixture conversations were not listed')
                for name, value in conversation.items():
                    entry = shown[value]
                    assert entry['exited'] is True and entry['kept'] is False, (name, entry)
                    assert 'deletes_ms' not in entry, ('deletes_ms while off', name, entry)
                    assert entry.get('master', False) == (name == 'master'), (name, entry)
                live = wait_for(lambda: [agent for agent in rpc.call('list_agents')['agents']
                                         if agent['session_id']], 'The live fixture was not listed')
                assert all(agent['kept'] is False for agent in live), live
                print('PASS listings carry kept, and no deletes_ms while auto-delete is off')

                # The live fixture agent manages an exited conversation, `led`.
                lead = live[0]['conversation_key']
                private(hooks / 'teams.json', dict(managers={
                    # Two managers: the stopped one first, the running one second.
                    conversation['manager']: dict(members=[conversation['recent'], conversation['led']],
                                                  joined={conversation['led']: 1}, briefed=True),
                    lead: dict(members=[conversation['led']], joined={conversation['led']: 2},
                               briefed=True)}, next=2))
                wait_for(lambda: listed()[conversation['led']]['managers'] == [conversation['manager'], lead],
                         'The exited member did not list its manager')

                watcher = owned_worker.Control(env, 'auto-delete-events')
                watcher.call('subscribe', {'topics': ['history']})
                events = teams.Events(watcher)
                events.drain()
                assert 'Unknown agent' in rpc.call('keep_agents', {
                    'agents': [key('conversation', 'omp', 'nobody')], 'kept': True}, error=True)
                assert 'at least one' in rpc.call('keep_agents', {'agents': [], 'kept': True}, error=True)
                assert 'unknown field' in rpc.call('keep_agents', {
                    'agents': [conversation['kept']], 'kept': True, 'pinned': True}, error=True)
                # By its process key, as a conversation not yet named would be.
                assert rpc.call('keep_agents', {'agents': [process['kept']], 'kept': True}) == {
                    'agents': [conversation['kept']], 'kept': True}
                events.expect('history')
                assert listed()[conversation['kept']]['kept'] is True
                kept_file = json.loads((hooks / 'kept.json').read_text())
                assert kept_file == [conversation['kept']], kept_file
                print('PASS keep_agents keeps by either key, refuses unknown keys, and publishes history')

                # An agent may not keep, whatever it names.
                agent = live[0]
                trigger = temp / f'run-{agent["pid"]}'
                trigger.write_text(json.dumps([str(BINARY), 'agent', 'keep', conversation['recent']]))
                ran = json.loads(wait_for(lambda: (temp / f'ran-{agent["pid"]}').exists()
                                          and (temp / f'ran-{agent["pid"]}').read_text(),
                                          'The fixture agent did not run the CLI'))
                assert ran['code'] == 1 and 'Only the owner keeps' in ran['stderr'], ran
                assert listed()[conversation['recent']]['kept'] is False
                print('PASS an agent may not keep a conversation')

                plan = json.loads(cli('auto-delete', '--dry-run').stdout)
                assert plan['enabled'] is False and plan['after'] == '72h', plan
                deleted = {item['conversation_key'] for item in plan['delete']}
                assert deleted == {conversation['gone-topic'], conversation['gone-plain']}, plan
                reasons = {item['conversation_key']: item['reason'] for item in plan['stay']}
                expected = {'recent': 'recent', 'kept': 'kept', 'coach': 'skipped', 'home': 'not_included',
                            'exact': 'schedule', 'reused': 'schedule', 'master': 'master',
                            'manager': 'manager', 'blocked': 'requested', 'led': 'team'}
                assert reasons == {conversation[name]: reason for name, reason in expected.items()}, reasons
                recent = next(item for item in plan['stay'] if item['conversation_key'] == conversation['recent'])
                assert recent['deletes_ms'] == entries['recent']['updated_ms'] + 72 * HOUR, recent
                details = {item['conversation_key']: item['detail'] for item in plan['stay']}
                assert 'exact-run' in details[conversation['exact']], details
                assert 'reuse-run' in details[conversation['reused']], details
                assert '^coach$' in details[conversation['coach']], details
                assert cli('auto-delete', check=False).returncode != 0, 'the dry run needs --dry-run'
                print('PASS the dry run lists what a pass would delete and why each other conversation stays')

                # Past the worker's first pass, with auto-delete off: nothing goes.
                # sleep-ok: past the first pass, which must delete nothing
                time.sleep(max(0, FIRST_PASS + 5 - (time.monotonic() - started)))
                assert requests() == [], requests()
                assert all(value in listed() for value in conversation.values())
                assert 'Auto-delete: deleted' not in log.read_text(errors='replace')
                print('PASS nothing is deleted while auto-delete is off, dry run included')

                # Messaging says which chats are bound before anything goes.
                wait_for(lambda: {'app', 'telegram'} <= {service['name']
                                     for service in rpc.call('services')['services']},
                         lambda: 'app and telegram never served bound_topics:\n'
                         + log.read_text(errors='replace')[-3000:], timeout=60)
                configure(True)
                wait_for(lambda: conversation['gone-topic'] not in listed()
                         and conversation['gone-plain'] not in listed(),
                         lambda: 'The pass did not delete the due conversations:\n'
                         + log.read_text(errors='replace')[-3000:], timeout=60)
                survivors = listed()
                for name in expected:
                    assert conversation[name] in survivors, (name, 'deleted')
                assert survivors[conversation['recent']]['deletes_ms'] == \
                    entries['recent']['updated_ms'] + 72 * HOUR, survivors[conversation['recent']]
                for name in ('kept', 'coach', 'home', 'exact', 'reused', 'master', 'manager', 'blocked',
                             'led'):
                    assert 'deletes_ms' not in survivors[conversation[name]], name
                receipts = requests()
                topics = sorted((request['conversation_key'], request['state'],
                                 tuple(topic['destination']['thread'] for topic in request['topics']))
                                for request in receipts)
                assert topics == sorted([
                    (conversation['gone-plain'], 'ready', ()),
                    (conversation['gone-topic'], 'ready', ('501',)),
                    (conversation['gone-topic'], 'ready', ('chat-77',)),
                ]), topics
                assert conversation_file.read_text() == 'owned conversation sentinel\n'
                tombstones = json.loads((history / 'deleted.json').read_text())
                assert {(stone['session_id']) for stone in tombstones} == {
                    'auto-gone-topic', 'auto-gone-plain'}, tombstones
                assert log.read_text(errors='replace').count('Auto-delete: deleted') == 2
                after = json.loads(cli('auto-delete', '--dry-run').stdout)
                assert after['enabled'] is True and after['delete'] == [], after
                print('PASS the pass deletes due conversations as a confirmed deletion does, files untouched')

                # The chooser: exited rows say when they go; its key keeps them, with a bookmark.
                chooser_config = temp / 'chooser.toml'
                chooser_config.write_text('icons = "text"\ntui.refresh_ms = 250\ntui.focus = "history"\n'
                                          + owned_worker.tmux_table(socket))
                # The owner sees the window the chooser runs in.
                client = owned_worker.attach(socket, 'work', env)
                pane = subprocess.check_output([*tmux, 'new-window', '-t', 'work:', '-n', 'chooser', '-P', '-F',
                                                '#{pane_id}', str(TUI), '--socket', socket,
                                                '--config', str(chooser_config)], env=env, text=True).strip()

                def screen():
                    return subprocess.check_output([*tmux, 'capture-pane', '-p', '-t', pane], env=env, text=True)

                def keys(*names):
                    subprocess.run([*tmux, 'send-keys', '-t', pane, *names], env=env, check=True)

                def row(title):
                    return next((line for line in screen().splitlines()
                                 if title in line and '(exited)' in line), '')

                wait_for(lambda: 'deletes in 1d' in row('Auto recent'),
                         lambda: 'The chooser did not show when the recent conversation goes:\n' + screen())
                assert 'deletes' not in row('Auto home') and '※' not in row('Auto home'), screen()
                keys('/')
                keys('-l', 'Auto recent')
                keys('Enter')
                wait_for(lambda: 'Activity history  1/1' in screen(), lambda: 'Search did not select:\n' + screen())
                footers = []

                def footer(text):
                    last = screen().rstrip('\n').splitlines()[-1]
                    if last not in footers:
                        footers.append(last)
                    return text in last

                wait_for(lambda: footer(' P\xa0keep'), lambda: 'The footer lacks the keep key:\n' + repr(footers))
                keys('P')
                wait_for(lambda: '※' in row('Auto recent') and 'deletes' not in row('Auto recent'),
                         lambda: 'The chooser did not keep the conversation:\n' + screen())
                assert listed()[conversation['recent']]['kept'] is True
                assert 'deletes_ms' not in listed()[conversation['recent']]
                assert footer('auto-delete never deletes it.'), footers
                keys('j')  # A key clears the notice; the only row stays selected.
                wait_for(lambda: footer(' P\xa0unkeep'), lambda: 'The footer did not offer unkeep:\n' + repr(footers))
                keys('P')
                wait_for(lambda: '※' not in row('Auto recent') and 'deletes in 1d' in row('Auto recent'),
                         lambda: 'The chooser did not stop keeping the conversation:\n' + screen())
                assert listed()[conversation['recent']]['kept'] is False
                keys('q')
                print('PASS the chooser shows when exited conversations go and its key keeps them, with a bookmark')

                # Unkept, the conversation goes in the pass a configuration change brings;
                # so does the member once its manager stopped.
                assert rpc.call('keep_agents', {'agents': [conversation['kept']], 'kept': False}) == {
                    'agents': [conversation['kept']], 'kept': False}
                assert json.loads((hooks / 'kept.json').read_text()) == []
                # Something else keeps the owned tmux server up once the manager ends.
                subprocess.run([*tmux, 'new-window', '-d', '-t', 'work:', 'sleep 600'], env=env, check=True)
                os.kill(agent['pid'], 15)
                wait_for(lambda: all(found['pid'] != agent['pid']
                                     for found in rpc.call('list_agents')['agents']),
                         'The manager did not stop')
                configure(True, 'touched')
                wait_for(lambda: conversation['kept'] not in listed() and conversation['led'] not in listed(),
                         lambda: 'The unkept conversation or the stopped manager\'s member stayed:\n'
                         + log.read_text(errors='replace')[-3000:], timeout=60)
                assert conversation['recent'] in listed() and conversation['coach'] in listed()
                assert lead in listed(), 'the stopped manager, stopped just now, went too'
                print('PASS an unkept conversation, and a stopped manager\'s member, go in the next pass')
                watcher.close()
                rpc.close()
                client.close()
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
    return 0


if __name__ == '__main__':
    sys.exit(main())
