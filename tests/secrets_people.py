#!/usr/bin/env python3
"""Passwords the admin shares with people, on owned workers and the stand-in
password manager only (tests/stand_in_secrets.py, scheme `test`).

The admin (the test's login name) runs an owned worker that supervises the
stand-in. Ana and bea are people added by the real `vendetta people add`
(tests/people.py). With `sharing_set`, ana gets the Agents vault and the Team
wiki item of Shared, and her project pinebox the Bank item of Personal; bea
gets nothing. On the admin's link sockets, as each person's worker calls: ana
sees only the vaults she gets some of, with no account name, writable only
where given whole; searches, describes, and reveals reach nothing else, by name
or id, and an item's vault none of its other items; naming pinebox adds its
item; a save into an item's vault is `secrets_read_only`; the provider is told
whose call it is. Bea gets nothing, nor does a hello naming ana on bea's
socket. Unsharing applies to ana's next call on the same connection, and
sharing again too. The admin's audit names ana in each entry her calls made.
Ana's own worker lists the admin's provider with what she gets, which her
agents see, and searches and reveals through it; her audit and the admin's
both have the reveal. Removing ana removes her entries and her project's. No
value reaches a log or the admin's state. Never the owner's real password
manager.

Usage: tests/secrets_people.py
"""
import contextlib
import json
import os
from pathlib import Path
import shutil
import socket
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
import stand_in_secrets as fake  # noqa: E402
from fixtures import build, waiting  # noqa: E402
from people import ADMIN, People, raw, short_runtime  # noqa: E402

BINARY = build.BIN / 'vendetta'
# An agent's key on ana's worker, as her worker names it.
THEIR_KEY = 'vendetta:conversation:v1/6:claude/3:s-1'
def result(frame, what):
    assert 'result' in frame, f'{what}: {frame.get("error")}'
    return frame['result']


def error(frame, what):
    assert frame.get('error'), f'{what} answered: {sorted((frame.get("result") or {}).keys())}'
    return frame['error']


def main():
    assert BINARY.exists(), f'Build first: {build.BUILD}'
    scratch = Path(tempfile.mkdtemp(prefix='vendetta-secrets-people-'))
    runtime_dir = short_runtime('mxs-')
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(('TMUX', 'VENDETTA', 'PROTON_PASS'))
           and key != 'DBUS_SESSION_BUS_ADDRESS'}
    home = scratch / 'admin'
    env.update(XDG_STATE_HOME=str(home / 'state'), XDG_CONFIG_HOME=str(home / 'config'),
               XDG_RUNTIME_DIR=str(runtime_dir))
    (home / 'state/vendetta').mkdir(parents=True, mode=0o700)
    (home / 'state').chmod(0o700)
    vault = scratch / 'vault'
    vault.mkdir()
    config = scratch / 'admin.toml'
    env['VENDETTA_CONFIG'] = str(config)
    tmux = runtime_dir / 'tmux.sock'
    config.write_text(owned_worker.tmux_table(tmux) + fake.table(vault) + '\n[people]\nmaster = false\n')
    people = People(scratch, BINARY, env, config)
    links = people.links()
    github = fake.value('test://Agents/GitHub PAT')
    admin_log = scratch / 'admin.log'
    with contextlib.ExitStack() as stack:
        stack.callback(people.stop)
        stack.enter_context(owned_worker.worker(BINARY, tmux, config, env, admin_log))
        admin = owned_worker.Control(env, 'secrets-people-test')
        waiting.wait(lambda: (vault / 'ready').exists(), 'the stand-in started')
        # The owner trusts the stand-in, as any provider but the shipped one needs.
        pending = waiting.wait(lambda: admin.call('secret_policy').get('config_pending'),
                               'the stand-in waits for confirmation')
        admin.call('secret_policy_confirm', {'hash': pending['hash']})
        people.add('ana', 'Ana')
        people.add('bea', 'Bea')

        def share(to, what, on=True):
            return admin.call('sharing_set', {'to': to, 'what': what, 'on': on})
        share('person:ana', 'vault:test://Agents')
        # Items by id until the catalog maps titles to ids (sent to the core).
        share('person:ana', 'item:test://Shared/i-wiki')
        # Ana's container project, as `vendetta machine project add` lists it (no container
        # runs): the admin's link reads it from her worker's `projects`.
        pinebox = scratch / 'pinebox'
        pinebox.mkdir()
        owned_worker.container_projects(people.env_of('ana'), {'pinebox': pinebox})

        def share_pinebox():
            frame = admin.receive(admin.send('sharing_set', {
                'to': 'project:ana/pinebox', 'what': 'item:test://Personal/i-bank', 'on': True}), 30)
            return 'result' in frame or not frame['error'].startswith('sharing_unknown')
        waiting.wait(share_pinebox, 'the admin\'s link lists ana\'s pinebox', timeout=60)
        entries = people.store()['entries']
        for entry in ({'to': 'person:ana', 'what': 'vault:test://v-agents'},
                      {'to': 'person:ana', 'what': 'item:test://v-shared/i-wiki'},
                      {'to': 'project:ana/pinebox', 'what': 'item:test://v-personal/i-bank'}):
            assert entry in entries, entries
        print('PASS sharing_set keeps ana\'s vault and items, and her project\'s item, by the provider\'s ids')

        for name in ('ana', 'bea'):
            waiting.wait(lambda: (links / ADMIN / f'{name}.sock').exists(), f'the admin serves {name}\'s link')
        ana, ana_link = raw(links / ADMIN / 'ana.sock', 'ana')
        stack.callback(ana_link.close)

        status = result(ana('admin_secret_status'), 'ana\'s status')
        assert [p['scheme'] for p in status['providers']] == ['test'], status
        seen = status['providers'][0]['status']
        assert 'account' not in seen and seen['name'] == 'Fixture Vault' and seen['state'] == 'ready', seen
        assert seen['vaults'] == [{'id': 'v-agents', 'name': 'Agents', 'writable': True},
                                  {'id': 'v-shared', 'name': 'Shared', 'writable': False}], seen
        in_pinebox = result(ana('admin_secret_status', {'project': 'pinebox'}), 'status in pinebox')
        assert [v['id'] for v in in_pinebox['providers'][0]['status']['vaults']] == \
            ['v-agents', 'v-personal', 'v-shared'], in_pinebox
        assert error(ana('admin_secret_status', {'project': '../x'}), 'a bad project').startswith('secrets_denied')
        print('PASS ana sees the vaults she gets some of, writable only where given whole, no account; '
              'her project adds its own')

        def search(query, vaults=None, project=None):
            args = {'scheme': 'test', 'query': query, 'limit': 50}
            if vaults is not None:
                args['vaults'] = vaults
            if project:
                args['project'] = project
            return [item['title'] for item in result(ana('admin_secret_search', args), f'search {query}')['items']]
        assert search('github') == ['GitHub PAT']
        assert search('bank') == [] and search('', ['v-personal']) == []
        assert set(search('')) >= {'GitHub PAT', 'Team wiki'} and 'Bank' not in search('')
        assert search('', ['v-personal'], 'pinebox') == ['Bank']
        print('PASS her searches reach only what she gets, an item\'s vault only that item; her project its own')

        def describe(reference):
            return ana('admin_secret_describe', {'scheme': 'test', 'reference': reference})
        described = result(describe('test://Agents/GitHub PAT'), 'describe GitHub PAT')
        assert described['item']['id'] == 'i-github' and described['field'] == 'password', described
        for other in ('test://Personal/Bank', 'test://v-personal/i-bank', 'test://Twin/Token'):
            assert error(describe(other), other).startswith('secrets_not_found'), other
        assert result(describe('test://Shared/Team wiki'), 'describe Team wiki')['item']['id'] == 'i-wiki'
        in_pinebox = ana('admin_secret_describe', {'scheme': 'test', 'reference': 'test://Personal/Telegram bot',
                                                   'project': 'pinebox'})
        assert error(in_pinebox, 'Telegram bot in pinebox').startswith('secrets_not_found'), \
            'an item\'s vault gave another of its items'
        print('PASS a reference outside her vaults is not found, by name or id, and its vault never asked')

        def reveal(vault_id, item, reason='publish v1.2', project=None):
            return ana('admin_secret_reveal', {
                'scheme': 'test', 'vault': vault_id, 'item': item, 'field': 'password', 'reason': reason,
                **({'project': project} if project else {}),
                'context': {'actor': {'kind': 'agent', 'conversation_key': THEIR_KEY, 'title': 'Release',
                                      'project': 'shop', 'person': 'admin'},
                            'granted': {'by': 'grant', 'grant': 'g1'}, 'program': '/usr/bin/gh'}})
        assert result(reveal('v-agents', 'i-github'), 'reveal GitHub PAT')['value'] == github, \
            'the revealed value is not the item\'s'
        assert error(reveal('v-personal', 'i-bank'), 'reveal Bank').startswith('secrets_not_found')
        told = [call['args'].get('reason') for call in fake.calls(vault, 'reveal')]
        assert told == ['Shared with ana: publish v1.2'], told
        assert result(reveal('v-personal', 'i-bank', project='pinebox'), 'reveal Bank in pinebox')['value'] == \
            fake.value('test://Personal/Bank'), 'not the item\'s value'
        print('PASS she reveals only what she gets, her project\'s item only there; the provider is told whose call')

        def save(vault_id, title):
            return ana('admin_secret_save', {
                'scheme': 'test', 'vault': vault_id, 'title': title, 'reason': 'minted',
                'fields': {'password': 'vt-fixture-saved-Ns3Pq8Wd1Lk6'}})
        assert error(save('v-shared', 'Wiki token'), 'save to an item\'s vault').startswith('secrets_read_only')
        assert error(save('v-personal', 'Mine'), 'save to Personal').startswith('secrets_not_found')
        saved = result(save('v-agents', 'CI token'), 'save to Agents')
        assert saved['item']['vault']['id'] == 'v-agents' and saved['item']['title'] == 'CI token', saved
        assert [call['args']['vault'] for call in fake.calls(vault, 'save')] == ['v-agents']
        print('PASS she saves only into a vault given whole')

        bea, bea_link = raw(links / ADMIN / 'bea.sock', 'bea')
        stack.callback(bea_link.close)
        assert result(bea('admin_secret_status'), 'bea\'s status') == {'providers': []}
        assert error(bea('admin_secret_reveal', {'scheme': 'test', 'vault': 'v-agents', 'item': 'i-github',
                                                 'field': 'password', 'reason': ''}), 'bea\'s reveal'
                     ).startswith('secrets_not_found')
        with socket.socket(socket.AF_UNIX) as posing:
            posing.settimeout(30)
            posing.connect(str(links / ADMIN / 'bea.sock'))
            posing.sendall((json.dumps({'type': 'request', 'id': 1, 'method': 'hello', 'params': {
                'plugin': 'peer:ana', 'protocol': 1}}) + '\n').encode())
            said = posing.makefile().readline()
            assert said == '', f'bea\'s socket called as ana said {said[:80]!r}'
        print('PASS bea, sharing nothing, gets nothing, nor does a hello naming ana on her socket')

        share('person:ana', 'vault:test://Agents', False)
        assert error(reveal('v-agents', 'i-github'), 'reveal after unsharing').startswith('secrets_not_found')
        assert error(save('v-agents', 'Second'), 'save after unsharing').startswith('secrets_not_found')
        status = result(ana('admin_secret_status'), 'status after unsharing')
        assert [v['id'] for v in status['providers'][0]['status']['vaults']] == ['v-shared'], status
        share('person:ana', 'vault:test://Agents')
        assert result(reveal('v-agents', 'i-github'), 'reveal after sharing again')['value'] == github
        print('PASS unsharing and sharing again apply to her next call on the same link')

        def audit(control, limit=50):
            return result(control.receive(control.send('secret_audit', {'limit': limit}), 30),
                          'secret_audit').get('entries') or []
        mine = [entry for entry in audit(admin) if entry.get('person') == 'ana']
        assert {entry['action'] for entry in mine} >= {'reveal', 'save'}, mine
        revealed = next(entry for entry in mine if entry['action'] == 'reveal' and entry['outcome'] == 'ok')
        assert revealed['actor']['person'] == 'ana' and revealed['actor']['title'] == 'Release', revealed
        assert revealed['actor']['conversation_key'] == 'vendetta:peer:v1/3:ana/' + str(len(THEIR_KEY)) + ':' + THEIR_KEY, revealed
        assert revealed['program'] == 'gh' and revealed['items'][0]['title'] == 'GitHub PAT', revealed
        print('PASS the admin\'s audit has ana\'s reveals and saves, with her name and her agent as hers')

        ana_worker = owned_worker.Control(people.env_of('ana'), 'secrets-people-ana')
        waiting.wait(lambda: any(p['name'] == ADMIN and p['state'] == 'linked'
                                 for p in ana_worker.call('people')['people']), 'ana linked to the admin')

        def ana_status():
            frame = ana_worker.receive(ana_worker.send('secret_status', {}), 30)
            return [p for p in (result(frame, 'ana\'s secret_status').get('providers') or [])
                    if p.get('plugin') == 'admin']
        listed = waiting.wait(ana_status, 'ana\'s worker lists the admin\'s provider')
        assert [p['scheme'] for p in listed] == ['test'], listed
        assert [v['id'] for v in listed[0]['status']['vaults']] == ['v-agents', 'v-shared'], listed
        assert listed[0]['agent_vaults'] == ['v-agents', 'v-shared'] and 'account' not in listed[0]['status'], listed
        print('PASS ana\'s worker lists the admin\'s provider with what she gets, seen by her agents')

        def ana_search(query):
            frame = ana_worker.receive(ana_worker.send('secret_search', {'query': query}), 60)
            return {found['item']['title'] for found in result(frame, f'ana\'s search for {query}')['items']}
        assert ana_search('GitHub') == {'GitHub PAT'}
        assert ana_search('Bank') == set() and ana_search('wiki') == {'Team wiki'}
        before = len(fake.calls(vault, 'reveal'))
        frame = ana_worker.receive(ana_worker.send('secret_reveal', {
            'references': ['test://Agents/GitHub PAT'], 'reason': 'from her worker'}), 90)
        assert result(frame, 'ana\'s reveal')['values'][0]['value'] == github, 'not the item\'s value'
        told = [call['args'].get('reason') for call in fake.calls(vault, 'reveal')][before:]
        assert told == ['Shared with ana: from her worker'], told
        frame = ana_worker.receive(ana_worker.send('secret_reveal', {
            'references': ['test://Personal/Bank'], 'any_vault': True}), 90)
        assert error(frame, 'ana\'s reveal of Bank').startswith('secrets_not_found'), frame
        theirs = [entry for entry in audit(ana_worker) if entry['action'] == 'reveal']
        assert any(entry['outcome'] == 'ok' and entry['items'][0]['title'] == 'GitHub PAT'
                   and 'person' not in entry for entry in theirs), theirs
        waiting.wait(lambda: any(entry.get('person') == 'ana' and entry['actor'] == {'kind': 'owner'}
                                 and entry['action'] == 'reveal' for entry in audit(admin)),
                     'the admin\'s audit has ana\'s own reveal')
        print('PASS ana\'s worker searches and reveals with the admin\'s provider; both audits have it')

        people.remove('ana')
        left = [e for e in people.store()['entries'] if e['to'] in ('person:ana',) or e['to'].startswith('project:ana/')]
        assert not left, left
        print('PASS removing ana removes her entries and her project\'s')

        found = fake.leaks([admin_log, people.state, people.base / 'units'],
                           {**fake.values(), 'saved': 'vt-fixture-saved-Ns3Pq8Wd1Lk6'})
        assert not found, f'values in files: {found}'
        print('PASS no value in a log or the admin\'s state')
    shutil.rmtree(scratch, ignore_errors=True)
    shutil.rmtree(runtime_dir, ignore_errors=True)


if __name__ == '__main__':
    main()
