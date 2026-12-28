#!/usr/bin/env python3
"""Real `claude -p` with the Vendetta Mod ends once its answer is there.

Uses an isolated CLAUDE_CONFIG_DIR with the Mod installed and a synthetic loopback
model. Claude waits for every request of a Mod's to end before it does: the helper's
open poll once kept each `claude -p` for a minute.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from fixtures import anthropic_model, build  # noqa: E402
from fixtures.waiting import soon  # noqa: E402

BINARY = build.BIN / 'vendetta-harness-claude'
KEY = 'sk-ant-api03-' + 'x' * 80
REPLY = 'SYNTHETIC PRINT REPLY'
# Less than the 20 s and 60 s a poll may be held, much more than Claude's own second.
LIMIT = 15


def main():
    if not shutil.which('claude'):
        print('SKIP claude is not installed')
        return
    root = Path(tempfile.mkdtemp(prefix='vt-cp-')).resolve()
    helped = []

    def reply(text, request):
        # An answer that came before the helper told of the turn would leave no poll open.
        helped.append(soon(lambda: list(root.rglob('claude-native-*.json')), 10))
        return REPLY
    server = anthropic_model.serve(reply)
    try:
        config = root / 'claude-config'
        config.mkdir()
        (config / '.claude.json').write_text(json.dumps({
            'hasCompletedOnboarding': True, 'projects': {},
            'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}}))
        (root / 'config.toml').write_text('')
        (root / 'run').mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX'))}
        # Never override HOME; Claude's sessions and the Mod stay in the owned config.
        env.update(CLAUDE_CONFIG_DIR=str(config), ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=server.base_url,
                   XDG_STATE_HOME=str(root / 'state'), XDG_RUNTIME_DIR=str(root / 'run'), VENDETTA_CONFIG=str(root / 'config.toml'),
                   DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        subprocess.run([str(BINARY), 'install'], check=True, env=env, capture_output=True)
        began = time.monotonic()
        done = subprocess.run(['claude', '-p', 'SYNTHETIC PRINT PROMPT'], cwd=root, env=env, text=True,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
        took = time.monotonic() - began
        assert done.returncode == 0 and REPLY in done.stdout, (done.stdout, done.stderr)
        assert helped and helped[0], 'The Mod did not start its helper'
        assert took < LIMIT, f'claude -p ended only after {took:.1f} s'
        print(f'PASS claude -p with the Mod ends with its answer ({took:.1f} s)')
    finally:
        server.shutdown()
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
