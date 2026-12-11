#!/usr/bin/env python3
"""Real Claude Code takes what the admin shares, and reloads for it in place.

The setup of tests/shared_tools.py: the admin (the test's login name) with the
real `vendetta-tools` reading fixture skills and a stand-in stdio MCP
server, and ana, a person added by the real `vendetta people add`
(tests/people.py). A person has no host Claude: her Claude runs in her
sandboxes, each of which mounts its target at /run/vendetta-claude. Her worker
asks the admin's proxies for sandbox `shop`'s targets (`proxy_target`), and the
test stands in for that sandbox without a container: a user and mount
namespace of the test's own, where the target's folder is
/run/vendetta-claude and the release `vendetta` is /usr/local/bin/vendetta,
holding the sandbox's own worker (`VENDETTA_SANDBOX`, as a sandbox's runs) and
its owned tmux. Its Claude sessions take an isolated CLAUDE_CONFIG_DIR with the
Mod installed, `CLAUDE_CODE_PLUGIN_DIRS` at /run/vendetta-claude/shared/plugin,
as a sandbox's do, and a synthetic loopback model. A `sharing_set` of a server
has the admin's tools plugin, once it delivered her gateway, ask her worker's
`claude-shared` service to reload (no Reload); her worker hands it to each
sandbox it links, the same service's `reload` there; with no container to
link, the test calls the sandbox worker's `claude-shared` `reload` with what
her worker sends, as soon as the server is delivered, before the sandbox's
own pass may have seen it. A Claude session of the admin's own, on the host,
stands for someone the share is not for.

Checks: ana's session lists the shared skill and calls nothing it was not
given; an edited skill reaches her idle session through a plain plugin reload,
the same process; once a server is shared, the reload has her idle session load
the gateway in place (same process, same conversation, never a resent prompt) and her
chat a one-line note, while a session mid-turn reads the `reload_pending` annotation and
reloads only once its turn ends; a running session learns a newly shared skill,
and one unshared, once, before its next Vendetta prompt; a tool the server
adds later reaches her session through the gateway's `list_changed`, with no
reload; a session of hers
with no Mod is told once, in its chat, to restart for the new tools, and never
again; and the admin's session is never reloaded.

Usage: tests/claude_shared.py
"""
import contextlib
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from people import People, short_runtime  # noqa: E402
from shared_tools import (BINARY, TOOLS, STAND_IN, admin_env, sandbox_target, proxy_table, tools_table,  # noqa: E402
                          skill, wait)

KEY = 'sk-ant-api03-' + 'x' * 80
# The sandbox worker's shared-reload pass, at its real 2 s: a reload asked
# right after a delivery comes before the pass has seen it, as a host's does.
TICK = .25
HOLD = 'SYNTHETIC HOLD THIS TURN'
requests = []
release = threading.Event()
held = []


def event(name, data):
    return f'event: {name}\ndata: {json.dumps(data)}\n\n'.encode()


def text_of(request):
    return json.dumps(request.get('messages', []))


class Model(http.server.BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'

    def log_message(self, *_):
        pass

    def reply(self, kind, body):
        self.send_response(200)
        self.send_header('content-type', kind)
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.reply('application/json', b'{"data":[]}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers['content-length']))
        if 'count_tokens' in self.path:
            return self.reply('application/json', b'{"input_tokens":1}')
        request = json.loads(body)
        requests.append(request)
        # Only the session's own turn is held, once, never a title request beside it.
        if HOLD in json.dumps(request.get('messages', [])) and request.get('tools') and not held:
            held.append(True)
            release.wait(120)
        answer = f'SYNTHETIC-REPLY-{len(requests)}'
        message = {'id': f'msg_{len(requests)}', 'type': 'message', 'role': 'assistant',
                   'model': 'claude-sonnet-4-5', 'stop_sequence': None,
                   'usage': {'input_tokens': 1, 'output_tokens': 1}}
        if not request.get('stream'):
            return self.reply('application/json', json.dumps({
                **message, 'content': [{'type': 'text', 'text': answer}], 'stop_reason': 'end_turn'}).encode())
        self.reply('text/event-stream', b''.join([
            event('message_start', {'type': 'message_start', 'message': {**message, 'content': [],
                                                                         'stop_reason': None}}),
            event('content_block_start', {'type': 'content_block_start', 'index': 0,
                                          'content_block': {'type': 'text', 'text': ''}}),
            event('content_block_delta', {'type': 'content_block_delta', 'index': 0,
                                          'delta': {'type': 'text_delta', 'text': answer}}),
            event('content_block_stop', {'type': 'content_block_stop', 'index': 0}),
            event('message_delta', {'type': 'message_delta', 'delta': {'stop_reason': 'end_turn',
                                                                       'stop_sequence': None},
                                    'usage': {'output_tokens': 1}}),
            event('message_stop', {'type': 'message_stop'}),
        ]))


NAMESPACE_FLAG = '--sandbox-namespace'


def reload(control):
    """What her worker sends each of her sandboxes for the admin's reload. The
    test is no host: the name it gives is ignored, and the notes say "the admin"."""
    return control.call('service_call', {'service': 'claude-shared', 'method': 'reload',
                                         'args': {'from': 'Georgi'}}, timeout=90)


def pending(agent):
    """Whether a session waits to reload: any plugin's `reload_pending` mark."""
    return any(marks.get('reload_pending') is True
               for marks in (agent.get('annotations') or {}).values())


def hold_namespace(target, binary, scratch):
    """The sandbox stand-in: a user and mount namespace of this user's own,
    where `target` is /run/vendetta-claude, its sockets at /run/vendetta-link/claude
    as a sandbox's link serves them, and `binary` is
    /usr/local/bin/vendetta; prints `ready`, then holds it until stdin ends."""
    import ctypes
    libc = ctypes.CDLL(None, use_errno=True)
    uid, gid = os.getuid(), os.getgid()
    os.unshare(os.CLONE_NEWUSER | os.CLONE_NEWNS)
    Path('/proc/self/setgroups').write_text('deny')
    Path('/proc/self/uid_map').write_text(f'{uid} {uid} 1')
    Path('/proc/self/gid_map').write_text(f'{gid} {gid} 1')
    MS_BIND, MS_REC, MS_PRIVATE = 4096, 16384, 1 << 18

    def mount(source, where, kind, flags, data=None):
        encode = lambda value: None if value is None else str(value).encode()
        if libc.mount(encode(source), encode(where), encode(kind), flags, encode(data)) != 0:
            raise OSError(ctypes.get_errno(), f'mount {source} on {where}')
    mount(None, '/', None, MS_REC | MS_PRIVATE)

    def overlay(folder):
        """A writable `folder` that still shows what it held, through links."""
        kept = scratch / ('old' + str(folder).replace('/', '-'))
        kept.mkdir()
        mount(folder, kept, None, MS_BIND | MS_REC)
        mount('tmpfs', folder, 'tmpfs', 0, 'mode=0755')
        for entry in os.listdir(kept):
            os.symlink(kept / entry, Path(folder) / entry)
    overlay('/run')
    os.mkdir('/run/vendetta-claude', 0o700)
    mount(target, '/run/vendetta-claude', None, MS_BIND)
    # Where a sandbox's link serves the folder's sockets; here, the folder itself.
    os.makedirs('/run/vendetta-link/claude', 0o700)
    mount(target, '/run/vendetta-link/claude', None, MS_BIND)
    overlay('/usr/local/bin')
    os.symlink(binary, '/usr/local/bin/vendetta')
    print('ready', flush=True)
    sys.stdin.read()


def main():
    claude = shutil.which('claude')
    if not claude:
        print('SKIP claude is not installed')
        return
    for binary in (BINARY, TOOLS):
        assert binary.is_file(), f'Build the test binaries first: {binary}'
    scratch = Path(tempfile.mkdtemp(prefix='mxcs-'))
    model = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Model)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    admin = scratch / 'admin'
    skills = admin / 'claude/skills'
    skills.mkdir(parents=True)
    skill(skills, 'notes', 'NOTES-DESCRIPTION-ONE')
    tools = admin / 'tools.json'
    tools.write_text(json.dumps(['ping']))
    claude_json = admin / 'claude.json'
    claude_json.write_text(json.dumps({'mcpServers': {'stand': {
        'command': sys.executable, 'args': [str(STAND_IN), 'stdio', str(tools)]}}}))
    runtimes = [short_runtime('mxc-'), short_runtime('mxm-')]
    claude_env = dict(ANTHROPIC_API_KEY=KEY, ANTHROPIC_BASE_URL=f'http://127.0.0.1:{model.server_address[1]}',
                      DISABLE_AUTOUPDATER='1', CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC='1',
                      ENABLE_TOOL_SEARCH='false')
    # The admin: their own Claude folder is the test's (which a person's
    # worker, inheriting it, reads for her own names).
    env = admin_env(scratch, runtimes[0])
    env.update(claude_env)
    config = scratch / 'georgi.toml'
    tmux = {'georgi': runtimes[0] / 'tmux.sock', 'shop': runtimes[1] / 'tmux.sock'}
    config.write_text(owned_worker.tmux_table(tmux['georgi']) + proxy_table(scratch)
                      + tools_table(scratch, admin, claude_json))
    people = People(scratch, BINARY, env, config)
    # The sandbox's worker: its own state, config, and runtime, as in a container.
    sandbox = scratch / 'm'
    sandbox_env = {key: value for key, value in env.items() if not key.startswith('CLAUDE')}
    sandbox_env.update(claude_env)
    sandbox_env.update(XDG_STATE_HOME=str(sandbox / 'state'), XDG_CONFIG_HOME=str(sandbox / 'config'),
                       XDG_RUNTIME_DIR=str(runtimes[1]), CLAUDE_CONFIG_DIR=str(sandbox / 'claude'),
                       CLAUDE_CODE_PLUGIN_DIRS='/run/vendetta-claude/shared/plugin', VENDETTA_SANDBOX='shop',
                       # The reloader's 2 s pass and the 3 s a session stays idle before it reloads.
                       VENDETTA_TEST_SHARED_TICK_MS=str(int(TICK * 1000)), VENDETTA_TEST_SHARED_SETTLED_MS='500')
    for variable in ('VENDETTA_INSTANCE_ROOT', 'VENDETTA_INSTANCE_BIN'):
        sandbox_env.pop(variable, None)
    (sandbox / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (sandbox / 'state').chmod(0o700)
    sandbox_config = scratch / 'sandbox.toml'
    sandbox_config.write_text(owned_worker.tmux_table(tmux['shop']))
    envs = {'georgi': env, 'shop': sandbox_env}
    for who, folder in (('georgi', scratch / 'host-claude'), ('shop', sandbox / 'claude')):
        folder.mkdir(parents=True, exist_ok=True)
        subprocess.run([str(BINARY.with_name('vendetta-harness-claude')), 'install'], check=True, env=envs[who], capture_output=True)
        (folder / 'settings.json').write_text(json.dumps({'permissions': {
            'allow': ['mcp__plugin_shared_vendetta']}}))
        projects = json.loads((folder / '.claude.json').read_text()) \
            if (folder / '.claude.json').exists() else {}
        projects.update({'hasCompletedOnboarding': True, 'theme': 'dark',
                         'customApiKeyResponses': {'approved': [KEY[-20:]], 'rejected': []}})
        projects.setdefault('projects', {})[str(scratch)] = {'hasTrustDialogAccepted': True}
        (folder / '.claude.json').write_text(json.dumps(projects))
    # The same Claude without the Mod, in her sandbox: nothing can reload it in place.
    plain = sandbox / 'claude-plain'
    plain.mkdir()
    shutil.copy(sandbox / 'claude/settings.json', plain / 'settings.json')
    shutil.copy(sandbox / 'claude/.claude.json', plain / '.claude.json')
    stack = contextlib.ExitStack()
    holder = None

    def tmux_of(who, *args):
        return subprocess.run(['tmux', '-f', '/dev/null', '-S', str(tmux[who]), *args],
                              capture_output=True, text=True, env=envs[who]).stdout

    try:
        tmux_of('georgi', 'new-session', '-d', '-s', 'base', '-x', '160', '-y', '45', '-c', str(scratch),
                'sleep 100000')
        stack.enter_context(owned_worker.worker(BINARY, tmux['georgi'], config, env, scratch / 'georgi.log'))
        stack.callback(people.stop)
        ana_env = people.add('ana', 'Ana')
        georgi = owned_worker.Control(env, 'claude-shared-test')
        ana = owned_worker.Control(ana_env, 'claude-shared-test')
        wait(lambda: any(i['title'] == 'notes' for i in
                         georgi.call('sharing_sources', {'kind': 'skill', 'to': 'everyone'})['items']),
             'no inventory from the plugin', timeout=60)
        shop = sandbox_target(ana, people, 'ana', 'shop')
        ana_plugin = shop / 'shared/plugin'
        georgi.call('sharing_set', {'to': 'person:ana', 'what': 'skill:notes', 'on': True}, timeout=90)
        wait(lambda: (ana_plugin / 'skills/notes/SKILL.md').exists(), 'ana never got notes')

        # Her sandbox: the namespace, its tmux, and its worker, all inside.
        holder = subprocess.Popen([sys.executable, __file__, NAMESPACE_FLAG, str(shop), str(BINARY), str(scratch)],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        assert holder.stdout.readline().strip() == 'ready', 'the sandbox\'s namespace did not start'
        enter = scratch / 'inside'
        enter.write_text('#!/bin/sh\nexec nsenter -t %d -U -m --preserve-credentials --wd="$PWD" -- "$@"\n'
                         % holder.pid)
        enter.chmod(0o700)
        inside_vendetta = scratch / 'inside-vendetta'
        inside_vendetta.write_text(f'#!/bin/sh\nexec "{enter}" "{BINARY}" "$@"\n')
        inside_vendetta.chmod(0o700)
        seen = subprocess.run([str(enter), 'cat', '/run/vendetta-claude/shared/plugin/skills/notes/SKILL.md'],
                              capture_output=True, text=True, env=sandbox_env)
        assert 'NOTES-DESCRIPTION-ONE' in seen.stdout, (seen.stdout, seen.stderr)
        subprocess.run([str(enter), 'tmux', '-f', '/dev/null', '-S', str(tmux['shop']), 'new-session', '-d', '-s',
                        'base', '-x', '160', '-y', '45', '-c', str(scratch), 'sleep 100000'],
                       env=sandbox_env, check=True)
        stack.enter_context(owned_worker.worker(inside_vendetta, tmux['shop'], sandbox_config, sandbox_env,
                                                scratch / 'sandbox.log'))
        inner = owned_worker.Control(sandbox_env, 'claude-shared-test')

        def start(who, name, command='claude'):
            tmux_of(who, 'new-session', '-d', '-s', name, '-x', '160', '-y', '45', '-c', str(scratch), command)
            screen = lambda: tmux_of(who, 'capture-pane', '-p', '-t', name)
            wait(lambda: '❯' in screen(), lambda: f'{name} did not start:\n{screen()}', timeout=60)
            return screen

        def agents(control):
            return [agent for agent in control.call('list_agents')['agents'] if agent['provider'] == 'claude']

        def ready(control, pid, since_ms=0):
            return next((agent for agent in agents(control)
                         if agent['pid'] == pid and agent['state'] in ('idle', 'input')
                         and agent['updated_ms'] > since_ms), None)

        def settled(pid, sent_ms):
            """Its turn over: idle again since the prompt went out."""
            wait(lambda: ready(inner, pid, sent_ms), 'ana\'s session did not settle', timeout=60)

        def prompt(name, text, want):
            """Types `text` in the owned pane, as Claude lists skills only for a
            typed prompt; the turn's request that has `want`, or none."""
            seen = len(requests)
            shown = lambda: tmux_of('shop', 'capture-pane', '-p', '-t', name).count(text)
            before = shown()
            tmux_of('shop', 'send-keys', '-t', name, '-l', text)
            wait(lambda: shown() > before, f'{name} never showed {text!r} typed')
            sent_ms = time.time() * 1000
            tmux_of('shop', 'send-keys', '-t', name, 'Enter')
            wait(lambda: any(text in text_of(r) for r in requests[seen:]),
                 f'the model never got {text!r}', timeout=60)
            settled(pid_one, sent_ms)
            return next((r for r in requests[seen:] if text in text_of(r) and want in json.dumps(r)), None)

        start('shop', 'one')
        first = wait(lambda: agents(inner) and agents(inner)[0], 'ana\'s first session is not listed', timeout=60)
        pid_one = first['pid']
        wait(lambda: ready(inner, pid_one), 'ana\'s first session never took input', timeout=60)
        start('georgi', 'own')
        own = wait(lambda: agents(georgi) and agents(georgi)[0], 'georgi\'s session is not listed', timeout=60)
        own_helper = lambda: sorted(p.name for p in (scratch / 'g/state/vendetta').glob(
            f'claude-native-{own["pid"]}-*.json'))
        wait(own_helper, 'georgi\'s Mod never registered', timeout=60)
        own_before = own_helper()
        request = prompt('one', 'FIRST PROMPT', 'NOTES-DESCRIPTION-ONE')
        assert request and 'shared:notes' in json.dumps(request), 'ana\'s session does not list the shared skill'
        assert not any(tool.get('name', '').startswith('mcp__') for tool in request.get('tools', [])), \
            'a tool she was not given'
        print('PASS ana\'s sandbox session lists the skill the admin shares with her, and no tool she was not given')

        helper_one = lambda: sorted(p.name for p in (sandbox / 'state/vendetta').glob(
            f'claude-native-{pid_one}-*.json'))
        before_edit = helper_one()
        skill(skills, 'notes', 'NOTES-DESCRIPTION-TWO')
        wait(lambda: 'TWO' in (ana_plugin / 'skills/notes/SKILL.md').read_text(), 'the edit never reached ana')
        wait(lambda: helper_one() != before_edit, 'her session never reloaded for the edit', timeout=60)
        wait(lambda: ready(inner, pid_one), 'ana\'s session did not settle', timeout=60)
        request = prompt('one', 'SECOND PROMPT', 'NOTES-DESCRIPTION-TWO')
        assert request, 'the edited skill did not reach her session'
        print('PASS an edited skill reaches ana\'s idle session by a plain plugin reload, the same process')

        # A new skill shared with her running session.
        before_probe = helper_one()
        skill(skills, 'probe', 'PROBE-DESCRIPTION-NEW')
        wait(lambda: any(i['title'] == 'probe' for i in
                         georgi.call('sharing_sources', {'kind': 'skill', 'to': 'everyone'})['items']),
             'the new skill never reached the picker', timeout=30)
        georgi.call('sharing_set', {'to': 'person:ana', 'what': 'skill:probe', 'on': True}, timeout=90)
        wait(lambda: (ana_plugin / 'skills/probe/SKILL.md').exists(), 'ana never got probe')
        wait(lambda: helper_one() != before_probe, 'her session never reloaded for the new skill', timeout=60)
        wait(lambda: ready(inner, pid_one), 'ana\'s session did not settle', timeout=60)
        changed = 'The skills shared with this session changed'

        def via_mod(text):
            seen = len(requests)
            sent_ms = time.time() * 1000
            receipt = inner.call('send_message', {'id': ready(inner, pid_one)['id'], 'text': text})
            assert receipt.get('submitted') is True, receipt
            wait(lambda: any(text in text_of(r) for r in requests[seen:]), f'{text} never ran', timeout=60)
            settled(pid_one, sent_ms)
            return next(r for r in requests[seen:] if text in text_of(r))

        request = via_mod('PROBE VIA MOD')
        assert 'shared:probe: PROBE-DESCRIPTION-NEW' in text_of(request), 'a Vendetta prompt never told of the new skill'
        assert 'shared:notes' not in text_of(request).split(changed)[1].split('system-reminder')[0], \
            'a skill Claude listed with a typed prompt was told again'
        assert text_of(request).index(changed) < text_of(request).index('PROBE VIA MOD'), 'told after the prompt'
        request = via_mod('PROBE AGAIN')
        assert text_of(request).count(changed) == 1, 'the new skill was told twice'
        georgi.call('sharing_set', {'to': 'person:ana', 'what': 'skill:probe', 'on': False}, timeout=90)
        before_probe = helper_one()
        wait(lambda: not (ana_plugin / 'skills/probe').exists(), 'probe stayed with ana')
        wait(lambda: helper_one() != before_probe, 'her session never reloaded for the removed skill', timeout=60)
        wait(lambda: ready(inner, pid_one), 'ana\'s session did not settle', timeout=60)
        request = via_mod('PROBE GONE')
        gone = text_of(request)[text_of(request).rfind('No longer available:'):]
        assert gone.startswith('No longer available:') and '- shared:probe' in gone[:60], \
            'a Vendetta prompt never told it went'
        print('PASS a running session learns a newly shared skill, and one unshared, once, before its next '
              'Vendetta prompt')

        # A second session of hers runs a long turn while the server comes.
        start('shop', 'two')
        two = wait(lambda: next((a for a in agents(inner) if a['pid'] != pid_one), None),
                   'ana\'s second session is not listed', timeout=60)
        pid_two = two['pid']
        wait(lambda: ready(inner, pid_two), 'ana\'s second session never took input', timeout=60)
        # A third, with no Mod.
        start('shop', 'three', f'env CLAUDE_CONFIG_DIR={plain} claude')
        three = wait(lambda: next((a for a in agents(inner) if a['pid'] not in (pid_one, pid_two)), None),
                     'ana\'s session with no Mod is not listed', timeout=60)
        pid_three = three['pid']
        receipt = inner.call('send_message', {'id': ready(inner, pid_two)['id'], 'text': HOLD})
        assert receipt.get('submitted') is True, receipt
        wait(lambda: any(HOLD in text_of(r) and r.get('tools') for r in requests),
             'the held turn never reached the model')
        wait(lambda: next(a for a in agents(inner) if a['pid'] == pid_two)['state'] == 'running',
             lambda: f'the held session does not read running: {agents(inner)}\n'
                     f'{tmux_of("shop", "capture-pane", "-p", "-t", "two")}')
        notes_before = len(inner.call('agent_notes')['notes'])
        # A process's start reads to the second (the boot time's), so the server comes clearly later.
        time.sleep(2)  # sleep-ok: a later start second
        state_json = shop / 'shared/state.json'
        mcp_before = json.loads(state_json.read_text())['mcp']
        georgi.call('sharing_set', {'to': 'person:ana', 'what': 'mcp:stand', 'on': True}, timeout=90)
        # state.json is written last: the delivery is whole once its digest moves.
        deadline = time.monotonic() + 30
        while json.loads(state_json.read_text())['mcp'] == mcp_before:
            assert time.monotonic() < deadline, 'the server never reached ana\'s plugin'
            time.sleep(.02)
        assert 'vendetta' in (ana_plugin / '.mcp.json').read_text()
        # What her worker sends each of her sandboxes for the admin's reload, as
        # soon as the server is there: the sandbox's pass may not have seen it yet.
        reloaded = reload(inner)
        states = sorted(s['state'] for s in reloaded['sessions'])
        assert states == ['pending', 'reloading', 'restart'], reloaded
        restart = 'Restart this conversation to use the new tools from the admin'
        three_key = next(a for a in agents(inner) if a['pid'] == pid_three)['conversation_key']
        told = [n for n in inner.call('agent_notes')['notes'][notes_before:] if n['text'] == restart]
        assert [n['conversation_key'] for n in told] == [three_key], told
        wait(lambda: any(n['text'] == 'Reloaded to pick up new tools from the admin'
                         for n in inner.call('agent_notes')['notes'][notes_before:]),
             'ana\'s idle session never reloaded', timeout=60)
        held = next(a for a in agents(inner) if a['pid'] == pid_two)
        assert held['state'] == 'running' and pending(held), held
        wait(lambda: ready(inner, pid_one), 'ana\'s first session did not come back', timeout=60)
        request = prompt('one', 'THIRD PROMPT', 'mcp__plugin_shared_vendetta__ping')
        assert request, 'the shared server\'s tool did not reach her session'
        # The same conversation, carried on: each earlier prompt in it once.
        assert text_of(request).count('FIRST PROMPT') == 1, 'the conversation lost or repeated a prompt'
        assert text_of(request).count('SECOND PROMPT') == 1, 'the conversation lost or repeated a prompt'
        print('PASS the reload has ana\'s idle session load the new server in place, and her chat gets its note')

        release.set()
        wait(lambda: len([n for n in inner.call('agent_notes')['notes'][notes_before:]
                          if n['text'].startswith('Reloaded')]) == 2,
             'the held session never reloaded once its turn ended', timeout=90)
        assert all(a['pid'] in (pid_one, pid_two, pid_three) for a in agents(inner)), 'a session was replaced'
        assert not any(pending(a) for a in agents(inner)), agents(inner)
        print('PASS a session mid-turn waits, then reloads once idle, never interrupted')

        # Asked again: the Mod-less session is not told twice, the reloaded never.
        again = reload(inner)
        assert [s['state'] for s in again['sessions']] == ['restart'], again
        # Three of the reloader's passes.
        time.sleep(3 * TICK + 1)  # sleep-ok: passes in which nobody may be told again
        told = [n for n in inner.call('agent_notes')['notes'][notes_before:] if n['text'] == restart]
        assert [n['conversation_key'] for n in told] == [three_key], told
        print('PASS a session with no Mod is told once to restart for the new tools, never again, '
              'and a reloaded one never')

        assert own_helper() == own_before, 'georgi\'s session was reloaded'
        print('PASS a session of someone the share is not for is never reloaded')

        # A tool the server adds later: its list_changed reaches her session
        # through the gateway, with no reload.
        loaded = helper_one()
        tools.write_text(json.dumps(['ping', 'pong']))
        added = None
        for attempt in range(8):
            added = prompt('one', f'PONG PROMPT {attempt}', 'mcp__plugin_shared_vendetta__pong')
            if added:
                break
            time.sleep(2)
        assert added, 'the new tool never reached her session'
        assert helper_one() == loaded, 'her session reloaded for a new tool'
        print('PASS a tool the server adds later reaches her running session through the gateway, '
              'with no reload')
        for control in (georgi, ana, inner):
            control.close()
    finally:
        release.set()
        stack.close()
        for who in tmux:
            subprocess.run(['tmux', '-S', str(tmux[who]), 'kill-server'], capture_output=True)
        if holder:
            holder.stdin.close()
            holder.wait(timeout=10)
        model.shutdown()
        for runtime_dir in runtimes:
            shutil.rmtree(runtime_dir, ignore_errors=True)
        if os.environ.get('SHARED_KEEP'):
            (scratch / 'requests.json').write_text(json.dumps(requests))
            print('kept', scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    if sys.argv[1:2] == [NAMESPACE_FLAG]:
        hold_namespace(*map(Path, sys.argv[2:5]))
        sys.exit(0)
    try:
        main()
    except AssertionError as error:
        import traceback
        traceback.print_exc()
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
