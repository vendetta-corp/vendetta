#!/usr/bin/env python3
"""An app's `agents create` with a photo, through the real messaging plugin
and an owned worker on an owned tmux server: refusals start nothing; the
worker starts a fixture Codex agent (a provider without native images) and
sends the caption, a photo, and a document as its first message once it takes
input, ephemeral as asked: a provider without native images gets the photo and
the document as the private local files messaging uses, byte for byte; and the
new chat, once it appears, shows the owner's message with both. Never
touches the owner's agents, chats, or state."""
import base64
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import app_transport  # noqa: E402
import owned_worker  # noqa: E402
import teams  # noqa: E402

os.environ.pop('MUXSCOPE_SESSION_PROFILE', None)
BINARY = Path(__file__).resolve().parents[1] / 'target/release/muxscope'
PLUGIN = BINARY.parent / 'muxscope-messaging'
wait_for = teams.wait_for
CAPTION = 'What is in this picture?'


def main():
    assert BINARY.is_file() and PLUGIN.is_file(), f'Build the release binaries first: {BINARY}, {PLUGIN}'
    with tempfile.TemporaryDirectory(prefix='muxscope-app-create-') as temporary:
        temp = Path(temporary)
        env = dict(os.environ)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME',
                         'XDG_RUNTIME_DIR'):
            directory = temp / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        for name in ('MUXSCOPE_CONFIG', 'TMUX', 'TMUX_PANE'):
            env.pop(name, None)
        hooks = Path(env['XDG_STATE_HOME']) / 'muxscope'
        hooks.mkdir(mode=0o700)
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        # A Codex stand-in: Codex takes no native images, so a photo comes as a file path.
        fake = bin_dir / 'codex'
        fake.write_text(teams.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks))
                        .replace('b"omp"', 'b"codex"').replace('provider="omp"', 'provider="codex"'))
        fake.chmod(0o755)
        env['PATH'] = str(bin_dir) + os.pathsep + env['PATH']
        env['TERM'] = 'xterm-256color'
        workdir = temp / 'work'
        workdir.mkdir()
        socket = str(temp / 'tmux.sock')
        tmux = ['tmux', '-S', socket]
        port = app_transport.free_port()
        config = Path(env['XDG_CONFIG_HOME']) / 'muxscope/config.toml'
        config.parent.mkdir()
        config.write_text(owned_worker.tmux_table(socket) + '[master]\nproject = "hq"\n'
                          + f'[plugins.messaging.app]\nlisten = "127.0.0.1:{port}"\n'
                          + f'public_url = "wss://example.invalid:{port}/v1"\n')
        log = temp / 'worker.log'
        subprocess.run([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160',
                        '-y', '40', '-c', str(workdir), 'sleep 900'], env=env, check=True)
        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'app-create-test')
                pairing = wait_for(lambda: (done := subprocess.run(
                    [str(PLUGIN), 'app', 'pair'], env=env, capture_output=True, text=True,
                    timeout=20)).returncode == 0 and done.stdout, 'The app transport did not start', timeout=60)
                code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
                client = app_transport.Client(port)
                client.send({'type': 'pair', 'code': code, 'device_name': 'Create test'})
                client.until(lambda f: f['type'] == 'paired', 'paired')
                client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
                seen = []
                counter = iter(range(100))

                def create(args, timeout=20):
                    request = f'create-{next(counter)}'
                    client.send({'type': 'agents', 'request': request, 'action': 'create', 'args': args})
                    return client.until(lambda f: seen.append(f) or (
                        f['type'] in ('agents_result', 'error') and request in (f.get('request'), f.get('id'))),
                        'the create reply', timeout=timeout)

                photo = app_transport.png(24)
                attachment = {'kind': 'photo', 'mime': 'image/png', 'data': base64.b64encode(photo).decode()}
                base = {'provider': 'codex', 'cwd': str(workdir), 'project': 'work'}
                for args in ({**base, 'attachments': [{**attachment, 'data': base64.b64encode(b'not a photo').decode()}]},
                             {**base, 'manager': True, 'attachments': [attachment]},
                             {**base, 'prompt': 'Hear this', 'attachments': [
                                 {'kind': 'voice', 'mime': 'audio/wav', 'data': attachment['data']}]},
                             {**base, 'attachments': [attachment] * 11}):
                    refused = create(args)
                    assert refused['type'] == 'error', refused
                time.sleep(1)
                assert rpc.call('list_agents')['agents'] == [], 'a refused create started an agent'
                print('PASS refused attachments start nothing: a bad photo, a manager, a voice note with text, eleven')

                notes = b'owner notes for the agent\n'
                document = {'kind': 'document', 'mime': 'text/plain', 'file_name': 'notes.txt',
                            'data': base64.b64encode(notes).decode()}
                created = create({**base, 'ephemeral': True, 'prompt': CAPTION,
                                  'attachments': [attachment, document]}, timeout=120)
                assert created['type'] == 'agents_result' and created['ok'], created
                value = created['value']
                assert value['prompted'] is True and value['ephemeral'] is True, value
                assert 'prompt_error' not in value, value
                assert value['conversation_key'].startswith('muxscope:conversation:'), value
                pid = int(wait_for(lambda: (path := temp / f'pid-{value["pane"]}').exists() and path.read_text(),
                                   'The fixture agent did not start'))
                listed = rpc.call('list_agents')['agents']
                assert [agent['pid'] for agent in listed] == [pid], listed
                assert listed[0]['ephemeral'] is True, listed[0]
                print('PASS create starts the agent, ephemeral, and replies once its first message went')

                # Codex takes no native images: the photo is a private file the prompt names.
                typed = temp / f'input-{value["pane"]}'
                text = wait_for(lambda: typed.exists() and CAPTION in (got := typed.read_bytes().decode(
                    errors='replace')) and 'private local image file' in got and got,
                    lambda: 'The agent did not get the caption and photo:\n'
                    + (typed.read_bytes().decode(errors='replace') if typed.exists() else '(nothing)')
                    + '\n' + log.read_text(errors='replace')[-3000:], timeout=60)
                path = json.loads(re.search(r'not a native attachment\): ("[^"]+")', text).group(1))
                assert Path(path).read_bytes() == photo, 'the photo file differs'
                assert text.count(CAPTION) == 1, 'the caption was sent twice'
                kept = json.loads(re.search(r'Private local path \(quoted\): ("[^"]+")', text).group(1))
                assert Path(kept).read_bytes() == notes, 'the document file differs'
                assert '"notes.txt"' in text, text
                print('PASS the agent gets the caption, the photo, and the document as private files, byte for byte, once')

                # Its chat, once there, shows the owner's message with both, as a sent one looks.
                # The plugin records the agent's topic before its chat's thread: wait for the thread.
                def chat_thread():
                    for path in Path(env['XDG_STATE_HOME']).rglob('messaging-app-*.json'):
                        for binding in json.loads(path.read_text()).get('topics', []):
                            thread = (binding.get('destination') or {}).get('thread')
                            if binding.get('conversation_key') == value['conversation_key'] and thread:
                                return thread
                    return None
                chat = wait_for(chat_thread, 'The new agent got no chat', timeout=60)
                shown = next((f['message'] for f in seen if f['type'] == 'message'
                              and f['message'].get('topic') == chat and f['message']['from'] == 'owner'), None) \
                    or client.until(lambda f: f['type'] == 'message' and f['message'].get('topic') == chat
                                    and f['message']['from'] == 'owner', 'the first message in its chat',
                                    timeout=30)['message']
                assert shown['text'] == CAPTION and shown['kind'] == 'album', shown
                assert [blob.get('file_name') for blob in shown['blobs']][1] == 'notes.txt', shown
                assert not shown.get('history'), shown
                client.send({'type': 'fetch', 'blob': shown['blobs'][1]['id'], 'request': 'notes'})
                fetched = client.until(lambda f: f['type'] in ('blob', 'error'), 'the document fetch')
                assert base64.b64decode(fetched['data']) == notes, fetched
                print('PASS its chat shows the owner\'s message with the photo and the document, fetched back whole')
                client.close()
                rpc.close()
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True)
    return 0


if __name__ == '__main__':
    sys.exit(main())
