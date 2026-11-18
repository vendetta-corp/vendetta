#!/usr/bin/env python3
"""Which plugins may act for the owner on secrets, on an owned worker with the
stand-in password manager (tests/stand_in_secrets.py). Its own world, so a
config that claims a role fails only these checks.

Three scripted plugins call the worker: `approver`, whose table claims
`approves_secrets`; `plain`, which claims nothing; and `telegram`, a shipped
plugin's name whose table runs another `command`, as an agent editing
`config.toml` could make it. Checks: none of them decides, lists cards, reads
the audit or policy, sets or confirms policy, or reveals or searches the
owner's way; the role is Vendetta's messaging binaries' alone; and a shipped
plugin's table whose `command` changes reads its confirmed reference only
after the owner confirms again; and no agent or plugin reads the Secrets
settings page or presses its YOLO switch.

Usage: tests/secrets_roles.py
"""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import secrets_world  # noqa: E402
from secrets_world import sha, wait  # noqa: E402
import stand_in_secrets as fake  # noqa: E402

GITHUB = 'test://Agents/GitHub PAT'
TELEGRAM = 'test://Personal/Telegram bot'
OWNER_METHODS = (
    ('secret_requests', {}),
    ('secret_grants', {}),
    ('secret_audit', {}),
    ('secret_policy', {}),
    ('secret_policy_set', {'policy': {'yolo': True, 'agent_vaults': ['test://*']}}),
    ('secret_reveal', {'references': [GITHUB], 'any_vault': True, 'wait_ms': 300}),
    ('secret_reveal', {'references': [TELEGRAM], 'any_vault': True, 'wait_ms': 300}),
    ('secret_search', {'query': 'bank'}),
)


def main():
    world = secrets_world.World('secrets-roles')
    approver = secrets_world.PluginCaller(world, 'approver')
    plain = secrets_world.PluginCaller(world, 'plain')
    telegram = secrets_world.PluginCaller(world, 'telegram')
    # Telegram's table names its token but is off: the owner confirms it with
    # Vendetta's own binary, which never runs here.
    disabled_telegram = f'\n[plugins.telegram]\nenabled = false\ntoken = {{ secret = "{TELEGRAM}" }}\n'
    base = approver.table(extra='approves_secrets = true\n') + plain.table()
    world.write_config(base + disabled_telegram)
    code = 1
    try:
        world.start()
        approver.wait_started()
        plain.wait_started()
        a1 = world.agent('a1', 'alpha')

        def no_plugin_acts_for_the_owner():
            world.reset()
            world.policy(agent_vaults=['test://Agents'])
            a1.call('secret_request', {'references': [GITHUB], 'wait_ms': 300})
            request = world.request_of(a1)
            # Something for a plugin to try to confirm: YOLO in config.
            world.write_config(base + disabled_telegram + '\n[secrets]\nyolo = true\n')
            pending = wait(lambda: world.owner('secret_policy').get('config_pending'),
                           'turning YOLO on in config did not wait', timeout=30)
            for caller in (approver, plain):
                for method, params in (*OWNER_METHODS,
                                       ('secret_decide', {'request': request['id'], 'allow': True,
                                                          'scope': 'always'}),
                                       ('secret_policy_confirm', {'hash': pending['hash']})):
                    frame = caller.call(method, params)
                    assert frame.get('error'), f'{caller.name} called {method}: {world.redact(frame)}'
            view = world.owner('secret_policy')
            assert view['effective']['yolo'] is False and view['app']['agent_vaults'] == ['test://Agents'], view
            assert view.get('config_pending', {}).get('hash') == pending['hash'], view
            world.write_config(base + disabled_telegram)
            wait(lambda: not world.owner('secret_policy').get('config_pending'),
                 'turning YOLO off again did not apply at once', timeout=30)
            assert [open_request['id'] for open_request in world.requests()] == [request['id']]
            assert world.owner('secret_grants')['grants'] == []
            assert not [call for call in fake.calls(world.vault, 'reveal')], 'a plugin read a value'
        world.check('no plugin decides, reads the audit or policy, sets or confirms it, or reads '
                    'the owner\'s way; a table claiming approves_secrets changes nothing',
                    no_plugin_acts_for_the_owner)

        def telegram_with_another_command():
            world.reset()
            world.policy(agent_vaults=['test://Agents'])
            assert not world.owner('secret_policy').get('config_pending'), 'the start left something pending'
            world.write_config(base + telegram.table(token=TELEGRAM))
            telegram.wait_started()
            pending = wait(lambda: world.owner('secret_policy').get('config_pending'),
                           'a shipped plugin running another command did not wait for the owner', timeout=30)
            [reference] = [ref for ref in pending['references'] if ref['plugin'] == 'telegram']
            assert reference['new'] and reference['command'], reference
            answer = telegram.config(TELEGRAM)
            assert answer.get('error', '').startswith('secrets_pending'), world.redact(answer)
            a1.call('secret_request', {'references': [GITHUB], 'wait_ms': 300})
            request = world.request_of(a1)
            for method, params in (('secret_decide', {'request': request['id'], 'allow': True}),
                                   ('secret_requests', {}),
                                   ('secret_policy_set', {'policy': {'yolo': True}}),
                                   ('secret_policy_confirm', {'hash': pending['hash']})):
                frame = telegram.call(method, params)
                assert frame.get('error'), f'telegram running another command called {method}'
            assert world.owner('secret_policy').get('config_pending', {}).get('hash') == pending['hash']
            assert [open_request['id'] for open_request in world.requests()] == [request['id']]
            # Once the owner confirms that command, it reads its token, and still decides nothing.
            world.owner('secret_policy_confirm', {'hash': pending['hash']})
            assert telegram.config(TELEGRAM).get('sha256') == sha(fake.value(TELEGRAM))
            assert telegram.call('secret_decide', {'request': request['id'], 'allow': True}).get('error')
        world.check("a shipped plugin's name running another command needs the owner's confirmation "
                    'for its token and never holds approves_secrets', telegram_with_another_command)

        def settings_page():
            world.reset()
            page = world.control.receive(world.control.send('ui_page', {'plugin': 'vendetta', 'page': 'secrets'}))
            if 'ui_page_unknown' in (page.get('error') or '') or secrets_world.missing(page.get('error')):
                raise secrets_world.Pending('the Secrets settings page')
            assert page.get('error') is None, page
            node = page['result']['nodes']['yolo']
            choices = [choice for choice in ((node.get('ask') or {}).get('choices') or [])]
            press = {'plugin': 'vendetta', 'page': 'secrets', 'node': 'yolo'}
            if choices:
                press['choice'] = choices[0].get('id', choices[0]) if isinstance(choices[0], dict) else choices[0]
            assert a1.call('ui_page', {'plugin': 'vendetta', 'page': 'secrets'}, error=True).startswith('owner_only')
            for caller in (plain, approver):
                frame = caller.call('ui_page', {'plugin': 'vendetta', 'page': 'secrets'})
                assert (frame.get('error') or '').startswith('owner_only'), f'{caller.name} read the Secrets page'
                assert caller.call('ui_call', press).get('error'), f'{caller.name} pressed YOLO'
            assert a1.call('ui_call', press, error=True)
            assert world.owner('secret_policy')['effective']['yolo'] is False, 'YOLO went on'
            # The same press from the owner's terminal turns it on, so the refusals above meant something.
            world.owner('ui_call', press)
            wait(lambda: world.owner('secret_policy')['effective']['yolo'], 'the owner\'s press did nothing',
                 timeout=10)
            world.policy()
        world.check('the Secrets page: no agent or plugin reads it or presses YOLO', settings_page)

        def nothing_kept():
            assert world.leaks() == [], world.leaks()
        world.check('no value is kept in the state, the runtime folder, or logs', nothing_kept)
        code = world.summary()
    finally:
        world.close()
    sys.exit(code)


if __name__ == '__main__':
    main()
