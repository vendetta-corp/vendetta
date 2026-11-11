#!/usr/bin/env python3
"""Shares in the apps: the real messaging plugin on two owned workers.

After cargo build --release --locked:
    python3 tests/sharing_app.py [--runtime docker|podman] [--keep]
Two owned workers stand for two people on this computer, georgi (the admin) and
ana, as tests/sharing.py has them (`MUXSCOPE_PEER_TEST`), each with its own
state, tmux server, and the real messaging plugin's app endpoint, and a device
paired with each. georgi's worker links an owned machine (`muxscope-test-*`
container, volumes, and image) whose Claude talks to a synthetic loopback model
inside it.

Checks: the admin flag on georgi's device only; people for the share sheet, and
admin requests refused on ana's; a project share from georgi's device; ana's
chat in a group of its own with the sharer, georgi's with who sees it; no chat
shares or roles; ana's prompt
answered in ana's chat and a person card with her name in georgi's; georgi's own
prompt a person card in ana's; a shared reply's image and page at ana, the page
kept as PERSON--MACHINE--PAGE; a push on ana's stand-in push service for a
shared chat's finished turn; the share ended from georgi's device takes ana's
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
from app_machine_live import PAGES, Device, connect, listening  # noqa: E402
from app_transport import free_port  # noqa: E402
from machines import BINARY, RELAY, TOKEN, Owner, proxy_fixture, run, tiny_png, wait  # noqa: E402
from web_push import PushService, bun  # noqa: E402

PEOPLE = ('georgi', 'ana')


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
    plugin = BINARY.parent / 'muxscope-messaging'
    assert BINARY.is_file() and plugin.is_file(), 'Build the release binaries first'
    assert shutil.which(runtime), f'{runtime} is not installed'
    assert shutil.which('bun'), 'bun is needed for the stand-in browser'
    pid = os.getpid()
    prefix = f'muxscope-test-{pid}-'
    name = 'groceries'
    container = prefix + name
    scratch = Path(tempfile.mkdtemp(prefix='mxsa-', dir=os.environ.get('MUXSCOPE_TEST_TMP')))
    sockets_of = {person: f'muxscope-test-peer-{pid}-{person}' for person in PEOPLE}
    seam = [{'name': person, 'display_name': person.capitalize(), 'admin': person == 'georgi',
             'socket': sockets_of[person]} for person in PEOPLE]
    envs, configs, tmux, ports = {}, {}, {}, {}
    runtime_dirs = []
    repo = scratch / name
    for person in PEOPLE:
        env = dict(os.environ)
        for variable in ('TMUX', 'TMUX_PANE', 'MUXSCOPE_CONTROL_SOCKET', 'MUXSCOPE_CONFIG'):
            env.pop(variable, None)
        runtime_dir = Path(tempfile.mkdtemp(prefix=f'mxsa-{person[0]}-'))
        runtime_dirs.append(runtime_dir)
        home = scratch / person
        env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
                   XDG_RUNTIME_DIR=str(runtime_dir),
                   MUXSCOPE_PEER_TEST=json.dumps({'me': person, 'people': seam}))
        (home / 'state/muxscope').mkdir(parents=True, mode=0o700)
        (home / 'state').chmod(0o700)
        envs[person] = env
        tmux[person] = runtime_dir / 'tmux.sock'
        ports[person] = free_port()
        configs[person] = scratch / f'{person}.toml'
        env['MUXSCOPE_CONFIG'] = str(configs[person])
    relay_socket = runtime_dirs[0] / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    app = {person: f'''
[plugins.messaging.app]
listen = "127.0.0.1:{ports[person]}"
public_url = "wss://{person}.example.invalid:{ports[person]}/v1"
''' for person in PEOPLE}
    model, proxy_table = proxy_fixture(scratch)
    configs['georgi'].write_text(owned_worker.tmux_table(tmux['georgi']) + proxy_table + f'''
[machines]
runtime = "{runtime}"
image = "muxscope-test-machine"
prefix = "{prefix}"
memory = "1g"

[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay_socket}"
''' + app['georgi'])
    configs['ana'].write_text(owned_worker.tmux_table(tmux['ana']) + app['ana'])
    owned_worker.container_projects(envs['georgi'], {name: repo})
    cli = [str(BINARY), '--config', str(configs['georgi']), 'machine']
    tag = None
    base = 'docker.io/library/debian:trixie-slim'
    had_base = run([runtime, 'image', 'inspect', base], check=False).returncode == 0
    workers = contextlib.ExitStack()
    try:
        run(['git', 'init', '-q', '-b', 'main', str(repo)])
        run(['git', '-C', str(repo), '-c', 'user.name=o', '-c', 'user.email=o@x', 'commit', '-q',
             '--allow-empty', '-m', 'init'])
        run([*cli, 'image', 'build'], env=envs['georgi'], timeout=900)
        tag = json.loads((scratch / 'georgi/state/muxscope/machines/image.json').read_text())['tag']
        run([*cli, 'create', name], env=envs['georgi'])
        clone = scratch / 'georgi/state/muxscope/machines' / name / name
        inside = [runtime, 'exec', container]
        wait(lambda: run([*inside, 'tmux', '-L', 'muxscope', 'has-session', '-t', name],
                         check=False).returncode == 0, 'the machine\'s tmux session')
        png = tiny_png()
        run([*inside, 'python3', '-c', f'open("{clone}/plot.png", "wb").write(bytes.fromhex("{png.hex()}"))'])
        run([*inside, 'sh', '-c', f'mkdir -p {PAGES} && echo "<p>shared plan</p>" > {PAGES}/plan.html'])
        print('PASS image build and machine create, its Claude through the proxy')

        for person in PEOPLE:
            run(['tmux', '-S', str(tmux[person]), '-f', '/dev/null', 'new-session', '-d', '-s',
                 name if person == 'georgi' else person, '-x', '160', '-y', '45', '-c', str(scratch)],
                env=envs[person])
            workers.enter_context(owned_worker.worker(
                BINARY, tmux[person], configs[person], envs[person], scratch / f'{person}.log'))
        owner = Owner(relay_socket)
        ana_control = owned_worker.Control(envs['ana'])
        wait(lambda: any(p['name'] == 'georgi' and p['state'] == 'linked'
                         for p in ana_control.call('people')['people']), 'ana linked to georgi', timeout=60)
        wait(lambda: any(p['name'] == 'ana' and p['state'] == 'linked'
                         for p in owner.call('people')['people']), 'georgi linked to ana', timeout=60)

        devices = {}
        for person in PEOPLE:
            pairing = wait(lambda: (lambda done: done.returncode == 0 and done.stdout)(
                run([str(plugin), 'app', 'pair'], env=envs[person], check=False, timeout=20)),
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

        people = request(ana, 'people', 'list')
        assert people['ok'], people
        listed = {p['name']: p for p in people['value']['people']}
        assert listed['ana']['me'] and not listed['ana']['admin'], listed
        assert listed['georgi'] == {'name': 'georgi', 'display_name': 'Georgi', 'admin': True, 'me': False,
                                    'state': 'linked'}, listed
        for kind, action, args in (('people', 'add', {'name': 'mira'}), ('people', 'instances', {}),
                                   ('claude_login', None, {}), ('projects', 'list', {'instance': 'georgi'})):
            refused = request(ana, kind, action, args)
            assert not refused['ok'] and refused['reason'] == 'admin_only' and not refused['uncertain'], refused
        print('PASS every device lists people; ana\'s devices are refused the admin\'s requests')

        owner.call('create_agent', {'project': name, 'provider': 'claude', 'cwd': str(repo)}, timeout=240)
        wait(lambda: next((a for a in owner.call('list_agents')['agents']
                           if a.get('machine') and a['state'] == 'idle'), None),
             'georgi\'s machine agent to idle', timeout=120)
        mine = georgi.until(lambda: next((t for t in georgi.topics.values()
                                          if (t.get('machine') or {}).get('name') == name), None),
                            'georgi\'s machine chat', timeout=120)
        refused = request(georgi, 'shares', 'share', {'project': 'nope', 'person': 'ana'})
        assert not refused['ok'] and refused['reason'] == 'not_container', refused
        # A whole container project, with one level of access.
        shared = request(georgi, 'shares', 'share', {'project': name, 'person': 'ana'})
        assert shared['ok'] and shared['value']['share']['project'] == name, shared
        share_id = shared['value']['share']['id']
        georgi.until(lambda: [s['name'] for s in georgi.topics[mine['id']].get('shares', [])] == ['Ana'],
                     'georgi\'s chat lists Ana', timeout=60)
        event = georgi.until(lambda: next((f for f in reversed(georgi.frames) if f['type'] == 'shares'
                                           and f['given']), None), 'the shares event', timeout=60)
        assert event['given'][0]['id'] == share_id and event['given'][0]['project'] == name, event
        assert georgi.topics[mine['id']]['shares'] == [{'id': share_id, 'name': 'Ana'}], georgi.topics[mine['id']]
        theirs = ana.until(lambda: next((t for t in ana.topics.values() if t.get('shared')), None),
                           'ana\'s shared chat', timeout=120)
        assert theirs['shared'] == {'by': 'Georgi', 'state': 'linked'}, theirs
        assert theirs['machine']['name'] == name, theirs
        group = ana.until(lambda: next((f['group'] for f in reversed(ana.frames) if f['type'] == 'group'
                                        and f['group']['id'] == theirs['group']
                                        and f['group'].get('shared_by')), None), 'its group', timeout=60)
        assert group['name'] == name and group['shared_by'] == 'Georgi', group
        received = request(ana, 'shares', 'list')['value']['received']
        assert [(s['id'], s['by'], s.get('group')) for s in received] == [(share_id, 'Georgi', theirs['group'])], \
            (received, theirs['group'], [f['group'] for f in ana.frames if f['type'] == 'group'])
        topic = theirs['id']
        print('PASS a project share from the app: ana\'s chat in a group of its own, georgi\'s lists her')

        # The admin's real worker methods: the container project with its share, and the proxy's status.
        listed = request(georgi, 'projects', 'list')
        assert listed['ok'], listed
        project = next(p for p in listed['value']['projects'] if p['name'] == name)
        assert project['shares'] == [{'id': share_id, 'name': 'Ana'}], project
        login = request(georgi, 'claude_login')
        assert login['ok'] and login['value']['plugin'] == 'running', login
        assert any(t['id'] == f'machine:{name}' for t in login['value']['targets']), login
        assert TOKEN not in json.dumps(login), 'the Claude login\'s status carried the token'
        print('PASS the admin\'s device lists its container project with the share, and the Claude login\'s status')

        assert not request(georgi, 'shares', 'set_role', {'id': share_id, 'role': 'viewer'})['ok']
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
        card = georgi.until(lambda: next((m for m in georgi.messages if m.get('topic') == mine['id']
                                          and m['from'] == 'owner' and 'hello from ana' in m['text']
                                          and (m.get('origin') or {}).get('kind') == 'person'), None),
                            'ana\'s prompt as a person card at georgi', timeout=120)
        assert card['origin']['name'] == 'Ana' and card['text'].strip() == 'hello from ana', card
        assert 'Muxscope: from' not in card['text'], card
        own = [m for m in ana.messages if m.get('topic') == topic and m['from'] == 'owner'
               and 'hello from ana' in m['text']]
        assert own and all(not m.get('origin') for m in own), own
        print('PASS a collaborator\'s prompt is answered; georgi sees it as Ana\'s card, ana as her own')

        reply(georgi, mine['id'], 'hello from georgi', 'the reply at georgi', lambda m: 'SYNTHETIC REPLY' in m['text'])
        theirs_card = ana.until(lambda: next((m for m in ana.messages if m.get('topic') == topic
                                              and 'hello from georgi' in m['text']), None),
                                'georgi\'s prompt at ana', timeout=120)
        assert theirs_card['origin'] == {'kind': 'person', 'name': 'Georgi'}, theirs_card
        assert not [m for m in georgi.messages if m.get('topic') == mine['id'] and 'hello from georgi' in m['text']
                    and m.get('origin')], 'georgi\'s own prompt became a card'
        print('PASS the sharer\'s own prompt is a person card in ana\'s chat and stays his in his')

        imaged = reply(ana, topic, 'please send image', 'the image at ana',
                       lambda m: any(b['mime'] == 'image/png' for b in m.get('blobs') or []))
        blob = next(b for b in imaged['blobs'] if b['mime'] == 'image/png')
        assert base64.b64decode(ana.fetch(blob['id'])['data']) == png
        paged = reply(ana, topic, 'please send page', 'the page at ana',
                      lambda m: any(b['mime'] == 'text/html' for b in m.get('blobs') or []))
        blob = next(b for b in paged['blobs'] if b['mime'] == 'text/html')
        assert b'shared plan' in base64.b64decode(ana.fetch(blob['id'])['data'])
        copied = scratch / 'ana/state/muxscope/pages' / f'georgi--{name}--plan.html'
        assert copied.read_bytes().startswith(b'<p>shared plan'), copied
        assert copied.stat().st_mode & 0o777 == 0o600
        assert not (scratch / 'ana/state/muxscope/pages' / f'{name}--plan.html').exists()
        print('PASS a shared reply\'s image comes inline and its page is kept as georgi--groceries--plan')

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
        assert '\ue000' not in notice['title'] and 'Muxscope: from' not in notice['title'], notice
        print(f'PASS a shared chat\'s finished turn pushes ana\'s browser: {notice["title"]!r}')

        ended = request(georgi, 'shares', 'unshare', {'id': share_id})
        assert ended['ok'], ended
        ana.until(lambda: any(f['type'] == 'topic_deleted' and f['topic'] == topic for f in ana.frames),
                  'ana\'s chat to go', timeout=90)
        print('PASS a share ended from the sharer\'s device takes the receiver\'s chat away')

        # Shared again: a new chat, which ana leaves.
        again = request(georgi, 'shares', 'share', {'project': name, 'person': 'ana'})
        assert again['ok'], again
        back = ana.until(lambda: next((t for t in ana.topics.values() if t.get('shared') and t['id'] != topic
                                       and t['id'] not in {f['topic'] for f in ana.frames
                                                           if f['type'] == 'topic_deleted'}), None),
                         'the chat back at ana', timeout=120)
        reply(ana, back['id'], 'hello again', 'the reply after sharing again', lambda m: 'SYNTHETIC REPLY' in m['text'])
        left = request(ana, 'shares', 'leave', {'id': again['value']['share']['id']})
        assert left['ok'], left
        wait(lambda: not owner.call('shares')['given'], 'the share gone at georgi', timeout=60)
        ana.until(lambda: any(f['type'] == 'topic_deleted' and f['topic'] == back['id'] for f in ana.frames),
                  'the left chat to go', timeout=90)
        print('PASS shared again, the chat comes back and takes prompts; ana leaves the share')
        for device in devices.values():
            device.client.close()
        print('sharing app test passed')
    except BaseException:
        for person in PEOPLE:
            log = scratch / f'{person}.log'
            if log.exists():
                print(f'--- {person}.log', log.read_text()[-5000:], sep='\n')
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
        for person in PEOPLE:
            run(['tmux', '-S', str(tmux[person]), 'kill-server'], check=False)
        for runtime_dir in runtime_dirs:
            shutil.rmtree(runtime_dir, ignore_errors=True)
        if not options.keep:
            shutil.rmtree(scratch, ignore_errors=True)
        left = run([runtime, 'ps', '-a', '--format', '{{.Names}}'], check=False).stdout.split()
        assert container not in left, f'{container} was left behind'


if __name__ == '__main__':
    main()
