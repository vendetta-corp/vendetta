#!/usr/bin/env python3
"""Live voice check, by hand: the real brain on real Claude through an owned
worker. A scripted stand-in hub and provider speak owner turns to it and time
each turn to its first spoken words; a `<send>` must reach the fixture agent
as Voice's. Prints each turn's time and the median. Nothing is saved: Claude
runs without session persistence, and the test's folders are removed.

Claude runs on your own login: the owned worker keeps a Claude folder of its
own, and only the model process, through a wrapper `[harnesses.claude]
command` names, reads yours. The ElevenLabs half, a real call through Funnel
(tests/voice_live_call.py), runs only with the key; without it, it is skipped.
It reads out a ~90 s reply and prints its pieces and the silence where they join;
--turn-ms shortens the provider's 40 s bound so the read-out is cut, and
VOICE_LIVE_TIMELINE=1 prints each turn's nudges and audio, and each piece's edge silence.

Usage, after cargo build --profile itest --locked (the brain, harness-claude,
harness-omp, terminal-tmux, voice-elevenlabs, tailscale):
vendetta secret exec --file VENDETTA_TEST_ELEVENLABS_KEY_FILE="pass://Agent Infrastructure/ElevenLabs API key (voice: TTS, STT)/API key" -- \
  tests/voice_live.py [--half brain|elevenlabs] [--model sonnet] [--effort low] [--turn-ms 4000]
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import team_relay  # noqa: E402
import tmux_control  # noqa: E402
import voice_brain  # noqa: E402
import voice_live_call  # noqa: E402

BINARY = tmux_control.BINARY
BRAIN = BINARY.with_name('vendetta-voice-brain')
CLAUDE = BINARY.with_name('vendetta-harness-claude')
CALL = 'decafbad' * 4
wait_for = team_relay.wait_for

# What the agent did, as its transcript holds it.
HISTORY = [
    ('Look at the token refresh path and fix what is wrong; keep the tests passing.',
     'I read the refresh handler. It validated input before checking the session, so an expired '
     'session returned a validation error instead of a redirect to login. I moved the session check '
     'first and added a test that posts with an expired cookie. The rate limiter keys on the IP alone, '
     'so users behind one NAT share a bucket; I left that and noted it.'),
    ('Now rotate refresh tokens on every use.',
     'Done. Refresh now rotates the refresh token on every use; the old one is revoked in the same '
     'transaction, and a reused token revokes the whole family. All 214 tests pass; three new ones '
     'cover rotation, reuse detection, and the clock-skew window.'),
]
TURNS = [
    'What did it do last?',
    'Why does a reused token revoke the whole family?',
    'How many tests pass now?',
    'Is anything left that it noted but did not fix?',
    'Hmm, should the rate limiter key on the user too? What do you think?',
    'Yes, go ahead and send that.',
    'What did you send exactly?',
    'Read me its last reply in full.',
    'Thanks. Anything else I should know?',
    'Okay, that is all for now.',
]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--model', default=None, help='the brain\'s model; its default without')
    parser.add_argument('--effort', default=None)
    parser.add_argument('--half', choices=('brain', 'elevenlabs'), default=None, help='only this half')
    parser.add_argument('--dry-run', action='store_true',
                        help='the ElevenLabs half without the key or ElevenLabs (tests/voice_live_call.py)')
    parser.add_argument('--turn-ms', type=int, default=None,
                        help='the provider\'s turn bound, shorter than its 40 s, so the read-out is cut')
    args = parser.parse_args()
    if args.half != 'elevenlabs':
        brain_half(args)
    if args.half != 'brain':
        voice_live_call.run(dry=args.dry_run, turn_ms=args.turn_ms)
    return 0


def brain_half(args):
    claude = shutil.which('claude')
    if not claude:
        print('SKIP no claude on PATH')
        return
    for binary in (BINARY, BRAIN, CLAUDE):
        assert binary.is_file(), f'Build it first: {binary}'
    with tempfile.TemporaryDirectory(prefix='vt-vl-') as temporary:
        temp = Path(temporary)
        socket = str(temp / 'tmux.sock')
        state = temp / 'state'
        hooks = state / 'vendetta'
        (hooks / 'history').mkdir(parents=True)
        hooks.chmod(0o700)
        config_home = temp / 'config'
        (config_home / 'vendetta').mkdir(parents=True)
        sessions = temp / 'omp/sessions/work'
        sessions.mkdir(parents=True)
        work = temp / 'work'
        work.mkdir()
        bin_dir = temp / 'bin'
        bin_dir.mkdir()
        fake = bin_dir / 'omp'
        fake.write_text(team_relay.FAKE.format(python=sys.executable, temp=str(temp), hooks=str(hooks)))
        fake.chmod(0o755)
        # The model process alone reads the owner's Claude login.
        wrapper = bin_dir / 'claude-own-login'
        wrapper.write_text(f'#!/bin/sh\nunset CLAUDE_CONFIG_DIR\nexec {claude} "$@"\n')
        wrapper.chmod(0o755)
        (temp / 'stand.py').write_text(voice_brain.STAND)
        brain = [f'[plugins.voice-brain]', f'command = ["{BRAIN}"]', 'progress_seconds = 300']
        brain += [f'model = "{args.model}"'] if args.model else []
        brain += [f'effort = "{args.effort}"'] if args.effort else []
        config = temp / 'config.toml'
        config.write_text(owned_worker.tmux_table(socket) + f'''
[harnesses.claude]
command = ["{wrapper}"]

[plugins.voicestand]
command = {json.dumps([sys.executable, str(temp / 'stand.py'), str(temp), CALL])}

''' + '\n'.join(brain) + '\n')
        env = {key: value for key, value in os.environ.items() if not key.startswith(('TMUX', 'VENDETTA'))}
        env.update({'TERM': 'xterm-256color', 'XDG_STATE_HOME': str(state),
                    'XDG_CONFIG_HOME': str(config_home), 'CLAUDE_CONFIG_DIR': str(temp / 'claude'),
                    'PI_CODING_AGENT_DIR': str(temp / 'omp'), 'VENDETTA_CONFIG': str(config),
                    'PATH': str(bin_dir) + os.pathsep + os.environ['PATH']})
        tmux = ['tmux', '-S', socket]
        log = temp / 'worker.log'

        def ask(**params):
            (temp / 'ask').write_text(json.dumps(params))
            answer = temp / 'answer'
            wait_for(answer.exists, 'the stand-in asked the brain', timeout=60)
            value = json.loads(answer.read_text())
            answer.unlink()
            return value

        def calls():
            path = temp / 'calls.jsonl'
            return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

        def spoken(turn):
            """The turn's words, and the seconds from the turn to its first words."""
            def done():
                says = [c for c in calls() if c.get('method') == 'say' and c['args']['turn'] == turn]
                return says and says[-1]['args']['final'] and says
            says = wait_for(done, f'turn {turn} was spoken', timeout=60)
            sent = next(c['at'] for c in calls() if c.get('turn_sent') == turn)
            first = next((c['at'] for c in says if c['args']['text'].strip()), None)
            return ''.join(c['args']['text'] for c in says), first and first - sent

        try:
            pane = subprocess.check_output([*tmux, '-f', '/dev/null', 'new-session', '-d', '-s', 'work', '-x', '160',
                                            '-y', '40', '-P', '-F', '#{pane_id}', '-c', str(work), str(fake)],
                                           env=env, text=True).strip()
            pid = int(wait_for(lambda: (temp / f'pid-{pane}').exists() and (temp / f'pid-{pane}').read_text(),
                               'The fixture did not start'))
            lines = [{'type': 'session', 'version': 1, 'id': f'relay-{pid}', 'timestamp': '2026-12-05T10:00:00.000Z',
                      'cwd': str(work)}]
            for index, (prompt, reply) in enumerate(HISTORY):
                lines.append({'type': 'message', 'id': f'u{index}', 'parentId': f'a{index - 1}' if index else None,
                              'timestamp': '2026-12-05T10:00:00.000Z',
                              'message': {'role': 'user', 'content': [{'type': 'text', 'text': prompt}]}})
                lines.append({'type': 'message', 'id': f'a{index}', 'parentId': f'u{index}',
                              'timestamp': '2026-12-05T10:00:00.000Z',
                              'message': {'role': 'assistant', 'stopReason': 'stop',
                                          'content': [{'type': 'text', 'text': reply}]}})
            (sessions / f'2026_relay-{pid}.jsonl').write_text(''.join(json.dumps(line) + '\n' for line in lines))
            with owned_worker.worker(BINARY, socket, config, env, log):
                rpc = owned_worker.Control(env, 'voice-live-test')
                agent = wait_for(lambda: next((a for a in rpc.call('list_agents')['agents']
                                               if a['pid'] == pid and a['session_id']), None),
                                 'The fixture was not listed')
                rpc.call('rename_agent', {'conversation_key': agent['conversation_key'], 'name': 'Auth refactor'})
                wait_for(lambda: {'voice', 'voice-test', 'voice-brain'} <= {
                    s['name'] for s in rpc.call('services')['services']},
                    lambda: f'The services were not served:\n{log.read_text()[-3000:]}', timeout=60)
                wait_for(lambda: any(h['id'] == 'claude' and h['running'] for h in rpc.call('harnesses')['harnesses']),
                         'harness-claude did not run', timeout=60)
                opened = ask(method='open', args={'call': CALL, 'provider': 'voice-test',
                                                  'conversation_key': agent['conversation_key']})
                assert opened.get('result') == {}, opened
                # A first turn, not counted, warms what the call's setup warms.
                warm = ask(method='turn', kind='owner', text='Hello, are you there?')
                print(f'warm-up turn: {spoken(warm["turn"])[1]:.2f} s')
                times = []
                for text in TURNS:
                    turned = ask(method='turn', kind='owner', text=text)
                    words, seconds = spoken(turned['turn'])
                    if seconds is not None:
                        times.append(seconds)
                    shown = f'{seconds:.2f} s' if seconds is not None else 'silent'
                    print(f'{shown:>8}  {text}\n          {words[:140]!r}')
                typed = (temp / f'input-{pane}').read_bytes().decode(errors='replace') \
                    if (temp / f'input-{pane}').exists() else ''
                origins = [p['origin'] for p in rpc.call('prompts', {'conversation_key': agent['conversation_key']})
                           ['prompts']]
                print(f'first words: median {statistics.median(times):.2f} s, max {max(times):.2f} s, '
                      f'{len(times)} of {len(TURNS)} turns spoken')
                print(f'sends reaching the agent as Voice\'s: {origins.count({"kind": "plugin", "name": "Voice"})}'
                      f' ({len(typed)} bytes typed)')
                assert {'kind': 'plugin', 'name': 'Voice'} in origins, 'The confirmed send never reached the agent'
                ask(method='close', args={'call': CALL})
                rpc.close()
        except BaseException:
            if log.exists():
                print(log.read_text()[-4000:], file=sys.stderr)
            raise
        finally:
            subprocess.run([*tmux, 'kill-server'], env=env, capture_output=True, timeout=10)
            tmux_control.cleanup_servers(socket, env)
            shutil.rmtree(temp, ignore_errors=True)


if __name__ == '__main__':
    try:
        sys.exit(main())
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
