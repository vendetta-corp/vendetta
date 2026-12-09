#!/usr/bin/env python3
"""workflows/vendetta/setup/reviewer-app.py without GitHub: its page posts the App's
manifest (pull requests write, the pull_request event, the webhook URL, a redirect back
to itself) to the organization's new-App form with a state; an answer with another state
is refused; GitHub's code is traded once, the key and webhook secret go to `save` alone,
never printed, and it returns the App's ID, bot, install link, and the saved references.

Usage: tests/review_workflow_setup.py
"""
import contextlib
import html
import importlib.util
import io
import json
from pathlib import Path
import re
import urllib.error
import urllib.parse
import urllib.request

SCRIPT = Path(__file__).resolve().parent.parent / 'workflows/vendetta/setup/reviewer-app.py'
PEM = 'fixture-pem-not-a-key-Hq7Lm2Zx'
HOOK_SECRET = 'fixture-hook-secret-Pd4Wn8Kc'


def get(url):
    try:
        with urllib.request.urlopen(url, timeout=10) as response:
            return response.status, response.read().decode()
    except urllib.error.HTTPError as error:
        return error.code, error.read().decode()


def main():
    spec = importlib.util.spec_from_file_location('reviewer_app', SCRIPT)
    app = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(app)
    traded, saved, seen = [], [], {}

    def opener(url):
        status, page = get(url)
        assert status == 200, (status, page)
        action = html.unescape(re.search(r'action="([^"]+)"', page).group(1))
        sent = json.loads(html.unescape(re.search(r'name="manifest" value="([^"]+)"', page).group(1)))
        seen.update(action=action, manifest=sent)
        state = urllib.parse.parse_qs(urllib.parse.urlsplit(action).query)['state'][0]
        redirect = sent['redirect_url']
        assert get(f'{redirect}?code=forged&state=wrong')[0] == 400
        assert get(f'{redirect}?code=the-code&state={state}')[0] == 200

    def convert(code):
        traded.append(code)
        return {'id': 4242, 'slug': 'shop-reviewer', 'name': 'Shop reviewer', 'pem': PEM,
                'webhook_secret': HOOK_SECRET, 'html_url': 'https://github.com/apps/shop-reviewer'}

    def save(vault, title, value, note):
        saved.append((vault, title, value))
        return 0

    args = app.parse(['--org', 'acme', '--webhook-url', 'https://h.example.ts.net:8443/hooks/github-pr',
                      '--vault', 'Agents', '--name', 'Shop reviewer'])
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        result = app.setup(args, convert=convert, save=save, opener=opener, timeout=30)
    printed = out.getvalue() + json.dumps(result)
    assert seen['action'].startswith('https://github.com/organizations/acme/settings/apps/new?state='), seen
    manifest = seen['manifest']
    assert manifest['hook_attributes'] == {'url': 'https://h.example.ts.net:8443/hooks/github-pr',
                                           'active': True}, manifest
    assert manifest['default_events'] == ['pull_request'] and not manifest['public'], manifest
    assert manifest['default_permissions']['pull_requests'] == 'write', manifest
    assert manifest['redirect_url'].startswith('http://127.0.0.1:'), manifest
    assert traded == ['the-code'], traded
    assert saved == [('pass://Agents', 'Shop reviewer key', PEM),
                     ('pass://Agents', 'Shop reviewer webhook secret', HOOK_SECRET)], saved
    assert app.vault('synced://Team/') == 'synced://Team', 'a vault with its scheme is kept'
    assert PEM not in printed and HOOK_SECRET not in printed, 'a secret was printed'
    assert result == {
        'app_id': 4242, 'slug': 'shop-reviewer', 'bot': 'shop-reviewer[bot]',
        'settings': 'https://github.com/apps/shop-reviewer',
        'install': 'https://github.com/apps/shop-reviewer/installations/new',
        'key': 'pass://Agents/Shop reviewer key',
        'webhook_secret': 'pass://Agents/Shop reviewer webhook secret',
    }, result
    print('PASS the reviewer App setup posts its manifest, takes only its own answer, and saves '
          'the key and webhook secret without printing them')


if __name__ == '__main__':
    main()
