#!/usr/bin/env python3
"""An Antigravity conversation goes on at another computer from its database, by a stand-in `agy`
(tests/fixtures/agy.py) that knows nothing else.

Two owned workers, `a` and `b`, as in claude_move.py. An agy at b older than the chat's refuses it
while its agent runs on at a. With an agy as new it goes there, though all of the chat is still in the
log beside the database: the coordinator got SQLite's own copy. A turn is stopped for it to go back,
over the database a had. With a's worker gone it goes on at b from the coordinator's copy alone, while
its agent at a stays: that one is ended before the chat comes back over its database. One opened there
by hand is not: the move is refused until it is closed.

Run after the itest build: python3 tests/agy_move.py"""
import contextlib
import json
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile

import claude_move
from claude_move import SOON, moved, two
from fixtures import agy
from fixtures.waiting import wait  # noqa: E402


class Agy(claude_move.Side):
    def lay_out(self):
        programs, self.home = agy.lay_out(self.root)
        self.data = self.home / '.gemini/antigravity-cli'
        self.data.mkdir(parents=True)
        self.env.update(PATH=f'{programs}:{self.env["PATH"]}', VENDETTA_TEST_AGY_HOME=str(self.home),
                        VENDETTA_TEST_AGY_DATABASE_QUIET_MS='500')
        claude_move.owned_worker.own_harness_home(self.env)
        return 'harness-agy', f'[harnesses.agy]\ncommand = ["{programs / "agy"}"]\n'

    def transcripts(self):
        return sorted((self.data / 'brain').glob('*/.system_generated/logs/transcript_full.jsonl'))

    def said(self):
        """What agy said."""
        return [('assistant', record['content']) for record in self.records() if record['type'] == 'PLANNER_RESPONSE']

    def database(self):
        found, = (self.data / 'conversations').glob('*.db')
        return found

    def log_beside(self):
        log = self.database().with_name(f'{self.database().name}-wal')
        return log.stat().st_size if log.exists() else 0

    def holds(self, key):
        """The agys here that have the conversation open."""
        lock = self.data / 'presence' / f'{key.rsplit(":", 1)[1]}.lock'
        found = subprocess.run(['lsof', '-t', str(lock)], capture_output=True, text=True).stdout
        return set(found.split())

    def heard(self, method):
        path = self.home / 'heard.jsonl'
        said = path.read_text().splitlines() if path.exists() else []
        return sum(json.loads(line)['method'] == method for line in said)


def asked(log, query):
    """Of a copy: who writes it holds the lock."""
    with tempfile.TemporaryDirectory() as folder:
        for part in log.parent.glob('log.db*'):
            with contextlib.suppress(FileNotFoundError):
                shutil.copy(part, folder)
        with contextlib.closing(sqlite3.connect(Path(folder) / 'log.db')) as db:
            try:
                return db.execute(query).fetchall()
            except sqlite3.DatabaseError:
                return None  # Copied while it was written.


def copied(root, side):
    """Whether a copy at the coordinator has all of the one chat of `side`, whose log read it to its end."""
    own, = (side.root / 'state').glob('**/log.db')
    transcript, = side.transcripts()
    if asked(own, 'SELECT read_to FROM session_file') != [(transcript.stat().st_size,)]:
        return False
    last = asked(own, "SELECT max(n) FROM row WHERE source IS NOT NULL AND kind IN ('message', 'reply')")
    said = [asked(copy, 'SELECT said FROM session_look JOIN session_state USING (chat) WHERE left_out = 0')
            for copy in (root / 'state').glob('**/message-logs/**/log.db')]
    return last is not None and last in said


def leaves(side, *more):
    """Waits until `side`'s log knows each message sent in the transcript: agy's records name none, so
    that is lost with the agent that a move ends."""
    log, = (side.root / 'state').glob('**/log.db')
    wait(lambda: asked(log, "SELECT count(*) FROM row WHERE kind = 'message' AND source IS NULL"
                            " AND state <> 'cancelled'") == [(0,)],
         lambda: f'A message is not known in the transcript\n{side.why()}', SOON)
    return moved(side, *more)


def settled(side, key, there):
    """Waits until the chat's move is done, as `side` is told."""
    told = []

    def done():
        told[:] = [side.cli('agent', 'move', key)]
        return json.loads(told[0])['state'] == 'settled'
    wait(done, lambda: f'It does not settle: {told}\n{there.why()}\n{side.why()}', SOON)


def main():
    root = Path(tempfile.mkdtemp(prefix='am-')).resolve()
    try:
        with contextlib.ExitStack() as stack:
            a, b = two(stack, root, Agy)
            a.cli('agent', 'create', '--provider', 'agy', '--headless', '--name', 'The trial', '--prompt', 'WORD FIRST')
            wait(lambda: ('assistant', 'SYNTHETIC REPLY FIRST') in a.said(), lambda: f'No first reply\n{a.why()}', SOON)
            wait(lambda: a.agent()['state'] == 'idle', a.why, SOON)
            key, pid = a.agent()['conversation_key'], a.agent()['process_key']
            (b.home / 'version').write_text('1.6.2')
            refused = []

            def older():
                refused[:] = a.tried('agent', 'move', key, 'b')
                return 'agy update' in refused[2]
            wait(older, lambda: f'An older agy does not refuse it: {refused}\n{a.why()}', SOON)
            assert 'Antigravity 1.6.3' in refused[2] and 'has 1.6.2' in refused[2], refused
            assert a.agent()['process_key'] == pid and not b.transcripts(), a.why()
            print('PASS an older agy at the other computer refuses it, and nothing is stopped')

            (b.home / 'version').unlink()
            assert a.log_beside(), 'The database at a has it all already'
            leaves(a, key, 'b')
            settled(a, key, b)
            a.cli('agent', 'send', key, 'WORD KNOWN')
            wait(lambda: ('assistant', 'SYNTHETIC REPLY FIRST KNOWN MOVED 1') in b.said(),
                 lambda: f'It does not go on at b\n{b.why()}\n{a.why()}', SOON)
            assert b.heard('session/resume') and not b.heard('session/new'), 'It began anew at b'
            assert b.agent()['cwd'].startswith(str(b.root)), b.agent()
            assert b.agent()['headless'], b.agent()
            assert a.agent() is None and len(a.said()) == 1, a.why()
            print('PASS it goes on at b with all it knew, in a folder there, without a terminal')

            a.cli('agent', 'send', key, 'WORD HOLD')
            wait(lambda: b.agent()['state'] == 'running', b.why, SOON)
            waits = moved(b, b.agent()['conversation_key'], 'a')
            assert waits['state'] == 'waiting' and waits['waiting'] == 'turn', waits
            leaves(b, key, 'a', '--now')
            settled(b, key, a)
            b.cli('agent', 'send', key, 'WORD KNOWN')
            wait(lambda: ('assistant', 'SYNTHETIC REPLY FIRST KNOWN HOLD KNOWN MOVED 2') in a.said(),
                 lambda: f'It does not come back\n{a.why()}\n{b.why()}', SOON)
            print('PASS a turn waits or is stopped, and it comes back over the database a had')

            wait(lambda: a.agent()['state'] == 'idle', a.why, SOON)
            stays = a.holds(key)
            assert stays, a.why()
            listed = json.loads(b.cli('agent', 'list'))
            there = wait(lambda: next((one['conversation_key'] for one in json.loads(b.cli('agent', 'history'))['entries']
                                       if one['conversation_key'].endswith(key)), None),
                         lambda: f'b does not list it: {listed}', SOON)
            wait(lambda: copied(root, a), lambda: f'The copy lacks something\n{a.why()}', SOON)
            a.owned.__exit__(None, None, None)
            moved(b, there, 'b')
            settled(b, there, b)
            b.cli('agent', 'send', there, 'WORD KNOWN')
            wait(lambda: ('assistant', 'SYNTHETIC REPLY FIRST KNOWN HOLD KNOWN KNOWN MOVED 3') in b.said(),
                 lambda: f'It does not go on from the copy\n{b.why()}', SOON)
            a.start()
            wait(lambda: a.tried('agent', 'list')[0] == 0, a.why, SOON)
            assert a.holds(key) == stays, 'Its agent at a ended by itself'
            print('PASS with its computer off it goes on from the copy')

            wait(lambda: b.agent()['state'] == 'idle', b.why, SOON)
            leaves(b, key, 'a')
            settled(b, key, a)
            b.cli('agent', 'send', key, 'WORD KNOWN')
            wait(lambda: ('assistant', 'SYNTHETIC REPLY FIRST KNOWN HOLD KNOWN KNOWN KNOWN MOVED 4') in a.said(),
                 lambda: f'It does not come back\n{a.why()}\n{b.why()}', SOON)
            assert not stays & a.holds(key), 'The outdated agent still has it open'
            print('PASS an agent that stayed there is ended before it comes back, and nothing is lost')

            wait(lambda: a.agent()['state'] == 'idle', a.why, SOON)
            leaves(a, key, 'b')
            settled(a, key, b)
            wait(lambda: (b.agent() or {}).get('state') == 'idle', b.why, SOON)
            there = b.agent()['process_key']
            subprocess.run(['tmux', '-S', a.socket, 'new-window', '-d', '-t', 'fixtures', '-c', str(a.root),
                            'agy', '--conversation', key.rsplit(':', 1)[1]], check=True, env=a.env)
            by_hand = wait(lambda: a.holds(key), 'None is open by hand', SOON)

            def names_it():
                refused[:] = b.tried('agent', 'move', key, 'a')
                assert refused[0] != 0, 'It comes under the agy opened by hand'
                return re.search(r'is open in a terminal on a.*`vendetta (agent close \S+)`', refused[2])
            close = wait(names_it, lambda: f'It is not refused: {refused}\n{a.why()}', SOON)[1]
            assert a.holds(key) == by_hand and b.agent()['process_key'] == there, b.why()
            a.cli(*close.split())
            wait(lambda: not a.holds(key), a.why, SOON)
            leaves(b, key, 'a')
            settled(b, key, a)
            print('PASS one opened there by hand is named, and closed by its command it lets the chat come')
    finally:
        shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
