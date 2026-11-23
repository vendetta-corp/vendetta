#!/usr/bin/env python3
"""Live Activities from the real messaging plugin to a stand-in APNs.

After cargo build --profile itest --locked -p vendetta-app:
    python3 tests/app_live_activity.py
Runs the real vendetta-app plugin as a stand-in worker's supervised
plugin (as tests/app_machine.py does), with APNs set up with a throwaway key
and `VENDETTA_APNS_URL` pointing its pushes at a loopback stand-in. Pairs a
device that reports its push-to-start token, then checks: the server confirms
the registration and logs it without tokens; the status activity push-starts at
once, "All quiet" (always on); an agent's own activity starts with its chat,
updates at once, and ends with its dismissal; work updates the status at low
priority; a token APNs disowns is dropped and the status activity starts again;
a device that turns it off gets it ended and never restarted. The status
carries each provider's usage left, the figures the apps' usage strip draws from
the same `agent_info` (one provider's week and 5 hours, two providers' weeks); usage
moving alone pushes nothing until it crosses 20%.
Never reaches Apple. No credentials, tmux, or network.
"""
import argparse
import http.server
import json
import math
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import time
from fixtures import build  # noqa: E402

sys.path.insert(0, str(Path(__file__).resolve().parent))
from app_machine import StandIn, connect  # noqa: E402
from app_transport import ROOT, free_port, wait_for  # noqa: E402

BUNDLE = 'dev.example.vendetta'
DEVICE = 'ab' * 32
START = 'cd' * 32
STATUS_TOKEN = 'ef' * 32
COACH_TOKEN = '12' * 32
NEW_TOKEN = '34' * 32


def member(name, state, updated_ms, muted=True):
    """A team member as `overview` lists it: muted, as managers' members are."""
    return {'id': f'live-{name}', 'title': name, 'provider': 'claude', 'project': 'team', 'state': state,
            'detail': '', 'updated_ms': updated_ms, 'conversation_key': f'conversation-{name}', 'muted': muted}


COLORS = {'team': 5}
HOUR = 3_600_000
# Each provider's limits as `agent_info` lists them; the tests change Codex's.
LIMITS = {
    'claude': [{'name': '5-hour', 'scope': None, 'used_percent': 38.4, 'window_minutes': 300},
               {'name': 'Weekly', 'scope': None, 'used_percent': 21.0, 'window_minutes': 10_080}],
    'codex': [{'name': '5-hour', 'scope': None, 'used_percent': 12.0, 'window_minutes': 300},
              {'name': 'Weekly', 'scope': None, 'used_percent': 50.0, 'window_minutes': 10_080}],
}


def strip(provider, info):
    """What the apps' usage strip shows of an `agent_info` reply (web/src/ui/plugin/UsagePart.tsx,
    kit/usage.ts): the provider's name, and per limit its rounded used percent (Math.round) and
    short window. The Live Activity carries them as left: the weekly window, then the 5-hour one."""
    def short(limit):
        minutes = limit.get('window_minutes')
        if not minutes:
            return limit['name']
        if minutes == 10_080:
            return 'wk'
        if minutes == 1440:
            return 'day'
        return f'{minutes}m' if minutes < 60 else f'{round(minutes / 60)}h' if minutes < 1440 else f'{round(minutes / 1440)}d'
    name = {'claude': 'Claude', 'codex': 'Codex'}[provider]
    ordered = sorted(info['limits'], key=lambda l: (l['window_minutes'] != 10_080, l['window_minutes'] != 300))
    return [{'name': name, 'left': 100 - math.floor(l['used_percent'] + 0.5), 'window': short(l),
             'resets': l['resets_at_ms']} for l in ordered]


def lanes(overview):
    """The Overview's Needs you and Working counts, each conversation once in its first lane
    (vendetta_protocol::overview), and the rows the status shows: each project with agents in
    either, those needing the owner first, then the busiest, then by name."""
    seen, counts, rows = set(), {'needs': 0, 'working': 0}, {}
    for lane, name in (('needs', 'attention'), ('working', 'running'), (None, 'ready')):
        for agent in overview[name]:
            key = agent.get('conversation_key') or agent.get('id')
            if not key or key in seen:
                continue
            seen.add(key)
            if lane:
                counts[lane] += 1
                row = rows.setdefault(agent['project'], {'name': agent['project'], 'needs': 0, 'working': 0})
                row[lane] += 1
    ordered = sorted(rows.values(), key=lambda r: (-r['needs'], -(r['needs'] + r['working']), r['name']))
    for row in ordered:
        if row['name'] in COLORS:
            row['color'] = COLORS[row['name']]
    return counts, [{k: row[k] for k in ('name', 'color', 'needs', 'working') if k in row} for row in ordered[:4]]


class Worker(StandIn):
    """The machine stand-in, whose agent works or idles, its Live Activities,
    and the overview: its agent and a team of muted members, as the worker
    lists them."""

    def __init__(self, path):
        super().__init__(path)
        self.working = False
        self.live = []
        # The team, beside the machine agent: {name: (state, updated_ms, muted)}.
        self.team = {}
        # A ready Codex agent, when there is one.
        self.codex = None
        now = int(time.time() * 1000)
        self.limits = {provider: [dict(limit, resets_at_ms=now + (5 if limit['window_minutes'] == 300 else 100) * HOUR)
                                  for limit in limits] for provider, limits in LIMITS.items()}

    def agent(self):
        agent = super().agent()
        agent['state'] = 'running' if self.working else 'idle'
        return agent

    def overview(self):
        with self.lock:
            team = dict(self.team)
        own = dict(self.agent(), muted=False)
        agents = [own] + [member(name, state, at, muted) for name, (state, at, muted) in team.items()]
        if self.codex:
            agents.append(dict(member('codex', 'idle', self.codex, False), provider='codex', project='tools'))
        lists = {'attention': ('question', 'approval'), 'running': ('running', 'starting'), 'ready': ('idle', 'unknown')}
        out = {name: [a for a in agents if a['state'] in states] for name, states in lists.items()}
        out['attention'].sort(key=lambda a: a['updated_ms'])
        for name in ('running', 'ready'):
            out[name].sort(key=lambda a: -a['updated_ms'])
        out['ended'] = []
        return out

    def answer(self, method, params, connection, counter):
        if method == 'live':
            with self.lock:
                return {'activities': list(self.live)}
        if method == 'overview':
            return self.overview()
        if method == 'agent_info':
            agents = [a for lane in ('attention', 'running', 'ready') for a in self.overview()[lane]]
            [agent] = [a for a in agents if a['conversation_key'] == params.get('conversation_key')]
            with self.lock:
                limits = [dict(limit) for limit in self.limits[agent['provider']]]
            return {'provider': agent['provider'], 'supported': True, 'limits': limits,
                    'conversation_key': agent['conversation_key'], 'id': None}
        if method == 'project_colors':
            return {'colors': [{'project': name, 'color': color} for name, color in COLORS.items()]}
        return super().answer(method, params, connection, counter)


class Apns:
    """APNs on loopback: keeps each request, answers 200 or a token's status."""

    def __init__(self):
        self.requests = []
        self.statuses = {}
        apns = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                body = self.rfile.read(int(self.headers['Content-Length']))
                token = self.path.rsplit('/', 1)[-1]
                apns.requests.append((self.path, {k.lower(): v for k, v in self.headers.items()}, json.loads(body)))
                status = apns.statuses.get(token, 200)
                reply = b'' if status == 200 else json.dumps({'reason': 'BadDeviceToken'}).encode()
                self.send_response(status)
                self.send_header('Content-Length', str(len(reply)))
                self.end_headers()
                self.wfile.write(reply)

            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.origin = f'http://127.0.0.1:{self.server.server_address[1]}'
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def live(self):
        return [r for r in self.requests if r[1].get('apns-push-type') == 'liveactivity']

    def next(self, seen, description, timeout=30):
        wait_for(lambda: len(self.live()) > seen, f'no Live Activity push: {description}', timeout=timeout)
        return self.live()[seen]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta-app')
    plugin = parser.parse_args().binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='vendetta-live-', dir='/tmp') as temporary:
        root = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        # A throwaway provider key, made here and never kept.
        env['TEST_APNS_KEY'] = subprocess.run(
            ['openssl', 'genpkey', '-algorithm', 'EC', '-pkeyopt', 'ec_paramgen_curve:P-256'],
            capture_output=True, text=True, check=True).stdout
        port = free_port()
        config = root / 'config.toml'
        config.write_text(f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
                          f'public_url = "wss://box.example.invalid:{port}/v1"\n'
                          '[plugins.app.apns]\nteam_id = "TEAM123456"\nkey_id = "KEY1234567"\n'
                          f'topics = ["{BUNDLE}"]\nkey = {{ env = "TEST_APNS_KEY" }}\n')
        env['VENDETTA_CONFIG'] = str(config)
        worker = Worker(root / 'control.sock')
        env['VENDETTA_CONTROL_SOCKET'] = str(worker.path)
        apns = Apns()
        env['VENDETTA_APNS_URL'] = apns.origin
        log = (root / 'plugin.log').open('w')
        process = subprocess.Popen([str(plugin)], env=env, stdin=subprocess.PIPE,
                                   stdout=log, stderr=subprocess.STDOUT)
        try:
            pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = wait_for(lambda: connect(port), 'the app endpoint did not listen')
            client.send({'type': 'pair', 'code': code, 'device_name': 'Live smoke'})
            client.until(lambda f: f['type'] == 'paired', 'paired')
            snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            assert snapshot['features'].get('live_activities') is True, snapshot['features']
            chat = next((t for t in snapshot['topics'] if t['title'] == 'Shopping'), None) or client.until(
                lambda f: f['type'] == 'topic' and f['topic']['title'] == 'Shopping', 'the chat', timeout=30)['topic']
            client.send({'type': 'push_token', 'token': DEVICE, 'sandbox': True, 'bundle': BUNDLE})
            client.until(lambda f: f['type'] == 'push_registered', 'push_registered')
            client.send({'type': 'live', 'start': START, 'activities': [],
                         'info': {'os': '26.1', 'enabled': True, 'start_token_seen': True}})
            registered = client.until(lambda f: f['type'] == 'live_registered', 'live_registered')
            assert registered == {'type': 'live_registered', 'start': True, 'activities': 0, 'status': True}, registered
            print('PASS the server offers Live Activities and confirms the device registered')

            # Always on: the status activity push-starts with nothing happening.
            path, headers, body = apns.next(0, 'the status start')
            assert path == f'/3/device/{START}', path
            assert headers['apns-topic'] == f'{BUNDLE}.push-type.liveactivity', headers
            assert headers['apns-priority'] == '10' and headers['authorization'].startswith('bearer '), headers
            aps = body['aps']
            assert aps['event'] == 'start' and aps['attributes-type'] == 'VendettaActivity', aps
            assert aps['attributes']['kind'] == 'status' and aps['input-push-token'] == 1, aps
            assert aps['content-state']['title'] == 'All quiet', aps
            assert aps['content-state']['summary'] == {'needs': 0, 'working': 0}, aps
            assert 'projects' not in aps['content-state'], aps
            # The apps' strip for the same agent: the chat's `agents info`, as the apps ask it.
            client.send({'type': 'agents', 'request': 'usage-1', 'action': 'info', 'args': {'topic': chat['id']}})
            info = client.until(lambda f: f['type'] == 'agents_result' and f.get('request') == 'usage-1', 'agent info')
            assert info['ok'], info
            weekly = info['value']['limits'][1]['resets_at_ms']
            assert aps['content-state']['usage'] == strip('claude', info['value']) == [
                {'name': 'Claude', 'left': 79, 'window': 'wk', 'resets': weekly},
                {'name': 'Claude', 'left': 62, 'window': '5h', 'resets': info['value']['limits'][0]['resets_at_ms']}], aps
            assert 'sound' not in aps['alert'] and aps['stale-date'] > time.time(), aps
            status_key = aps['attributes']['key']
            log.flush()
            logged = (root / 'plugin.log').read_text()
            assert 'reports start token present, 0 activities (0 with update tokens), status on, os 26.1' in logged, logged
            assert START not in logged, 'a token reached the log'
            print('PASS the status activity starts with nothing happening, and the log says what the device reported')

            # The phone reports it with its token; the agent's own activity starts.
            client.send({'type': 'live', 'start': START,
                         'activities': [{'key': status_key, 'token': STATUS_TOKEN}]})
            now = int(time.time() * 1000)
            coach = {'id': 'agent:coach', 'conversation_key': worker.agent()['conversation_key'],
                     'content': {'title': 'Squats', 'subtitle': 'Set 3 of 5', 'progress': {'value': 3, 'total': 5},
                                 'timer': {'ends': now + 90_000}},
                     'started_ms': now, 'updated_ms': now, 'state': 'active',
                     'origin': {'kind': 'agent', 'name': 'Coach', 'conversation_key': worker.agent()['conversation_key']}}
            seen = len(apns.live())
            with worker.lock:
                worker.live = [coach]
            worker.emit('live')
            path, headers, body = apns.next(seen, 'the coach start')
            aps = body['aps']
            assert path == f'/3/device/{START}' and aps['event'] == 'start', (path, aps)
            assert aps['attributes']['kind'] == 'agent' and aps['attributes']['key'].startswith('agent:coach@'), aps
            assert aps['content-state']['title'] == 'Squats' and aps['content-state']['topic'] == chat['id'], aps
            # Its source line names the agent as its chat is titled.
            assert aps['content-state']['source'] == 'Shopping', aps
            assert aps['relevance-score'] == 100, aps
            coach_key = aps['attributes']['key']
            client.send({'type': 'live', 'start': START,
                         'activities': [{'key': status_key, 'token': STATUS_TOKEN},
                                        {'key': coach_key, 'token': COACH_TOKEN}]})
            print('PASS an agent\'s own activity push-starts with its chat')

            # Its update goes at once, at priority 10, to its own token.
            time.sleep(6)
            seen = len(apns.live())
            coach = dict(coach, content=dict(coach['content'], subtitle='Set 4 of 5', progress={'value': 4, 'total': 5}))
            with worker.lock:
                worker.live = [coach]
            worker.emit('live')
            path, headers, body = apns.next(seen, 'the coach update')
            assert path == f'/3/device/{COACH_TOKEN}' and headers['apns-priority'] == '10', (path, headers)
            assert body['aps']['event'] == 'update' and body['aps']['content-state']['subtitle'] == 'Set 4 of 5', body
            print('PASS an agent\'s update reaches its activity at once')

            # It ends, staying five minutes.
            seen = len(apns.live())
            ended_ms = int(time.time() * 1000)
            with worker.lock:
                worker.live = [dict(coach, state='ended', ended_ms=ended_ms, dismiss_ms=ended_ms + 300_000)]
            worker.emit('live')
            path, headers, body = apns.next(seen, 'the coach end')
            assert path == f'/3/device/{COACH_TOKEN}' and body['aps']['event'] == 'end', (path, body)
            assert body['aps']['dismissal-date'] == (ended_ms + 300_000) // 1000, body
            print('PASS an ended activity ends with its dismissal')

            # A Codex agent comes in with plenty left: its usage is read at once, and moving
            # usage alone pushes nothing.
            seen = len(apns.live())
            asked = len(worker.called('agent_info'))
            worker.codex = int(time.time() * 1000)
            worker.emit('agents')
            wait_for(lambda: any(p['conversation_key'] == 'conversation-codex'
                                 for p in worker.called('agent_info')[asked:]), 'Codex usage was not read', timeout=20)
            time.sleep(5)
            assert len(apns.live()) == seen, apns.live()[seen:]
            # It goes and comes back with 15% left of its week: one push, at priority 5, both weeks.
            worker.codex = None
            worker.emit('agents')
            time.sleep(4)
            with worker.lock:
                worker.limits['codex'][1]['used_percent'] = 85.4
            worker.codex = int(time.time() * 1000)
            worker.emit('agents')
            path, headers, body = apns.next(seen, 'the low usage status', timeout=40)
            assert path == f'/3/device/{STATUS_TOKEN}' and headers['apns-priority'] == '5', (path, headers)
            usage = body['aps']['content-state']['usage']
            codex_info = {'limits': worker.limits['codex']}
            # Without a Master, in the worker's order of harnesses.
            assert [(u['name'], u['window']) for u in usage] == [('Codex', 'wk'), ('Claude', 'wk')], usage
            assert usage == [strip('codex', codex_info)[0], strip('claude', {'limits': worker.limits['claude']})[0]], usage
            assert usage[0]['left'] == 15, usage
            assert len(json.dumps(body)) < 4096
            print('PASS the status carries usage as the apps show it, weeks first, and pushes for it '
                  'only when it crosses 20%')

            # The agent and a muted team start work, beside 30 ready (21 of them muted): the
            # status counts what the Overview's lanes count, within the 20 s window.
            base = int(time.time() * 1000)
            team = {f'member {n}': ('idle', base - 100_000 - n, n <= 21) for n in range(1, 30)}
            team.update({'member a': ('running', base - 3_000, True), 'member b': ('running', base - 2_000, True),
                         'member c': ('running', base - 1_000, True)})
            seen = len(apns.live())
            with worker.lock:
                worker.team = team
            worker.working = True
            changed = time.monotonic()
            worker.emit('agents')
            path, headers, body = apns.next(seen, 'the working status', timeout=40)
            assert time.monotonic() - changed <= 25, 'the change took longer than the 20 s window'
            assert path == f'/3/device/{STATUS_TOKEN}' and headers['apns-priority'] == '5', (path, headers)
            state = body['aps']['content-state']
            assert body['aps']['event'] == 'update', body
            counts, rows = lanes(worker.overview())
            assert state['summary'] == {'needs': 0, 'working': 4} == counts, (state, counts)
            # A row per busy project, with the app's project colour: the muted team, then the machine agent's.
            assert state['projects'] == rows == [{'name': 'team', 'color': 5, 'needs': 0, 'working': 3},
                                                 {'name': 'groceries', 'needs': 0, 'working': 1}], state
            assert 'subtitle' not in state and 'more' not in state, state
            print('PASS work, muted members included, updates the status with the Overview\'s counts '
                  'and a row per project at priority 5')

            # A muted member asks: at once, at priority 10, counted as needing the owner.
            seen = len(apns.live())
            with worker.lock:
                worker.team['member b'] = ('question', base, True)
            changed = time.monotonic()
            worker.emit('agents')
            path, headers, body = apns.next(seen, 'the asking status', timeout=20)
            assert time.monotonic() - changed <= 8, 'a new question waited for the gap'
            state = body['aps']['content-state']
            assert headers['apns-priority'] == '10', headers
            counts, rows = lanes(worker.overview())
            assert state['summary'] == {'needs': 1, 'working': 3} == counts, (state, counts)
            assert state['projects'] == rows and state['projects'][0] == {
                'name': 'team', 'color': 5, 'needs': 1, 'working': 2}, state
            assert state['subtitle'] == 'Question waiting', state
            print('PASS a muted member\'s question reaches the status at once, at priority 10')

            # Back to the machine agent alone, idle: the counts follow.
            with worker.lock:
                worker.team = {}
            worker.emit('agents')

            # APNs disowns the status token: the server forgets that activity, and starts another.
            apns.statuses[STATUS_TOKEN] = 410
            seen = len(apns.live())
            worker.working = False
            worker.emit('agents')
            apns.next(seen, 'the update to a gone token', timeout=40)
            [devices] = list(Path(env['XDG_STATE_HOME']).rglob('app-devices.json'))

            def forgotten():
                live = json.loads(devices.read_text())['devices'][0].get('live') or {}
                return all(a['key'] != status_key for a in live.get('activities', []))
            wait_for(forgotten, 'the disowned activity stayed')
            path, _, body = apns.next(seen + 1, 'a new status activity', timeout=90)
            assert path == f'/3/device/{START}' and body['aps']['event'] == 'start', (path, body)
            new_key = body['aps']['attributes']['key']
            print('PASS a token APNs disowns is dropped and the status activity starts again')

            # The device turns the status activity off: it ends and does not start again.
            seen = len(apns.live())
            client.send({'type': 'live', 'start': START, 'status': False,
                         'activities': [{'key': new_key, 'token': NEW_TOKEN}]})
            registered = client.until(lambda f: f['type'] == 'live_registered' and f['status'] is False, 'live_registered off')
            assert registered['status'] is False, registered
            path, _, body = apns.next(seen, 'the status end')
            assert path == f'/3/device/{NEW_TOKEN}' and body['aps']['event'] == 'end', (path, body)
            time.sleep(3)
            assert all(r[2]['aps']['event'] != 'start' for r in apns.live()[seen:]), apns.live()[seen:]
            print('PASS a device that turns the status activity off gets it ended and never restarted')
            client.close()
            print('live activity smoke passed')
        except BaseException:
            log.flush()
            print((root / 'plugin.log').read_text()[-4000:])
            print('errors:', worker.errors[-10:])
            print('pushes:', json.dumps([(p, b) for p, _, b in apns.requests], indent=1)[-3000:])
            raise
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                process.kill()
            log.close()
            apns.server.shutdown()


if __name__ == '__main__':
    main()
