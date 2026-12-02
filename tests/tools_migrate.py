#!/usr/bin/env python3
"""`vendetta tools migrate`, on owned copies of configs shaped like a real
install's (never the owner's files): a worker that ran the Claude proxy and a
git proxy and joined a coordinator, a person added by `vendetta people add`,
target folders with the old per-server bridge sockets, and a coordinator
whose `coordinator.toml` ran the proxy with a `[plugins.claude-proxy.share]`
table.

Checks: the dry run prints what would change and changes nothing; the run
adds `[plugins.tools]` to the worker's config, every other byte kept, with a
copy of the old file beside it, and `vendetta config check` takes it; the
person's config, which ran no proxy, stays; old bridge sockets go, the
gateway's stays; the sharing store is read and left; the run is logged and
marked; a second run changes nothing; the coordinator's share table moves
to `[plugins.tools]` with the proxy's credentials path, its old shared
folders go; and a coordinator started on an earlier install migrates its
config once, by itself.

Usage: tests/tools_migrate.py
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket as sockets
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'

WORKER = '''# Vendetta, as the owner keeps it
[plugins.terminal-tmux]
socket = "/run/user/1000/tmux-1000/default"

[plugins.app]
listen = "127.0.0.1:8743"

[plugins.dashboard]

[plugins.claude-proxy]

[plugins.git-proxy.hosts."git.example.dev"]
username = "you"
token = { command = ["/home/you/bin/forge-token"] }  # prints the token

[plugins.diff]

[coordinator]
url = "https://coordinator.example.ts.net"

[plugins.apps]
'''

PERSON = '''[person]
name = "ana"

[plugins.app]
listen = "127.0.0.1:18744"
public_url = "wss://example.ts.net:18744/v1"
'''

COORDINATOR = '''[coordinator]
listen = "127.0.0.1:{port}"

[plugins.claude-proxy]  # your Claude login
credentials = "{home}/login/.credentials.json"

[plugins.claude-proxy.share]
claude_dir = "{home}/claude"
reviewed = [
  "glab/references/troubleshooting.md:abc123",
]

[plugins.git-proxy.hosts."git.example.dev"]
username = "you"
token = {{ command = ["/home/you/bin/forge-token"] }}
'''


def run(env, *arguments, check=True):
    done = subprocess.run([str(BINARY), *arguments], env=env, capture_output=True, text=True,
                          timeout=60, stdin=subprocess.DEVNULL)
    assert not check or done.returncode == 0, done
    return done


def bound(path):
    """A Unix socket left at `path`, as the old proxy left its bridges'."""
    path.parent.mkdir(parents=True, exist_ok=True)
    listener = sockets.socket(sockets.AF_UNIX)
    listener.bind(str(path))
    listener.close()
    return path


def gateway_socket(folder):
    digest = hashlib.sha256(b'vendetta').hexdigest()
    return folder / f'shared/mcp/{digest[:12]}.sock'


def main():
    assert BINARY.is_file(), f'Build the test binary first: {BINARY}'
    scratch = Path(tempfile.mkdtemp(prefix='mxmig-'))
    try:
        home = scratch / 'home'
        state = home / 'state/vendetta'
        config_home = home / 'config/vendetta'
        for folder in (state, config_home):
            folder.mkdir(parents=True)
        env = {key: value for key, value in os.environ.items()
               if key not in ('VENDETTA_CONFIG', 'VENDETTA_CONTROL_SOCKET', 'TMUX', 'TMUX_PANE')}
        env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
                   XDG_RUNTIME_DIR=str(scratch / 'run'), HOME=str(home))
        (scratch / 'run').mkdir(mode=0o700)
        worker = config_home / 'config.toml'
        worker.write_text(WORKER)
        worker.chmod(0o600)
        person = state / 'people/ana/config/vendetta/config.toml'
        person.parent.mkdir(parents=True)
        person.write_text(PERSON)
        (state / 'sharing.json').write_text(json.dumps({'entries': [
            {'to': 'person:ana', 'what': 'mcp:web'}, {'to': 'everyone', 'what': 'skill:notes'}]}))
        sandbox = state / 'sandboxes/shop/claude'
        stale = [bound(sandbox / 'shared/mcp/0123456789ab.sock'),
                 bound(state / 'people/ana/targets/sandboxes/pinebox/shared/mcp/ba9876543210.sock')]
        kept = bound(gateway_socket(sandbox))
        store_before = (state / 'sharing.json').read_bytes()

        dry = run(env, 'tools', 'migrate', '--dry-run').stdout
        assert 'would change: added [plugins.tools]' in dry, dry
        assert "ana's config" in dry and 'nothing to change' in dry, dry
        assert 'would remove 2 old bridge sockets' in dry, dry
        assert 'sharing store: 2 entries' in dry, dry
        assert worker.read_text() == WORKER and all(path.exists() for path in stale)
        assert not (state / 'tools/migrate.log').exists()
        print('PASS the dry run says what it would change and changes nothing')

        done = run(env, 'tools', 'migrate').stdout
        assert worker.read_text() == WORKER + '\n[plugins.tools]\n', worker.read_text()
        assert worker.stat().st_mode & 0o777 == 0o600
        assert Path(f'{worker}.before-tools').read_text() == WORKER
        assert person.read_text() == PERSON, 'a person\'s config that ran no proxy changed'
        assert not any(path.exists() for path in stale) and kept.exists()
        assert (state / 'sharing.json').read_bytes() == store_before
        log = (state / 'tools/migrate.log').read_text()
        assert 'changed: added [plugins.tools]' in log and (state / 'tools/migrated-v1').exists(), log
        checked = run(env, '--config', str(worker), 'config', 'check', check=False)
        assert checked.returncode == 0, checked
        print('PASS the run adds [plugins.tools], every other byte kept and the old file beside it; '
              'the person\'s stays; old bridge sockets go, the gateway\'s stays; logged and marked')

        again = run(env, 'tools', 'migrate').stdout
        assert 'nothing to change' in again and 'changed:' not in again, again
        assert worker.read_text() == WORKER + '\n[plugins.tools]\n'
        print('PASS a second run changes nothing')

        coordinator_toml = config_home / 'coordinator.toml'
        port = waiting.free_port()
        coordinator_toml.write_text(COORDINATOR.format(port=port, home=home))
        old = home / 'state/vendetta-coordinator/p/0123456789ab/shared/plugin'
        old.mkdir(parents=True)
        (old / '.mcp.json').write_text('{"mcpServers": {"web": {}}}')
        done = run(env, 'tools', 'migrate', '--coordinator').stdout
        text = coordinator_toml.read_text()
        assert '[plugins.claude-proxy.share]' not in text, text
        assert text.endswith(f'\n[plugins.tools]\ncredentials = "{home}/login/.credentials.json"\n'
                             f'claude_dir = "{home}/claude"\nreviewed = [\n'
                             '  "glab/references/troubleshooting.md:abc123",\n]\n'), text
        assert '[plugins.claude-proxy]  # your Claude login' in text
        assert not old.parent.exists(), 'the coordinator\'s old shared folder stayed'
        assert 'removed 1 old shared folders' in done, done
        print('PASS the coordinator\'s share table moves to [plugins.tools] with the proxy\'s credentials; '
              'its old shared folders go')

        # An earlier coordinator install, upgraded: its start migrates once, by itself.
        coordinator_toml.write_text(COORDINATOR.format(port=port, home=home))
        (home / 'state/vendetta-coordinator/tools/migrated-v1').unlink()
        with open(scratch / 'coordinator.log', 'w') as output:
            process = subprocess.Popen([str(BINARY), 'coordinator', 'run'], env=env, stdout=output,
                                       stderr=output)
        try:
            deadline = time.monotonic() + 30
            while 'Coordinator running' not in (scratch / 'coordinator.log').read_text():
                assert process.poll() is None, (scratch / 'coordinator.log').read_text()
                assert time.monotonic() < deadline, 'the coordinator did not start'
                time.sleep(.1)
        finally:
            process.terminate()
            process.wait(timeout=30)
        assert '[plugins.tools]' in coordinator_toml.read_text()
        assert 'Tools migration: coordinator.toml' in (scratch / 'coordinator.log').read_text()
        print('PASS a coordinator started on an earlier install migrates its config once, by itself')
    finally:
        shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
