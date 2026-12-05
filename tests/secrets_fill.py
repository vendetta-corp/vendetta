#!/usr/bin/env python3
"""`secret_caller` and `secret_fill` (docs/protocol.md, "Secrets"), as brave-mcp's
`type_secret` uses them, on an owned worker with the stand-in password manager
(tests/stand_in_secrets.py) and a Codex stand-in, `a1`, in project `alpha`.

The filler is a transient systemd user unit of this test's own, named in
`[secrets] fillers` and confirmed by the owner. Checks: only an agent gets a
caller token; only a process in a confirmed filler unit, run by no agent, gets a
value, and only for a live agent's token; the page must be on a site the item
lists, refused before any card; the read takes the agent's grants, a card that
names the page, or YOLO; each fill is audited with its origin; and no value is
kept anywhere.

Usage: tests/secrets_fill.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import secrets_world  # noqa: E402
from secrets_world import sha  # noqa: E402
import stand_in_secrets as fake  # noqa: E402

GITHUB = 'test://Agents/GitHub PAT'
UNIT = f'vendetta-test-fill-{uuid.uuid4().hex[:12]}.service'

# One control call, printed as the reply frame with any value replaced by its
# sha256, so nothing the test prints holds one.
FILL = r'''
import hashlib, json, socket, sys
path, method, params = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
connection = socket.socket(socket.AF_UNIX)
connection.connect(path)
stream = connection.makefile("rb")
for ident, (name, args) in enumerate((("hello", {"plugin": "fill-test", "protocol": 1}),
                                      (method, params)), 1):
    connection.sendall((json.dumps({"type": "request", "id": ident, "method": name,
                                    "params": args}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("type") == "response" and frame.get("id") == ident:
            break
value = (frame.get("result") or {}).pop("value", None)
if value is not None:
    frame["result"]["sha256"] = hashlib.sha256(value.encode()).hexdigest()
print(json.dumps(frame))
'''


# tests/slot's slice, for the unit: in it, the check's CPU cap holds there too.
SLICE = [f'--slice={os.environ["VENDETTA_TEST_SLICE"]}'] if os.environ.get('VENDETTA_TEST_SLICE') else []


def user_manager():
    """The environment `systemd-run --user` needs: the real user manager's,
    which the world hides from the worker."""
    runtime = f'/run/user/{os.getuid()}'
    return {**os.environ, 'XDG_RUNTIME_DIR': runtime,
            'DBUS_SESSION_BUS_ADDRESS': f'unix:path={runtime}/bus'}


def main():
    if not shutil.which('systemd-run') or not Path(f'/run/user/{os.getuid()}/bus').exists():
        print('SKIP secrets_fill: no systemd user manager')
        return 0
    config = f'\n[secrets]\nagent_vaults = ["test://Agents"]\nfillers = ["{UNIT}"]\n'
    world = secrets_world.World('secrets-fill', config)
    code = 1
    try:
        world.start()
        a1 = world.agent('a1', 'alpha')
        script = world.root / 'fill.py'
        script.write_text(FILL)
        socket_path = str(owned_worker.control_socket(world.env))

        def filler(params, unit=UNIT):
            """`secret_fill` from a process in systemd user unit `unit`."""
            done = subprocess.run(
                ['systemd-run', '--user', '--quiet', '--wait', '--pipe', '--collect', *SLICE,
                 f'--unit={unit}', sys.executable, str(script), socket_path, 'secret_fill',
                 json.dumps(params)],
                env=user_manager(), capture_output=True, text=True, timeout=180,
                stdin=subprocess.DEVNULL)
            assert done.returncode == 0, world.redact(done.stderr)
            return json.loads(done.stdout.strip().splitlines()[-1])

        def token():
            result = a1.cli('caller')
            assert result['code'] == 0, world.redact(result)
            return result['stdout'].strip()

        def fill(caller, origin='https://github.com/login', **extra):
            return filler({'caller': caller, 'reference': GITHUB, 'origin': origin, 'wait_ms': 0,
                           'reason': 'sign in', **extra})

        def only_agents_get_a_token():
            world.reset()
            assert token().startswith('vc1.')
            refused = world.owner('secret_caller', {}, error=True)
            assert refused.startswith('owner_only'), refused
            assert world.script('secret_caller')['error'].startswith('owner_only')
        world.check('only an agent gets a caller token', only_agents_get_a_token)

        def only_fillers_get_values():
            world.reset()
            world.policy(yolo=True)
            caller = token()
            params = {'caller': caller, 'reference': GITHUB, 'origin': 'https://github.com/'}
            # The agent itself, this test's terminal, a script, and another unit.
            assert a1.call('secret_fill', params, error=True).startswith('owner_only')
            assert world.owner('secret_fill', params, error=True).startswith('owner_only')
            assert world.script('secret_fill', params)['error'].startswith('owner_only')
            other = filler(params, unit=f'vendetta-test-other-{uuid.uuid4().hex[:12]}.service')
            assert other['error'].startswith('owner_only'), other
            # A forged token names no agent.
            forged = fill(caller[:-3] + 'AAA')
            assert forged['error'].startswith('secrets_denied'), forged
            got = fill(caller)
            assert got.get('result', {}).get('sha256') == sha(fake.value(GITHUB)), world.redact(got)
            assert got['result']['granted'] == {'by': 'yolo'}, got
        world.check('only a confirmed filler unit gets a value, for a live agent', only_fillers_get_values)

        def look_alikes_are_refused_before_a_card():
            world.reset()
            caller = token()
            for page in ('https://github.com.example.invalid/login', 'http://github.com/login',
                         'https://example.invalid/'):
                refused = fill(caller, page)
                assert refused['error'].startswith('secrets_origin'), refused
            assert world.requests() == []
            entry = world.audit(1)[0]
            assert entry['outcome'] == 'secrets_origin' and entry['program'] == 'type_secret', entry
        world.check("a page off the item's site is refused before any card", look_alikes_are_refused_before_a_card)

        def a_card_names_the_page():
            world.reset()
            caller = token()
            pending = fill(caller)
            assert pending['error'].startswith('secrets_pending'), pending
            [request] = world.requests()
            assert request['command'] == 'type_secret https://github.com', request
            world.owner('secret_decide', {'request': request['id'], 'allow': True, 'scope': 'session'})
            got = fill(caller, request=request['id'])
            assert got.get('result', {}).get('sha256') == sha(fake.value(GITHUB)), world.redact(got)
            # The session grant covers the next fill, and the agent's own exec.
            again = fill(caller)
            assert again['result']['granted']['by'] == 'grant', again
            entry = next(entry for entry in world.audit() if entry['action'] == 'reveal' and entry['outcome'] == 'ok')
            assert entry['origin'] == 'https://github.com' and entry['program'] == 'type_secret', entry
            assert entry['actor'].get('conversation_key') == a1.key, entry
            listed = world.cli('audit', '--limit', '5')
            assert 'type_secret on https://github.com' in listed.stdout, listed.stdout
        world.check('a card names the page; its grant covers later fills; the audit has the origin',
                    a_card_names_the_page)

        def nothing_kept():
            assert world.leaks() == [], world.leaks()
        world.check('no value is kept in the state, the runtime folder, or logs', nothing_kept)
        code = world.summary()
    finally:
        world.close()
    return code


if __name__ == '__main__':
    sys.exit(main())
