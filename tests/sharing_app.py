#!/usr/bin/env python3
"""Shares in the apps: the real messaging plugin on two owned workers.

After cargo build --profile itest --locked:
    python3 tests/sharing_app.py [--runtime docker|podman] [--keep]
Two people on this host: the admin (the test's login name, shown as
Georgi), whose owned worker has its own state and tmux server, and ana, added by
the real `vendetta people add` under the same account with only `systemctl`
and `tailscale` stood in (tests/people.py). Each runs the real messaging
plugin's app endpoint, with a device paired with each. The admin's worker links
an owned sandbox (`vendetta-test-*` container, volumes, and image) whose Claude
talks to a synthetic loopback model inside it.

Checks: the admin flag on the admin's device only; a project share made by
georgi's worker: ana's chat in a group of its own with the sharer, georgi's with
who sees it; ana's prompt
answered in ana's chat and a person card with her name in georgi's; georgi's own
prompt a person card in ana's; the same words from both each shown as the
other's in their chats; a shared reply's image and page at ana, the page
kept as PERSON--SANDBOX--PAGE; a push on ana's stand-in push service for a
shared chat's finished turn; the share ended by georgi takes ana's
chat away; the sharer's actions refused to ana; the project shared again, which
ana leaves. Everything it creates is removed by exact
name; nothing is pruned.
"""
import argparse
import base64
import contextlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from app_transport import Client, free_port  # noqa: E402
from sandboxes import BINARY, RELAY, Owner, proxy_fixture, run, tiny_png, wait  # noqa: E402
from people import ADMIN, People, short_runtime  # noqa: E402
from web_push import PushService, bun  # noqa: E402

PEOPLE = ('georgi', 'ana')

PAGES = '/home/agent/.local/state/vendetta/pages'


class Device:
    """A paired app connection that keeps every frame it saw."""

    def __init__(self, port, code):
        self.port = port
        self.client = Client(port)
        self.client.send({'type': 'pair', 'code': code, 'device_name': 'Sharing'})
        self.token = self.client.until(lambda f: f['type'] == 'paired', 'paired')['token']
        snapshot = self.client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
        self.topics = {}
        self.messages = []
        self.take(snapshot)
        self.frames = []
        self.counter = 0
        self.reconnects = 0

    def take(self, snapshot):
        self.epoch, self.seq = snapshot['epoch'], snapshot['seq']
        self.topics.update({topic['id']: topic for topic in snapshot['topics']})
        self.messages.extend(snapshot['messages'])

    def reconnect(self):
        """As the apps do when the endpoint closes: resume from the last event."""
        self.reconnects += 1
        self.client.close()
        self.client = wait(lambda: connect(self.port), 'the app endpoint again', timeout=60)
        self.client.send({'type': 'hello', 'token': self.token, 'epoch': self.epoch, 'cursor': str(self.seq)})
        first = self.client.until(lambda f: f['type'] in ('welcome', 'snapshot', 'error'), 'resume')
        print(f'reconnect {self.reconnects}: {first["type"]} {first.get("code", "")}', flush=True)
        if first['type'] == 'snapshot':
            self.take(first)

    def note(self, frame):
        if isinstance(frame.get('seq'), int):
            self.seq = max(self.seq, frame['seq'])
        self.frames.append(frame)
        if frame['type'] == 'topic':
            self.topics[frame['topic']['id']] = frame['topic']
        if frame['type'] in ('message', 'edit'):
            self.messages.append(frame['message'])

    def until(self, predicate, what, timeout=120):
        """Waits for a state `predicate` finds in what the device holds."""
        found = predicate()
        if found:
            return found
        holder = []

        def seen(frame):
            if frame.get('type') == 'closed':
                raise ConnectionResetError
            self.note(frame)
            value = predicate()
            holder.append(value)
            return value
        deadline = time.monotonic() + timeout
        while True:
            try:
                # As the apps do, a ping every so often keeps the connection.
                self.client.until(seen, what, timeout=min(15, max(1, deadline - time.monotonic())))
                return holder[-1]
            except AssertionError:
                if time.monotonic() >= deadline:
                    raise
                self.client.send({'type': 'ping'})
            except (ConnectionResetError, EOFError, OSError) as error:
                print(f'connection ended: {error!r}', flush=True)
                assert time.monotonic() < deadline and self.reconnects < 5, f'{what}: the endpoint kept closing'
                self.reconnect()
                found = predicate()
                if found:
                    return found

    def said(self, topic):
        """What the chat `topic` holds: what came live, and its rows."""
        return ([m for m in self.messages if m.get('topic') == topic]
                + self.client.rows(self.topics[topic], self.note))

    def finds(self, topic, matches, what, timeout=120):
        """The first of what the chat `topic` holds that `matches`, once it does."""
        deadline = time.monotonic() + timeout
        while True:
            try:
                found = next((m for m in self.said(topic) if matches(m)), None)
            except (AssertionError, EOFError, OSError):
                assert time.monotonic() < deadline and self.reconnects < 5, f'{what}: the endpoint kept closing'
                self.reconnect()
                continue
            if found:
                return found
            assert time.monotonic() < deadline, f'{what}: {self.topics[topic].get("shared_log")}'
            # The next frame, as the log says something is new, or a look by the clock.
            with contextlib.suppress(AssertionError):
                self.client.until(lambda f: self.note(f) or f['type'] == 'log', what, timeout=2)

    def agent_messages(self, topic, since):
        return [m for m in self.messages[since:] if m.get('topic') == topic and m['from'] == 'agent'
                and not m.get('history')]

    def send(self, topic, text):
        self.counter += 1
        self.client.send({'type': 'send', 'client_id': f'live-{self.counter}', 'topic': topic, 'text': text})
        return len(self.messages)

    def fetch(self, blob):
        self.client.send({'type': 'fetch', 'blob': blob, 'request': blob})
        return self.client.until(lambda f: self.note(f) or (f['type'] in ('blob', 'error')
                                                            and blob in (f.get('blob'), f.get('id'))),
                                 f'fetch {blob}')


def connect(port):
    try:
        return Client(port)
    except OSError:
        return None


def listening(port):
    import socket
    try:
        socket.create_connection(('127.0.0.1', port), timeout=1).close()
        return True
    except OSError:
        return False


def request(device, kind, action=None, args=None, timeout=90):
    """One sharing request from a device, and its `*_result`."""
    device.counter += 1
    ident = f'r-{device.counter}'
    frame = {'type': kind, 'request': ident, 'args': args or {}}
    if action:
        frame['action'] = action
    device.client.send(frame)
    return device.until(lambda: next((f for f in device.frames if f.get('type') == f'{kind}_result'
                                      and f.get('request') == ident), None), f'{kind} {action}', timeout)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--runtime', choices=['docker', 'podman'], default='docker')
    parser.add_argument('--keep', action='store_true', help='keep the scratch folder')
    options = parser.parse_args()
    runtime = options.runtime
    plugin = BINARY.parent / 'vendetta-app'
    assert BINARY.is_file() and plugin.is_file(), 'Build the test binaries first, then python3 tests/fixtures/sandbox_build.py'
    assert shutil.which(runtime), f'{runtime} is not installed'
    assert shutil.which('bun'), 'bun is needed for the stand-in browser'
    pid = os.getpid()
    prefix = f'vendetta-test-{pid}-'
    name = 'groceries'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='mxsa-', dir=os.environ.get('VENDETTA_TEST_TMP')))
    env = dict(os.environ)
    for variable in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG'):
        env.pop(variable, None)
    runtime_dir = short_runtime('mxsa-')
    runtime_dirs = [runtime_dir]
    home = scratch / 'georgi'
    env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir))
    (home / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (home / 'state').chmod(0o700)
    # Where the admin's config is read by default: `[instances] display_name`
    # is read from there, whatever the worker's --config says.
    configs = {'georgi': home / 'config/vendetta/config.toml'}
    configs['georgi'].parent.mkdir(parents=True)
    env['VENDETTA_CONFIG'] = str(configs['georgi'])
    envs = {'georgi': env}
    tmux = runtime_dir / 'tmux.sock'
    ports = {'georgi': free_port()}
    repo = scratch / name
    relay_socket = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    model, proxy_table = proxy_fixture(scratch)
    configs['georgi'].write_text(owned_worker.tmux_table(tmux) + proxy_table + f'''
[sandboxes]
runtime = "{runtime}"
image = "{prefix}sandbox"
registry = ""
prefix = "{prefix}"
memory = "1g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"

[instances]
display_name = "Georgi"

[plugins.app]
listen = "127.0.0.1:{ports['georgi']}"
public_url = "wss://georgi.example.invalid:{ports['georgi']}/v1"
''')
    people = People(scratch, BINARY, env, configs['georgi'])
    owned_worker.sandbox_projects(envs['georgi'], {name: repo})
    cli = [str(BINARY), '--config', str(configs['georgi']), 'sandbox']
    tag = None
    base = 'quay.io/fedora/fedora-bootc:45'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    workers = contextlib.ExitStack()
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=envs['georgi'], timeout=900)
        tag = json.loads((scratch / 'georgi/state/vendetta/sandboxes/image.json').read_text())['tag']
        run([*cli, 'create', name], env=envs['georgi'])
        clone = scratch / 'georgi/state/vendetta/sandboxes' / name / name
        inside = [runtime, 'exec', container]
        wait(lambda: run([*inside, 'tmux', '-L', 'vendetta', 'has-session', '-t', name],
                         check=False).returncode == 0, 'the sandbox\'s tmux session')
        png = tiny_png()
        run([*inside, 'python3', '-c', f'open("{clone}/plot.png", "wb").write(bytes.fromhex("{png.hex()}"))'])
        run([*inside, 'sh', '-c', f'mkdir -p {PAGES} && echo "<p>shared plan</p>" > {PAGES}/plan.html'])
        print('PASS image build and sandbox create, its Claude through the proxy')

        run(['tmux', '-S', str(tmux), '-f', '/dev/null', 'new-session', '-d', '-s', name,
             '-x', '160', '-y', '45', '-c', str(scratch)], env=env)
        workers.enter_context(owned_worker.worker(
            BINARY, tmux, configs['georgi'], env, scratch / 'georgi.log'))
        workers.callback(people.stop)
        envs['ana'] = people.add('ana', 'Ana')
        ports['ana'] = people.app_port('ana')
        owner, sharer = Owner(relay_socket), owned_worker.Control(envs['georgi'])
        ana_control = owned_worker.Control(envs['ana'])
        wait(lambda: any(p['name'] == ADMIN and p['state'] == 'linked'
                         for p in ana_control.call('people')['people']), 'ana linked to the admin', timeout=60)
        wait(lambda: any(p['name'] == 'ana' and p['state'] == 'linked'
                         for p in owner.call('people')['people']), 'the admin linked to ana', timeout=60)

        devices = {}
        for person in PEOPLE:
            pairing = wait(lambda: (lambda done: done.returncode == 0 and done.stdout)(
                run([str(plugin), 'pair'], env=envs[person], check=False, timeout=20)),
                f'pairing at {person}', timeout=60)
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            port = ports[person]
            devices[person] = wait(lambda: Device(port, code) if listening(port) else None,
                                   f'{person}\'s app endpoint')
        georgi, ana = devices['georgi'], devices['ana']

        # The admin flag follows the worker's people: a device reads it on each hello.
        features = {}
        for person, device, expected in (('georgi', georgi, True), ('ana', ana, False)):
            def flag():
                device.client.close()
                client = wait(lambda: connect(device.port), 'the endpoint', timeout=30)
                client.send({'type': 'hello', 'token': device.token})
                first = client.until(lambda f: f['type'] in ('welcome', 'snapshot'), 'hello')
                device.client = client
                if first['type'] == 'snapshot':
                    device.take(first)
                return first['features'].get('admin', False) == expected and first
            features[person] = wait(flag, f'features.admin {expected}', timeout=60)['features']
        print('PASS features.admin is on the admin\'s devices only')

        owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
        wait(lambda: next((a for a in owner.call('list_agents')['agents']
                           if a.get('sandbox') and a['state'] == 'idle'), None),
             'georgi\'s sandbox agent to idle', timeout=120)
        mine = georgi.until(lambda: next((t for t in georgi.topics.values()
                                          if (t.get('sandbox') or {}).get('name') == name), None),
                            'georgi\'s sandbox chat', timeout=120)
        # A whole sandbox project, shared by the worker: the app shows it.
        share_id = sharer.call('share', {'project': name, 'person': 'ana'})['share']['id']
        georgi.until(lambda: [s['name'] for s in georgi.topics[mine['id']].get('shares', [])] == ['Ana'],
                     'georgi\'s chat lists Ana', timeout=60)
        assert georgi.topics[mine['id']]['shares'] == [{'id': share_id, 'name': 'Ana'}], georgi.topics[mine['id']]
        theirs = ana.until(lambda: next((t for t in ana.topics.values() if t.get('shared')), None),
                           'ana\'s shared chat', timeout=120)
        assert theirs['shared'] == {'by': 'Georgi', 'state': 'linked'}, theirs
        assert theirs['sandbox']['name'] == name, theirs
        group = ana.until(lambda: next((f['group'] for f in reversed(ana.frames) if f['type'] == 'group'
                                        and f['group']['id'] == theirs['group']
                                        and f['group'].get('shared_by')), None), 'its group', timeout=60)
        assert group['name'] == name and group['shared_by'] == 'Georgi', group
        topic = theirs['id']
        print('PASS a project share: ana\'s chat in a group of its own, georgi\'s lists her')

        # The sharer alone stops, renames, and deletes.
        for action, args in (('stop', {'topic': theirs['id']}), ('rename', {'topic': theirs['id'], 'name': 'x'})):
            refused = request(ana, 'agents', action, args)
            assert not refused['ok'] and not refused.get('uncertain'), (action, refused)
        print('PASS the sharer\'s own actions are refused to ana, sending nothing uncertain')

        def reply(device, chat, text, what, check=lambda m: True):
            since = device.send(chat, text)
            try:
                return device.until(lambda: next((m for m in device.agent_messages(chat, since) if check(m)), None),
                                    what, timeout=180)
            except AssertionError:
                print('chat said:', [m['text'][:300] for m in device.agent_messages(chat, since)])
                raise
        reply(ana, topic, 'hello from ana', 'the reply at ana', lambda m: 'SYNTHETIC REPLY' in m['text'])
        card = georgi.finds(mine['id'], lambda m: m['from'] == 'owner' and 'hello from ana' in m['text']
                            and (m.get('origin') or {}).get('kind') == 'person',
                            'ana\'s prompt as a person card at georgi')
        assert card['origin']['name'] == 'Ana' and card['text'].strip() == 'hello from ana', card
        assert 'Vendetta: from' not in card['text'], card
        own = [m for m in ana.said(topic) if m['from'] == 'owner' and 'hello from ana' in m['text']]
        assert own and all(not m.get('origin') for m in own), own
        print('PASS a collaborator\'s prompt is answered; georgi sees it as Ana\'s card, ana as her own')

        reply(georgi, mine['id'], 'hello from georgi', 'the reply at georgi', lambda m: 'SYNTHETIC REPLY' in m['text'])
        theirs_card = ana.finds(topic, lambda m: 'hello from georgi' in m['text'], 'georgi\'s prompt at ana')
        assert theirs_card['origin'] == {'kind': 'person', 'name': 'Georgi'}, theirs_card
        assert not [m for m in georgi.said(mine['id']) if 'hello from georgi' in m['text'] and m.get('origin')], 'georgi\'s own prompt became a card'
        print('PASS the sharer\'s own prompt is a person card in ana\'s chat and stays his in his')

        # The same words from both: each still sees the other's, with who sent it.
        # A prompt sent as a turn ends may be refused (nothing submitted) until
        # the agent takes input again: sent again then.
        def answered(device, chat, what):
            for _ in range(10):
                since = device.send(chat, 'same words')
                client = f'live-{device.counter}'

                def outcome():
                    if any(m.get('client_id') == client and m.get('outcome') == 'rejected'
                           for m in device.messages[since:]):
                        return 'rejected'
                    return next((m['text'] for m in device.agent_messages(chat, since)
                                 if 'SYNTHETIC REPLY' in m['text']), None)
                answer = device.until(outcome, what, timeout=180)
                if answer != 'rejected':
                    return answer
                time.sleep(1)
            raise AssertionError(f'{what}: refused every time')
        def same_words(device, chat, sender, what):
            device.finds(chat, lambda m: m['from'] == 'owner' and m['text'].strip() == 'same words'
                         and (m.get('origin') or {}).get('name') == sender, what)
        answer = answered(ana, topic, 'ana\'s same words answered')
        same_words(georgi, mine['id'], 'Ana', 'ana\'s same words at georgi')
        # Her turn's reply reaches him before he sends: a reply after his is his.
        georgi.finds(mine['id'], lambda m: m['text'] == answer, 'the reply to ana\'s same words at georgi')
        answered(georgi, mine['id'], 'georgi\'s same words answered')
        # Hers was in her chat first: his, in the same words, still shows.
        same_words(ana, topic, 'Georgi', 'georgi\'s same words at ana')
        for device, chat, person in ((ana, topic, 'ana'), (georgi, mine['id'], 'georgi')):
            same_words(device, chat, None, f'{person}\'s own same words')
        print('PASS the same words from both people show in each chat as the other\'s and their own')

        imaged = reply(ana, topic, 'please send image', 'the image at ana',
                       lambda m: any(b['mime'] == 'image/png' for b in m.get('blobs') or []))
        blob = next(b for b in imaged['blobs'] if b['mime'] == 'image/png')
        assert base64.b64decode(ana.fetch(blob['id'])['data']) == png
        paged = reply(ana, topic, 'please send page', 'the page at ana',
                      lambda m: any(b['mime'] == 'text/html' for b in m.get('blobs') or []))
        blob = next(b for b in paged['blobs'] if b['mime'] == 'text/html')
        assert b'shared plan' in base64.b64decode(ana.fetch(blob['id'])['data'])
        pages = people.root('ana') / 'state/vendetta/pages'
        copied = pages / f'{ADMIN}--{name}--plan.html'
        assert copied.read_bytes().startswith(b'<p>shared plan'), copied
        assert copied.stat().st_mode & 0o777 == 0o600
        assert not (pages / f'{name}--plan.html').exists()
        print(f'PASS a shared reply\'s image comes inline and its page is kept as {ADMIN}--{name}--plan')

        service = PushService()
        browser = bun('keys')
        key = features['ana']['web_push_key']
        subscription = {'endpoint': f'{service.origin}/push/ana', 'expirationTime': None,
                        'keys': {'p256dh': browser['p256dh'], 'auth': browser['auth']}}
        ana.client.send({'type': 'web_push_subscribe', 'key': key, 'subscription': subscription})
        ana.client.until(lambda f: f['type'] == 'web_push_registered', 'web_push_registered')
        ana.client.send({'type': 'presence', 'foreground': False})
        reply(georgi, mine['id'], 'push me', 'the reply at georgi', lambda m: 'SYNTHETIC REPLY' in m['text'])
        wait(lambda: service.requests, 'a push at ana', timeout=60)
        _, headers, body = service.requests[0]
        opened = bun('open', stdin=json.dumps({
            'jwk': browser['jwk'], 'p256dh': browser['p256dh'], 'auth': browser['auth'],
            'body': base64.urlsafe_b64encode(body).decode(), 'authorization': headers['authorization'],
            'key': key}))
        notice = json.loads(opened['plaintext'])
        assert notice['topic'] == topic and 'SYNTHETIC REPLY' in notice['body'], notice
        assert '\ue000' not in notice['title'] and 'Vendetta: from' not in notice['title'], notice
        print(f'PASS a shared chat\'s finished turn pushes ana\'s browser: {notice["title"]!r}')

        sharer.call('unshare', {'id': share_id})
        ana.until(lambda: any(f['type'] == 'topic_deleted' and f['topic'] == topic for f in ana.frames),
                  'ana\'s chat to go', timeout=90)
        print('PASS a share ended by the sharer takes the receiver\'s chat away')

        # Shared again: a new chat, which ana leaves.
        again = sharer.call('share', {'project': name, 'person': 'ana'})['share']
        back = ana.until(lambda: next((t for t in ana.topics.values() if t.get('shared') and t['id'] != topic
                                       and t['id'] not in {f['topic'] for f in ana.frames
                                                           if f['type'] == 'topic_deleted'}), None),
                         'the chat back at ana', timeout=120)
        reply(ana, back['id'], 'hello again', 'the reply after sharing again', lambda m: 'SYNTHETIC REPLY' in m['text'])
        ana_control.call('leave_share', {'id': again['id']})
        wait(lambda: not owner.call('shares')['given'], 'the share gone at georgi', timeout=60)
        ana.until(lambda: any(f['type'] == 'topic_deleted' and f['topic'] == back['id'] for f in ana.frames),
                  'the left chat to go', timeout=90)
        print('PASS shared again, the chat comes back and takes prompts; ana leaves the share')
        for device in devices.values():
            device.client.close()
        print('sharing app test passed')
    except BaseException:
        log = scratch / 'georgi.log'
        if log.exists():
            print('--- georgi.log', log.read_text()[-5000:], sep='\n')
        print('--- ana\'s worker', people.log('ana')[-5000:], sep='\n')
        raise
    finally:
        workers.close()
        model.terminate()
        run([runtime, 'rm', '--force', container], check=False)
        for volume in (f'{container}-claude', f'{container}-state'):
            run([runtime, 'volume', 'rm', volume], check=False)
        if tag:
            run([runtime, 'image', 'rm', tag], check=False)
        if not had_base:
            run([runtime, 'image', 'rm', base], check=False)
        run(['tmux', '-S', str(tmux), 'kill-server'], check=False)
        for runtime_dir in runtime_dirs:
            shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = run([runtime, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        assert container not in left, f'{container} was left behind'


if __name__ == '__main__':
    main()
