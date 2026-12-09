#!/usr/bin/env python3
"""Creates the reviewer GitHub App for the vendetta workflow from its manifest, once.

    python3 reviewer-app.py --org ORG --webhook-url https://HOST/hooks/github-pr --vault pass://VAULT

Open the page it prints, in a browser signed in to GitHub as an owner of ORG, and
confirm. GitHub sends the browser back here with a one-time code; this trades it for
the App and saves its private key and webhook secret with `vendetta secret save`,
straight from memory: neither is printed or written to a file. It then prints the App's
ID and where to install it.

`--user` creates it under your own account instead of an organization.
"""
import argparse
import html
import http.server
import json
import secrets
import subprocess
import sys
import threading
import urllib.error
import urllib.parse
import urllib.request
import webbrowser

PERMISSIONS = {'pull_requests': 'write', 'contents': 'read', 'issues': 'read', 'metadata': 'read'}


def manifest(name, webhook_url, redirect_url):
    return {
        'name': name,
        'url': 'https://vendetta.sh',
        'description': 'Reviews pull requests for the vendetta workflow.',
        'hook_attributes': {'url': webhook_url, 'active': True},
        'redirect_url': redirect_url,
        'public': False,
        'default_permissions': PERMISSIONS,
        'default_events': ['pull_request'],
    }


def convert(code):
    """GitHub's App for a manifest's one-time code: id, slug, pem, webhook_secret, ..."""
    request = urllib.request.Request(
        f'https://api.github.com/app-manifests/{urllib.parse.quote(code)}/conversions', method='POST',
        headers={'Accept': 'application/vnd.github+json', 'User-Agent': 'vendetta'}, data=b'')
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.load(response)


def save(vault, title, value, note):
    """Saves `value` through stdin; exits with save's status."""
    return subprocess.run(['vendetta', 'secret', 'save', '--vault', vault, '--title', title, '--note', note,
                           '--reason', 'the vendetta workflow reviewer App', '--wait', '600'],
                          input=value.encode(), timeout=700).returncode


def vault(name):
    """`pass://VAULT` for a bare name; a name with its scheme as given."""
    name = name.rstrip('/')
    return name if '://' in name else f'pass://{name}'


def parse(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    where = parser.add_mutually_exclusive_group(required=True)
    where.add_argument('--org', help='the organization that owns the App')
    where.add_argument('--user', action='store_true', help='your own account owns the App')
    parser.add_argument('--webhook-url', required=True, help='where GitHub sends pull request events')
    parser.add_argument('--vault', required=True, type=vault,
                        help='the vault the key and secret go in, such as pass://VAULT; a bare name is a Proton Pass vault')
    parser.add_argument('--name', default='Vendetta reviewer', help='the App\'s name, unique on GitHub')
    return parser.parse_args(argv)


def setup(args, convert=convert, save=save, opener=webbrowser.open, timeout=1800):
    """Serves the page, waits for GitHub's code, makes the App, and saves its secrets.
    Returns what to print, or exits."""
    state = secrets.token_urlsafe(24)
    done = threading.Event()
    result = {}

    class Handler(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def page(self, status, body):
            data = f'<!doctype html><meta charset="utf-8"><title>{html.escape(args.name)}</title>{body}'.encode()
            self.send_response(status)
            self.send_header('Content-Type', 'text/html; charset=utf-8')
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            query = urllib.parse.parse_qs(url.query)
            if url.path == '/':
                owner = 'settings/apps/new' if args.user else f'organizations/{urllib.parse.quote(args.org)}/settings/apps/new'
                target = f'https://github.com/{owner}?state={state}'
                body = json.dumps(manifest(args.name, args.webhook_url, f'{base}/done'))
                return self.page(200, f'<form id="f" method="post" action="{html.escape(target)}">'
                                      f'<input type="hidden" name="manifest" value="{html.escape(body)}">'
                                      f'<p>Creating the {html.escape(args.name)} GitHub App…</p>'
                                      '<button>Continue on GitHub</button></form>'
                                      '<script>document.getElementById("f").submit()</script>')
            if url.path == '/done' and not done.is_set():
                if query.get('state') != [state] or not query.get('code'):
                    return self.page(400, '<p>This is not the answer to this setup.</p>')
                result['code'] = query['code'][0]
                done.set()
                return self.page(200, '<p>Done: you can close this page and go back to the terminal.</p>')
            return self.page(404, '<p>Not found.</p>')

    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    base = f'http://127.0.0.1:{server.server_address[1]}'
    threading.Thread(target=server.serve_forever, daemon=True).start()
    print(f'Open {base}/ in a browser signed in to GitHub'
          + (' as you.' if args.user else f' as an owner of {args.org}.'), flush=True)
    opener(f'{base}/')
    answered = done.wait(timeout=timeout)
    server.shutdown()
    if not answered:
        sys.exit('No answer from GitHub in 30 minutes; run it again.')
    try:
        app = convert(result.pop('code'))
    except urllib.error.HTTPError as error:
        sys.exit(f'GitHub refused the code ({error.code}); run it again.')
    title = app.get('name') or args.name
    codes = [save(args.vault, f'{title} key', app.pop('pem'), f'GitHub App {app["id"]} private key'),
             save(args.vault, f'{title} webhook secret', app.pop('webhook_secret'),
                  f'GitHub App {app["id"]} webhook secret')]
    if any(codes):
        sys.exit('A save did not finish: delete the App on GitHub (its settings page) and run this again.')
    return {
        'app_id': app['id'], 'slug': app['slug'], 'bot': f'{app["slug"]}[bot]',
        'settings': app.get('html_url'), 'install': f'{app.get("html_url")}/installations/new',
        'key': f'{args.vault}/{title} key',
        'webhook_secret': f'{args.vault}/{title} webhook secret',
    }


def main():
    print(json.dumps(setup(parse()), indent=2))


if __name__ == '__main__':
    main()
