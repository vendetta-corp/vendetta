#!/usr/bin/env python3
"""Config references to secrets end to end, on an owned worker with the
stand-in password manager (tests/stand_in_secrets.py).

The real ntfy plugin reads its token as `{ secret = "test://Personal/ntfy" }`
and posts to a loopback stand-in ntfy server; a scripted plugin, `reader`,
asks `secret_config` for the references its own table names and records
each answer's hash, never the value. Checks: a reference waits for the
owner's confirmation and alerts them; only the owner confirms, with the hash
they were shown; once confirmed the plugin gets the value and ntfy sends it;
a plugin reads only what its own table names; a changed reference waits again;
a confirmed config reads silently after a restart; config's `[secrets]`
loosening waits and tightening does not; a provider not up yet is waited for,
then `secrets_unavailable`; a locked or signed-out one says so; config reads
are audited as the plugin's; removing an allow entry's projects or field or
widening to every vault loosens; a plugin with several references starts
within one wait while the provider is down; and nothing in the worker's state
or logs holds a value.

Usage: tests/secrets_config.py
"""
import http.server
import json
import os
from pathlib import Path
import signal
import sys
import threading
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import secrets_world  # noqa: E402
from secrets_world import sha, wait  # noqa: E402
from fixtures import waiting  # noqa: E402
import stand_in_secrets as fake  # noqa: E402

NTFY_REF = 'test://Personal/ntfy'
BANK_REF = 'test://Personal/Bank'
TELEGRAM_REF = 'test://Personal/Telegram bot'

class Ntfy:
    """A loopback stand-in ntfy server: each POST's Authorization header's hash."""

    def __init__(self):
        self.posts, self.lock = [], threading.Lock()
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def do_POST(self):
                self.rfile.read(int(self.headers.get('Content-Length', 0)))
                with outer.lock:
                    outer.posts.append(sha(self.headers.get('Authorization', '')))
                self.send_response(200)
                self.send_header('Content-Length', '0')
                self.end_headers()

        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.port = self.server.server_port

    def authorizations(self):
        with self.lock:
            return list(self.posts)


# How long a plugin's credential lookup waits (crates/credentials), 8 s, shortened for the
# owned worker's plugins.
LOOKUP = 3


def main():
    ntfy = Ntfy()
    world = secrets_world.World('secrets-config')
    world.env['VENDETTA_NTFY_ALLOW_LOCAL_HTTP'] = '1'
    world.env['VENDETTA_TEST_CREDENTIAL_TIMEOUT_MS'] = str(LOOKUP * 1000)
    reader = secrets_world.PluginCaller(world, 'reader')
    ntfy_table = (f'\n[plugins.ntfy]\nurl = "http://127.0.0.1:{ntfy.port}/owned-topic"\n'
                  f'token = {{ secret = "{NTFY_REF}" }}\n')
    notify = [str(secrets_world.BINARY), '--socket', str(world.root / 'tmux.sock'), '--config',
              str(world.config), 'notify']

    def notify_test():
        import subprocess
        return subprocess.run([*notify, 'test'], env=world.env, capture_output=True, text=True, timeout=60)

    def ntfy_token():
        return sha('Bearer ' + fake.value(NTFY_REF))

    def confirm():
        pending = world.owner('secret_policy').get('config_pending')
        assert pending, 'nothing waits for confirmation'
        world.owner('secret_policy_confirm', {'hash': pending['hash']})
        assert not world.owner('secret_policy').get('config_pending'), 'confirming left it pending'

    def restart_ntfy():
        """Restarts the owned worker's ntfy plugin, found among its own descendants alone."""
        ours = str(secrets_world.BINARY.parent / 'vendetta-ntfy')
        [old] = wait(lambda: world.plugins(ours), 'the owned ntfy plugin is not running', timeout=30)
        os.kill(old, signal.SIGTERM)
        wait(lambda: [pid for pid in world.plugins(ours) if pid != old], 'ntfy did not come back', timeout=60)

    try:
        # The owner trusts the stand-in first; the references come after.
        world.start()
        world.owner('subscribe', {'topics': ['notifications']})
        world.write_config(ntfy_table + reader.table(token=BANK_REF))
        reader.wait_started()
        agent = world.agent('config-agent', 'alpha')

        def waits_for_confirmation():
            answer = reader.config(BANK_REF)
            assert answer.get('error', '').startswith('secrets_pending'), world.redact(answer)
            view = world.owner('secret_policy')
            pending = view.get('config_pending')
            assert pending and pending['hash'], view
            named = {(ref['plugin'], tuple(ref['path']), ref['reference'], ref['new'])
                     for ref in pending['references']}
            assert ('reader', ('token',), BANK_REF, True) in named, named
            assert ('ntfy', ('token',), NTFY_REF, True) in named, named
            failed = notify_test()
            assert failed.returncode != 0 and not ntfy.authorizations(), (failed.stdout, failed.stderr)
            alerted = wait(lambda: [note for note in world.owner('notifications')['notifications']
                                    if 'secret' in json.dumps(note).lower()],
                           'the owner was not alerted to a reference waiting for confirmation', timeout=20)
            assert fake.value(BANK_REF) not in json.dumps(alerted)
            assert not fake.calls(world.vault, 'reveal'), 'a value was read before confirmation'
        world.check('a config reference waits for the owner to confirm it, and alerts them', waits_for_confirmation)

        def only_the_owner_confirms():
            pending = world.owner('secret_policy')['config_pending']
            refused = world.script('secret_policy_confirm', {'hash': pending['hash']})
            assert refused.get('error'), refused
            assert agent.call('secret_policy_confirm', {'hash': pending['hash']}, error=True)
            stale = world.owner('secret_policy_confirm', {'hash': 'stale' + pending['hash']}, error=True)
            assert 'changed' in stale, stale
            assert world.owner('secret_policy')['config_pending']['hash'] == pending['hash']
            assert reader.config(BANK_REF).get('error', '').startswith('secrets_pending')
        world.check('only the owner confirms, and only the config they were shown', only_the_owner_confirms)

        def confirmed_reads():
            confirm()
            answer = reader.config(BANK_REF)
            assert answer.get('sha256') == sha(fake.value(BANK_REF)), world.redact(answer)
            restart_ntfy()
            sent = wait(lambda: notify_test().returncode == 0, 'ntfy did not send once confirmed', timeout=60)
            assert sent and ntfy.authorizations()[-1] == ntfy_token(), 'ntfy sent another token'
            reveals = [call for call in fake.calls(world.vault, 'reveal') if call['args']['item'] == 'i-bank']
            assert reveals and all(call['caller']['kind'] == 'worker' for call in reveals), reveals
        world.check('once confirmed, the plugin reads the value and ntfy sends it', confirmed_reads)

        def own_table_only():
            for reference in (NTFY_REF, TELEGRAM_REF, 'test://Agents/GitHub PAT'):
                answer = reader.config(reference)
                assert answer.get('error') and 'sha256' not in answer, (reference, world.redact(answer))
            assert agent.call('secret_config', {'reference': BANK_REF}, error=True)
            assert world.owner('secret_config', {'reference': BANK_REF}, error=True)
            assert world.script('secret_config', {'reference': BANK_REF}).get('error')
        world.check('a plugin reads only what its own table names; nobody else calls secret_config',
                    own_table_only)

        def changed_reference_waits():
            before = reader.pid()
            world.write_config(ntfy_table + reader.table(token=TELEGRAM_REF))
            reader.wait_started(after=before)
            answer = wait(lambda: (lambda frame: frame if frame.get('error', '').startswith('secrets_pending')
                                   else None)(reader.config(TELEGRAM_REF)),
                          'the changed reference did not wait for confirmation', timeout=30)
            assert answer
            pending = world.owner('secret_policy')['config_pending']
            new = [(ref['plugin'], ref['reference']) for ref in pending['references'] if ref['new']]
            assert new == [('reader', TELEGRAM_REF)], new
            assert reader.config(BANK_REF).get('error'), 'a reference no longer named still reads'
            confirm()
            answer = reader.config(TELEGRAM_REF)
            assert answer.get('sha256') == sha(fake.value(TELEGRAM_REF)), world.redact(answer)
        world.check('pointing a plugin at another item waits for confirmation again', changed_reference_waits)

        def nested_path():
            before = reader.pid()
            world.write_config(ntfy_table + reader.table(token=TELEGRAM_REF, hooks=BANK_REF))
            reader.wait_started(after=before)
            pending = world.owner('secret_policy')['config_pending']
            paths = {tuple(ref['path']) for ref in pending['references'] if ref['new']}
            assert paths == {('hooks', 'deploy', 'secret')}, paths
            confirm()
            assert reader.config(BANK_REF).get('sha256') == sha(fake.value(BANK_REF))
        world.check('a reference deeper in a table is confirmed at its path', nested_path)

        def changed_command_waits():
            table = reader.table(token=TELEGRAM_REF, hooks=BANK_REF)
            moved = table.replace(f'"{reader.name}"]', f'"{reader.name}", "--moved"]')
            assert moved != table
            before = reader.pid()
            world.write_config(ntfy_table + moved)
            reader.wait_started(after=before)
            pending = wait(lambda: world.owner('secret_policy').get('config_pending'),
                           'a changed command did not wait for confirmation', timeout=30)
            changed = {ref['reference'] for ref in pending['references'] if ref['new']}
            assert changed == {TELEGRAM_REF, BANK_REF}, changed
            assert all(ref['command'] for ref in pending['references'] if ref['plugin'] == 'reader'), pending
            assert reader.config(TELEGRAM_REF).get('error', '').startswith('secrets_pending')
            confirm()
            assert reader.config(TELEGRAM_REF).get('sha256') == sha(fake.value(TELEGRAM_REF))
            # Back to the command later checks start from, once the plugin has restarted with it.
            before = reader.pid()
            world.write_config(ntfy_table + table)
            reader.wait_started(after=before)
            if world.owner('secret_policy').get('config_pending'):
                confirm()
            assert reader.config(TELEGRAM_REF).get('sha256') == sha(fake.value(TELEGRAM_REF))
        world.check("a reference is confirmed with its plugin's command: a changed command waits again",
                    changed_command_waits)

        def new_provider_waits():
            extra = world.root / 'vault-extra'
            current = world.config.read_text()
            world.config.write_text(current + fake.table(extra, plugin='extra-secrets', scheme='extra'))
            try:
                wait(lambda: (extra / 'ready').exists(), 'the second stand-in did not start', timeout=30)
                pending = wait(lambda: world.owner('secret_policy').get('config_pending'),
                               'a new provider did not wait for the owner', timeout=30)
                claims = [(claim['scheme'], claim['plugin']) for claim in pending['providers']]
                assert claims == [('extra', 'extra-secrets')], claims
                frame = world.control.receive(world.control.send('secret_search', {'query': 'github',
                                                                                   'scheme': 'extra'}))
                assert frame.get('error') or frame['result']['items'] == [], world.redact(frame)
                refused = world.owner('secret_reveal', {'references': ['extra://Agents/GitHub PAT'],
                                                        'any_vault': True}, error=True)
                assert refused.startswith('secrets_unavailable') and 'confirm' in refused, refused
                assert not fake.calls(extra), 'an unconfirmed provider was asked'
                confirm()
                found = world.owner('secret_search', {'query': 'github', 'scheme': 'extra'})['items']
                assert [entry['reference'] for entry in found] == ['extra://Agents/GitHub PAT'], found
            finally:
                world.config.write_text(current)
                wait(lambda: 'secrets-extra' not in [service['name'] for service in
                                                     world.owner('services')['services']],
                     'the second stand-in did not stop', timeout=30)
        world.check('a provider other than the shipped one waits for the owner before it is asked anything',
                    new_provider_waits)

        def restart_reads_silently():
            world.restart()
            world.owner('subscribe', {'topics': ['notifications']})
            reader.wait_started()
            assert not world.owner('secret_policy').get('config_pending')
            answer = reader.config(TELEGRAM_REF, wait_ms=20000)
            assert answer.get('sha256') == sha(fake.value(TELEGRAM_REF)), world.redact(answer)
            alerts = [note for note in world.owner('notifications')['notifications']
                      if 'secret' in json.dumps(note).lower()]
            assert not alerts, alerts
        world.check('a confirmed config reads silently after the worker restarts', restart_reads_silently)

        def policy_loosening_waits():
            base = ntfy_table + reader.table(token=TELEGRAM_REF, hooks=BANK_REF)
            world.write_config(base + '\n[secrets]\nyolo = true\nagent_vaults = ["test://Agents"]\n')
            view = wait(lambda: (lambda view: view if view.get('config_pending') else None)(
                world.owner('secret_policy')), 'loosening [secrets] did not wait', timeout=30)
            assert view['config_pending']['policy']['yolo'] is True, view
            assert view['effective']['yolo'] is False and not view['effective'].get('agent_vaults'), view
            assert agent.call('secret_status')['yolo'] is False
            assert agent.call('secret_search', {'query': 'github'})['items'] == []
            confirm()
            view = world.owner('secret_policy')
            assert view['effective']['yolo'] is True and view['effective']['agent_vaults'] == ['test://Agents']
            assert [found['reference'] for found in agent.call('secret_search', {'query': 'github'})['items']] \
                == ['test://Agents/GitHub PAT']
            world.write_config(base + '\n[secrets]\nagent_vaults = ["test://Agents"]\n')
            view = wait(lambda: (lambda view: view if view['effective']['yolo'] is False else None)(
                world.owner('secret_policy')), 'turning YOLO off did not apply at once', timeout=30)
            assert not view.get('config_pending'), view
            assert world.owner('secret_status')['yolo'] is False
        world.check("config's [secrets] loosening waits for confirmation and tightening applies at once",
                    policy_loosening_waits)

        def provider_not_up():
            (world.vault / 'hold').write_text('')
            try:
                for pid in world.plugins(str(world.vault) + '\0'):
                    os.kill(pid, signal.SIGTERM)
                wait(lambda: 'secrets-test' not in [service['name'] for service in
                                                     world.owner('services')['services']],
                     'the stand-in did not go', timeout=30)
                started = time.monotonic()
                gone = reader.config(BANK_REF, wait_ms=1500)
                assert gone.get('error', '').startswith('secrets_unavailable'), gone
                assert 1.2 < time.monotonic() - started < 15
                threading.Timer(1.5, lambda: (world.vault / 'hold').unlink(missing_ok=True)).start()
                answer = reader.config(BANK_REF, wait_ms=20000)
                assert answer.get('sha256') == sha(fake.value(BANK_REF)), \
                    world.redact(answer)
            finally:
                # The stand-in back and serving, whatever failed, so no later check confirms without it.
                (world.vault / 'hold').unlink(missing_ok=True)
                wait(lambda: (world.vault / 'ready').exists(), 'the stand-in did not come back', timeout=60)
        world.check('a provider not up yet is waited for, then secrets_unavailable', provider_not_up)

        settled = ntfy_table + reader.table(token=TELEGRAM_REF, hooks=BANK_REF)

        def secrets_table(agent_vaults, allow=()):
            lines = ['\n[secrets]', f'agent_vaults = {json.dumps(agent_vaults)}']
            for item, projects in allow:
                lines += ['[[secrets.allow]]', f'item = {json.dumps(item)}']
                if projects is not None:
                    lines.append(f'projects = {json.dumps(projects)}')
            return '\n'.join(lines) + '\n'

        def allowed(policy):
            return sorted((entry['item'], tuple(entry.get('projects', []))) for entry in policy.get('allow', []))

        def written(agent_vaults, allow=()):
            """Writes [secrets] and waits until the worker has read it: the
            effective policy or what waits shows it."""
            world.write_config(settled + secrets_table(agent_vaults, allow))
            want = (sorted(agent_vaults), sorted((item, tuple(projects or ())) for item, projects in allow))

            def read():
                view = world.owner('secret_policy')
                shown = (view.get('config_pending') or {}).get('policy') or view['config']
                return view if (sorted(shown.get('agent_vaults', [])), allowed(shown)) == want else None
            return wait(read, f'the worker did not read [secrets] {want}', timeout=30)

        def loosening_cases():
            world.reset()
            npm = 'test://Agents/npm/token'
            start = (['test://Agents'], [(npm, ['alpha'])])
            for label, agent_vaults, allow in (
                    ('an allow entry for every project', ['test://Agents'], [(npm, None)]),
                    ('an allow entry for every field', ['test://Agents'], [('test://Agents/npm', ['alpha'])]),
                    ('every vault', ['test://*'], [(npm, ['alpha'])])):
                view = written(*start)
                if view.get('config_pending'):
                    confirm()
                view = written(agent_vaults, allow)
                assert view.get('config_pending'), f'{label} did not wait for confirmation'
                effective = world.owner('secret_policy')['effective']
                assert effective['agent_vaults'] == ['test://Agents'] and allowed(effective) == \
                    [(npm, ('alpha',))], (label, effective)
            # A change that tightens one thing and loosens another: the
            # tightening at once, the loosening once confirmed.
            view = written(*start)
            if view.get('config_pending'):
                confirm()
            view = written(['test://Agents', 'test://Personal'])
            assert view.get('config_pending'), 'a new vault did not wait'
            effective = world.owner('secret_policy')['effective']
            assert effective['agent_vaults'] == ['test://Agents'] and allowed(effective) == [], effective
            confirm()
            written(['test://Agents'])
        world.check('removing an allow entry\'s projects or field, or widening to every vault, loosens; '
                    'a mixed change tightens at once', loosening_cases)

        def webhooks_provider_down():
            port = waiting.free_port()
            hooks = (('one', 'test://Agents/GitHub PAT'), ('two', 'test://Agents/Cloudflare deploy'),
                     ('three', 'test://Agents/CI%2FCD'), ('four', 'test://Agents/npm/token'))

            def webhooks(enabled):
                return (f'\n[plugins.webhooks]\nenabled = {str(enabled).lower()}\nlisten = "127.0.0.1:{port}"\n'
                        + ''.join(f'\n[plugins.webhooks.hooks.{name}]\nschedule = "hook-{name}"\n'
                                  f'secret = {{ secret = {json.dumps(reference)} }}\n' for name, reference in hooks))
            world.write_config(settled + webhooks(False))
            wait(lambda: world.owner('secret_policy').get('config_pending'), 'the hooks did not wait', timeout=30)
            confirm()
            (world.vault / 'hold').write_text('')
            try:
                for pid in world.plugins(str(world.vault) + '\0'):
                    os.kill(pid, signal.SIGTERM)
                wait(lambda: 'secrets-test' not in [service['name'] for service in
                                                     world.owner('services')['services']],
                     'the stand-in did not stop', timeout=30)
                logged = len(world.log.read_bytes())
                started = time.monotonic()
                world.write_config(settled + webhooks(True))
                wait(lambda: b'vendetta-webhooks: listening on' in world.log.read_bytes()[logged:],
                     'webhooks did not start with the provider down', timeout=150, every=.5)
                took = time.monotonic() - started
                # One lookup's wait: the first learns the provider is down, the rest fail at once.
                assert took < 2 * LOOKUP, f'4 hooks waited {took:.0f} s for a provider that is down'
                assert b'made no progress' not in world.log.read_bytes()[logged:], 'a heartbeat ran out'
            finally:
                (world.vault / 'hold').unlink(missing_ok=True)
                wait(lambda: (world.vault / 'ready').exists(), 'the stand-in did not come back', timeout=60)
                world.write_config(settled)
        world.check('with the provider down, a plugin with 4 references starts within one wait, '
                    'far inside its heartbeat', webhooks_provider_down)

        def locked_and_signed_out():
            for state, code in (('locked', 'secrets_locked'), ('signed_out', 'secrets_signed_out')):
                fake.set_state(world.vault, state)
                answer = reader.config(BANK_REF)
                assert answer.get('error', '').startswith(code), (state, answer)
            fake.set_state(world.vault, 'ready')
            assert reader.config(BANK_REF).get('sha256')
        world.check('a locked or signed-out provider says so', locked_and_signed_out)

        def audited_without_values():
            entries = world.audit()
            reads = [entry for entry in entries if entry['action'] == 'reveal'
                     and entry['actor'].get('kind') == 'plugin' and entry['actor'].get('name') == 'reader']
            assert reads, [entry['action'] for entry in entries]
            assert any(entry['actor'].get('path') == ['hooks', 'deploy', 'secret'] for entry in reads), reads
            assert all(entry['granted'] == {'by': 'config'} for entry in reads if entry['outcome'] == 'ok'), reads
            assert any(entry['action'] == 'policy' for entry in entries), 'confirmation is not audited'
            assert world.leaks() == [], world.leaks()
            assert fake.value(NTFY_REF) not in world.log.read_text(errors='replace')
            folder = world.state / 'secrets'
            for path in folder.iterdir():
                assert path.stat().st_mode & 0o077 == 0, f'{path.name} is not private'
        world.check('config reads are audited as the plugin\'s, and no value is kept anywhere',
                    audited_without_values)
        code = world.summary()
    finally:
        world.close()
        ntfy.server.shutdown()
    sys.exit(code)


if __name__ == '__main__':
    main()
