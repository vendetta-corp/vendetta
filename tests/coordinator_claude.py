#!/usr/bin/env python3
"""The Claude login synced through a coordinator (#39), on owned processes,
synthetic credentials, stand-in `claude`s, and a loopback stand-in API only:
never the owner's login. Worker A has a login of its own; B has none. Each
runs the real `vendetta-claude-proxy` with a fixture container project as its
one target. Unsynced, B has no login. Once the owner syncs `claude` on A, B
forwards with A's token; A, holding `refresh:claude`, refreshes an expiring
token and pushes it back sealed, and B forwards with the new one, never
running a refresh of its own. Both then join a fresh coordinator: B, keeping
a later version sealed to its old id, takes the fresh one's version 1. No
synthetic token reaches the coordinator's state, a worker's link copy, or any
log."""
import contextlib
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

import owned_worker
import coordinator as base
import claude_proxy as proxy
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
PLUGIN = build.BIN / 'vendetta-claude-proxy'
TOKENS = ['sk-ant-oat01-SYNTHETIC-synced-' + 'a' * 40, 'sk-ant-oat01-SYNTHETIC-rotated-' + 'b' * 40,
          'sk-ant-oat01-SYNTHETIC-rejoined-' + 'c' * 40]
TTL_MS = int(os.environ.get('VENDETTA_TEST_LEASE_TTL_MS', '4000'))


def count_tokens(socket):
    return proxy.call(socket, 'POST', '/v1/messages/count_tokens?beta=true', b'{}',
                      {'authorization': 'Bearer ssh-placeholder', 'anthropic-beta': 'claude-code-20250219',
                       'content-type': 'application/json'})


def bearer():
    return proxy.seen[-1]['authorization'] if proxy.seen else None


def main():
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: cargo build --profile itest --locked ({binary.name})'
    upstream = http.server.ThreadingHTTPServer(('127.0.0.1', 0), proxy.Upstream)
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(prefix='vendetta-claude-sync-') as temporary, contextlib.ExitStack() as stack:
        temp = Path(temporary)

        def logs_on_failure(kind, *_):
            # What each process said, for a failure under load; the tokens are synthetic.
            if kind is not None:
                for log in sorted(temp.glob('*.log')):
                    print(f'--- {log.name}\n' + log.read_text(errors='replace')[-3000:], file=sys.stderr)
        stack.push(logs_on_failure)
        stack.callback(upstream.shutdown)
        environ = {key: value for key, value in os.environ.items()
                   if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        timers = {'VENDETTA_TEST_COORDINATOR_POLL_MS': '200', 'VENDETTA_TEST_LEASE_TTL_MS': str(TTL_MS),
                  'VENDETTA_TEST_CLAUDE_SYNC_MS': '200'}

        def environment(name):
            env = {**environ, **timers, 'XDG_STATE_HOME': str(temp / name / 'state'),
                   'XDG_CONFIG_HOME': str(temp / name / 'config'), 'DISABLE_AUTOUPDATER': '1'}
            (temp / name / 'config/vendetta').mkdir(parents=True)
            return env

        def coordinator(name):
            env = environment(name)
            port = waiting.free_port()
            (temp / name / 'config/vendetta/coordinator.toml').write_text(f'[coordinator]\nlisten = "127.0.0.1:{port}"\n')
            log = open(temp / f'{name}.log', 'ab')
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=env, stdout=log, stderr=log)
            stack.callback(lambda: (process.terminate(), process.wait(timeout=30)))
            base.Coordinator(env, f'claude-sync-test-{name}')
            return env, f'http://127.0.0.1:{port}'

        def join(worker, env, url, name):
            invited = subprocess.run([str(BINARY), 'coordinator', 'invite'], env=env,
                                     capture_output=True, text=True, timeout=30)
            joined = base.cli(worker['env'], worker['config'], 'coordinator', 'join', url, invited.stdout.strip(),
                              '--name', name)
            assert joined.returncode == 0, joined
            waiting.wait(lambda: worker['control'].call('coordinator_status')['state'] == 'linked',
                         f'{name} did not link', 30)

        coordinator_env, url = coordinator('coordinator')

        def start(name, credentials):
            env = environment(name)
            repo = temp / name / 'repo'
            subprocess.run(['git', 'init', '-q', str(repo)], check=True)
            refreshes = temp / name / 'refreshes'
            stand_in = temp / name / 'claude-stand-in'
            # A's `auth status` rewrites its file as Claude's refresh does; B's only counts.
            rewrite = (f'''python3 -c 'import json,os,time; p=os.environ["CLAUDE_CONFIG_DIR"]+"/.credentials.json"; '''
                       f'''t=p+".tmp"; json.dump({{"claudeAiOauth":{{"accessToken":"{TOKENS[1]}","expiresAt":'''
                       f'''int(time.time()*1000)+8*3600000}}}},open(t,"w")); os.replace(t,p)' ''') if name == 'a' else 'exit 1'
            stand_in.write_text(f'#!/bin/sh\n[ "$1 $2" = "auth status" ] || exit 3\necho run >> \'{refreshes}\'\n{rewrite}\n')
            stand_in.chmod(0o755)
            tmux = str(temp / name / 'tmux.sock')
            config = temp / name / 'worker.toml'
            config.write_text(owned_worker.tmux_table(tmux) + f'''
[plugins.claude-proxy]
credentials = "{credentials}"
claude = "{stand_in}"
upstream = "http://127.0.0.1:{upstream.server_address[1]}"

[machines]
prefix = "vendetta-test-claude-sync-{name}-"
''')
            owned_worker.container_projects(env, {'fixture': repo})
            worker = dict(env=env, config=config, refreshes=refreshes, log=temp / f'{name}.log',
                          socket=temp / name / 'state/vendetta/machines/fixture/claude/claude.sock')
            worker['process'] = stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, worker['log']))
            worker['control'] = owned_worker.Control(env, f'test-{name}')
            waiting.wait(worker['socket'].exists, lambda: f'{name}: no proxy socket\n'
                         + worker['log'].read_text(errors='replace')[-2000:], 30)
            join(worker, coordinator_env, url, name)
            return worker

        a_login = temp / 'a/claude/.credentials.json'
        a_login.parent.mkdir(parents=True)
        proxy.credentials(a_login, TOKENS[0], int(time.time() * 1000) + 8 * 3600 * 1000)
        a = start('a', a_login)
        b = start('b', temp / 'b/claude/.credentials.json')

        # Unsynced, nothing changes: B has no login, and nothing of A's leaves A.
        code, _ = count_tokens(b['socket'])
        assert code != 200 and not proxy.seen, (code, proxy.seen)
        code, _ = count_tokens(a['socket'])
        assert code == 200 and bearer() == f'Bearer {TOKENS[0]}', proxy.seen[-1:]
        print('PASS unsynced, each proxy has its own login or none, as before')

        synced = subprocess.run([str(BINARY), 'secret', 'sync', 'add', 'claude'], env=a['env'],
                                stdin=open(a_login), capture_output=True, text=True, timeout=60)
        assert synced.returncode == 0 and TOKENS[0] not in synced.stdout + synced.stderr, synced
        waiting.wait(lambda: count_tokens(b['socket'])[0] == 200, 'B did not take the synced login', 30)
        assert bearer() == f'Bearer {TOKENS[0]}', proxy.seen[-1:]
        print('PASS synced, B forwards with A\'s token')

        # A holds refresh:claude, then refreshes an expiring token and pushes it back.
        def a_holds():
            return any(lease['job'] == 'refresh:claude' for lease in a['control'].call('coordinator_status')['leases'])
        waiting.wait(a_holds, lambda: f'A never held refresh:claude: {a["control"].call("coordinator_status")}',
                     4 * TTL_MS / 1000 + 30)
        waiting.wait(lambda: a['control'].call('claude_login')['source'].get('synced') == 'holder',
                     lambda: f'A\'s proxy is not the holder: {a["control"].call("claude_login")["source"]}', 30)
        waiting.wait(lambda: b['control'].call('claude_login')['source'].get('synced') == 'follower',
                     lambda: f'B\'s proxy is not a follower: {b["control"].call("claude_login")["source"]}', 30)
        proxy.credentials(a_login, TOKENS[0], int(time.time() * 1000) + 60_000)
        code, _ = count_tokens(a['socket'])
        assert code == 200 and bearer() == f'Bearer {TOKENS[1]}', proxy.seen[-1:]
        assert a['refreshes'].read_text().count('run') == 1
        waiting.wait(lambda: count_tokens(b['socket'])[0] == 200 and bearer() == f'Bearer {TOKENS[1]}',
                     'B did not take the refreshed token', 30)
        assert not b['refreshes'].exists(), 'B ran a refresh of its own'
        print('PASS A, holding refresh:claude, refreshes and pushes it back; B takes it and never refreshes')

        # Both join a fresh coordinator. B keeps a later version than its version 1,
        # sealed to its old id: the fresh one's must still reach it.
        def kept(worker):
            path = temp / worker['name'] / 'state/vendetta/coordinator/credentials/claude.json'
            return json.loads(path.read_text()) if path.exists() else None
        a['name'], b['name'] = 'a', 'b'
        old = kept(b)
        assert old and old['version'] >= 2, old
        fresh_env, fresh_url = coordinator('fresh')
        for worker in (a, b):
            left = base.cli(worker['env'], worker['config'], 'coordinator', 'leave')
            assert left.returncode == 0, left
            # The old link gone first: a call right after joining must reach the fresh one.
            waiting.wait(lambda: worker['control'].call('coordinator_status')['state'] == 'off',
                         f'{worker["name"]} is still linked after leaving', 30)
            join(worker, fresh_env, fresh_url, worker['name'])
            waiting.wait(lambda: worker['control'].call('coordinator_status').get('url') == fresh_url,
                         f'{worker["name"]} did not link to the fresh coordinator', 30)
        b_id = json.loads((temp / 'b/state/vendetta/coordinator/enrollment.json').read_text())['worker_id']
        assert b_id not in old['keys'], 'the fresh coordinator gave B its old id'
        proxy.credentials(a_login, TOKENS[2], int(time.time() * 1000) + 8 * 3600 * 1000)
        synced = subprocess.run([str(BINARY), 'secret', 'sync', 'add', 'claude'], env=a['env'],
                                stdin=open(a_login), capture_output=True, text=True, timeout=60)
        assert synced.returncode == 0, synced
        waiting.wait(lambda: (kept(b) or {}).get('version') == 1 and b_id in kept(b)['keys'],
                     lambda: f'B kept {kept(b) and (kept(b)["version"], sorted(kept(b)["keys"]))}, '
                     'not the fresh coordinator\'s version 1', 30)
        waiting.wait(lambda: count_tokens(b['socket'])[0] == 200 and bearer() == f'Bearer {TOKENS[2]}',
                     'B did not take the fresh coordinator\'s login', 30)
        listed = json.loads(base.cli(b['env'], b['config'], 'secret', 'sync', 'list', '--json').stdout)
        entry = listed['credentials'][0]
        assert entry['version'] == 1 and entry['here'] and b_id in entry['holders'], entry
        print('PASS joined to a fresh coordinator, B takes its version 1 over a later one sealed to its old id')

        def holding(root, token):
            return [str(path) for path in root.rglob('*') if path.is_file() and not path.is_symlink()
                    and path.name != '.credentials.json' and token.encode() in path.read_bytes()]
        for token in TOKENS:
            for name in ('coordinator', 'fresh'):
                assert holding(temp / name, token) == [], holding(temp / name, token)
            for name in ('a', 'b'):
                assert holding(temp / name / 'state', token) == [], holding(temp / name / 'state', token)
            for path in temp.glob('*.log'):
                assert token not in path.read_text(errors='replace'), path
        assert not (temp / 'b/claude/.credentials.json').exists(), 'B was given a credentials file'
        print('PASS no synthetic token in the coordinator\'s state, a worker\'s state, or any log; B has no file')


if __name__ == '__main__':
    sys.exit(main())
