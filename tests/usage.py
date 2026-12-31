#!/usr/bin/env python3
"""The usage plugin end to end under an owned Vendetta worker.

An owned worker on an owned tmux server supervises the real `vendetta-usage`
plugin with `[plugins.usage]`. Isolated `XDG_STATE_HOME` holds an
`omp-limits.json` with one live and one expired window; `CLAUDE_CONFIG_DIR`
holds a synthetic `.claude.json` containing canaries (`emailAddress` and
an OAuth token) alongside cached 5-hour/weekly utilization. Checks:
- `ui_contributions` publishes the `usage` nav entry (`Usage`, letter badge)
- `ui_open` / `ui_page` returns the Usage page with Claude & omp meters and
  omits expired windows
- The account's email stands on its card, never in the navigation or the worker log; the token
  reaches neither the page nor the log
- The other computers are asked for Antigravity's limits when the page is opened and while it stays
  open, never with nobody looking, and one that hangs holds back nothing of this one's
- `ui_call` on `refresh` acknowledges and picks up updated `omp-limits.json`
"""
import contextlib
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures.waiting import wait  # noqa: E402

BINARY = build.BIN / 'vendetta'
PLUGIN = build.BIN / 'vendetta-usage'
CANARY_EMAIL = 'canary-usage-secret@example.invalid'
CANARY_TOKEN = 'sk-ant-CANARY-USAGE-TOKEN-999'


def write_omp_limits(stateroot: Path, now_ms: int, five_hour_used: float, claude_reset_5h_ms: int):
    state_dir = stateroot / 'vendetta'
    state_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    path = state_dir / 'omp-limits.json'
    path.write_text(json.dumps({
        'anthropic': {
            'plan': 'max',
            'as_of_ms': now_ms - 5_000,
            'limits': [
                {
                    'window_minutes': 300,
                    'used_percent': 41.0,
                    'resets_at_ms': claude_reset_5h_ms,
                },
            ],
        },
        'zai': {
            'plan': 'pro',
            'as_of_ms': now_ms - 10_000,
            'limits': [
                {
                    'window_minutes': 300,
                    'used_percent': five_hour_used,
                    'resets_at_ms': now_ms + 3_600_000,
                },
                {
                    'window_minutes': 10080,
                    'used_percent': 99.0,
                    'resets_at_ms': now_ms - 60_000,
                },
            ],
        },
    }))
    path.chmod(0o600)


def write_claude_cache(claude_dir: Path, now_ms: int, reset_5h_ms: int):
    claude_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
    reset_5h = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(reset_5h_ms / 1000))
    reset_7d = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime((now_ms + 259_200_000) / 1000))
    path = claude_dir / '.claude.json'
    path.write_text(json.dumps({
        'oauthAccount': {
            'accountUuid': 'acct-test-usage-1',
            'emailAddress': CANARY_EMAIL,
            'oauthToken': CANARY_TOKEN,
            'organizationType': 'claude_max',
            'organizationRateLimitTier': 'default_claude_max_20x',
        },
        'cachedUsageUtilization': {
            'accountUuid': 'acct-test-usage-1',
            'fetchedAtMs': now_ms - 15_000,
            'utilization': {
                'five_hour': {'utilization': 39.0, 'resets_at': reset_5h},
                'seven_day': {'utilization': 61.0, 'resets_at': reset_7d},
            },
        },
    }))
    path.chmod(0o600)


def page(control):
    try:
        return control.call('ui_page', {'plugin': 'usage', 'page': 'usage'})
    except AssertionError:
        return None


class StandIn:
    """A worker for the plugin alone, to see what it asks and when: `looking` is whether a
    client has the page open, and `answer` what the other computers say, once `free` is set."""

    def __init__(self, root: Path, answer: dict):
        self.answer, self.free = answer, threading.Event()
        self.looking, self.used, self.seq = False, 0, 0
        self.asked, self.sets, self.events = [], [], []
        root.mkdir(mode=0o700)
        (root / 'config' / 'vendetta').mkdir(parents=True)
        (root / 'config' / 'vendetta' / 'config.toml').write_text('[plugins.usage]\n')
        self.listener = socket.socket(socket.AF_UNIX)
        self.listener.bind(str(root / 's'))
        self.listener.listen()
        threading.Thread(target=self.accept, daemon=True).start()
        env = {k: v for k, v in os.environ.items() if not k.startswith('CLAUDE')}
        env |= {'HOME': str(root), 'XDG_STATE_HOME': str(root / 'state'), 'XDG_CONFIG_HOME': str(root / 'config'),
                'VENDETTA_CONTROL_SOCKET': str(root / 's'), 'VENDETTA_TEST_USAGE_RECHECK_MS': '1500'}
        self.plugin = subprocess.Popen([PLUGIN], env=env, stdin=subprocess.PIPE)

    def accept(self):
        while True:
            peer, _ = self.listener.accept()
            threading.Thread(target=self.serve, args=(peer,), daemon=True).start()

    def serve(self, peer):
        with contextlib.suppress(OSError):
            for line in peer.makefile():
                asked = json.loads(line)
                if asked['method'] == 'subscribe':
                    self.events.append(peer)
                result = self.reply(asked['method'], asked.get('params') or {})
                peer.sendall(json.dumps({'type': 'response', 'id': asked['id'], 'result': result}).encode() + b'\n')

    def reply(self, method, params):
        if method == 'hello':
            return {'protocol': 1, 'tmux_socket': '', 'version': '0', 'build': ''}
        if method == 'list_agents':
            return {'agents': [{'id': 'a', 'provider': 'codex', 'conversation_key': 'c:a'}]}
        if method == 'agent_info':  # Another figure each time, so that each backstop has something to show.
            self.used += 0.1
            return {'limits': [{'name': '5-hour', 'window_minutes': 300, 'used_percent': self.used}]}
        if method == 'ui_set_page':
            self.sets.append((time.monotonic(), params['page'], json.dumps(params['nodes'])))
            return {'read_ms': 100} if self.looking else {'read_ms': 60_000}
        if method == 'harness_limits':
            self.asked.append(time.monotonic())
            self.free.wait(20)
            return self.answer
        return {}

    def backstops(self, count):
        """Waits for so many more: each sets the page, as its figures changed."""
        until = len(self.sets) + 2 * count
        wait(lambda: len(self.sets) >= until, lambda: 'the plugin sets no more pages', timeout=30)

    def open(self, name):
        """A client reads the page whole: how long until the plugin set it, as the worker waits for."""
        before, start = len(self.sets), time.monotonic()
        self.seq += 1
        event = {'type': 'event', 'seq': self.seq, 'event': {'kind': 'ui_wanted', 'plugin': 'usage', 'page': name}}
        self.events[0].sendall(json.dumps(event).encode() + b'\n')
        return wait(lambda: next((at - start for at, page, _ in self.sets[before:] if page == name), None),
                    lambda: f'{name} was not set again', timeout=8)


def others_are_asked_only_while_someone_looks(root: Path):
    root.mkdir(mode=0o700)
    later = int(time.time() * 1000) + 3_600_000
    there = [{'name': '5-hour', 'scope': 'Gemini Models', 'used_percent': 77.0, 'window_minutes': 300,
              'resets_at_ms': later, 'as_of_ms': later - 3_600_000}]
    worker = StandIn(root / 'a', {'name': 'desk', 'workers': [{'id': 'b', 'name': 'attic', 'limits': there}]})
    silent = StandIn(root / 'b', {'name': 'desk', 'workers': [{'id': 'b', 'name': 'attic', 'limits': []}]})
    silent.free.set()
    try:
        for each in (worker, silent):
            wait(lambda: len(each.sets) > 3, lambda: 'the plugin set no pages', timeout=20)
        # One that never reads anything is asked again three times, not for ever.
        assert silent.open('usage') < 2
        worker.backstops(3)
        assert not worker.asked, 'nobody looks, and others were asked'
        assert worker.open('usage-own') < 2
        worker.backstops(1)
        assert not worker.asked, "this computer's own app had others asked"

        # Opened: what is known at once, this computer's figures while the other hangs, then the other's.
        worker.looking = True
        assert worker.open('usage') < 2
        wait(lambda: worker.asked, lambda: 'opening asked nobody', timeout=5)
        worker.backstops(2)
        assert not any('77%' in nodes for _, _, nodes in worker.sets)
        worker.free.set()
        wait(lambda: any('77%' in nodes for _, page, nodes in worker.sets if page == 'usage'),
             lambda: "the other's limits never came", timeout=10)
        assert not any('77%' in nodes for _, page, nodes in worker.sets if page == 'usage-own')
        wait(lambda: len(worker.asked) >= 3, lambda: 'an open page asked no more', timeout=15)

        worker.looking = False
        worker.backstops(3)  # The first finds nobody; what was asked before it ends.
        asked = len(worker.asked)
        worker.backstops(3)
        assert len(worker.asked) == asked, 'others are still asked once nobody looks'
        wait(lambda: len(silent.asked) >= 4, lambda: 'it was not asked again', timeout=15)
        silent.backstops(3)
        assert len(silent.asked) == 4, silent.asked
    finally:
        for each in (worker, silent):
            each.plugin.terminate()
            each.plugin.wait(10)
    print('PASS other computers are asked only while someone has the page open')


def main():
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: {build.BUILD} ({binary.name})'

    root = Path(tempfile.mkdtemp(prefix='vt-usage-'))
    others_are_asked_only_while_someone_looks(root / 'o')
    tmux_socket = str(root / 'tmux.sock')
    stateroot = root / 'state'
    stateroot.mkdir(mode=0o700)
    runtime = root / 'run'
    runtime.mkdir(mode=0o700)
    claude_dir = root / 'claude-config'
    now_ms = int(time.time() * 1000)
    reset_5h_ms = ((now_ms + 7_200_000) // 1000) * 1000
    write_omp_limits(stateroot, now_ms, 37.5, reset_5h_ms)
    write_claude_cache(claude_dir, now_ms, reset_5h_ms)

    config = root / 'config.toml'
    config.write_text(owned_worker.tmux_table(tmux_socket) + '\n[plugins.usage]\n')

    env = {
        key: value
        for key, value in os.environ.items()
        if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'GIT_'))
    }
    env.update(
        XDG_STATE_HOME=str(stateroot),
        XDG_RUNTIME_DIR=str(runtime),
        VENDETTA_CONFIG=str(config),
        CLAUDE_CONFIG_DIR=str(claude_dir),
    )

    log = root / 'worker.log'
    subprocess.run(
        ['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'usage-test',
         '-x', '120', '-y', '40', '-c', str(root)],
        env=env,
        check=True,
    )
    try:
        with contextlib.ExitStack() as stack:
            stack.enter_context(owned_worker.worker(BINARY, tmux_socket, config, env, log))
            control = owned_worker.Control(env, 'usage-test')
            stack.callback(control.close)

            nav = wait(
                lambda: next(
                    (c for c in control.call('ui_contributions', {}).get('contributions', [])
                     if c.get('plugin') == 'usage' and c.get('id') == 'usage'),
                    None,
                ),
                lambda: f'No usage nav contribution: {control.call("ui_contributions", {})}\n{log.read_text()[-2000:]}',
                timeout=30,
            )
            assert nav.get('slot') == 'nav', nav
            assert nav.get('label') == 'Usage', nav
            print('PASS usage plugin published nav contribution')

            shown = wait(
                lambda: (p := page(control)) and 'card:omp:zai' in p.get('nodes', {}) and p,
                lambda: f'Usage page did not populate card:omp:zai: {page(control)}\n{log.read_text()[-2000:]}',
                timeout=30,
            )
            opened = time.monotonic()
            page(control)
            opened = time.monotonic() - opened
            assert opened < 4, f'opening the page waited {opened:.1f} s for the plugin to set it'

            serialized = json.dumps(shown)
            assert CANARY_EMAIL not in json.dumps(control.call('ui_contributions', {})), 'canary email leaked into the navigation'
            assert CANARY_TOKEN not in serialized, 'canary token leaked onto Usage page'

            nodes = shown['nodes']
            assert 'card:claude:0' in nodes, nodes.keys()
            assert 'card:omp:anthropic' not in nodes, f'omp anthropic must merge into Claude login card: {nodes.keys()}'
            owner_card = nodes['card:claude:0']
            assert owner_card['title'] == 'Claude · Max 20x', owner_card
            assert nodes['card:claude:0:email']['text'] == CANARY_EMAIL, nodes['card:claude:0:email']
            owner_texts = ' '.join(
                json.dumps(nodes[k])
                for k in owner_card['children']
            )
            assert 'Claude Code, omp' in owner_texts, owner_texts
            assert '41%' in owner_texts, owner_texts
            assert '39%' not in owner_texts, f'stale 5-hour reading should be replaced by fresher omp reading: {owner_texts}'

            omp_texts = ' '.join(
                json.dumps(nodes[k])
                for k in nodes
                if k == 'card:omp:zai' or k.startswith('m:omp:')
            )
            assert '38%' in omp_texts, omp_texts
            assert '99%' not in omp_texts, f'expired omp window stayed visible: {omp_texts}'
            print('PASS Usage page merges omp + Claude Code per login and drops expired windows')

            write_omp_limits(stateroot, int(time.time() * 1000), 52.0, reset_5h_ms)
            reply = control.call('ui_call', {'plugin': 'usage', 'page': 'usage', 'node': 'refresh'})
            assert reply.get('notice') == 'Refreshing', reply

            refreshed = wait(
                lambda: (p := page(control))
                and '52%' in json.dumps(p.get('nodes', {}).get('m:omp:0:0', {}))
                and p,
                lambda: f'Refresh did not update omp meter: {page(control)}',
                timeout=20,
            )
            assert CANARY_TOKEN not in json.dumps(refreshed)
            assert CANARY_EMAIL not in log.read_text(), 'canary email leaked to worker log'
            assert CANARY_TOKEN not in log.read_text(), 'canary token leaked to worker log'
            print('PASS refresh updates quotas cleanly and keeps secrets out of UI and logs')
    finally:
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], capture_output=True)
    print('PASS usage')


if __name__ == '__main__':
    main()
