#!/usr/bin/env python3
"""The Secrets settings page on an owned worker with the stand-in password
manager (tests/stand_in_secrets.py): no agent or plugin reads it or presses its
YOLO switch, whatever a plugin's table claims, and the owner's press works.
Run by hand until the page is in the worker (docs/dev/plugin-ui-secrets.md).

Usage: tests/secrets_page.py
"""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import secrets_world  # noqa: E402
from secrets_world import wait  # noqa: E402


def main():
    world = secrets_world.World('secrets-page', pending_allowed='the Secrets settings page')
    approver = secrets_world.PluginCaller(world, 'approver')
    plain = secrets_world.PluginCaller(world, 'plain')
    world.write_config(approver.table(extra='approves_secrets = true\n') + plain.table())
    code = 1
    try:
        world.start()
        approver.wait_started()
        plain.wait_started()
        a1 = world.agent('a1', 'alpha')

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

        code = world.summary()
    finally:
        world.close()
    sys.exit(code)


if __name__ == '__main__':
    main()
