#!/usr/bin/env python3
"""Videos, audio files, and marks through the app endpoint, against real OMP.

After cargo build --profile itest --locked:
    python3 tests/app_media.py
An owned worker supervises the real messaging plugin and the tmux host for an
owned tmux server, where real OMP runs with an isolated configuration and an
owned loopback model whose reply links a photo and a committed fixture video.
The test pairs with the app endpoint; checks the reply's `image` and `video`
messages and their kept copies; streams the video's byte ranges over the
plugin's loopback port on one keep-alive connection; sends marks on the video
and the photo with two pictures, and checks the exact prompt and images the
model receives; restarts the plugin and checks the history copies carry the
same media and marks, and that marks still go, by the kept copies, to a reply
the plugin no longer holds; checks a reply's audio files (a WAV, an MP3, and a
refused ALAC file) as `audio` messages with their names and link text, streams
the MP3's ranges, sends a typed and a spoken mark on it and checks the exact
prompt, and their history copies after the restart; checks a reply's video with
a narration SRT and an on-screen WebVTT as tracks on its blob, streams a track
as text/vtt, sends a change, a removal, a new cue, and a spoken note on cues and
checks the exact prompt, and its history copies; sends spoken mark notes and a spoken message through
a stand-in `[plugins.speech.transcription] command`, failing whole on a failing clip and
serving another chat while a slow clip is heard, and checks the exact prompt
and the transcripts on the owner's message; and that revoking the device ends
its media URL.
"""
import argparse
import base64
import hashlib
import http.client
import http.server
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile
import threading
import time

from app_transport import Client, free_port, png, wait_for
from fixtures import build, omp_extension  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / 'fixtures/media/tiny.mp4'
MEDIA_PROMPT = 'OWNED_MEDIA_PLEASE'
AUDIO_PROMPT = 'OWNED_AUDIO_PLEASE'
TRACKS_PROMPT = 'OWNED_TRACKS_PLEASE'
CONVERT_PROMPT = 'OWNED_CONVERT_PLEASE'
# What the stand-in transcriber hears in a clip, by its length in tenths of a
# second: a failure, or a wait for the gate file.
HEARD = {2: 'slow this down', 4: 'make the intro calmer', 8: 'late but fine'}
FAILS, WAITS = 6, 8
STAND_IN = '''import sys, time, struct, pathlib
wav = sys.stdin.buffer.read()
rate = struct.unpack('<I', wav[24:28])[0]
size = struct.unpack('<I', wav[wav.index(b'data') + 4:][:4])[0]
tenths = round(size / 2 / rate * 10)
here = pathlib.Path(sys.argv[1])
if tenths == %d:
    sys.exit(1)
if tenths == %d:
    (here / 'slow-started').touch()
    while not (here / 'gate').exists():
        time.sleep(.05)
sys.stdout.write(%r[tenths])
''' % (FAILS, WAITS, HEARD)


def wav(tenths):
    """A mono 16 kHz WAV of silence, `tenths` of a second long."""
    data = b'\0\0' * (1600 * tenths)
    return (b'RIFF' + (36 + len(data)).to_bytes(4, 'little') + b'WAVEfmt '
            + (16).to_bytes(4, 'little') + (1).to_bytes(2, 'little') + (1).to_bytes(2, 'little')
            + (16000).to_bytes(4, 'little') + (32000).to_bytes(4, 'little')
            + (2).to_bytes(2, 'little') + (16).to_bytes(2, 'little')
            + b'data' + len(data).to_bytes(4, 'little') + data)


def text_of(message):
    content = message.get('content')
    if isinstance(content, str):
        return content
    return '\n'.join(block.get('text', '') for block in content or []
                     if isinstance(block, dict) and block.get('type') == 'text')


def images_of(message):
    content = message.get('content')
    return [block for block in content or [] if isinstance(block, dict) and block.get('type') == 'image_url']


def clock(ms):
    hours, rest = divmod(ms, 3_600_000)
    minutes, rest = divmod(rest, 60_000)
    seconds, millis = divmod(rest, 1000)
    return f'{hours}:{minutes:02}:{seconds:02}.{millis:03}' if hours else f'{minutes}:{seconds:02}.{millis:03}'


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--omp', default=shutil.which('omp'))
    parser.add_argument('--binary', type=Path, default=build.BIN / 'vendetta')
    args = parser.parse_args()
    assert args.omp, 'Install OMP or pass --omp /path/to/omp'
    binary = args.binary.resolve(strict=True)
    plugin = binary.parent / 'vendetta-app'
    assert plugin.is_file(), 'Build vendetta-app beside vendetta'
    received = []

    with tempfile.TemporaryDirectory(prefix='vendetta-app-media-', dir='/tmp') as temporary:
        root = Path(temporary)
        out = root / 'project/out'
        out.mkdir(parents=True)
        (root / 'project/.git').mkdir()
        video_path, photo_path = out / 'intro.mp4', out / 'plot.png'
        shutil.copyfile(FIXTURE, video_path)
        photo_path.write_bytes(png(8))
        media_reply = f'Here is the intro: ![plot]({photo_path}) and [the video]({video_path})'
        sfx = root / 'project/sfx'
        sfx.mkdir()
        wav_path, mp3_path, alac_path = sfx / 'whoosh-1.wav', sfx / 'whoosh-2.mp3', sfx / 'whoosh-3.m4a'
        for source, target in (('tiny.wav', wav_path), ('tiny.mp3', mp3_path), ('tiny-alac.m4a', alac_path)):
            shutil.copyfile(ROOT / 'fixtures/media' / source, target)
        audio_reply = (f'Three whooshes: [soft]({wav_path}), [whoosh-2.mp3]({mp3_path}), '
                       f'[long]({alac_path})')
        cut_path, srt_path, vtt_path = out / 'cut.mp4', out / 'cut.narration.srt', out / 'cut.onscreen.vtt'
        # Its own bytes (an empty `free` box after the fixture), so its own copy and name.
        cut_bytes = FIXTURE.read_bytes() + b'\0\0\0\x08free'
        cut_path.write_bytes(cut_bytes)
        shutil.copyfile(ROOT / 'fixtures/media/tiny.narration.srt', srt_path)
        shutil.copyfile(ROOT / 'fixtures/media/tiny.onscreen.vtt', vtt_path)
        tracks_reply = f'New cut: [cut]({cut_path}) with [narration]({srt_path}) and [On screen]({vtt_path})'
        # A WebM (VP9 and Opus), which phones and browsers do not all play: converted.
        webm_path = out / 'clip.webm'
        if shutil.which('ffmpeg'):
            subprocess.run(['ffmpeg', '-nostdin', '-loglevel', 'error', '-y', '-f', 'lavfi', '-i',
                            'testsrc=size=161x91:rate=10', '-f', 'lavfi', '-i', 'sine=frequency=440',
                            '-t', '1', '-c:v', 'libvpx-vp9', '-c:a', 'libopus', str(webm_path)], check=True)
        convert_reply = f'The clip: [clip]({webm_path})'

        class Model(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def do_POST(self):
                request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
                prompt = next((m for m in reversed(request['messages']) if m['role'] == 'user'), {})
                text = text_of(prompt)
                if 'Vendetta marks: ' in text:
                    received.append(prompt)
                    reply = 'Marks noted.'
                elif MEDIA_PROMPT in text:
                    reply = media_reply
                elif AUDIO_PROMPT in text:
                    reply = audio_reply
                elif TRACKS_PROMPT in text:
                    reply = tracks_reply
                elif CONVERT_PROMPT in text:
                    reply = convert_reply
                else:
                    reply = 'Owned short reply.'
                self.send_response(200)
                self.send_header('Content-Type', 'text/event-stream')
                self.end_headers()
                for delta, finish in (({'role': 'assistant', 'content': reply}, None), ({}, 'stop')):
                    chunk = {'id': 'owned', 'object': 'chat.completion.chunk', 'created': 1, 'model': 'fixture',
                             'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]}
                    self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
                    self.wfile.flush()
                self.wfile.write(b'data: [DONE]\n\n')
                self.wfile.flush()

        env = dict(os.environ)
        for key in ('TMUX', 'TMUX_PANE', 'OMP_PROFILE', 'PI_PROFILE', 'VENDETTA_CONFIG'):
            env.pop(key, None)
        for variable in ('XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                         'XDG_DATA_HOME', 'XDG_RUNTIME_DIR'):
            directory = root / variable.lower()
            directory.mkdir(mode=0o700)
            env[variable] = str(directory)
        for name in ('agent', 'sessions'):
            (root / name).mkdir()
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        (root / 'agent/config.yml').write_text(
            'startup:\n  setupWizard: false\n  quiet: true\nmemory:\n  backend: off\n')
        (root / 'agent/models.yml').write_text(json.dumps({'providers': {'openai': {
            'baseUrl': f'http://127.0.0.1:{server.server_port}/v1', 'apiKey': 'owned-synthetic-key',
            'api': 'openai-completions', 'models': [{
                'id': 'fixture', 'name': 'Owned local fixture', 'reasoning': False, 'input': ['text', 'image'],
                'cost': {'input': 0, 'output': 0, 'cacheRead': 0, 'cacheWrite': 0},
                'contextWindow': 128000, 'maxTokens': 65536,
            }],
        }}}))
        # Isolate provider configuration and state without repurposing HOME/CODEX_HOME.
        env.update(PI_CODING_AGENT_DIR=str(root / 'agent'), TERM='xterm-256color')
        port = free_port()
        tmux_socket = root / 'tmux.sock'
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta').mkdir()
        stand_in = root / 'transcribe.py'
        stand_in.write_text(STAND_IN)
        (Path(env['XDG_CONFIG_HOME']) / 'vendetta/config.toml').write_text(
            f'[plugins.speech.transcription]\nprovider = "command"\n'
            f'command = ["python3", "{stand_in}", "{root}"]\ntimeout_seconds = 30\n'
            f'[plugins.host-tmux]\nsocket = "{tmux_socket}"\n'
            f'[plugins.app]\nlisten = "127.0.0.1:{port}"\n'
            f'public_url = "wss://example.invalid:{port}/v1"\n')
        tmux = ['tmux', '-S', str(tmux_socket)]
        notify = [str(binary), '--socket', str(tmux_socket), 'notify']
        log = (root / 'worker.log').open('w')
        worker = subprocess.Popen(notify + ['run'], env=env, stdin=subprocess.DEVNULL,
                                  stdout=log, stderr=subprocess.STDOUT)

        def cli(*arguments):
            done = subprocess.run([str(binary), 'agent', *arguments], env=env, capture_output=True,
                                  text=True, timeout=60)
            assert done.returncode == 0, (arguments, done.stdout, done.stderr)
            return json.loads(done.stdout)

        def connect():
            client = Client(port)
            client.send({'type': 'hello', 'token': token})
            snapshot = client.until(lambda f: f['type'] == 'snapshot', 'snapshot')
            return client, snapshot

        def running():
            return 'app=running' in subprocess.run(
                notify + ['status'], env=env, capture_output=True, text=True, timeout=20).stdout

        try:
            wait_for(running, 'messaging plugin running', timeout=30)
            subprocess.run(tmux + ['new-session', '-d', '-s', 'owned-omp', '-x', '140', '-y', '40',
                                   args.omp, '--cwd', str(root / 'project'),
                                   '--session-dir', str(root / 'sessions'), '--no-extensions',
                                   '--no-skills', '--no-rules', '--no-lsp', '--no-title', '--tools', 'read',
                                   '--thinking', 'off', '--system-prompt', 'Owned loopback fixture.',
                                   '-e', omp_extension.path(),
                                   '--provider', 'openai', '--model', 'fixture'],
                           env=env, check=True)
            pairing = subprocess.run([str(plugin), 'pair'], env=env, capture_output=True,
                                     text=True, timeout=20, check=True).stdout
            code = re.search(r'Pairing code: ([A-Z0-9-]+)', pairing).group(1)
            client = Client(port)
            client.send({'type': 'pair', 'code': code, 'device_name': 'Owned test device'})
            token = client.until(lambda f: f['type'] == 'paired', 'paired')['token']
            client.close()
            client, _ = connect()

            agent = wait_for(lambda: next((a for a in cli('list')['agents']
                                           if a['state'] in ('idle', 'input')), None),
                             'OMP did not become ready', timeout=60)
            key = agent['process_key']
            # A chat comes once OMP names its conversation, after its first turn.
            assert cli('send', key, 'Owned first prompt.')['submitted'] is True
            agent = wait_for(lambda: next((a for a in cli('list')['agents']
                                           if a['process_key'] == key and a['session_id']
                                           and a['state'] in ('idle', 'input')), None),
                             'OMP did not finish its first turn', timeout=60)
            conversation = agent['conversation_key']
            seen = []
            counter = iter(range(1000))

            def request(kind, done, **fields):
                name = f'r{next(counter)}'
                client.send({'type': kind, 'request': name, **fields})
                return client.until(lambda f: seen.append(f) or (
                    f['type'] in (done, 'error') and name in (f.get('request'), f.get('id'))), f'{kind} reply')

            def chat_of():
                reply = request('agents', 'agents_result', action='history')
                return next((e.get('topic') for e in reply['value']['entries']
                             if e['conversation_key'] == conversation), None)

            chat = wait_for(chat_of, 'the agent got no app chat', timeout=30)

            def message(predicate, description, timeout=60):
                found = next((f['message'] for f in seen if f['type'] == 'message' and predicate(f['message'])), None)
                return found or client.until(lambda f: seen.append(f) or (
                    f['type'] == 'message' and predicate(f['message'])), description, timeout)['message']

            # The reply's photo and video come as messages of their own after its text.
            client.send({'type': 'send', 'client_id': 'owned-media', 'topic': chat, 'text': MEDIA_PROMPT})
            reply = message(lambda m: m.get('topic') == chat and m['format'] == 'markdown'
                            and m['text'] == media_reply, 'the reply did not arrive')
            image = message(lambda m: m.get('topic') == chat and m['kind'] == 'image', 'no image message')
            video = message(lambda m: m.get('topic') == chat and m['kind'] == 'video', 'no video message')
            photo_blob, video_blob = image['blobs'][0], video['blobs'][0]
            fixture = FIXTURE.read_bytes()
            assert re.fullmatch(r'm-[0-9a-f]{32}', video_blob['id']), video_blob
            assert video_blob['id'] == 'm-' + hashlib.sha256(fixture).hexdigest()[:32], video_blob
            assert (video_blob['mime'], video_blob['size'], video_blob['width'], video_blob['height']) == \
                ('video/mp4', len(fixture), 160, 90), video_blob
            duration = video_blob['duration_ms']
            assert 900 <= duration <= 1100, video_blob
            assert video_blob['file_name'] == 'intro.mp4'
            assert video_blob['frame_rate'] == 10.0, video_blob
            assert 'frame_rate' not in photo_blob, photo_blob
            assert photo_blob['id'] == 'm-' + hashlib.sha256(photo_path.read_bytes()).hexdigest()[:32]
            anchor = reply['anchor']
            assert len(video['same']) == 1 and video['same'][0].startswith('r'), video
            print('PASS a final reply sends its photo and video as messages with kept copies')

            # A video that cannot play as it is: the reply says it follows; it comes converted.
            if webm_path.exists():
                client.send({'type': 'send', 'client_id': 'owned-convert', 'topic': chat, 'text': CONVERT_PROMPT})
                message(lambda m: m.get('topic') == chat and 'clip.webm is being converted to play here; it follows.'
                        in m['text'], 'the reply did not say its video follows')
                converted = message(lambda m: m.get('topic') == chat and m['kind'] == 'video'
                                    and m['blobs'][0].get('file_name') == 'clip.mp4', 'no converted video', timeout=120)
                blob = converted['blobs'][0]
                # The odd-sized source keeps its shape: a display width of 159 to 161.
                assert blob['mime'] == 'video/mp4' and blob['height'] == 90 and 159 <= blob['width'] <= 161, blob
                print('PASS a WebM reply video is converted to H.264 and AAC and follows its reply')
            else:
                print('SKIP converting a video: ffmpeg is not installed')

            # Images still come whole; videos stream.
            def fetch(blob):
                name = f'r{next(counter)}'
                client.send({'type': 'fetch', 'request': name, 'blob': blob})
                return client.until(lambda f: seen.append(f) or (f['type'] == 'blob' and f['blob'] == blob)
                                    or (f['type'] == 'error' and f.get('id') == name), 'fetch reply')

            fetched = fetch(photo_blob['id'])
            assert base64.b64decode(fetched['data']) == photo_path.read_bytes(), fetched
            refused = fetch(video_blob['id'])
            assert refused['type'] == 'error' and 'media' in refused['message'], refused
            granted = request('media', 'media_result', blob=video_blob['id'])
            assert granted['ok'] and granted['url'].startswith('/media/') and granted['url'].endswith('/intro.mp4'), granted
            assert granted['expires_ms'] > time.time() * 1000 + 3500 * 1000, granted
            unknown = request('media', 'media_result', blob='m-' + '0' * 32)
            assert not unknown['ok'] and 'gone' not in unknown, unknown
            url = granted['url']
            stream = http.client.HTTPConnection('127.0.0.1', port, timeout=10)

            def get(method='GET', **headers):
                stream.request(method, url, headers=headers)
                response = stream.getresponse()
                return response.status, dict(response.getheaders()), response.read()

            status, headers, body = get(Range='bytes=0-1')
            assert (status, body, headers['Content-Range']) == (206, fixture[:2], f'bytes 0-1/{len(fixture)}'), headers
            assert headers['Content-Type'] == 'video/mp4' and headers['Accept-Ranges'] == 'bytes', headers
            status, headers, body = get(Range='bytes=2-')
            assert (status, body) == (206, fixture[2:]), (status, len(body))
            status, headers, body = get(Range='bytes=-100')
            assert (status, body) == (206, fixture[-100:]), status
            status, headers, body = get()
            assert (status, body) == (200, fixture), status
            status, headers, body = get('HEAD')
            assert (status, body, headers['Content-Length']) == (200, b'', str(len(fixture))), headers
            status, headers, _ = get(Range=f'bytes={len(fixture)}-')
            assert (status, headers['Content-Range']) == (416, f'bytes */{len(fixture)}'), headers
            assert 'Content-Disposition' not in headers, headers
            # Asked to save, the same URL answers as an attachment named as the blob.
            url = granted['url'] + '?download=1'
            status, headers, body = get()
            assert (status, body) == (200, fixture), status
            assert headers['Content-Disposition'] == \
                'attachment; filename="intro.mp4"; filename*=UTF-8\'\'intro.mp4', headers
            url = granted['url']
            stream.close()
            print('PASS the video streams byte ranges on one keep-alive connection, HEAD and 416 included')
            print('PASS the video blob carries its frame rate, and ?download saves it under its name')

            # The agent rewrites its file: the message still plays what it showed.
            video_path.write_bytes(b'rewritten by the agent')
            stream = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
            assert get(Range='bytes=0-1')[2] == fixture[:2]
            stream.close()

            # A reply's audio files: each its own message, named, with its link's
            # text when that says more; an ALAC file stays a link with a line.
            client.send({'type': 'send', 'client_id': 'owned-audio', 'topic': chat, 'text': AUDIO_PROMPT})
            message(lambda m: m.get('topic') == chat and m['format'] == 'markdown'
                    and m['text'] == audio_reply, 'the audio reply did not arrive')
            refusal = message(lambda m: m.get('topic') == chat and 'whoosh-3.m4a was not attached' in m['text'],
                              'no line for the ALAC file')
            assert refusal['text'] == 'Audio whoosh-3.m4a was not attached: not AAC M4A, MP3, PCM WAV, or FLAC.', \
                refusal['text']
            soft = message(lambda m: m.get('topic') == chat and m['kind'] == 'audio'
                           and m['blobs'][0]['file_name'] == 'whoosh-1.wav', 'no WAV message')
            hard = message(lambda m: m.get('topic') == chat and m['kind'] == 'audio'
                           and m['blobs'][0]['file_name'] == 'whoosh-2.mp3', 'no MP3 message')
            assert soft['text'] == 'soft' and hard['text'] == '', (soft, hard)
            assert int(soft['id']) < int(hard['id'])
            wav_blob, mp3_blob = soft['blobs'][0], hard['blobs'][0]
            mp3 = mp3_path.read_bytes()
            assert wav_blob == {'id': 'm-' + hashlib.sha256(wav_path.read_bytes()).hexdigest()[:32],
                                'mime': 'audio/wav', 'size': wav_path.stat().st_size, 'duration_ms': 250,
                                'file_name': 'whoosh-1.wav'}, wav_blob
            assert (mp3_blob['mime'], mp3_blob['size'], mp3_blob['duration_ms']) == ('audio/mpeg', len(mp3), 432)
            assert 'width' not in mp3_blob and len(hard['same']) == 1 and hard['same'][0].startswith('r'), hard
            refused = fetch(mp3_blob['id'])
            assert refused['type'] == 'error' and 'media' in refused['message'], refused
            granted = request('media', 'media_result', blob=mp3_blob['id'])
            assert granted['ok'] and granted['url'].endswith('/whoosh-2.mp3'), granted
            url = granted['url']
            stream = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
            status, headers, body = get(Range='bytes=0-3')
            assert (status, body, headers['Content-Type']) == (206, mp3[:4], 'audio/mpeg'), headers
            status, headers, body = get(Range='bytes=4-')
            assert (status, body) == (206, mp3[4:]), status
            status, headers, body = get()
            assert (status, body) == (200, mp3), status
            stream.close()
            print('PASS a reply\'s audio files come as named audio messages and stream their ranges')

            # Marks on the video and the photo, with a picture of the frame and of the photo.
            pictures = [png(4), png(6)]
            marks = [
                {'number': 1, 'blob': video_blob['id'], 'note': 'Logo pops in too early', 'at_ms': 500,
                 'rect': {'x': 0.25, 'y': 0.5, 'w': 0.5, 'h': 0.25}},
                {'number': 2, 'blob': video_blob['id'], 'note': 'Make this part "slower"',
                 'start_ms': 100, 'end_ms': 900},
                {'number': 3, 'blob': photo_blob['id'], 'note': 'Label overlaps\nthe axis',
                 'rect': {'x': 0.125, 'y': 0.25, 'w': 0.5, 'h': 0.5}},
            ]

            def send_marks(client_id, reply_to, marks):
                client.send({'type': 'send', 'client_id': client_id, 'topic': chat, 'text': 'Fix these.',
                             'reply_to': reply_to, 'marks': marks, 'attachments': [
                                 {'kind': 'photo', 'mime': 'image/png', 'data': base64.b64encode(p).decode(),
                                  'marks': [number]} for p, number in zip(pictures, (1, 3))]})
                return client.until(lambda f: seen.append(f) or (f['type'] in ('sent', 'send_failed')
                                                                 and f['client_id'] == client_id), 'send reply')

            # Refused whole: a mark past the video's end sends nothing.
            late = [dict(marks[0]), dict(marks[1], end_ms=duration + 1), marks[2]]
            failed = send_marks('owned-late', video['id'], late)
            assert failed['type'] == 'send_failed' and 'segment' in failed['message'], failed
            sent = send_marks('owned-marks', video['id'], marks)
            assert sent['type'] == 'sent', sent
            wait_for(lambda: received, 'the model did not receive the marked prompt', timeout=60)
            prompt = received[0]
            media_dir = next(Path(env['XDG_STATE_HOME']).rglob('media/index.json')).parent
            pinned_video = media_dir / (hashlib.sha256(fixture).hexdigest() + '.mp4')
            pinned_photo = media_dir / (hashlib.sha256(photo_path.read_bytes()).hexdigest() + '.png')
            assert pinned_video.read_bytes() == fixture and pinned_photo.is_file()
            expected = (
                'Fix these.\n\n'
                'Vendetta marks: the owner marked 2 things you sent. Act on each numbered note. '
                'Images 1-2 below show where each mark is, with its number, not its note.\n\n'
                'Video 1 intro.mp4\n'
                f'- Sent from: {video_path}\n'
                f'- Pinned copy: {pinned_video} (what the owner saw)\n'
                f'- 160x90, {clock(duration)} ({duration} ms)\n'
                '- Mark 1 at 0:00.500 (500 ms); rectangle x 0.2500-0.7500, y 0.5000-0.7500 '
                '(pixels 40,45 to 120,68); image 1. Note: "Logo pops in too early"\n'
                '- Mark 2 from 0:00.100 to 0:00.900 (100-900 ms). Note: "Make this part \\"slower\\""\n\n'
                'Photo 2 plot.png\n'
                f'- Sent from: {photo_path}\n'
                f'- Pinned copy: {pinned_photo} (what the owner saw)\n'
                '- 8x8\n'
                '- Mark 3 rectangle x 0.1250-0.6250, y 0.2500-0.7500 (pixels 1,2 to 5,6); image 2. '
                'Note: "Label overlaps\\nthe axis"'
            )
            assert text_of(prompt) == expected, f'{text_of(prompt)!r}\n!=\n{expected!r}'
            images = images_of(prompt)
            assert len(images) == 2 and all(i['image_url']['url'].startswith('data:image/') for i in images), images
            print('PASS the marked prompt reaches the agent with both pictures as native images:')
            print(text_of(prompt))

            owner = message(lambda m: m['id'] == sent['id'], 'the marked message')
            assert owner['kind'] == 'text' and 'blobs' not in owner, owner
            assert [m['blob'] for m in owner['marks']] == [video_blob['id']] * 2 + [photo_blob['id']]
            assert [b['id'] for b in owner['marked']] == [video_blob['id'], photo_blob['id']], owner
            print("PASS the owner's message keeps its marks and the media they mark")

            # Marks on an audio file: a typed time and a spoken segment.
            received.clear()
            audio_marks = [
                {'number': 1, 'blob': mp3_blob['id'], 'note': 'Cut the attack here', 'at_ms': 100},
                {'number': 2, 'blob': mp3_blob['id'], 'note': '', 'start_ms': 200, 'end_ms': 400},
            ]
            boxed = [dict(audio_marks[0], rect={'x': 0.1, 'y': 0.1, 'w': 0.2, 'h': 0.2}), audio_marks[1]]

            def send_audio_marks(client_id, marks):
                client.send({'type': 'send', 'client_id': client_id, 'topic': chat, 'text': 'Use the second, but',
                             'reply_to': hard['id'], 'marks': marks, 'attachments': [
                                 {'kind': 'voice', 'mime': 'audio/wav', 'data': base64.b64encode(wav(2)).decode(),
                                  'duration': 1, 'marks': [2]}]})
                return client.until(lambda f: seen.append(f) or (f['type'] in ('sent', 'send_failed')
                                                                 and f['client_id'] == client_id), 'send reply')

            failed = send_audio_marks('owned-audio-boxed', boxed)
            assert failed['type'] == 'send_failed' and 'time or a segment' in failed['message'], failed
            audio_sent = send_audio_marks('owned-audio-marks', audio_marks)
            assert audio_sent['type'] == 'sent', audio_sent
            wait_for(lambda: received, 'the audio marks did not reach the agent', timeout=60)
            pinned_mp3 = media_dir / (hashlib.sha256(mp3).hexdigest() + '.mp3')
            assert pinned_mp3.read_bytes() == mp3
            expected = (
                'Use the second, but\n\n'
                'Vendetta marks: the owner marked 1 thing you sent. Act on each numbered note. '
                'Spoken notes and messages are transcriptions; read past misheard words.\n\n'
                'Audio 1 whoosh-2.mp3\n'
                f'- Sent from: {mp3_path}\n'
                f'- Pinned copy: {pinned_mp3} (what the owner heard)\n'
                '- 0:00.432 (432 ms)\n'
                '- Mark 1 at 0:00.100 (100 ms). Note: "Cut the attack here"\n'
                '- Mark 2 from 0:00.200 to 0:00.400 (200-400 ms). Spoken note: "slow this down"'
            )
            assert text_of(received[0]) == expected, f'{text_of(received[0])!r}\n!=\n{expected!r}'
            assert not images_of(received[0])
            audio_owner = message(lambda m: m['id'] == audio_sent['id'], 'the audio-marked message')
            assert [b['id'] for b in audio_owner['marked']] == [mp3_blob['id']], audio_owner
            received.clear()
            print('PASS typed and spoken audio marks reach the agent, naming the file:')
            print(expected)

            # A video's narration and on-screen text, as tracks on its blob.
            client.send({'type': 'send', 'client_id': 'owned-tracks', 'topic': chat, 'text': TRACKS_PROMPT})
            cut = message(lambda m: m.get('topic') == chat and m['kind'] == 'video'
                          and m['blobs'][0]['file_name'] == 'cut.mp4', 'no video with tracks')
            tracks = cut['blobs'][0]['subtitles']
            assert [(t['file_name'], t['role'], t['label'], t['cues']) for t in tracks] == [
                ('cut.narration.srt', 'narration', 'Narration', 3),
                ('cut.onscreen.vtt', 'onscreen', 'On screen', 3)], tracks
            narration, onscreen = tracks
            pinned_tracks = {}
            for track in tracks:
                granted = request('media', 'media_result', blob=track['id'])
                served = track['file_name'].rsplit('.', 1)[0] + '.vtt'
                assert granted['ok'] and granted['url'].endswith('/' + served), granted
                url = granted['url']
                stream = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
                status, headers, body = get()
                stream.close()
                assert status == 200 and headers['Content-Type'] == 'text/vtt; charset=utf-8', headers
                assert body.startswith(b'WEBVTT\n\n1\n'), body
                assert track['id'] == 'm-' + hashlib.sha256(body).hexdigest()[:32], track
                pinned_tracks[track['id']] = media_dir / (hashlib.sha256(body).hexdigest() + '.vtt')
            assert b'Tom &amp; Jerry &lt;3' in pinned_tracks[narration['id']].read_bytes()
            print('PASS a reply\'s tracks go on its video\'s blob and stream as text/vtt')

            # Suggestions on the cues: a change, a removal, a new cue, and a spoken note.
            received.clear()
            cue_marks = [
                {'number': 1, 'blob': cut['blobs'][0]['id'], 'note': '', 'track': narration['id'], 'cue': 3,
                 'cue_edit': 'change', 'start_ms': 650, 'end_ms': 1000, 'suggest': 'Tom and Jerry'},
                {'number': 2, 'blob': cut['blobs'][0]['id'], 'note': 'too busy', 'track': onscreen['id'], 'cue': 2,
                 'cue_edit': 'remove', 'start_ms': 200, 'end_ms': 700},
                {'number': 3, 'blob': cut['blobs'][0]['id'], 'note': '', 'track': narration['id'], 'cue': 1,
                 'cue_edit': 'add', 'at_ms': 400, 'suggest': 'A new line.'},
                {'number': 4, 'blob': cut['blobs'][0]['id'], 'note': '', 'track': narration['id'], 'cue': 2,
                 'start_ms': 300, 'end_ms': 650},
            ]

            def send_cue_marks(client_id, marks):
                client.send({'type': 'send', 'client_id': client_id, 'topic': chat, 'text': 'Tighten the script',
                             'reply_to': cut['id'], 'marks': marks, 'attachments': [
                                 {'kind': 'voice', 'mime': 'audio/wav', 'data': base64.b64encode(wav(2)).decode(),
                                  'duration': 1, 'marks': [4]}]})
                return client.until(lambda f: seen.append(f) or (f['type'] in ('sent', 'send_failed')
                                                                 and f['client_id'] == client_id), 'send reply')

            same = [dict(cue_marks[0], suggest='Tom & Jerry <3')] + cue_marks[1:]
            failed = send_cue_marks('owned-cue-same', same)
            assert failed['type'] == 'send_failed' and 'already says' in failed['message'], failed
            moved = [dict(cue_marks[0], start_ms=600)] + cue_marks[1:]
            failed = send_cue_marks('owned-cue-moved', moved)
            assert failed['type'] == 'send_failed' and "cue's own times" in failed['message'], failed
            cue_sent = send_cue_marks('owned-cue-marks', cue_marks)
            assert cue_sent['type'] == 'sent', cue_sent
            wait_for(lambda: received, 'the cue marks did not reach the agent', timeout=60)

            def quoted(text):
                return json.dumps(text, ensure_ascii=False)

            expected = (
                'Tighten the script\n\n'
                'Vendetta marks: the owner marked 1 thing you sent. Act on each numbered note. '
                "Narration cues are the voice-over's words: re-voice the lines that change and re-time the cut. "
                'On-screen text cues are text drawn on the frames: change the text shown. '
                "Suggested: lines are the owner's exact wording. "
                'Spoken notes and messages are transcriptions; read past misheard words.\n\n'
                'Video 1 cut.mp4\n'
                f'- Sent from: {cut_path}\n'
                f'- Pinned copy: {media_dir / (hashlib.sha256(cut_bytes).hexdigest() + ".mp4")} (what the owner saw)\n'
                f'- 160x90, {clock(duration)} ({duration} ms)\n'
                '- Track "Narration" (narration) cut.narration.srt\n'
                f'  Sent from: {srt_path}\n'
                f'  Pinned copy: {pinned_tracks[narration["id"]]} (normalized WebVTT, what the owner saw)\n'
                '- Track "On screen" (on-screen text) cut.onscreen.vtt\n'
                f'  Sent from: {vtt_path}\n'
                f'  Pinned copy: {pinned_tracks[onscreen["id"]]} (normalized WebVTT, what the owner saw)\n'
                '- Mark 1: change narration cue 3 of "Narration" (cut.narration.srt), '
                'from 0:00.650 to 0:01.000 (650-1000 ms).\n'
                f'  Current:   {quoted("Tom & Jerry <3")}\n'
                '  Suggested: "Tom and Jerry"\n'
                '- Mark 2: remove on-screen text cue 2 of "On screen" (cut.onscreen.vtt), '
                'from 0:00.200 to 0:00.700 (200-700 ms). Note: "too busy"\n'
                '  Current:   "Only today"\n'
                '- Mark 3: add a narration cue to "Narration" (cut.narration.srt) after cue 1, at 0:00.400 (400 ms).\n'
                '  Suggested: "A new line."\n'
                '- Mark 4: note on narration cue 2 of "Narration" (cut.narration.srt), '
                'from 0:00.300 to 0:00.650 (300-650 ms). Spoken note: "slow this down"\n'
                f'  Current:   {quoted("Scroll the comments" + chr(10) + "on any post.")}'
            )
            assert text_of(received[0]) == expected, f'{text_of(received[0])!r}\n!=\n{expected!r}'
            assert not images_of(received[0])
            cue_owner = message(lambda m: m['id'] == cue_sent['id'], 'the cue-marked message')
            assert [t['id'] for t in cue_owner['marked'][0]['subtitles']] == [narration['id'], onscreen['id']]
            received.clear()
            print('PASS suggestions on narration and on-screen cues reach the agent:')
            print(expected)

            # A restarted plugin holds none of these messages; its history copies
            # carry the same media and marks, and marks still go by the kept copies.
            client.close()
            stream.close()

            def plugin_pid():
                children = subprocess.run(['pgrep', '-P', str(worker.pid), '-x', 'vendetta-app'],
                                          capture_output=True, text=True).stdout.split()
                return int(children[0]) if children else None

            killed = plugin_pid()
            assert killed
            os.kill(killed, signal.SIGKILL)
            wait_for(lambda: plugin_pid() not in (None, killed), 'the plugin was not restarted', timeout=60)
            wait_for(running, 'messaging plugin restarted', timeout=60)

            def history():
                nonlocal client
                try:
                    client, snapshot = connect()
                except (OSError, EOFError, AssertionError):
                    return None
                held = [m for m in snapshot['messages'] + client.older(snapshot, chat)
                        if m.get('topic') == chat and m.get('history')]
                try:
                    frame = client.until(lambda f: f['type'] == 'messages', 'history', timeout=15)
                    held += frame.get('messages', [])
                except AssertionError:
                    pass
                copy = next((m for m in held if m['text'] == media_reply), None)
                marked = next((m for m in held if m.get('marks') and m['text'] == 'Fix these.'), None)
                audio_copy = next((m for m in held if m['text'] == audio_reply), None)
                audio_marked = next((m for m in held if m.get('marks') and m['text'] == 'Use the second, but'),
                                    None)
                tracks_copy = next((m for m in held if m['text'] == tracks_reply), None)
                cue_marked = next((m for m in held if m.get('marks') and m['text'] == 'Tighten the script'), None)
                found = (copy, marked, audio_copy, audio_marked, tracks_copy, cue_marked)
                return all(found) and found

            copy, marked, audio_copy, audio_marked, tracks_copy, cue_marked = wait_for(
                history, 'the restarted plugin showed no history', timeout=90)
            assert tracks_copy['blobs'] == cut['blobs'], (tracks_copy['blobs'], cut['blobs'])
            assert cue_marked['marks'] == cue_owner['marks'], (cue_marked['marks'], cue_owner['marks'])
            assert cue_marked['marked'] == cue_owner['marked'], cue_marked['marked']
            assert [s['transcript'] for s in cue_marked['spoken']] == ['slow this down'], cue_marked
            print('PASS the tracks and the cue suggestions come back as history copies')
            assert audio_copy['blobs'] == [wav_blob, mp3_blob], audio_copy['blobs']
            assert set(hard['same']) <= set(audio_copy['same']), audio_copy
            assert audio_marked['marks'] == audio_owner['marks'], audio_marked
            assert audio_marked['marked'] == audio_owner['marked'], audio_marked
            assert [s['transcript'] for s in audio_marked['spoken']] == ['slow this down'], audio_marked
            print('PASS the audio reply and its marks come back as history copies')
            assert [b['id'] for b in copy['blobs']] == [photo_blob['id'], video_blob['id']], copy
            assert copy['anchor'] == anchor and set(video['same']) <= set(copy['same']), copy
            assert marked['text'] == 'Fix these.', marked
            assert marked['marked'] == owner['marked'], (marked['marked'], owner['marked'])
            assert [m['note'] for m in marked['marks']] == [m['note'] for m in marks], marked
            assert marked['marks'][1] == owner['marks'][1], marked
            assert set(marked['same']) & set(owner['same']), (marked['same'], owner['same'])
            print('PASS history copies carry the reply\'s media and the marks, keyed as the live messages')

            seen.clear()
            received.clear()
            sent = send_marks('owned-again', copy['id'], marks)
            assert sent['type'] == 'sent', sent
            wait_for(lambda: received, 'marks on the history copy did not reach the agent', timeout=60)
            received.clear()
            gone = send_marks('owned-gone', video['id'], marks)
            assert gone['type'] == 'sent', gone
            wait_for(lambda: received, 'marks on a message no longer held did not reach the agent', timeout=60)
            print('PASS marks go from a history copy, and from a message the plugin no longer holds')

            # Spoken notes and a spoken message. The server says it can hear them.
            probe, snapshot = connect()
            probe.close()
            assert snapshot['features'].get('transcription') is True, snapshot['features']
            spoken_marks = [
                {'number': 1, 'blob': video_blob['id'], 'note': '', 'at_ms': 500},
                {'number': 2, 'blob': video_blob['id'], 'note': 'Typed too', 'start_ms': 100, 'end_ms': 900},
            ]

            def clip(tenths, marks):
                return {'kind': 'voice', 'mime': 'audio/wav', 'data': base64.b64encode(wav(tenths)).decode(),
                        'duration': 1, 'marks': marks}

            def send_spoken(client_id, clips):
                client.send({'type': 'send', 'client_id': client_id, 'topic': chat, 'reply_to': video['id'],
                             'marks': spoken_marks, 'attachments': clips})
                return client.until(lambda f: seen.append(f) or (f['type'] in ('sent', 'send_failed')
                                                                 and f['client_id'] == client_id), 'send reply')

            def frame(predicate, description, timeout=60):
                found = next((f for f in seen if predicate(f)), None)
                return found or client.until(lambda f: seen.append(f) or predicate(f), description, timeout)

            # One clip fails: the send fails whole and nothing reaches the agent.
            received.clear()
            failed = send_spoken('owned-spoken-fails', [clip(2, [1]), clip(FAILS, [2])])
            assert failed['type'] == 'sent', failed
            outcome = frame(lambda f: f['type'] == 'outcome' and f['id'] == failed['id'], 'outcome')
            assert outcome['outcome'] == 'rejected', outcome
            # Why rides on the message itself, in a second outcome (docs/app-protocol.md): no notice.
            why = frame(lambda f: f['type'] == 'outcome' and f['id'] == failed['id'] and f.get('reason'),
                        'the refusal reason')
            assert why['reason'].startswith('Transcribing the spoken note of mark 2 failed'), why
            assert not any(f['type'] == 'message' and f['message'].get('topic') == chat
                           and f['message']['from'] != 'owner'
                           and f['message']['text'].startswith('Transcribing') for f in seen), 'a notice in the chat'
            assert not received, received
            print('PASS a failing clip fails the spoken send whole; nothing reaches the agent')

            # A slow clip holds only its own send: another chat is answered meanwhile.
            spoken = send_spoken('owned-spoken', [clip(2, [1]), clip(4, []), clip(WAITS, [2])])
            assert spoken['type'] == 'sent', spoken
            wait_for(lambda: (root / 'slow-started').exists(), 'the slow clip did not start', timeout=30)
            client.send({'type': 'send', 'client_id': 'owned-root', 'text': 'Anyone there?'})
            root_reply = frame(lambda f: f['type'] == 'message' and f['message'].get('topic') is None
                               and f['message']['from'] == 'agent', 'the root chat was not answered', timeout=15)
            assert not received and (root / 'slow-started').exists(), received
            print(f"PASS another chat is answered while a clip is heard: {root_reply['message']['text'][:60]!r}")
            (root / 'gate').touch()
            wait_for(lambda: received, 'the spoken prompt did not reach the agent', timeout=60)
            expected = (
                'make the intro calmer\n\n'
                'Vendetta marks: the owner marked 1 thing you sent. Act on each numbered note. '
                "The owner's message above was spoken. "
                'Spoken notes and messages are transcriptions; read past misheard words.\n\n'
                'Video 1 intro.mp4\n'
                f'- Sent from: {video_path}\n'
                f'- Pinned copy: {pinned_video} (what the owner saw)\n'
                f'- 160x90, {clock(duration)} ({duration} ms)\n'
                '- Mark 1 at 0:00.500 (500 ms). Spoken note: "slow this down"\n'
                '- Mark 2 from 0:00.100 to 0:00.900 (100-900 ms). Note: "Typed too". '
                'Spoken note: "late but fine"'
            )
            assert text_of(received[0]) == expected, f'{text_of(received[0])!r}\n!=\n{expected!r}'
            print('PASS the spoken prompt reaches the agent:')
            print(text_of(received[0]))
            heard = frame(lambda f: f['type'] == 'edit' and f['message']['id'] == spoken['id']
                          and all(s.get('transcript') for s in f['message'].get('spoken', [])),
                          'the transcripts on the owner message')['message']
            assert heard['text'] == '', heard
            assert [(s.get('mark'), s['transcript'], s['blob']['mime']) for s in heard['spoken']] == [
                (1, 'slow this down', 'audio/wav'), (None, 'make the intro calmer', 'audio/wav'),
                (2, 'late but fine', 'audio/wav')], heard['spoken']
            assert base64.b64decode(fetch(heard['spoken'][0]['blob']['id'])['data']) == wav(2)
            print("PASS the owner's message plays its clips and shows each transcript")

            # Revoking the device ends its media URLs at once.
            granted = request('media', 'media_result', blob=video_blob['id'])
            stream = http.client.HTTPConnection('127.0.0.1', port, timeout=10)
            url = granted['url']
            assert get(Range='bytes=0-1')[0] == 206
            devices = json.loads(subprocess.run([str(plugin), 'devices'], env=env,
                                                capture_output=True, text=True, check=True).stdout)
            subprocess.run([str(plugin), 'revoke', '--', devices[0]['id']], env=env,
                           capture_output=True, check=True)
            assert get(Range='bytes=0-1')[0] == 404
            stream.close()
            client.close()
            print('PASS revoking the device ends its media URL')
            print('app media smoke passed')
        except BaseException:
            log.flush()
            print((root / 'worker.log').read_text()[-4000:])
            raise
        finally:
            subprocess.run(tmux + ['kill-server'], env=env, capture_output=True, timeout=10)
            subprocess.run(notify + ['stop'], env=env, capture_output=True, timeout=30)
            worker.wait(timeout=30)
            server.shutdown()


if __name__ == '__main__':
    main()
