#!/usr/bin/env python3
"""Agents and secrets on an owned worker, with the stand-in password manager
(tests/stand_in_secrets.py) and Codex stand-ins: `a1` and `a2` in project
`alpha`, `b1` in `beta`, each calling the worker as an agent.

Checks: agents see, search, and ask only in `agent_vaults`, and a reference
outside them is not found with no card; a request shows the owner what the
card needs and waits for their decision; each scope covers whom it says
(`session` one conversation, `once` one call, `project` its project for its
minutes, `always` an allow entry); grants are revoked by the owner or their
agent alone; an agent or a script never decides, and no agent waits on
another's request (tests/secrets_roles.py checks plugins); a provider that is
down fails a call within one wait; YOLO grants at once
in visible vaults only; the owner's own reveal needs no card; limits hold;
grants outlive a restart and open requests do not; a new conversation in the
same process has no grant; the audit records each step, newest first, with no
value anywhere; and the `secrets` event says what changed.

Usage: tests/secrets_agents.py
"""
import json
import os
from pathlib import Path
import signal
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import secrets_world  # noqa: E402
from secrets_world import sha, wait  # noqa: E402
import stand_in_secrets as fake  # noqa: E402

GITHUB = 'test://Agents/GitHub PAT'
NPM = 'test://Agents/npm/token'
KUBE = 'test://Agents/k8s/config'
CLOUDFLARE = 'test://Agents/Cloudflare deploy'
SLASH = 'test://Agents/CI%2FCD'
BANK = 'test://Personal/Bank'
SCOPES = {'session', 'once', 'project', 'always'}
DAY_MS = 24 * 60 * 60 * 1000
# A project grant's minute, shortened for the owned worker, so one ends in seconds.
MINUTE_MS = 2000
VALUES = fake.values()


def hashed(reference):
    return sha(fake.value(reference))


def main():
    world = secrets_world.World('secrets-agents')
    world.env['VENDETTA_TEST_SECRETS_MINUTE_MS'] = str(MINUTE_MS)
    code = 1
    try:
        world.start()
        a1 = world.agent('a1', 'alpha')
        a2 = world.agent('a2', 'alpha')
        b1 = world.agent('b1', 'beta')
        visible = {'agent_vaults': ['test://Agents']}

        def revealed(agent, *references, wait_ms=500, **extra):
            """The reveal's answer with each value's hash in place of it."""
            answer = agent.call('secret_reveal', {'references': list(references), 'wait_ms': wait_ms, **extra})
            for entry in answer['values']:
                entry['sha256'] = sha(entry.pop('value'))
            return answer

        def asks(agent, *references, **extra):
            """A reveal that is not granted: the error it gets."""
            return agent.call('secret_reveal', {'references': list(references), 'wait_ms': 300, **extra},
                              error=True)

        def decide(agent, allow=True, **choice):
            request = world.request_of(agent)
            return request, world.owner('secret_decide', {'request': request['id'], 'allow': allow, **choice})

        def visibility():
            world.reset()
            status = a1.call('secret_status')
            [provider] = [provider for provider in status['providers'] if provider['scheme'] == 'test']
            assert provider['plugin'] == 'fake-secrets' and provider['agent_vaults'] == [], provider
            assert provider['status']['vaults'] == [], 'an agent sees vaults agent_vaults does not name'
            assert a1.call('secret_search', {'query': 'github'})['items'] == []
            owner_found = world.owner('secret_search', {'query': 'bank'})['items']
            assert [found['reference'] for found in owner_found] == [BANK], owner_found
            world.policy(**visible)
            status = a1.call('secret_status')
            [provider] = [provider for provider in status['providers'] if provider['scheme'] == 'test']
            assert provider['agent_vaults'] == ['v-agents'], provider
            assert [vault['name'] for vault in provider['status']['vaults']] == ['Agents'], provider
            found = a1.call('secret_search', {'query': 'github'})['items']
            assert [entry['reference'] for entry in found] == [GITHUB], found
            assert found[0]['item']['fields'] == ['password'] and 'value' not in json.dumps(found), found
            assert a1.call('secret_search', {'query': 'bank'})['items'] == []
            assert a1.call('secret_search', {'query': 'example.invalid'})['items'][0]['item']['title'] \
                == 'Cloudflare deploy'
            for reference in (BANK, 'test://v-personal/i-bank', 'test://Shared/Team wiki'):
                refused = a1.call('secret_request', {'references': [reference], 'wait_ms': 300}, error=True)
                assert refused.startswith('secrets_not_found'), (reference, refused)
                refused = asks(a1, reference)
                assert refused.startswith('secrets_not_found'), (reference, refused)
            assert world.requests() == [], 'a reference outside the visible vaults made a card'
            world.policy(agent_vaults=['test://*'])
            assert [entry['reference'] for entry in a1.call('secret_search', {'query': 'bank'})['items']] == [BANK]
            assert a1.call('secret_request', {'references': ['test://Agents/Duplicate'], 'wait_ms': 300},
                           error=True).startswith('secrets_ambiguous')
            assert a1.call('secret_request', {'references': ['other://Agents/x'], 'wait_ms': 300},
                           error=True).startswith('secrets_unavailable')
        world.check('agents see, search, and ask only in agent_vaults; outside them is not found, no card',
                    visibility)

        def session_grant():
            world.reset()
            world.policy(**visible)
            asked = a1.call('secret_request', {'references': [GITHUB], 'reason': 'publish v1.2',
                                               'command': ['gh', 'release', 'create', 'v1.2'], 'wait_ms': 300})
            assert asked['state'] == 'pending' and asked['request'], asked
            [request] = world.requests()
            assert request['id'] == asked['request'] and request['access'] == 'read', request
            requester = request['requester']
            assert requester['kind'] == 'agent' and requester['conversation_key'] == a1.key, requester
            assert requester.get('project') == 'alpha' and requester.get('provider') == 'codex', requester
            [item] = request['items']
            assert (item['reference'], item['vault'], item['title'], item['kind'], item['field']) == \
                (GITHUB, 'Agents', 'GitHub PAT', 'login', 'password'), item
            assert request['reason'] == 'publish v1.2' and 'gh release create v1.2' in request['command']
            assert request['scopes'][0] == 'session' and set(request['scopes']) == SCOPES, request
            assert request['expires_ms'] - request['at_ms'] == 10 * 60 * 1000, request
            assert not fake.calls(world.vault, 'reveal'), 'a value was read before the owner decided'
            # A call waiting on the request returns when the owner decides.
            waiting = a1.send('secret_request', {'references': [GITHUB], 'request': asked['request'],
                                                 'wait_ms': 60000})
            time.sleep(1)  # sleep-ok: the waiting call is held before the owner decides
            started = time.monotonic()
            decided = world.owner('secret_decide', {'request': request['id'], 'allow': True})
            frame = a1.receive(waiting)
            assert time.monotonic() - started < 10, 'the waiting call did not return on the decision'
            assert frame['result']['state'] == 'granted', frame
            assert frame['result']['granted'] == {'by': 'grant', 'grant': decided['grant']}, frame
            answer = revealed(a1, GITHUB)
            assert answer['granted'] == {'by': 'grant', 'grant': decided['grant']}, answer
            assert answer['values'] == [{'reference': GITHUB, 'sha256': hashed(GITHUB)}], 'another value'
            [grant] = world.grants()
            assert grant['id'] == decided['grant'] and grant['scope'] == 'session', grant
            assert grant['subject'] == {'kind': 'conversation', 'key': a1.key}, grant
            assert grant['access'] == 'read' and grant['request'] == request['id'], grant
            [granted] = grant['items']
            assert (granted['scheme'], granted['vault_id'], granted['item_id'], granted['field']) == \
                ('test', 'v-agents', 'i-github', 'password'), granted
            assert grant['expires_ms'] and grant['expires_ms'] - grant['created_ms'] <= 7 * DAY_MS, grant
            assert asks(a2, GITHUB).startswith('secrets_pending'), 'a session grant reached another conversation'
            assert asks(a1, 'test://Agents/GitHub PAT/username').startswith('secrets_no_field')
            [other] = world.requests()
            assert other['requester']['conversation_key'] == a2.key, other
            world.owner('secret_decide', {'request': other['id'], 'allow': False})
        world.check('a request shows the card and waits; a session grant covers that conversation alone',
                    session_grant)

        def denied():
            world.reset()
            world.policy(**visible)
            asked = a1.call('secret_request', {'references': [CLOUDFLARE], 'wait_ms': 300})
            _, decided = decide(a1, allow=False)
            assert decided.get('grant') is None, decided
            again = a1.call('secret_request', {'references': [CLOUDFLARE], 'request': asked['request'],
                                               'wait_ms': 300})
            assert again['state'] == 'denied', again
            assert world.requests() == []
            assert a1.call('secret_request', {'references': [CLOUDFLARE], 'request': 'nonexistent',
                                              'wait_ms': 300}, error=True)
        world.check('the owner denies a request and the agent learns it by its id', denied)

        def once():
            world.reset()
            world.policy(**visible)
            waiting = a1.send('secret_reveal', {'references': [CLOUDFLARE], 'wait_ms': 60000})
            request, decided = decide(a1, scope='once')
            frame = a1.receive(waiting)
            assert frame.get('error') is None, world.redact(frame)
            assert [sha(entry['value']) for entry in frame['result']['values']] == [hashed(CLOUDFLARE)]
            assert asks(a1, CLOUDFLARE).startswith('secrets_pending'), 'a once grant covered a second call'
            assert not [grant for grant in world.grants() if grant['scope'] == 'once'
                        and grant['request'] == request['id']], 'a once grant outlived its call'
        world.check('a once grant covers one call', once)

        def project():
            world.reset()
            world.policy(**visible)
            a1.call('secret_request', {'references': [NPM], 'wait_ms': 300})
            request = world.request_of(a1)
            too_long = world.owner('secret_decide', {'request': request['id'], 'allow': True, 'scope': 'project',
                                                     'minutes': 7 * 24 * 60 + 1}, error=True)
            assert too_long, too_long
            decided = world.owner('secret_decide', {'request': request['id'], 'allow': True, 'scope': 'project',
                                                    'minutes': 5})
            [grant] = [grant for grant in world.grants() if grant['id'] == decided['grant']]
            assert grant['subject']['kind'] == 'project' and grant['subject']['name'] == 'alpha', grant
            assert grant['expires_ms'] - grant['created_ms'] == 5 * MINUTE_MS, grant
            answer = revealed(a2, NPM)
            assert answer['granted'] == {'by': 'grant', 'grant': grant['id']}, answer
            assert answer['values'][0]['sha256'] == hashed(NPM)
            assert asks(b1, NPM).startswith('secrets_pending'), 'a project grant reached another project'
            world.owner('secret_decide', {'request': world.request_of(b1)['id'], 'allow': False})
        world.check('a project grant covers its project\'s agents for its minutes', project)

        def always():
            world.reset()
            world.policy(**visible)
            a1.call('secret_request', {'references': [KUBE], 'wait_ms': 300})
            request, decided = decide(a1, scope='always')
            app = world.owner('secret_policy')['app']
            [entry] = app['allow']
            assert entry['item'] in (KUBE, 'test://Agents/k8s', 'test://v-agents/i-kube/config',
                                     'test://v-agents/i-kube'), entry
            assert entry['projects'] == ['alpha'], entry
            answer = revealed(a2, KUBE)
            assert answer['granted'] == {'by': 'allow'}, answer
            assert answer['values'][0]['sha256'] == hashed(KUBE)
            assert asks(b1, KUBE).startswith('secrets_pending'), 'an allow entry reached another project'
            world.owner('secret_decide', {'request': world.request_of(b1)['id'], 'allow': False})
            world.policy(**visible)
            assert asks(a2, KUBE).startswith('secrets_pending'), 'a removed allow entry still reads'
        world.check('an always decision is an allow entry for the item and project, removed in the policy',
                    always)

        def revoke():
            world.reset()
            world.policy(**visible)
            a1.call('secret_request', {'references': [GITHUB], 'wait_ms': 300})
            _, mine = decide(a1)
            b1.call('secret_request', {'references': [GITHUB], 'wait_ms': 300})
            _, theirs = decide(b1)
            assert [grant['id'] for grant in world.grants(a1)] == [mine['grant']]
            assert [grant['id'] for grant in world.grants(b1)] == [theirs['grant']]
            assert b1.call('secret_revoke', {'grant': mine['grant']}, error=True)
            assert revealed(a1, GITHUB)['granted']['by'] == 'grant'
            a1.call('secret_revoke', {'grant': mine['grant']})
            assert asks(a1, GITHUB).startswith('secrets_pending'), 'a revoked grant still reads'
            world.owner('secret_revoke', {'grant': theirs['grant']})
            assert asks(b1, GITHUB).startswith('secrets_pending')
            assert world.grants() == []
        world.check('the owner, or the agent whose grant it is, revokes it; another agent cannot', revoke)

        def who_decides():
            world.reset()
            world.policy(**visible)
            a1.call('secret_request', {'references': [GITHUB], 'wait_ms': 300})
            request = world.request_of(a1)
            for method, params in (('secret_decide', {'request': request['id'], 'allow': True}),
                                   ('secret_requests', {}), ('secret_audit', {}), ('secret_policy', {}),
                                   ('secret_policy_set', {'policy': {'yolo': True}})):
                assert a1.call(method, params, error=True), method
                assert world.script(method, params).get('error'), method
            assert world.owner('secret_policy')['effective']['yolo'] is False
            assert [open_request['id'] for open_request in world.requests()] == [request['id']]
            # Another agent cannot wait on it, or learn the decision.
            stolen = b1.receive(b1.send('secret_request', {'references': [GITHUB], 'request': request['id'],
                                                           'wait_ms': 300}))
            assert (stolen.get('error') or '').startswith('secrets_not_found'), stolen
            world.owner('secret_decide', {'request': request['id'], 'allow': True, 'scope': 'once'})
            stolen = b1.receive(b1.send('secret_reveal', {'references': [GITHUB], 'request': request['id'],
                                                          'wait_ms': 300}))
            assert (stolen.get('error') or '').startswith('secrets_not_found'), world.redact(stolen)
        world.check('only the owner decides, not an agent or a script; no agent uses another\'s request',
                    who_decides)

        def yolo():
            world.reset()
            world.policy(yolo=True)
            assert a1.call('secret_search', {'query': 'github'})['items'] == [], 'YOLO widened visibility'
            assert asks(b1, CLOUDFLARE).startswith('secrets_not_found')
            world.policy(yolo=True, **visible)
            answer = revealed(b1, CLOUDFLARE)
            assert answer['granted'] == {'by': 'yolo'}, answer
            assert answer['values'][0]['sha256'] == hashed(CLOUDFLARE)
            assert a1.call('secret_request', {'references': [NPM]})['granted'] == {'by': 'yolo'}
            assert asks(b1, BANK).startswith('secrets_not_found'), 'YOLO reached a vault agents do not see'
            assert world.requests() == []
            assert a1.call('secret_status')['yolo'] is True
            entry = next(entry for entry in world.audit() if entry['action'] == 'reveal' and entry['outcome'] == 'ok')
            assert entry['granted'] == {'by': 'yolo'} and entry['actor']['conversation_key'] == b1.key, entry
        world.check('YOLO grants every request at once, in the visible vaults only, audited', yolo)

        def owner_reveal():
            world.reset()
            world.policy(**visible)
            answer = world.owner('secret_reveal', {'references': [GITHUB]})
            assert answer['granted'] == {'by': 'owner'}, world.redact(answer)
            assert sha(answer['values'][0]['value']) == hashed(GITHUB)
            assert world.requests() == []
            entry = next(entry for entry in world.audit() if entry['action'] == 'reveal' and entry['outcome'] == 'ok')
            assert entry['actor'] == {'kind': 'owner'} and entry['granted'] == {'by': 'owner'}, entry
            # A vault agents do not see: a card for the owner, or any_vault.
            hidden = world.owner('secret_reveal', {'references': [BANK], 'wait_ms': 300}, error=True)
            assert hidden.startswith('secrets_pending'), hidden
            [request] = world.requests()
            assert request['requester'] == {'kind': 'owner'} and request['scopes'] == ['once'], request
            world.owner('secret_decide', {'request': request['id'], 'allow': False})
            answer = world.owner('secret_reveal', {'references': [BANK], 'any_vault': True})
            assert answer['granted'] == {'by': 'any_vault'}, world.redact(answer)
            assert sha(answer['values'][0]['value']) == hashed(BANK)
            assert a1.call('secret_reveal', {'references': [BANK], 'any_vault': True, 'wait_ms': 300},
                           error=True).startswith(('secrets_not_found', 'owner_only')), 'an agent used any_vault'
            refused = world.script('secret_reveal', {'references': [GITHUB]})
            assert refused.get('error') and 'result' not in refused, world.redact(refused)
        world.check("the owner's reveal needs no card in agents' vaults and any_vault elsewhere; "
                    "a script's is refused", owner_reveal)

        def limits():
            world.reset()
            world.policy(**visible)
            nine = [GITHUB, NPM, KUBE, CLOUDFLARE, 'test://Agents/CI%2FCD', 'test://Agents/Deploy key/private_key',
                    'test://Agents/Too big', 'test://v-agents/i-github', 'test://v-agents/i-npm/token']
            assert a1.call('secret_request', {'references': nine, 'wait_ms': 300}, error=True)
            assert world.requests() == []
            a1.call('secret_request', {'references': [GITHUB], 'reason': 'r' * 300, 'command': ['x' * 300],
                                       'wait_ms': 300})
            request = world.request_of(a1)
            assert len(request['reason']) <= 200 and len(request['command']) <= 200, request
            world.owner('secret_decide', {'request': request['id'], 'allow': True, 'scope': 'once'})
            refused = a1.call('secret_reveal', {'references': ['test://Agents/Too big'], 'wait_ms': 300},
                              error=True)
            assert refused.startswith(('secrets_too_large', 'secrets_pending')), refused
            entry = next(entry for entry in world.audit() if entry.get('reason'))
            assert len(entry['reason']) <= 200, entry
        world.check('at most 8 references; reasons and commands cut to 200 characters', limits)

        def restart():
            world.reset()
            world.policy(**visible)
            a1.call('secret_request', {'references': [GITHUB], 'wait_ms': 300})
            _, kept = decide(a1)
            asked = a2.call('secret_request', {'references': [GITHUB], 'wait_ms': 300})
            grants = world.state / 'secrets' / 'grants.json'
            assert grants.stat().st_mode & 0o077 == 0, 'grants.json is not private'
            world.restart()
            assert world.requests() == [], 'an open request outlived the worker'
            frame = a2.receive(a2.send('secret_request', {'references': [GITHUB], 'request': asked['request'],
                                                          'wait_ms': 300}))
            # Gone with the worker: expired, never not found.
            assert (frame.get('error') or '').startswith('secrets_expired') \
                or (frame.get('result') or {}).get('state') == 'expired', frame
            assert [grant['id'] for grant in world.grants()] == [kept['grant']]
            assert revealed(a1, GITHUB)['granted'] == {'by': 'grant', 'grant': kept['grant']}
        world.check('grants outlive a worker restart; open requests end as expired', restart)

        def new_conversation():
            world.reset()
            world.policy(**visible)
            a1.call('secret_request', {'references': [GITHUB], 'wait_ms': 300})
            _, decided = decide(a1)
            before = a1.key
            a1.new_conversation(f'a1-cleared-{world.root.name}')
            wait(lambda: a1.key != before, 'the worker did not take the new conversation', timeout=30)
            assert asks(a1, GITHUB).startswith('secrets_pending'), 'a new conversation kept the old grant'
            [grant] = world.grants()
            assert grant['id'] == decided['grant'] and grant['subject']['key'] == before, grant
        world.check('a new conversation in the same process (/clear) has no grant', new_conversation)

        def first_named():
            c1 = world.agent('c1', 'alpha', session='')
            unnamed = c1.key
            world.reset()
            world.policy(**visible)
            c1.call('secret_request', {'references': [GITHUB], 'wait_ms': 300})
            _, decided = decide(c1)
            c1.new_conversation(f'c1-named-{world.root.name}')
            wait(lambda: c1.key != unnamed, 'the provider did not name the conversation', timeout=30)
            assert revealed(c1, GITHUB)['granted'] == {'by': 'grant', 'grant': decided['grant']}
            [grant] = world.grants()
            assert grant['subject'] == {'kind': 'conversation', 'key': c1.key}, grant
        world.check('a session grant follows its process to the conversation the provider names', first_named)

        def provider_down():
            world.reset()
            world.policy(**visible)
            (world.vault / 'hold').write_text('')
            try:
                for pid in world.plugins(str(world.vault) + '\0'):
                    os.kill(pid, signal.SIGTERM)
                wait(lambda: 'secrets-test' not in [service['name'] for service in
                                                     world.owner('services')['services']],
                     'the stand-in did not stop', timeout=30)
                many = [GITHUB, NPM, KUBE, CLOUDFLARE, 'test://Agents/CI%2FCD',
                        'test://Agents/Deploy key/private_key', 'test://v-agents/i-github',
                        'test://v-agents/i-npm/token']
                started = time.monotonic()
                waiting = a1.send('secret_request', {'references': many, 'wait_ms': 300})
                time.sleep(2)  # sleep-ok: the provider down a while before the worker is asked
                quick = time.monotonic()
                world.owner('secret_status')
                assert time.monotonic() - quick < 5, 'the worker stalled while a provider was down'
                frame = a1.receive(waiting, timeout=200)
                took = time.monotonic() - started
                assert (frame.get('error') or '').startswith('secrets_unavailable'), frame
                assert took < 60, f'resolving 8 references with no provider took {took:.0f} s'
            finally:
                (world.vault / 'hold').unlink(missing_ok=True)
                wait(lambda: (world.vault / 'ready').exists(), 'the stand-in did not come back', timeout=60)
        world.check('with the provider down, a call naming 8 references fails within one wait, '
                    'and the worker keeps answering', provider_down)

        def locked():
            world.reset()
            world.policy(**visible)
            fake.set_state(world.vault, 'locked')
            try:
                frame = a1.receive(a1.send('secret_search', {'query': 'github'}))
                assert (frame.get('error') or '').startswith('secrets_locked') or \
                    frame.get('result', {}).get('items') == [], frame
                refused = a1.call('secret_request', {'references': [GITHUB], 'wait_ms': 300}, error=True)
                assert refused.startswith('secrets_locked'), refused
                assert world.requests() == []
                status = world.owner('secret_status')
                assert next(provider for provider in status['providers'])['status']['state'] == 'locked', status
            finally:
                fake.set_state(world.vault, 'ready')
        world.check('a locked provider is locked for agents and in status', locked)

        def project_expired():
            world.reset()
            world.policy(**visible)
            # For an item no other check reads, left to end on its own.
            a1.call('secret_request', {'references': [SLASH], 'wait_ms': 300})
            decided = world.owner('secret_decide', {'request': world.request_of(a1)['id'], 'allow': True,
                                                    'scope': 'project', 'minutes': 1})
            [grant] = [grant for grant in world.grants() if grant['id'] == decided['grant']]
            wait(lambda: time.time() * 1000 > grant['expires_ms'] + 300, 'time stands still', timeout=30, every=.1)
            refused = asks(a2, SLASH)
            assert refused.startswith('secrets_pending'), f'a project grant outlived its minutes: {refused}'
            # The worker's upkeep, once a minute and at start, last ran at the restart above: the
            # grant is still stored, so the call itself refused it.
            stored = json.loads((world.state / 'secrets' / 'grants.json').read_text())['grants']
            assert grant['id'] in [stored_grant['id'] for stored_grant in stored], \
                'the upkeep pruned the grant before the call: the call was not checked'
            assert grant['id'] not in [listed['id'] for listed in world.owner('secret_grants')['grants']]
            # The upkeep at the next start prunes and audits it.
            world.restart()
            wait(lambda: grant['id'] not in [stored_grant['id'] for stored_grant in
                                             json.loads((world.state / 'secrets' / 'grants.json').read_text())['grants']],
                 'an expired grant was not pruned', timeout=30, every=.2)
            wait(lambda: any(entry['action'] == 'expire' and entry.get('granted') ==
                             {'by': 'grant', 'grant': grant['id']} for entry in world.audit()),
                 'a grant ran out unaudited', timeout=30, every=.2)
        world.check('a project grant ends after its minutes and is pruned', project_expired)

        def audit():
            entries = world.audit(limit=1000)
            actions = {entry['action'] for entry in entries}
            assert {'request', 'allow', 'deny', 'reveal', 'revoke', 'policy'} <= actions, actions
            assert [entry['seq'] for entry in entries] == sorted((entry['seq'] for entry in entries), reverse=True)
            first = world.owner('secret_audit', {'limit': 2})
            assert len(first['entries']) == 2 and first['more'] is True, first
            older = world.owner('secret_audit', {'before': first['entries'][-1]['seq'], 'limit': 2})
            assert older['entries'][0]['seq'] < first['entries'][-1]['seq'], older
            agents = [entry for entry in entries if entry['actor'].get('kind') == 'agent']
            assert {entry['actor']['conversation_key'] for entry in agents} >= {a1.key, b1.key}, agents
            assert any(entry['actor'].get('project') == 'alpha' for entry in agents)
            assert not any('gh release' in json.dumps(entry) for entry in entries), 'a command reached the audit'
            assert any(entry.get('reason') == 'publish v1.2' for entry in entries)
            path = world.state / 'secrets' / 'audit.jsonl'
            assert path.stat().st_mode & 0o077 == 0, 'audit.jsonl is not private'
            assert world.leaks() == [], world.leaks()
        world.check('the audit records each step newest first, pages, and holds no value; nothing else does',
                    audit)

        def events():
            world.reset()
            world.policy(**visible)
            listener = owned_worker.Control(world.env, 'secrets-events')
            listener.call('subscribe', {'topics': ['secrets']})
            a1.call('secret_request', {'references': [GITHUB], 'wait_ms': 300})
            changed = set()

            def heard():
                import select
                while select.select([listener.socket], [], [], .1)[0]:
                    chunk = listener.socket.recv(1 << 20)
                    if not chunk:
                        break
                    listener.buffer.extend(chunk)
                while b'\n' in listener.buffer:
                    line, _, rest = listener.buffer.partition(b'\n')
                    listener.buffer = bytearray(rest)
                    frame = json.loads(line)
                    if frame.get('type') == 'event' and frame['event'].get('kind') == 'secrets':
                        changed.update(frame['event']['changed'])
                return 'requests' in changed
            wait(heard, 'no secrets event for a new request', timeout=15)
            decide(a1)
            wait(lambda: heard() and 'grants' in changed, f'no grants event: {changed}', timeout=15)
            listener.close()
        world.check('the secrets event names what changed', events)
        code = world.summary()
    finally:
        world.close()
    sys.exit(code)


if __name__ == '__main__':
    main()
