#!/usr/bin/env python3
"""Apps on the coordinator, end to end, on owned processes only: one owned
coordinator running its own app plugin, and two owned workers A and B, each
with its own app plugin and a fixture agent. A test device pairs with the
coordinator and sees both workers' agents; a prompt through it reaches B's
agent; the same token works directly on A; and an alert from B's agent is
pushed exactly once, to a stand-in push service, while both workers are linked.

Devices each worker paired before it joined carry over: the coordinator adopts
both workers' and pushes to them. The coordinator's app takes the web push key
of A (the Master's worker, as the first enrolled), so it pushes to A's browser
itself; B's browser, subscribed to B's own key, is pushed once by B, linked or
not. Only `coordinator revoke` removes a device, everywhere.

A Chats start from the coordinator's app at A's own place, `a`, runs on A, the worker
that answers the rest for it. A new chat on either worker gets its first reply, once, though
it may be written before the router sees the agent. A coordinator whose messaging state
was reset keeps one chat per conversation."""
import contextlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import owned_worker
from app_transport import Client
from coordinator import AGENT, BINARY, Coordinator, cli, kill
from fixtures import waiting  # noqa: E402
from web_push import PushService, bun

POLL_MS = 200

# An omp stand-in that answers each message in its transcript at once, as a
# stand-in model does: its first reply is often written before a router
# through the fleet sees the agent.
FAKE = '''#!{python}
import ctypes, datetime, json, os, pathlib, sys, time, tty
ctypes.CDLL(None).prctl(15, b"omp", 0, 0, 0)
temp = pathlib.Path({temp!r})
pane = os.environ["TMUX_PANE"]
pid = os.getpid()
start = pathlib.Path(f"/proc/{{pid}}/stat").read_text().rsplit(")", 1)[1].split()[19]
session = "fake-" + str(pid)
# Raw before it says it is ready: going raw drops whatever was typed before it.
tty.setraw(0)
hook_path = pathlib.Path({hooks!r}) / (str(pid) + ".json")
def hook(session_id):
    record = dict(provider="omp", pid=pid, process_start=start, session_id=session_id,
                  state="idle", detail="Fixture ready", updated_ms=int(time.time() * 1000))
    hook_path.with_suffix(".tmp").write_text(json.dumps(record))
    hook_path.with_suffix(".tmp").replace(hook_path)
hook(session)
folder = pathlib.Path({sessions!r}) / "sessions" / "fake"
folder.mkdir(parents=True, exist_ok=True)
transcript = folder / ("2026-01-01T00-00-00_" + session + ".jsonl")
def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat().replace("+00:00", "Z")
def append(record):
    with open(transcript, "a") as file:
        file.write(json.dumps(record) + "\\n")
(temp / ("pid-" + pane)).write_text(str(pid))
os.write(1, b"\\x1b[2J\\x1b[?2004h\\x1b[HFIXTURE READY")
pending = b""
turns = 0
with open(temp / ("input-" + pane), "ab", buffering=0) as log:
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        log.write(data)
        pending += data
        while b"\\r" in pending:
            line, _, pending = pending.partition(b"\\r")
            text = line.replace(b"\\x1b[200~", b"").replace(b"\\x1b[201~", b"").decode(errors="replace").strip()
            if not text:
                continue
            if not transcript.exists():
                append(dict(type="session", version=3, id=session, timestamp=now(), cwd=os.getcwd()))
            turns += 1
            append(dict(type="message", id=f"u{{turns}}", timestamp=now(),
                        message=dict(role="user", content=[dict(type="text", text=text)])))
            append(dict(type="message", id=f"a{{turns}}", timestamp=now(),
                        message=dict(role="assistant", content=[dict(type="text", text="Answered: " + text)],
                                     stopReason="stop")))
'''


def one_each(snapshot, named):
    """Each conversation once in `snapshot`, and each chat titled in `named` naming its worker."""
    by_key = {}
    for topic in snapshot.get('topics', []):
        by_key.setdefault(topic.get('fleet_key'), []).append(topic)
    doubled = {key: [(t['id'], t.get('title'), t.get('worker')) for t in topics]
               for key, topics in by_key.items() if key and len(topics) > 1}
    assert not doubled, f'Chats listed twice: {doubled}'
    for title, worker in named.items():
        chats = [t for t in snapshot['topics'] if t.get('title') == title]
        assert [(t.get('worker') or {}).get('name') for t in chats] == [worker], chats


def connect(port, origin=None):
    """A connection to the app port, or None while it is not served yet: refused,
    or answered without the upgrade (a 404 before the app's route is up).
    With `origin`, as a browser's page there."""
    try:
        return Client(port, origin)
    except (OSError, AssertionError):
        return None


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    with tempfile.TemporaryDirectory(prefix='vt-ca-', dir='/tmp') as temporary, \
            contextlib.ExitStack() as stack:
        temp = Path(temporary)
        base = {key: value for key, value in os.environ.items() if key not in ('TMUX', 'TMUX_PANE')}

        def environment(name):
            env = {**base, 'XDG_STATE_HOME': str(temp / name / 's'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'),
                   'VENDETTA_TEST_COORDINATOR_POLL_MS': str(POLL_MS)}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        def log(name):
            return (temp / f'{name}.log').read_text(errors='replace')[-3000:]

        coordinator_env = environment('coordinator')
        port = waiting.free_port()
        app_port = waiting.free_port()
        coordinator_config = temp / 'coordinator/config/vendetta/coordinator.toml'
        coordinator_config.write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
        coordinator_log = open(temp / 'coordinator.log', 'ab')

        def run_coordinator():
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=owned_worker.guarded(coordinator_env),
                                       stdout=coordinator_log, stderr=coordinator_log)
            stack.callback(lambda: (process.poll() is None and process.terminate(), process.wait(timeout=60)))
            return process
        coordinator = run_coordinator()
        control = Coordinator(coordinator_env, 'capps-test')

        # An omp stand-in on each worker, for starts there.
        fixtures = temp / 'fixtures'
        fixtures.mkdir()
        sessions = temp / 'omp-agent'
        fakes = {}
        for name in ('a', 'b'):
            fake = temp / f'bin-{name}/omp'
            fake.parent.mkdir()
            fake.write_text(FAKE.format(python=sys.executable, temp=str(fixtures),
                                        hooks=str(temp / name / 's/vendetta'), sessions=str(sessions)))
            fake.chmod(0o755)
            fakes[name] = fake

        workers = {}
        for name in ('a', 'b'):
            env = environment(name)
            env['PATH'] = str(fakes[name].parent) + os.pathsep + env['PATH']
            env['TERM'] = 'xterm-256color'
            env['PI_CODING_AGENT_DIR'] = str(sessions)
            config = temp / name / 'worker.toml'
            worker_port = waiting.free_port()
            config.write_text(f'icons = "text"\n[plugins.terminal-tmux]\nsocket = {str(temp / name / "tmux.sock")!r}\n'
                              f'[plugins.app]\nlisten = "127.0.0.1:{worker_port}"\n'
                              f'public_url = "wss://{name}.example.invalid:{worker_port}/v1"\n')
            process = stack.enter_context(owned_worker.worker(
                BINARY, str(temp / name / 'tmux.sock'), config, env, temp / f'{name}.log'))
            workers[name] = dict(env=env, config=config, process=process, port=worker_port,
                                 control=owned_worker.Control(env, f'capps-{name}'))

        # Before either joins, a device of each worker's own, paired with its app.
        service = PushService()
        stack.callback(service.server.shutdown)
        browser = bun('keys')
        own = {}
        for name in ('a', 'b'):
            pairing = cli(workers[name]['env'], workers[name]['config'], 'app', 'pair', '--json')
            assert pairing.returncode == 0, (pairing, log(name))
            device = waiting.wait(lambda: connect(workers[name]['port']), f'{name}\'s app did not listen', 60)
            device.send({'type': 'pair', 'code': json.loads(pairing.stdout)['code'], 'device_name': f'{name} phone'})
            own[name] = dict(token=device.until(lambda f: f['type'] == 'paired', 'paired')['token'])
            start = device.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            own[name]['key'] = start['features']['web_push_key']
            # Its browser subscribes to the worker's own key.
            device.send({'type': 'web_push_subscribe', 'key': own[name]['key'], 'subscription': {
                'endpoint': f'{service.origin}/push/{name}-phone', 'expirationTime': None,
                'keys': {'p256dh': browser['p256dh'], 'auth': browser['auth']}}})
            device.until(lambda f: f['type'] == 'web_push_registered', 'web_push_registered')
            device.close()

        # A joins first: the Master's worker, whose devices the coordinator adopts.
        url = f'http://127.0.0.1:{port}'
        for name in ('a', 'b'):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=coordinator_env,
                                     capture_output=True, text=True, timeout=30)
            assert invited.returncode == 0, invited
            joined = cli(workers[name]['env'], workers[name]['config'], 'coordinator', 'join', url,
                         invited.stdout.strip(), '--name', name)
            assert joined.returncode == 0, joined
            workers[name]['id'] = json.loads(
                (temp / name / 's/vendetta/coordinator/enrollment.json').read_text())['worker_id']
        for name in ('a', 'b'):
            waiting.wait(lambda: workers[name]['control'].call('coordinator_status')['state'] == 'linked',
                         lambda: f'{name} did not link: {log(name)}', 60)

        # The app is turned on once the workers are linked: it starts with A's devices and key.
        notifications = temp / 'coordinator/s/vendetta-coordinator/plugins/vendetta/notifications'
        waiting.wait(lambda: (notifications / 'web-push.json').exists(),
                     lambda: f'the coordinator took no web push key: {log("coordinator")}', 60)
        coordinator.terminate()
        coordinator.wait(timeout=60)
        with open(coordinator_config, 'a') as file:
            file.write(f'[app]\nlisten = "127.0.0.1:{app_port}"\n'
                       f'public_url = "wss://coordinator.example.invalid:{app_port}/v1"\n')
        coordinator = run_coordinator()
        for name in ('a', 'b'):
            waiting.wait(lambda: workers[name]['control'].call('coordinator_status')['state'] == 'linked',
                         lambda: f'{name} did not link again: {log(name)}', 60)

        # A fixture agent on each worker, in a project of its own.
        launcher = temp / 'agent.py'
        launcher.write_text(AGENT)
        agents = {}
        for name in ('a', 'b'):
            project = temp / f'{name}-project'
            (project / '.git').mkdir(parents=True)
            ready = temp / f'{name}-ready'
            subprocess.run([sys.executable, str(launcher), str(temp / name / 's/vendetta'), str(ready)],
                           cwd=project, env=workers[name]['env'], check=True, timeout=10)
            pid = int(waiting.wait(lambda: ready.exists() and ready.read_text(), f'No agent on {name}'))
            stack.callback(lambda pid=pid: kill(pid))
            agents[name] = waiting.wait(lambda: next(
                (agent for agent in workers[name]['control'].call('list_agents')['agents']
                 if agent['pid'] == pid), None), f'{name} does not list its agent', 30)

        # Pair with the coordinator's app.
        paired = subprocess.run([str(BINARY), 'coordinator', 'pair', '--json'], env=coordinator_env,
                                capture_output=True, text=True, timeout=60)
        assert paired.returncode == 0, (paired, log('coordinator'))
        code = json.loads(paired.stdout)['code']
        def stuck():
            tree = subprocess.run(['ps', '-eo', 'pid,ppid,args', '--forest'], capture_output=True, text=True).stdout
            mine = '\n'.join(line for line in tree.splitlines() if str(temp) in line or 'vendetta' in line and
                             ('relay' in line or 'vendetta-app' in line))
            pids = [line.split()[0] for line in tree.splitlines()
                    if str(temp) in line or ('coordinator relay' in line) or ('target/itest/vendetta' in line)]
            sockets = subprocess.run(['ss', '-xpn'], capture_output=True, text=True).stdout
            queued = '\n'.join(line for line in sockets.splitlines()
                               if any(f'pid={pid},' in line for pid in pids)
                               and not line.split()[2:4] == ['0', '0'])
            waits = ''
            for line in tree.splitlines():
                if 'coordinator relay' in line or ('itest/vendetta-app' in line) or ('itest/vendetta --socket' in line):
                    pid = line.split()[0]
                    for task in sorted(Path(f'/proc/{pid}/task').glob('*')):
                        with contextlib.suppress(OSError):
                            name = (task / 'comm').read_text().strip()
                            wchan = (task / 'wchan').read_text().strip()
                            if 'coordinator' in name or 'relay' in name or 'control' in name or 'vendetta' in name \
                                    or task.name == pid or 'app' in name:
                                waits += f'{pid}/{task.name} {name}: {wchan}\n'
            return mine + '\nQUEUED:\n' + queued + '\nWAITS:\n' + waits
        client = waiting.wait(lambda: connect(app_port), lambda: f'{stuck()}\nThe coordinator\'s app did not listen: '
                              f'{log("coordinator")} A: {log("a")} B: {log("b")}', 60)
        client.send({'type': 'pair', 'code': code, 'device_name': 'Coordinator test'})
        token = client.until(lambda f: f['type'] == 'paired', 'paired')['token']
        snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
        print('PASS a device pairs with the coordinator\'s own app')

        # Both workers' agents, as each told them.
        topics = {}
        seen = []

        def topic_of(name):
            for frame in [snapshot, *seen]:
                for topic in frame.get('topics', []) + ([frame['topic']] if frame.get('type') == 'topic' else []):
                    if topic.get('title') == f'{name}-project':
                        return topic
            return None
        for name in ('a', 'b'):
            if not topic_of(name):
                try:
                    client.until(lambda f: seen.append(f) or topic_of(name) is not None,
                                 f'{name}\'s agent as a chat', timeout=60)
                except AssertionError:
                    shown = [(t.get('title'), t.get('group')) for t in snapshot.get('topics', [])]
                    shown += [(f['topic'].get('title'), f['topic'].get('group')) for f in seen if f.get('type') == 'topic']
                    raise AssertionError(f'No chat for {name}\'s agent; chats: {shown}; '
                                         f'A lists {workers["a"]["control"].call("list_agents")["agents"]}')
            topics[name] = topic_of(name)
        print('PASS the coordinator\'s app shows both workers\' agents')

        # The workers' app endpoints, from the coordinator's registry.
        again = waiting.wait(lambda: connect(app_port), 'reconnect', 30)
        again.send({'type': 'hello', 'token': token})
        fresh = again.until(lambda f: f['type'] in ('snapshot', 'welcome'), 'a fresh snapshot')
        addresses = {worker['name']: worker for worker in fresh.get('workers', [])}
        assert addresses.get('a', {}).get('url') == f'wss://a.example.invalid:{workers["a"]["port"]}/v1', fresh.get('workers')
        assert addresses.get('b', {}).get('id') == workers['b']['id'], fresh.get('workers')
        assert [addresses.get(name, {}).get('state') for name in ('a', 'b')] == ['linked', 'linked'], fresh.get('workers')
        assert not fresh.get('self_worker'), fresh.get('self_worker')
        again.close()
        print('PASS the snapshot names every worker\'s app endpoint and that it is linked')
        # A worker takes the web app's page, here the one open on its own computer; the coordinator has none.
        waiting.wait(lambda: connect(workers['a']['port'], 'http://127.0.0.1:8742'), 'A takes the web app\'s page', 30).close()
        assert not connect(workers['a']['port'], f'https://coordinator.example.invalid:{app_port}')
        print('PASS a worker takes the web app\'s page and not one at its coordinator\'s address')
        # Over workers with chats of their own, a fresh coordinator shows one chat per conversation.
        def snapshot_now():
            look = connect(app_port)
            if not look:
                return None
            try:
                look.send({'type': 'hello', 'token': token})
                return look.until(lambda f: f['type'] in ('snapshot', 'welcome'), 'a snapshot')
            # An app still starting may close a connection: not yet.
            except (AssertionError, OSError, EOFError):
                return None
            finally:
                look.close()

        def bound_snapshot(titles):
            shown = snapshot_now()
            if not shown:
                return None
            # Every chat of a live agent bound, as the router names it, and its worker
            # named.
            live = [t for t in shown.get('topics', []) if t.get('title') in titles]
            return shown if len(live) >= len(titles) and all(
                t.get('fleet_key') and t.get('worker') for t in live) else None
        one_each(waiting.wait(lambda: bound_snapshot(('a-project', 'b-project')), 'The coordinator\'s app never bound its chats', 60),
                 {'a-project': 'a', 'b-project': 'b'})
        print('PASS one chat per conversation, each naming its worker')

        # A prompt through the coordinator reaches B's agent: B answers that it has no terminal.
        client.send({'type': 'send', 'client_id': 'c1', 'topic': topics['b']['id'], 'text': 'from the phone'})
        answer = client.until(lambda f: f['type'] in ('sent', 'send_failed') and f.get('client_id') == 'c1',
                              'the send\'s answer', timeout=60)
        assert answer['type'] == 'sent', answer
        after = []
        try:
            client.until(lambda f: after.append(f) or 'terminal' in json.dumps(f), 'B\'s refusal', timeout=30)
        except AssertionError:
            pass
        print('frames after the send:', json.dumps([f for f in after if f.get('type') not in ('ui',)])[:3000])
        # And a rename from the device: B lists its agent by the new name.
        client.send({'type': 'agents', 'request': 'r1', 'action': 'rename',
                     'args': {'topic': topics['b']['id'], 'name': 'Named from the phone'}})
        renamed = client.until(lambda f: f['type'] in ('agents_result', 'error') and 'r1' in (f.get('request'), f.get('id')),
                               'the rename\'s answer', timeout=60)
        assert renamed.get('ok'), renamed
        waiting.wait(lambda: any(agent['title'] == 'Named from the phone'
                                 for agent in workers['b']['control'].call('list_agents')['agents']),
                     'The rename did not reach B', 30)
        print('PASS a prompt and a rename through the coordinator reach B\'s agent')


        def names(name):
            copy = temp / name / 's/vendetta/notifications/app-devices.json'
            return sorted(device['name'] for device in json.loads(copy.read_text()).get('devices', []))

        def listed():
            done = subprocess.run([str(BINARY), 'coordinator', 'devices'], env=coordinator_env,
                                  capture_output=True, text=True, timeout=60)
            assert done.returncode == 0, done
            return {device['name']: device for device in json.loads(done.stdout)}

        def works(port, token):
            direct = waiting.wait(lambda: connect(port), f'no app on {port}', 30)
            direct.send({'type': 'hello', 'token': token})
            first = direct.until(lambda f: f['type'] in ('snapshot', 'welcome', 'error', 'closed'), 'an answer')
            direct.close()
            return first['type'] in ('snapshot', 'welcome')

        # Each worker's own devices joined the coordinator's, and every device reached every worker.
        every = ['Coordinator test', 'a phone', 'b phone']
        for name in ('a', 'b'):
            waiting.wait(lambda: names(name) == every,
                         lambda: f'{name} holds {names(name)}: {log(name)} {log("coordinator")}', 30)
        assert sorted(listed()) == every, listed()
        for name, port_of, device_token in (('the coordinator\'s device', workers['a']['port'], token),
                                           ('A\'s own device', workers['a']['port'], own['a']['token']),
                                           ('A\'s own device', app_port, own['a']['token']),
                                           ('B\'s own device', workers['b']['port'], own['b']['token']),
                                           ('B\'s own device', app_port, own['b']['token'])):
            assert works(port_of, device_token), f'{name} does not work on {port_of}'
        print('PASS each worker\'s own device carries over: in coordinator devices, working on the coordinator and its worker')

        # An alert from B's agent, pushed once: by the coordinator's app, never A's or B's own.
        key = fresh['features']['web_push_key'] if 'features' in fresh else snapshot['features']['web_push_key']
        assert key == own['a']['key'], 'The coordinator\'s app did not take A\'s web push key'
        subscription = {'endpoint': f'{service.origin}/push/coordinator', 'expirationTime': None,
                        'keys': {'p256dh': browser['p256dh'], 'auth': browser['auth']}}
        client.send({'type': 'web_push_subscribe', 'key': key, 'subscription': subscription})
        client.until(lambda f: f['type'] == 'web_push_registered', 'web_push_registered')
        for name in ('a', 'b'):
            copy = temp / name / 's/vendetta/notifications/app-devices.json'
            waiting.wait(lambda: any('web_push' in device and device['name'] == 'Coordinator test'
                                     for device in json.loads(copy.read_text())['devices']),
                         f'The subscription did not reach {name}', 30)
        # The workers' own apps would push to the same subscription: none may.
        time.sleep(3 * POLL_MS / 1000)  # sleep-ok: polls in which the workers' own apps may not push
        alerted = subprocess.run([str(BINARY), 'alert', 'Kettle boiled'],
                                 env={**workers['b']['env'], 'VENDETTA_AGENT': agents['b']['conversation_key']},
                                 capture_output=True, text=True, timeout=30)
        assert alerted.returncode == 0, alerted
        client.until(lambda f: f['type'] == 'message' and f['message'].get('alert')
                     and f['message']['text'] == 'Kettle boiled', 'the alert in B\'s chat', timeout=60)
        def pushed(endpoint):
            return [headers for path, headers, _ in service.requests if path == f'/push/{endpoint}']
        endpoints = ('coordinator', 'a-phone', 'b-phone')
        for endpoint in endpoints:
            waiting.wait(lambda: pushed(endpoint), lambda: f'No push to {endpoint}: {service.requests} '
                         f'{log("coordinator")} {log("b")}', 30)
        deadline = time.monotonic() + 20 * POLL_MS / 1000
        while time.monotonic() < deadline:
            for endpoint in endpoints:
                assert len(pushed(endpoint)) == 1, f'{len(pushed(endpoint))} pushes to {endpoint} for one alert'
            time.sleep(.1)
        # Each signed with the key its browser subscribed with, as a push service demands:
        # A's by the coordinator, which took A's key, and B's by B, which holds its own.
        for name in ('a', 'b'):
            assert f'k={own[name]["key"]}' in pushed(f'{name}-phone')[0]['authorization'], pushed(f'{name}-phone')
        assert own['a']['key'] != own['b']['key']
        print('PASS an alert from B\'s agent is pushed exactly once to each device, each with its subscription\'s key')

        # A Chats start at A's own place, through the coordinator's app: it runs on A.
        before = {agent['pid'] for agent in workers['a']['control'].call('list_agents')['agents']}
        client.send({'type': 'agents', 'request': 'c2', 'action': 'create',
                     'args': {'provider': 'omp', 'project_id': 'chats', 'place': 'a',
                              'prompt': 'Started on a'}})
        created = client.until(lambda f: f['type'] in ('agents_result', 'error') and 'c2' in (f.get('request'), f.get('id')),
                               'the create\'s answer', timeout=60)
        assert created.get('ok'), created
        chat = created['value']['topic']

        def failed(frame):
            topic = frame.get('topic') if frame.get('type') == 'topic' else None
            if topic and topic['id'] == chat and (topic.get('start') or {}).get('phase') == 'failed':
                raise RuntimeError(f'The start failed: {topic["start"]}')
            return False

        def started():
            with contextlib.suppress(AssertionError):
                client.until(failed, 'frames', timeout=.2)
            return next((agent for agent in workers['a']['control'].call('list_agents')['agents']
                         if agent['pid'] not in before and agent.get('project_id') == 'chats'), None)
        agent = waiting.wait(started, lambda: f'Nothing started on A: {log("a")} {log("coordinator")}', 90)
        waiting.wait(lambda: any('Started on a' in path.read_bytes().decode(errors='replace')
                                 for path in fixtures.glob('input-*')),
                     lambda: f'A\'s agent did not get its first message: {log("a")}', 90)
        # Bound to the chat the start opened: the agent's one chat.
        def its_chats():
            shown = snapshot_now() or {'topics': []}
            return [t for t in shown['topics'] if t.get('conversation') and t['id'] == chat], shown
        waiting.wait(lambda: its_chats()[0], lambda: f'The start\'s chat was never bound: '
                     f'{[(t["id"], t.get("title"), t.get("fleet_key")) for t in its_chats()[1]["topics"]]} '
                     f'{agent["process_key"]} {(temp / "coordinator/s/vendetta-coordinator/plugins/vendetta/notifications/app-topics.json").read_text()[-1500:]}', 60)
        kill(agent['pid'])
        print('PASS a start at the Master\'s worker\'s own place, from the coordinator\'s app, runs there')

        # A new chat on each worker gets its first reply, written at once, often before the
        # router saw its agent: once, in the coordinator app's snapshot, its worker named.
        for name in ('b', 'a'):
            request = f'first-{name}'
            client.send({'type': 'agents', 'request': request, 'action': 'create',
                         'args': {'provider': 'omp', 'project_id': 'chats', 'place': name,
                                  'prompt': f'Hello {name}'}})
            created = client.until(lambda f: f['type'] in ('agents_result', 'error')
                                   and request in (f.get('request'), f.get('id')), 'the create\'s answer', timeout=60)
            assert created.get('ok'), created
            chat = created['value']['topic']
            client.until(lambda f: f['type'] == 'message' and f['message'].get('topic') == chat
                         and f['message'].get('text') == f'Answered: Hello {name}',
                         lambda: f'No first reply in {name}\'s new chat: {log(name)} {log("coordinator")}', timeout=90)
            shown = waiting.wait(lambda: (lambda shown: shown if any(
                t['id'] == chat and t.get('fleet_key') and t.get('worker') for t in shown['topics']) else None)(snapshot_now() or {'topics': []}),
                lambda: f'{name}\'s new chat never bound: {log("coordinator")}', 60)
            replies = [m for m in shown['messages'] if m.get('topic') == chat and m.get('from') != 'owner']
            assert [m['text'] for m in replies] == [f'Answered: Hello {name}'], replies
            mine = [t for t in shown['topics'] if t['id'] == chat]
            assert [(t.get('worker') or {}).get('name') for t in mine] == [name], mine
            twins = [t for t in shown['topics'] if t.get('fleet_key') == mine[0]['fleet_key']]
            assert len(twins) == 1, twins
        print('PASS a new chat on either worker gets its first reply once, its worker named')
        client.close()

        # A coordinator whose messaging state is gone, over workers with chats, as when
        # its state was moved aside: each conversation keeps its one chat, its worker named.
        coordinator.terminate()
        coordinator.wait(timeout=60)
        state = temp / 'coordinator/s/vendetta-coordinator/plugins/vendetta/notifications'
        moved = [path for path in state.glob('messaging-app-*.json*')]
        assert moved, sorted(state.iterdir())
        for path in moved:
            path.rename(temp / f'aside-{path.name}')
        coordinator = run_coordinator()
        reset = waiting.wait(lambda: bound_snapshot(('a-project', 'Named from the phone')), lambda: f'The reset coordinator never bound its chats: '
                             f'{[(t["id"], t.get("title"), t.get("fleet_key")) for t in (snapshot_now() or {}).get("topics", [])]} '
                             f'{(state / "app-topics.json").read_text()[:3000]} {log("coordinator")[-1500:]}', 90)
        one_each(reset, {'a-project': 'a', 'Named from the phone': 'b'})
        print('PASS a coordinator whose messaging state was reset keeps one chat per conversation, its worker named')

        # The coordinator lists and revokes its devices; the workers' copies follow.
        before = listed()
        for device in before.values():
            revoked = subprocess.run([str(BINARY), 'coordinator', 'revoke', '--', device['id']], env=coordinator_env,
                                     capture_output=True, text=True, timeout=60)
            assert revoked.returncode == 0, (revoked, before, listed(), log('coordinator')[-2000:])
        assert listed() == {}
        waiting.wait(lambda: names('a') == [], lambda: f'The revoked devices stayed on A: {names("a")}', 30)
        waiting.wait(lambda: names('b') == [], lambda: f'The revoked devices stayed on B: {names("b")}', 30)
        for name in ('a', 'b'):
            assert not works(workers[name]['port'], own[name]['token']), f'{name}\'s revoked device still works there'
        # The workers, still linked, do not hand them back.
        time.sleep(5 * POLL_MS / 1000)  # sleep-ok: polls in which the workers must not hand the devices back
        assert listed() == {}
        gone = waiting.wait(lambda: connect(app_port), 'reconnect', 30)
        gone.send({'type': 'hello', 'token': token})
        refused = gone.until(lambda f: f['type'] in ('error', 'closed', 'snapshot', 'welcome'), 'the refusal')
        assert refused['type'] != 'snapshot' and refused['type'] != 'welcome', refused
        print('PASS coordinator revoke ends a device here and on every worker, and no worker hands it back')


if __name__ == '__main__':
    sys.exit(main())
