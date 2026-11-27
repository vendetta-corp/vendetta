#!/usr/bin/env python3
"""Plugins' annotations on agents and notes for their chats, on an owned worker.

A scripted plugin, `marker`, annotates a fixture conversation with three keys
(`annotate_agents`), is refused a fifth key and a bad value whole, and writes a
note (`agent_note`). Checks: `list_history` carries the annotations as
`annotations.marker`; a caller that is no supervised plugin is refused both
methods; `agent_notes` lists the note with its plugin; and when the plugin's
connection ends, its annotations go while the note stays.

Usage: tests/annotations.py
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures import build, waiting  # noqa: E402

BINARY = build.BIN / 'vendetta'
BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()

PLUGIN = r'''
import json, os, socket, sys, threading, time
log = open(sys.argv[1], 'a', buffering=1)
conversation, leave, again = sys.argv[2], sys.argv[3], sys.argv[4]
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
control = socket.socket(socket.AF_UNIX); control.connect(os.environ["VENDETTA_CONTROL_SOCKET"])
stream = control.makefile()
counter = [0]
def call(method, params):
    counter[0] += 1
    control.sendall((json.dumps({"type": "request", "id": counter[0], "method": method,
                                 "params": params}) + "\n").encode())
    while True:
        frame = json.loads(stream.readline())
        if frame.get("type") == "response" and frame["id"] == counter[0]:
            return frame
def say(*words):
    log.write(" ".join(str(word) for word in words) + "\n")
call("hello", {"plugin": "marker", "protocol": 1})
call("report_health", {"state": "running"})
# Restarted after leaving: annotate nothing again.
if os.path.exists(again):
    say("restarted")
    while True:
        time.sleep(1)
open(again, "w").close()
def one(key, value):
    return {"conversation_key": conversation, "key": key, "value": value}
say("set", json.dumps(call("annotate_agents", {"set": [
    one("reload_pending", True), one("since_ms", 1700000000000), one("label", "Reloading"),
    one("gone", "removed below")]}).get("error")))
say("removed", json.dumps(call("annotate_agents", {"set": [one("gone", None)]}).get("error")))
say("fifth", json.dumps(call("annotate_agents", {"set": [one("a", True), one("b", True)]}).get("error")))
say("float", json.dumps(call("annotate_agents", {"set": [one("label", 1.5)]}).get("error")))
say("note", json.dumps(call("agent_note", {"conversation_key": conversation,
                                           "text": "Reloaded for new tools"}).get("error")))
say("long", json.dumps(call("agent_note", {"conversation_key": conversation,
                                           "text": "x" * 201}).get("error")))
say("ready")
while not os.path.exists(leave):
    time.sleep(0.05)
say("leaving")
os._exit(0)
'''


def key(kind, *values):
    return 'vendetta:' + kind + ':v1' + ''.join(f'/{len(value.encode())}:{value}' for value in values)


def private(path, value):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    path.write_text(json.dumps(value))
    path.chmod(0o600)


def main():
    assert BINARY.exists(), 'Build first: cargo build --profile itest --locked'
    root = Path(tempfile.mkdtemp(prefix='vt-ann-'))
    tmux_socket = str(root / 'tmux.sock')
    try:
        state = root / 'state'
        history = state / 'vendetta' / 'history'
        history.mkdir(parents=True)
        for folder in (state, state / 'vendetta', history):
            folder.chmod(0o700)
        (root / 'run').mkdir(mode=0o700)
        pid = 4_291_000
        assert not Path(f'/proc/{pid}').exists(), pid
        private(history / 'fixture.json', [dict(
            boot=BOOT, server=tmux_socket, pane='%9200', tmux_session='$92', provider='omp', pid=pid,
            process_start='100', session_id='annotated', state='idle', detail='Session ended',
            activity='stopped', updated_ms=int(time.time() * 1000) - 3_600_000, title='Annotated', project='home',
            tab='0: agents', cwd=str(root), session_file='')])
        conversation = key('conversation', 'omp', 'annotated')
        plugin_log, leave, again = root / 'marker.log', root / 'leave', root / 'again'
        (root / 'marker.py').write_text(PLUGIN)
        config = root / 'config.toml'
        config.write_text(owned_worker.tmux_table(tmux_socket) + f'''
[plugins.marker]
command = ["{sys.executable}", "{root / 'marker.py'}", "{plugin_log}", "{conversation}", "{leave}", "{again}"]
''')
        env = {name: value for name, value in os.environ.items() if not name.startswith(('TMUX', 'VENDETTA'))}
        env.update(XDG_STATE_HOME=str(state), XDG_RUNTIME_DIR=str(root / 'run'),
                   VENDETTA_CONFIG=str(config))
        log = root / 'worker.log'
        subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', 'p',
                        '-x', '100', '-y', '30'], env=env, check=True)
        with owned_worker.worker(BINARY, tmux_socket, config, env, log):
            control = owned_worker.Control(env, 'annotations-test')

            def entry():
                found = [entry for entry in control.call('list_history', {'limit': 50})['entries']
                         if entry['conversation_key'] == conversation]
                return found[0] if found else None

            waiting.wait(lambda: plugin_log.exists() and 'ready' in plugin_log.read_text(),
                         lambda: f'The plugin did not start:\n{log.read_text()[-2000:]}', 30, every=.1)
            said = dict(line.split(' ', 1) for line in plugin_log.read_text().splitlines() if ' ' in line)
            assert json.loads(said['set']) is None and json.loads(said['removed']) is None, said
            assert 'at most 4' in json.loads(said['fifth']), said
            assert 'i64' in json.loads(said['float']), said
            assert json.loads(said['note']) is None and '200' in json.loads(said['long']), said
            listed = waiting.wait(entry, lambda: 'The fixture conversation was not listed: ' + json.dumps(control.call('list_history', {'limit': 50})), 30, every=.1)
            assert listed.get('annotations') == {'marker': {
                'reload_pending': True, 'since_ms': 1_700_000_000_000, 'label': 'Reloading'}}, listed
            assert 'annotations' not in json.dumps(control.call('list_agents')['agents']), 'no live agent'
            print('PASS a plugin\'s annotations show on the conversation\'s entry; a fifth key and a bad '
                  'value are refused whole, and null removes one')

            for method, params in (('annotate_agents', {'set': []}),
                                   ('agent_note', {'conversation_key': conversation, 'text': 'x'})):
                refused = control.call(method, params, error=True)
                assert 'only available to supervised plugins' in refused, refused
            notes = [note for note in control.call('agent_notes')['notes']
                     if note['conversation_key'] == conversation]
            assert notes == [{'id': notes[0]['id'], 'conversation_key': conversation,
                              'text': 'Reloaded for new tools', 'plugin': 'marker'}], notes
            print('PASS agent_notes lists the plugin\'s note; neither method serves a caller that is no plugin')

            leave.write_text('go')
            waiting.wait(lambda: 'annotations' not in (entry() or {'annotations': 1}),
                         lambda: f'Annotations outlived their plugin:\n{plugin_log.read_text()}', 30, every=.1)
            assert 'leaving' in plugin_log.read_text()
            assert any(note['conversation_key'] == conversation
                       for note in control.call('agent_notes')['notes'])
            control.close()
            print('PASS the plugin\'s end takes its annotations; its note stays')
    finally:
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], capture_output=True)
        if os.environ.get('ANNOTATIONS_KEEP'):
            print('kept', root)
        else:
            shutil.rmtree(root, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
