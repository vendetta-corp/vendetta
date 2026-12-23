#!/usr/bin/env python3
"""The forges plugin end to end, on loopback stand-ins for each forge's API.

An owned worker on an owned tmux server supervises the real `vendetta-forges`,
its hosts pointed at stand-ins (one HTTP server per forge kind, in `FORGES`);
GitHub's token comes from the real github plugin's `token` service, connected
from an account file in owned state.
A tmux session sits in a git folder whose remote names the GitLab repo, so its
items carry that project; the Forgejo repo comes from `repos`. Checks: every
forge's items appear on page `forges`; each request carries the token and the
User-Agent; a Refresh past the minimum refresh asks each list with its ETag and reuses the
items on 304; a 429 shows a notice, keeps the items, and is not asked again
while it backs off; an item page's buttons carry its draft, project, and
link; an item page shows its description and latest comments, read when
opened (GitLab's event notes left out); open pulls show their CI and review
(GitHub's and GitLab's GraphQL, Forgejo's statuses and reviews), a requested
review is the owner's, and the labels make a facet; no token reaches the log;
after the stand-ins stop and the plugin is killed, its restart shows every
item, with its CI and review, from its cache on disk (0600, no token,
description, or comment). Never a real forge or token.

A forge's stand-in is a `StandIn` subclass with `KIND`, its config lines,
its `route` (path → items, or an item's detail), `graphql` (a query's data, or
None), `META` (paths of CI and review reads), the item keys and spans it
expects, and the item whose detail is checked (`DETAIL`); add
one to `FORGES` and the checks cover it.

Usage: tests/forges.py
"""
import contextlib
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from urllib.parse import parse_qs, urlsplit

sys.path.insert(0, str(Path(__file__).resolve().parent))
import owned_worker  # noqa: E402
from fixtures.waiting import wait  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures import git_env  # noqa: E402

BINARY = build.BIN / 'vendetta'
PLUGIN = build.BIN / 'vendetta-forges'
NOW = time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime(time.time() - 3600))
PROJECT = 'app'


class StandIn(http.server.BaseHTTPRequestHandler):
    """One forge's API. Subclasses set `KIND`, `TOKEN`, `ACCOUNT`, and `route`."""
    protocol_version = 'HTTP/1.1'
    KIND = ''
    TOKEN = ''
    # Shared per subclass (set in `make`): requests seen, what to refuse.
    seen = None
    limited = None

    @classmethod
    def make(cls):
        cls.seen = []
        cls.limited = threading.Event()
        server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), cls)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        cls.port = server.server_address[1]
        cls.server = server
        return server

    def log_message(self, *_):
        pass

    def handle(self):
        # The plugin's pooled connection ends with it.
        with contextlib.suppress(ConnectionResetError):
            super().handle()

    def answer(self, status, value=None, headers=()):
        body = b'' if value is None else json.dumps(value).encode()
        self.send_response(status)
        self.send_header('content-type', 'application/json')
        for name, header in headers:
            self.send_header(name, header)
        self.send_header('content-length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    GRAPHQL = None
    META = ()

    def graphql(self, variables):
        return None

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get('content-length') or 0)) or b'{}')
        seen = {'path': self.path, 'query': {}, 'etag': None, 'meta': True,
                'auth': self.headers.get('authorization') == f'Bearer {self.TOKEN}',
                'agent': self.headers.get('user-agent'), 'status': None, 'variables': body.get('variables')}
        type(self).seen.append(seen)
        data = self.graphql(body.get('variables') or {}) if self.path == self.GRAPHQL else None
        if not seen['auth'] or data is None:
            seen['status'] = 401 if not seen['auth'] else 404
            return self.answer(seen['status'], {'message': 'no'})
        assert any(word in body.get('query', '') for word in ('pullRequests', 'mergeRequests')), body
        seen['status'] = 200
        self.answer(200, {'data': data})

    def do_GET(self):
        split = urlsplit(self.path)
        query = {key: values[0] for key, values in parse_qs(split.query).items()}
        seen = {'path': split.path, 'query': query, 'etag': self.headers.get('if-none-match'),
                'auth': self.headers.get('authorization') == f'Bearer {self.TOKEN}',
                'agent': self.headers.get('user-agent'), 'status': None,
                'meta': any(split.path.startswith(prefix) for prefix in self.META)}
        type(self).seen.append(seen)
        if not seen['auth']:
            seen['status'] = 401
            return self.answer(401, {'message': 'unauthorized'})
        if split.path == self.USER:
            seen['status'] = 200
            return self.answer(200, self.account())
        items = self.route(split.path, query)
        if items is None:
            seen['status'] = 404
            return self.answer(404, {'message': 'not found'})
        if self.limited.is_set():
            seen['status'] = 429
            return self.answer(429, {'message': 'slow down'}, [('Retry-After', '3600')])
        # As a forge's: the body's, so a moving `since` with the same items still 304s.
        tag = '"%s-%s"' % (self.KIND, zlib.crc32(json.dumps(items, sort_keys=True).encode()))
        if seen['etag'] == tag:
            seen['status'] = 304
            return self.answer(304, headers=[('ETag', tag)])
        seen['status'] = 200
        self.answer(200, items, [('ETag', tag)])

    @classmethod
    def lists(cls, since=0):
        """The item lists read since `since` (not the account, CI, or reviews)."""
        return [s for s in cls.seen[since:] if s['path'] != cls.USER and not s.get('meta')]


class Forgejo(StandIn):
    KIND = 'forgejo'
    HOST = 'git.forgejo.test'
    TOKEN = 'forgejo-SYNTHETIC-' + 'f' * 24
    USER = '/api/v1/user'

    def account(self):
        return {'id': 1, 'login': 'me', 'full_name': 'Me'}

    @classmethod
    def config(cls):
        return f'''
[[plugins.forges.hosts]]
kind = "forgejo"
host = "{cls.HOST}"
api = "http://127.0.0.1:{cls.port}/api/v1"
token = {{ env = "FORGES_TEST_FORGEJO" }}
repos = ["me/tools"]
'''

    META = ('/api/v1/repos/me/tools/pulls', '/api/v1/repos/me/tools/commits/')

    def route(self, path, query):
        if path == '/api/v1/repos/me/tools/pulls':
            assert query['state'] == 'open', query
            return [{'number': 16, 'updated_at': NOW, 'requested_reviewers': [{'login': 'me'}],
                     'head': {'sha': 'abc123'}}]
        if path == '/api/v1/repos/me/tools/commits/abc123/status':
            return {'state': 'failure', 'total_count': 1, 'statuses': [{'status': 'failure'}]}
        if path == '/api/v1/repos/me/tools/pulls/16/reviews':
            return [{'user': {'login': 'bo'}, 'state': 'COMMENT'}]
        if path == '/api/v1/repos/me/tools/issues/12':
            return {'number': 12, 'body': '<!-- template -->\r\nIt crashes.\r\n\r\nOn start.', 'comments': 2}
        if path == '/api/v1/repos/me/tools/issues/12/comments':
            return [{'id': 1, 'body': 'Seen it too', 'user': {'login': 'bo'}, 'created_at': NOW},
                    {'id': 2, 'body': 'Fixing', 'user': {'login': 'me'}, 'created_at': NOW}]
        if path != '/api/v1/repos/me/tools/issues':
            return None
        assert query['limit'] == '50', query
        if query['type'] == 'pulls' and query['state'] == 'open':
            return [{'number': 16, 'title': 'Retry uploads', 'state': 'open', 'user': {'login': 'ana'},
                     'html_url': f'https://{self.HOST}/me/tools/pulls/16', 'updated_at': NOW,
                     'pull_request': {'merged': False}}]
        if query['type'] == 'issues' and query['state'] == 'open':
            return [{'number': 12, 'title': 'Crash on start', 'state': 'open',
                     'user': {'login': 'ana'}, 'assignees': [{'login': 'me'}], 'labels': [{'name': 'bug'}],
                     'html_url': f'https://{self.HOST}/me/tools/issues/12', 'updated_at': NOW,
                     'pull_request': None, 'body': 'a long body'}]
        if query['type'] == 'pulls' and query['state'] == 'closed':
            assert 'since' in query, query
            return [{'number': 14, 'title': 'Faster start', 'state': 'closed',
                     'user': {'login': 'me'}, 'html_url': f'https://{self.HOST}/me/tools/pulls/14',
                     'updated_at': NOW, 'pull_request': {'merged': True}}]
        return []

    KEYS = {f'{HOST}/me/tools:issue:12': None, f'{HOST}/me/tools:pull:14': None,
            f'{HOST}/me/tools:pull:16': None}
    CHAINS = 4
    # The open pull's CI and review; a review is asked of the owner.
    SPANS = {f'{HOST}/me/tools:pull:16': (['review'], [('Checks failed', 'alarm'), ('Review required', 'ask')])}
    DETAIL = (f'{HOST}/me/tools:issue:12', ['It crashes.', 'On start.'], [('bo', 'Seen it too'), ('me', 'Fixing')])


class Gitlab(StandIn):
    KIND = 'gitlab'
    HOST = 'gitlab.test'
    TOKEN = 'glpat-SYNTHETIC-' + 'g' * 24
    USER = '/api/v4/user'

    def account(self):
        return {'id': 1, 'username': 'me'}

    @classmethod
    def config(cls):
        return f'''
[[plugins.forges.hosts]]
kind = "gitlab"
host = "{cls.HOST}"
api = "http://127.0.0.1:{cls.port}/api/v4"
token = {{ command = ["printenv", "FORGES_TEST_GITLAB"] }}
'''

    GRAPHQL = '/api/graphql'

    def graphql(self, variables):
        if variables.get('path') != 'team/sub/app':
            return None
        assert variables.get('iids') == ['3'], variables
        return {'project': {'mergeRequests': {'nodes': [
            {'iid': '3', 'approved': True, 'detailedMergeStatus': 'MERGEABLE',
             'headPipeline': {'status': 'SUCCESS'}, 'approvedBy': {'nodes': [{'username': 'bo'}]},
             'reviewers': {'nodes': [{'username': 'bo'}, {'username': 'me'}]}}]}}}

    def route(self, path, query):
        base = '/api/v4/projects/team%2Fsub%2Fapp/'
        if path == base + 'merge_requests/3':
            return {'iid': 3, 'description': 'Fixes the loop.', 'user_notes_count': 1}
        if path == base + 'merge_requests/3/notes':
            assert query['sort'] == 'desc' and query['order_by'] == 'created_at', query
            return [{'id': 2, 'body': 'Looks good', 'system': False, 'author': {'username': 'ana'},
                     'created_at': NOW},
                    {'id': 1, 'body': 'marked as draft', 'system': True, 'author': {'username': 'me'},
                     'created_at': NOW}]
        if not path.startswith(base):
            return None
        assert query['per_page'] == '100' and query['order_by'] == 'updated_at', query
        what = path[len(base):]
        if what == 'merge_requests' and query['state'] == 'opened':
            return [{'iid': 3, 'title': 'Draft: fix login', 'state': 'opened', 'draft': True,
                     'author': {'username': 'me'}, 'assignees': [], 'labels': ['p1'],
                     'web_url': f'https://{self.HOST}/team/sub/app/-/merge_requests/3', 'updated_at': NOW}]
        if what == 'issues' and query['state'] == 'opened':
            return [{'iid': 3, 'title': 'Login loops', 'state': 'opened', 'author': {'username': 'bo'},
                     'assignees': [], 'labels': [],
                     'web_url': f'https://{self.HOST}/team/sub/app/-/issues/3', 'updated_at': NOW}]
        if what in ('issues', 'merge_requests'):
            assert 'updated_after' in query, query
            return []
        return None

    KEYS = {f'{HOST}/team/sub/app:pull:3': PROJECT, f'{HOST}/team/sub/app:issue:3': PROJECT}
    CHAINS = 4
    SPANS = {f'{HOST}/team/sub/app:pull:3': (['authored', 'review'],
                                              [('Checks passed', 'ok'), ('Approved', 'ok')])}
    DETAIL = (f'{HOST}/team/sub/app:pull:3', ['Fixes the loop.'], [('ana', 'Looks good')])


class Github(StandIn):
    """github.com, its token from the github plugin's connection (the `token`
    service): the plugin runs connected from an account file in owned state."""
    KIND = 'github'
    HOST = 'github.com'
    TOKEN = 'gho_SYNTHETIC' + 'h' * 24
    USER = '/user'

    def account(self):
        return {'id': 1, 'login': 'me'}

    @classmethod
    def config(cls):
        return f'''
[[plugins.forges.hosts]]
kind = "github"
api = "http://127.0.0.1:{cls.port}"
repos = ["ana/web"]
'''

    @classmethod
    def plugin(cls, stateroot):
        """The github plugin's table, connected as `me` with the token."""
        store = stateroot / 'vendetta' / 'github'
        for folder in (store.parent, store):
            folder.mkdir(mode=0o700, exist_ok=True)
            folder.chmod(0o700)
        account = store / 'account.json'
        account.write_text(json.dumps({'access_token': cls.TOKEN, 'login': 'me', 'scopes': 'repo',
                                       'connected_ms': 1}))
        account.chmod(0o600)
        return f'''
[plugins.github]
client_id = "Ov23liTEST"
web = "http://127.0.0.1:{cls.port}"
api = "http://127.0.0.1:{cls.port}"
git = "http://127.0.0.1:{cls.port}"
'''

    GRAPHQL = '/graphql'

    def graphql(self, variables):
        if (variables.get('owner'), variables.get('name')) != ('ana', 'web'):
            return None
        return {'repository': {'pullRequests': {'nodes': [
            {'number': 6, 'reviewDecision': 'CHANGES_REQUESTED', 'reviewRequests': {'nodes': []},
             'commits': {'nodes': [{'commit': {'statusCheckRollup': {'state': 'PENDING'}}}]}}]}}}

    def route(self, path, query):
        if path == '/repos/ana/web/issues/6':
            return {'number': 6, 'body': None, 'comments': 1}
        if path == '/repos/ana/web/issues/6/comments':
            assert query == {'per_page': '100', 'page': '1'}, query
            return [{'id': 1, 'body': 'Try:\n```\nmake\n```', 'user': {'login': 'bo'}, 'created_at': NOW}]
        if path != '/repos/ana/web/issues':
            return None
        assert query['per_page'] == '100' and query['sort'] == 'updated', query
        if query['state'] == 'open':
            return [{'number': 5, 'title': 'Broken link', 'state': 'open', 'user': {'login': 'bo'},
                     'assignees': [{'login': 'me'}], 'labels': [{'name': 'docs'}],
                     'html_url': f'https://{self.HOST}/ana/web/issues/5', 'updated_at': NOW},
                    {'number': 6, 'title': 'New header', 'state': 'open', 'user': {'login': 'me'},
                     'draft': True, 'html_url': f'https://{self.HOST}/ana/web/pull/6', 'updated_at': NOW,
                     'pull_request': {'merged_at': None}}]
        if query['state'] == 'closed':
            assert 'since' in query, query
            return [{'number': 4, 'title': 'Faster build', 'state': 'closed', 'user': {'login': 'me'},
                     'html_url': f'https://{self.HOST}/ana/web/pull/4', 'updated_at': NOW,
                     'pull_request': {'merged_at': NOW}}]
        return None

    KEYS = {f'{HOST}/ana/web:issue:5': None, f'{HOST}/ana/web:pull:6': None,
            f'{HOST}/ana/web:pull:4': None}
    CHAINS = 2
    SPANS = {f'{HOST}/ana/web:pull:6': (['authored'],
                                         [('Checks running', None), ('Changes requested', 'alarm')])}
    DETAIL = (f'{HOST}/ana/web:pull:6', [], [('bo', 'Try:\nmake')])


# Read in this order each pass.
FORGES = [Forgejo, Gitlab, Github]
# Seconds a Refresh skips a repo read this recently: 30 for the owner.
MIN_REFRESH = 1.5


def main():
    for binary in (BINARY, PLUGIN):
        assert binary.exists(), f'Build first: {build.BUILD} ({binary.name})'
    root = Path(tempfile.mkdtemp(prefix='vt-forges-'))
    for forge in FORGES:
        forge.make()
    tmux_socket = str(root / 'tmux.sock')
    try:
        quiet = {'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null', 'PATH': os.environ['PATH']}
        project = root / PROJECT
        subprocess.run(['git', 'init', '-q', str(project)], check=True, env=git_env.clean(quiet))
        subprocess.run(['git', '-C', str(project), 'remote', 'add', 'origin',
                        f'git@{Gitlab.HOST}:team/sub/app.git'], check=True, env=git_env.clean(quiet))
        stateroot = root / 'state'
        stateroot.mkdir(mode=0o700)
        runtime = root / 'run'
        runtime.mkdir(mode=0o700)
        config = root / 'config.toml'
        config.write_text(owned_worker.tmux_table(tmux_socket) + Github.plugin(stateroot)
                          + '\n[plugins.forges]\n' + ''.join(forge.config() for forge in FORGES))
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(('CLAUDE', 'ANTHROPIC', 'TMUX', 'GIT_'))}
        env.update(XDG_STATE_HOME=str(stateroot), XDG_RUNTIME_DIR=str(runtime), VENDETTA_CONFIG=str(config),
                   FORGES_TEST_FORGEJO=Forgejo.TOKEN, FORGES_TEST_GITLAB=Gitlab.TOKEN,
                   VENDETTA_TEST_FORGE_MIN_REFRESH_MS=str(int(MIN_REFRESH * 1000)),
                   VENDETTA_TEST_FORGE_SAVE_EVERY_MS='1000', **quiet)
        # The connected github plugin's git plumbing writes an include here.
        env['GIT_CONFIG_GLOBAL'] = str(root / 'gitconfig')
        log = root / 'worker.log'
        subprocess.run(['tmux', '-f', '/dev/null', '-S', tmux_socket, 'new-session', '-d', '-s', PROJECT,
                        '-x', '120', '-y', '40', '-c', str(project)], env=env, check=True)
        with contextlib.ExitStack() as stack:
            worker = stack.enter_context(owned_worker.worker(BINARY, tmux_socket, config, env, log))
            control = owned_worker.Control(env, 'forges-test')
            stack.callback(control.close)
            check(control, log)
            restart_from_cache(control, worker, stateroot, log)
            text = log.read_text()
            for forge in FORGES:
                assert forge.TOKEN not in text, f'{forge.KIND} token in the log'
            print('PASS no token reaches the log')
    finally:
        subprocess.run(['tmux', '-S', tmux_socket, 'kill-server'], capture_output=True)
    print('PASS forges')


def page(control, name='forges'):
    try:
        return control.call('ui_page', {'plugin': 'forges', 'page': name})
    except AssertionError:
        return None


def check(control, log):
    keys = {key: project for forge in FORGES for key, project in forge.KEYS.items()}
    # The plugin reads the projects at its start, maybe before the tmux host
    # has them; Refresh reads them again.
    wait(lambda: any(s.get('tmux_session_name') == PROJECT and s.get('cwd')
                     for s in control.call('list_tmux_sessions').get('sessions', [])),
         lambda: f'The project\'s session is not listed: {control.call("list_tmux_sessions")}')
    wait(lambda: page(control), 'No page forges')
    refresh(control)

    def listed():
        shown = page(control)
        if not shown:
            return None
        rows = {key[len('item:'):] for key in shown['nodes'] if key.startswith('item:')}
        return shown if set(keys) <= rows else None
    shown = wait(listed, lambda: f'Not every item on the page:\n{page(control)}\n'
                 f'sessions: {control.call("list_tmux_sessions", {})}\n{log.read_text()[-3000:]}',
                 timeout=60)
    first_read = time.monotonic()
    nodes = shown['nodes']
    for key, project in keys.items():
        row = nodes[f'item:{key}']
        assert (row.get('project') or {}).get('name') == project, (key, row)
    assert nodes['item:' + f'{Gitlab.HOST}/team/sub/app:pull:3']['kicker'] == 'team/sub/app !3', nodes
    merged = nodes[f'item:{Forgejo.HOST}/me/tools:pull:14']
    assert 'item:' + f'{Forgejo.HOST}/me/tools:pull:14' in nodes['closed']['children'], nodes['closed']
    assert merged.get('tone') == 'muted', merged
    for forge in FORGES:
        seen = forge.seen
        assert seen and all(s['auth'] and s['agent'] == 'vendetta-forges' for s in seen), (forge.KIND, seen)
        assert sum(1 for s in seen if s['path'] == forge.USER) == 1, (forge.KIND, seen)
    print('PASS every forge\'s items are on page forges, with the token and the User-Agent')

    shown = wait(lambda: statuses(page(control)), lambda: 'No CI or review on the open pulls:\n' + json.dumps(
        {key: page(control)['nodes'].get(f'item:{key}') for forge in FORGES for key in forge.SPANS}, indent=1)
        + '\n' + log.read_text()[-2000:], timeout=30)
    nodes = shown['nodes']
    facets = {facet['id']: [option['value'] for option in facet['options']]
              for facet in nodes['filters']['facets']}
    assert facets['mine'] == ['assigned', 'authored', 'review'], facets
    assert {'bug', 'docs', 'p1'} <= set(facets['label']), facets
    assert nodes[f'item:{Forgejo.HOST}/me/tools:issue:12']['facets']['label'] == ['bug']
    for forge in FORGES:
        meta = [s for s in forge.seen if s.get('meta')]
        assert meta and all(s['auth'] and s['agent'] == 'vendetta-forges' for s in meta), (forge.KIND, meta)
    print('PASS open pulls show CI and review, a requested review is the owner\'s, labels make a facet')

    def item_page(key):
        target = nodes[f'item:{key}']['on']['page']
        return wait(lambda: page(control, target), f'No item page for {key}')['nodes']
    gitlab_mr = item_page(f'{Gitlab.HOST}/team/sub/app:pull:3')
    draft = f'MR !3 in team/sub/app: Draft: fix login\nhttps://{Gitlab.HOST}/team/sub/app/-/merge_requests/3\n\n'
    assert gitlab_mr['new']['on'] == {'navigate': {'new_agent': {'project': PROJECT, 'draft': draft}}}, gitlab_mr
    assert gitlab_mr['forward']['on'] == {'navigate': {'forward': {'draft': draft}}}, gitlab_mr
    url = f'https://{Forgejo.HOST}/me/tools/issues/12'
    forgejo_issue = item_page(f'{Forgejo.HOST}/me/tools:issue:12')
    assert forgejo_issue['new']['on'] == {'navigate': {'new_agent': {
        'draft': f'Issue #12 in me/tools: Crash on start\n{url}\n\n'}}}, forgejo_issue
    assert forgejo_issue['copy']['on'] == {'copy': url} and forgejo_issue['open']['on'] == {'url': url}
    github_pr = item_page(f'{Github.HOST}/ana/web:pull:6')
    url = f'https://{Github.HOST}/ana/web/pull/6'
    assert github_pr['new']['on'] == {'navigate': {'new_agent': {
        'draft': f'PR #6 in ana/web: New header\n{url}\n\n'}}}, github_pr
    assert nodes[f'item:{Github.HOST}/ana/web:pull:6']['kicker'] == 'ana/web #6'
    assert f'item:{Github.HOST}/ana/web:pull:4' in nodes['closed']['children'], nodes['closed']
    print('PASS item pages carry the draft, the project, and the link')

    for forge in FORGES:
        key, body, comments = forge.DETAIL
        target = nodes[f'item:{key}']['on']['page']

        def detailed():
            shown = page(control, target)
            return shown['nodes'] if shown and 'comments' in shown['nodes'] else None
        item = wait(detailed, lambda: f'No detail on {key}: {page(control, target)}\n{log.read_text()[-2000:]}',
                    timeout=30)
        texts = lambda parent: [item[k].get('text') for k in item[parent]['children']]  # noqa: E731
        assert texts('body') == (body or ['No description']), (key, item['body'], item)
        said = []
        for child in item['comments']['children']:
            parts = item[child]['children']
            said.append((item[parts[0]]['title'], '\n'.join(item[k]['text'] for k in parts[1:])))
        assert said == comments, (key, said)
    print('PASS item pages show the description and the latest comments, read when opened')

    # Refresh reads a repo again only past the minimum refresh since its last read.
    time.sleep(max(0.0, MIN_REFRESH + 0.5 - (time.monotonic() - first_read)))  # sleep-ok: past the minimum refresh
    before = {forge.KIND: len(forge.seen) for forge in FORGES}
    Gitlab.limited.set()
    refresh(control)
    for forge in FORGES:
        wait(lambda: len(forge.lists(before[forge.KIND])) >= (1 if forge is Gitlab else forge.CHAINS),
             lambda: f'{forge.KIND} not read again: {forge.seen[before[forge.KIND]:]}', timeout=30)
    again = Forgejo.lists(before['forgejo'])
    assert len(again) == Forgejo.CHAINS and all(s['etag'] and s['status'] == 304 for s in again), again
    # The open pulls list too; the finished CI is not asked again, nor the unmoved reviews.
    wait(lambda: any(s['path'].endswith('/pulls') for s in Forgejo.seen[before['forgejo']:]),
         'Forgejo\'s open pulls not read again')
    pulls = [s for s in Forgejo.seen[before['forgejo']:] if s.get('meta')]
    assert [s['status'] for s in pulls] == [304], pulls
    print('PASS a Refresh asks with each list\'s ETag and reuses the items on 304')

    limited = Gitlab.lists(before['gitlab'])
    assert limited[0]['status'] == 429, limited

    def noticed():
        shown = page(control)
        notices = [n for k, n in shown['nodes'].items() if k.startswith('notice:')]
        return shown if any('team/sub/app' in json.dumps(n) and 'Rate limited' in json.dumps(n)
                            for n in notices) else None
    shown = wait(noticed, lambda: f'No rate-limit notice: {page(control)["nodes"].get("notices")}')
    rows = {key[len('item:'):] for key in shown['nodes'] if key.startswith('item:')}
    assert set(keys) <= rows, 'a 429 dropped items'
    count, after = len(Gitlab.lists()), len(Github.seen)
    time.sleep(MIN_REFRESH + 0.5)  # sleep-ok: past the minimum refresh
    refresh(control)
    # GitHub is read after GitLab in the same pass.
    wait(lambda: Github.lists(after), 'GitHub not read again past the minimum refresh')
    assert len(Gitlab.lists()) == count, Gitlab.lists(count)
    print('PASS a 429 shows a notice, keeps the items, and backs off')


def descendants(pid):
    """The owned worker's processes, never the owner's."""
    found, queue = [], [pid]
    while queue:
        parent = queue.pop()
        try:
            tasks = list(Path(f'/proc/{parent}/task').iterdir())
        except OSError:
            continue  # It exited since its parent named it.
        for task in tasks:
            with contextlib.suppress(OSError):
                children = [int(c) for c in (task / 'children').read_text().split()]
                found += children
                queue += children
    return found


def plugin_pid(worker):
    for pid in descendants(worker.pid):
        with contextlib.suppress(OSError):
            if Path(f'/proc/{pid}/exe').resolve().name == PLUGIN.name:
                return pid
    return None


def statuses(shown):
    """The page, when its open pulls show the CI, review, and `mine` each forge expects."""
    for forge in FORGES:
        for key, (mine, spans) in forge.SPANS.items():
            row = (shown or {}).get('nodes', {}).get(f'item:{key}') or {}
            texts = [(span.get('text'), span.get('tone')) for span in row.get('spans', []) if 'text' in span]
            if not all(span in texts for span in spans) or row.get('facets', {}).get('mine') != mine:
                return None
    return shown


def restart_from_cache(control, worker, stateroot, log):
    keys = {key for forge in FORGES for key in forge.KEYS}
    cache = stateroot / 'vendetta' / 'forges' / 'cache.json'
    # Written within a second of a change in a test (30 s for the owner).
    wait(lambda: cache.exists(), 'No cache on disk', timeout=40)
    assert cache.stat().st_mode & 0o777 == 0o600, oct(cache.stat().st_mode)
    text = cache.read_text()
    assert all(forge.TOKEN not in text for forge in FORGES), 'a token in the cache'
    said = [line for forge in FORGES for line in forge.DETAIL[1] + [c for _, c in forge.DETAIL[2]]]
    assert not [line for line in said if line in text], 'a description or comment in the cache'
    for forge in FORGES:
        forge.server.shutdown()
        forge.server.server_close()
    old = wait(lambda: plugin_pid(worker), 'No forges plugin among the owned worker\'s processes')
    # Killed, not stopped: what it wrote on its way is not what this checks.
    os.kill(old, 9)
    wait(lambda: (pid := plugin_pid(worker)) and pid != old and pid, 'The forges plugin did not restart',
         timeout=30)

    def from_cache():
        shown = page(control)
        if not shown:
            return None
        rows = {key[len('item:'):] for key in shown['nodes'] if key.startswith('item:')}
        notices = json.dumps([n for k, n in shown['nodes'].items() if k.startswith('notice:')])
        # The notices are the new process's: no stand-in answers its login.
        if keys <= rows and all(f.HOST in notices for f in FORGES):
            return statuses(shown)
        return None
    wait(from_cache, lambda: f'The restart lost the cached items:\n{page(control)}\n{log.read_text()[-3000:]}',
         timeout=30)
    print('PASS a restart with the forges down shows every item, with its CI and review, from the cache')


def refresh(control):
    answer = control.call('ui_call', {'plugin': 'forges', 'page': 'forges', 'node': 'refresh'})
    assert answer.get('notice') == 'Refreshing', answer


if __name__ == '__main__':
    main()
