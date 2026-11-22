#!/usr/bin/env python3
"""The sharing store and its resolver, on one owned worker and stand-ins only.

The admin (the test's login name) runs an owned worker whose relay plugin
`proxies`, so the test reports through it as the Claude proxy does: a Claude
login, and skills and servers by name and state. Ana is a person in the
registry only (no worker of hers runs), whose link socket the test calls as
her worker would, asking the proxies for her machine `pinebox` before its
container exists (`proxy_target`).

Checks: `sharing_set` writes `sharing.json` (0600) at once, a duplicate is one
entry, off always works; what a target never takes and what the admin has not
got are refused by code; an agent sets skills but nothing acting with the
owner's credentials (`owner_only`); the resolver gives a person Everyone's
and theirs, and a project of theirs Everyone's, theirs, and its own, each with
its sources, and the proxy's targets carry it; `proxy_target` says whether her
machine gets the admin's Claude; another writer holding the lock makes a
change `sharing_busy`; a store written elsewhere (as the carry-over writes it)
is read back, an entry this build cannot read left out; and turning a person's
Claude off takes it from their projects' targets.

Usage: tests/sharing_store.py
"""
import contextlib
import fcntl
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
from fixtures import build  # noqa: E402
from machines import RELAY, Owner, run, wait  # noqa: E402
from people import ADMIN, raw, short_runtime  # noqa: E402

BINARY = build.BIN / 'vendetta'

SKILLS = [
    {'id': 'notes', 'name': 'notes', 'description': 'Take notes well', 'source': 'skills', 'state': 'ok',
     'reason': None},
    {'id': 'plans', 'name': 'plans', 'description': 'Plans for multi-step work', 'source': 'skills',
     'state': 'ok', 'reason': None},
    {'id': 'leaky', 'name': 'leaky', 'description': '', 'source': 'skills', 'state': 'refused',
     'reason': 'leaky/key.txt is named like a credential'},
]
SERVERS = [{'id': 'gate', 'name': 'gate', 'transport': 'stdio', 'source': 'user', 'state': 'ok', 'reason': None}]


def main():
    assert BINARY.is_file(), f'Build the test binaries first: {BINARY}'
    scratch = Path(tempfile.mkdtemp(prefix='vendetta-sharing-store-'))
    runtime_dir = short_runtime('mxst-')
    env = {key: value for key, value in os.environ.items()
           if key not in ('TMUX', 'TMUX_PANE', 'VENDETTA_CONTROL_SOCKET', 'VENDETTA_CONFIG')}
    env.update(XDG_STATE_HOME=str(scratch / 'state'), XDG_CONFIG_HOME=str(scratch / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir),
               # How long a change waits for the store's lock: 3 s.
               VENDETTA_TEST_SHARING_LOCK_MS='600',
               # How often the worker looks for a store written elsewhere: 2 s.
               VENDETTA_TEST_SHARING_WATCH_MS='300')
    state = scratch / 'state/vendetta'
    state.mkdir(parents=True, mode=0o700)
    (scratch / 'state').chmod(0o700)
    store_file = state / 'sharing.json'
    (state / 'instances.json').write_text(json.dumps({'instances': [
        {'name': 'ana', 'port': 18744, 'public_url': 'wss://test.ts.net:18744/v1', 'state': 'ready',
         'created': '2026-11-22T00:00:00Z', 'display_name': 'Ana', 'master': True}]}))
    tmux = runtime_dir / 'tmux.sock'
    relay = runtime_dir / 'relay.sock'
    (scratch / 'relay.py').write_text(RELAY)
    config = scratch / 'admin.toml'
    config.write_text(owned_worker.tmux_table(tmux) + f'''
[plugins.relay]
command = ["{sys.executable}", "{scratch / 'relay.py'}"]
listen = "{relay}"
proxies = true

[people]
master = false
''')
    env['VENDETTA_CONFIG'] = str(config)
    stack = contextlib.ExitStack()
    try:
        run(['tmux', '-S', str(tmux), '-f', '/dev/null', 'new-session', '-d', '-s', 'admin',
             '-x', '120', '-y', '40', '-c', str(scratch)], env=env)
        stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, scratch / 'admin.log'))
        proxy = Owner(relay)
        proxy.call('proxy_report', {'source': {'present': True}, 'targets': []})
        proxy.call('share_items_report', {'skills': SKILLS, 'mcp': SERVERS})
        # Ana's machine asks for its targets, through her link, before its container exists.
        link = runtime_dir / 'vendetta/links' / ADMIN / 'ana.sock'
        wait(link.exists, 'ana\'s link socket at the admin', timeout=30)
        as_ana, connection = raw(link, 'ana')
        asked = as_ana('proxy_target', {'machine': 'pinebox'})['result']
        assert asked['claude_login'] is False, asked
        owner = owned_worker.Control(env)

        def set_entry(to, what, on=True, error=False):
            return owner.call('sharing_set', {'to': to, 'what': what, 'on': on}, error=error, timeout=60)

        def entries():
            return json.loads(store_file.read_text())['entries'] if store_file.exists() else []

        said = set_entry('person:ana', 'claude')
        assert said == {'entry': {'to': 'person:ana', 'what': 'claude'}, 'on': True, 'reloads': []}, said
        set_entry('person:ana', 'claude')
        set_entry('everyone', 'skill:plans')
        set_entry('person:ana', 'skill:notes')
        set_entry('project:ana/pinebox', 'mcp:gate')
        set_entry('project:ana/pinebox', 'skill:notes')
        assert entries() == [{'to': 'person:ana', 'what': 'claude'}, {'to': 'everyone', 'what': 'skill:plans'},
                             {'to': 'person:ana', 'what': 'skill:notes'},
                             {'to': 'project:ana/pinebox', 'what': 'mcp:gate'},
                             {'to': 'project:ana/pinebox', 'what': 'skill:notes'}], entries()
        assert store_file.stat().st_mode & 0o777 == 0o600, oct(store_file.stat().st_mode)
        print('PASS sharing_set writes sharing.json at once, private, a duplicate once')

        for to, what, code in (
                ('project:ana/pinebox', 'voice', 'sharing_not_here'),
                ('project:ana/master', 'skill:notes', 'sharing_master'),
                ('project:ana/elsewhere', 'skill:notes', 'sharing_unknown'),
                ('project:mine', 'skill:notes', 'not_container'),
                ('person:bo', 'skill:notes', 'sharing_unknown'),
                ('person:ana', 'skill:leaky', 'sharing_unknown'),
                ('person:ana', 'skill:nothing', 'sharing_unknown'),
                ('person:ana', 'git', 'sharing_unknown'),
                ('person:ana', 'voice', 'sharing_unknown'),
                ('person:ana', 'vault:pass://*', 'sharing_unknown'),
                ('person:ana', 'tool:x', 'sharing_unknown'),
                ('people:ana', 'claude', 'sharing_unknown')):
            refused = set_entry(to, what, error=True)
            assert refused.startswith(code + ': '), (to, what, refused)
        set_entry('person:ana', 'skill:nothing', on=False)
        set_entry('person:ana', 'voice', on=False)
        print('PASS what a target never takes, and what the admin has not got, are refused by code; off always works')

        # An agent sets skills, never what acts with the owner's credentials.
        agent = lambda what, on=True: owned_worker.call_without_terminal(
            env, 'sharing_set', {'to': 'person:ana', 'what': what, 'on': on})
        assert 'result' in agent('skill:plans'), agent('skill:plans')
        agent('skill:plans', on=False)
        for what in ('claude', 'mcp:gate', 'vault:pass://Team', 'item:pass://Team/Key'):
            refused = agent(what).get('error') or ''
            assert refused.startswith('owner_only: '), (what, refused)
        assert agent('voice', on=False).get('error', '').startswith('owner_only: ')
        print('PASS an agent sets skills only; Claude, Git, Voice, servers, and passwords stay the owner\'s')

        overview = owner.call('people_overview', timeout=60)
        ana = next(p for p in overview['people'] if p['name'] == 'ana')
        listed = lambda items: [(i['what'], i['sources'], i['here']) for i in items]
        assert listed(ana['sharing']) == [('claude', ['person'], True), ('skill:notes', ['person'], True),
                                          ('skill:plans', ['everyone'], False)], ana['sharing']
        assert listed(ana['project_sharing']['pinebox']) == [
            ('claude', ['person'], False), ('skill:notes', ['person', 'project'], True),
            ('skill:plans', ['everyone'], False), ('mcp:gate', ['project'], True)], ana['project_sharing']
        assert ana['line'] == 'Claude · notes · plans · 1 project', ana['line']
        assert overview['everyone']['line'] == 'plans', overview['everyone']
        assert ana['status'] == 'offline' and ana['projects'][0]['name'] == 'pinebox', ana
        sources = owner.call('sharing_sources', {'kind': 'skill', 'to': 'project:ana/pinebox'})
        by_name = {i['title']: i for i in sources['items']}
        assert by_name['notes']['on'] and by_name['notes']['sources'] == ['person', 'project'], by_name
        assert by_name['leaky']['state'] == 'refused' and not by_name['leaky']['on'], by_name
        print('PASS the resolver: a person gets Everyone\'s and theirs, their project its own on top, '
              'each with its sources')

        targets = lambda: {t['id']: t for t in proxy.call('proxy_targets')['targets']}
        pinebox = wait(lambda: targets().get('instance:ana/machine:pinebox'), 'her machine\'s target')
        assert pinebox['claude'] is True, pinebox
        assert sorted(pinebox['shared']['skills']) == ['notes', 'plans'], pinebox
        assert pinebox['shared']['mcp'] == ['gate'], pinebox
        asked = as_ana('proxy_target', {'machine': 'pinebox'})['result']
        assert asked['claude_login'] is True, asked
        print('PASS the Claude proxy\'s target carries what the resolver gives her machine, and her '
              'machine is told it takes the admin\'s Claude')

        # Another writer holds the lock: busy, nothing changed.
        with open(state / 'sharing.lock', 'a') as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            started = time.monotonic()
            refused = set_entry('person:ana', 'skill:plans', error=True)
            assert refused.startswith('sharing_busy: '), refused
            assert time.monotonic() - started >= 0.5
            fcntl.flock(held, fcntl.LOCK_UN)
        assert {'to': 'person:ana', 'what': 'skill:plans'} not in entries()
        print('PASS a change while another holds the lock is sharing_busy, and changes nothing')

        # Written elsewhere, as the carry-over writes it: read back, unknown entries left out.
        carried = {'entries': [
            {'to': 'person:ana', 'what': 'git'}, {'to': 'person:ana', 'what': 'voice'},
            {'to': 'person:ana', 'what': 'skill:notes'},
            {'to': 'everyone', 'what': 'mcp:gate'},
            {'to': 'person:ana', 'what': 'vault:pass://v-team'},
            {'to': 'person:ana', 'what': 'item:pass://v-agents/i-ghpat'},
            {'to': 'person:ana', 'what': 'a-kind-this-build-has-not:x'}]}
        temporary = state / '.sharing.json.test'
        temporary.write_text(json.dumps(carried))
        temporary.chmod(0o600)
        temporary.replace(store_file)
        def ana_now():
            people = owner.call('people_overview', timeout=60)['people']
            return [i['what'] for i in next(p for p in people if p['name'] == 'ana')['sharing']]
        wait(lambda: ana_now() == ['git', 'voice', 'skill:notes', 'mcp:gate', 'vault:pass://v-team',
                                   'item:pass://v-agents/i-ghpat'],
             lambda: f'the carried store read back as {ana_now()}', timeout=15)
        people = owner.call('people_overview', timeout=60)['people']
        states = {i['what']: i['state'] for i in next(p for p in people if p['name'] == 'ana')['sharing']}
        assert states['git'] == 'unavailable' and states['vault:pass://v-team'] == 'unavailable', states
        assert 'left out' in (scratch / 'admin.log').read_text(errors='replace')
        pinebox = wait(lambda: (lambda t: t if t and t['claude'] is False else None)(
            targets().get('instance:ana/machine:pinebox')), 'Claude off for her machine', timeout=15)
        assert pinebox['shared'] == {'skills': ['notes'], 'mcp': ['gate']}, pinebox
        print('PASS a store written elsewhere is read back, an entry this build cannot read left out; with '
              'her Claude gone her machine\'s target has none')
        connection.close()
        owner.close()
        proxy.close()
    finally:
        stack.close()
        run(['tmux', '-S', str(tmux), 'kill-server'], check=False)
        shutil.rmtree(runtime_dir, ignore_errors=True)
        if os.environ.get('SHARING_KEEP'):
            print('kept', scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        print(f'FAIL {error}', file=sys.stderr)
        sys.exit(1)
