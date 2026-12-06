#!/usr/bin/env python3
"""The chooser's stills for the site's capabilities, from the company world (northwind.py).

    python3 media/capture/terminal/stills.py [--only slug,slug] [--draft]

One owned tmux server and worker hold the world; each still opens the chooser fresh,
presses its keys, and writes site/public/media/<slug>.png with its manifest. Chats and
the preview's chat come from the web client's mock on the showcase world
(media/worlds/showcase.ts), as the web stills show it. `--draft` prints each screen
as text instead.
"""
import argparse
import json
import os
import re
import shlex
import shutil
from pathlib import Path
import socket
import subprocess
import sys
import time
import uuid

SRC = Path(__file__).resolve().parent
sys.path.insert(0, str(SRC))
sys.dont_write_bytecode = True
WEB = Path(os.environ.get('VENDETTA_WEB') or Path.home() / 'projects/vendetta-wt/site-media3/web')
# Fonts and Playwright for drawing the screens, from the same checkout's web client.
os.environ.setdefault('CAPTURE_NODE_MODULES', str(WEB / 'node_modules'))
import northwind as N  # noqa: E402
import run  # noqa: E402
import world as W  # noqa: E402

SITE = SRC.parents[2]
MOCK_PORT = int(os.environ.get('TUI_MOCK_PORT', '8871'))
COLS, ROWS = 118, 36


# The showcase world's chats (media/worlds/company.ts, showcase.ts) by the agents here they belong to.
TOPICS = {'master': 'nw-master', 'chief': 'chief', 'eng': 'eng', 'growth': 'growth', 'support': 'support', 'r1': 'refund',
          'e1': 'calsync', 'e2': 'invoice', 'ef': 'vat', 'pm': 'planmig', 'g1': 'pricing', 'g2': 'onboard', 's1': 'triage',
          's2': 'helpc'}


class Mock:
    """The web client's mock app endpoint on the showcase world, for Chats."""

    def __enter__(self):
        with socket.socket() as probe:
            if probe.connect_ex(('127.0.0.1', MOCK_PORT)) == 0:
                raise SystemExit(f'port {MOCK_PORT} is taken; set TUI_MOCK_PORT')
        # The worlds as committed, so an edit under way elsewhere doesn't change the stills.
        worlds = W.SCRATCH / 'worlds'
        worlds.mkdir(parents=True, exist_ok=True)
        archive = subprocess.run(['git', '-C', str(SITE), 'archive', 'HEAD', 'media/worlds'], check=True, capture_output=True).stdout
        subprocess.run(['tar', '-x', '-C', str(worlds)], input=archive, check=True)
        # The showcase world with each chat named by the conversation of its agent here,
        # so the chooser finds an agent's chat (o, Alt+v).
        keys = {topic: W.serialized_key('conversation', agent['provider'],
                                        str(uuid.uuid5(uuid.NAMESPACE_DNS, 'vendetta-demo-' + agent['id'])))
                for topic, agent in ((topic, next(a for a in N.AGENTS if a['id'] == id)) for topic, id in TOPICS.items())}
        (worlds / 'terminal.ts').write_text(
            'import showcase from "./media/worlds/showcase.ts";\n'
            f'export default function (m: any) {{ showcase(m); Object.assign(m.world.resumed, {json.dumps(keys)}); }}\n')
        env = {**os.environ, 'TZ': 'UTC', 'MOCK_DEMO': '1', 'MOCK_QUIET': '1', 'MOCK_WORLD': str(worlds / 'terminal.ts')}
        self.process = subprocess.Popen(['nice', '-n', '15', 'bun', 'mock/server.ts', '--port', str(MOCK_PORT)], cwd=WEB, env=env,
                                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.monotonic() + 30
        while True:
            with socket.socket() as probe:
                if probe.connect_ex(('127.0.0.1', MOCK_PORT)) == 0:
                    break
            if self.process.poll() is not None or time.monotonic() > deadline:
                raise SystemExit('the mock did not start')
            time.sleep(.2)
        return f'ws://127.0.0.1:{MOCK_PORT}/v1'

    def __exit__(self, *_):
        self.process.terminate()
        self.process.wait(timeout=10)


def people(w):
    """Two people under this worker, as `vendetta people add` leaves them, and what each has."""
    state = w.state / 'vendetta'
    instances = [dict(name=name, port=port, public_url=f'wss://{name}.example.org:{port}/v1', state='ready',
                      created='2026-11-22T00:00:00Z', display_name=display, master=True)
                 for name, display, port in (('dana', 'Dana', 8751), ('marco', 'Marco', 8752))]
    for name, value in (('instances.json', {'instances': instances}),
                        ('sharing.json', {'entries': [{'to': 'person:dana', 'what': 'claude'}, {'to': 'person:dana', 'what': 'git'},
                                                      {'to': 'person:marco', 'what': 'claude'}]})):
        fd = os.open(state / name, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, 'w') as file:
            file.write(json.dumps(value))


PLUGINS = '[people]\nmaster = false\n[plugins.diff]\n[plugins.forges]\nfake = true\n[plugins.apps]\n'
# The agents' work in northwind, committed as they would leave it: a base, then each one's change.
WORK = (
    ('billing: the webhook handler and refunds', {
        'src/billing/webhooks.ts': '''import { chargeInvoice } from "./charges";
import { events } from "./events";
import { receipts } from "./receipts";

export async function onInvoicePaid(event: StripeEvent) {
  const charge = await chargeInvoice(event.data.invoice);
  await events.record(event.id);
  await receipts.send(charge);
}
''',
        'src/calendar/recurrence.ts': '''import { addInterval } from "./time";

export function nextOccurrence(rule: Rule, after: Date) {
  return addInterval(rule.startUtc, rule.interval, after);
}
'''}),
    ('billing: record the event before charging', {
        'src/billing/webhooks.ts': '''import { chargeInvoice } from "./charges";
import { events } from "./events";
import { receipts } from "./receipts";

export async function onInvoicePaid(event: StripeEvent) {
  // A retried webhook finds its event and charges nothing.
  if (!(await events.claim(event.id))) return;
  const charge = await chargeInvoice(event.data.invoice, { idempotencyKey: event.id });
  await receipts.send(charge);
}
''',
        'src/billing/refunds.ts': '''import { charges } from "./charges";

/** Refunds a charge once, found by the webhook event that made it. */
export async function refundDouble(eventId: string, reason: string) {
  const charge = await charges.byIdempotencyKey(eventId);
  if (!charge || charge.refunded) return charge;
  return charges.refund(charge.id, { reason, idempotencyKey: `refund-${eventId}` });
}
'''}),
    ('calendar: store the rule\'s local time and zone', {
        'src/calendar/recurrence.ts': '''import { addInterval, fromZone, toZone } from "./time";

export function nextOccurrence(rule: Rule, after: Date) {
  const local = addInterval(rule.startLocal, rule.interval, toZone(after, rule.zone));
  return fromZone(local, rule.zone);
}
'''}),
)


BRANCHES = (None, 'fix/double-charge', 'fix/dst-drift')


def commit_work(w):
    """The base on main, then each agent's change on a branch of its own."""
    folder = w.checkout('northwind')
    for (subject, files), branch in zip(WORK, BRANCHES):
        if branch:
            W.git(folder, 'checkout', '-q', '-b', branch, 'main')
        for name, text in files.items():
            (folder / name).parent.mkdir(parents=True, exist_ok=True)
            (folder / name).write_text(text)
        W.git(folder, 'add', '-A')
        W.git(folder, 'commit', '-q', '-m', subject)
    W.git(folder, 'checkout', '-q', 'main')


def as_owner(w, *args, cwd=None):
    """`vendetta ARGS` in a terminal of the owner's, as the owner-only commands need."""
    done = w.root / f'owner-{time.monotonic_ns()}'
    command = ' '.join(shlex.quote(part) for part in (
        'env', f'XDG_STATE_HOME={w.state}', f'XDG_CONFIG_HOME={w.config_home}', f'XDG_RUNTIME_DIR={w.runtime}',
        f'XDG_DATA_HOME={w.env["XDG_DATA_HOME"]}', f'PATH={w.env["PATH"]}', str(W.BINARY), '--socket', w.socket,
        '--config', str(w.config), *args))
    w.tmux('new-window', '-d', '-t', 'holding:', '-c', str(cwd or w.root), 'sh', '-c', f'{command} > {done}.out 2>&1; echo $? > {done}',
           server=w.outer)
    w.wait_for(lambda: done.exists() and done.read_text().strip(), f'{args} did not finish', timeout=30)
    assert done.read_text().strip() == '0', (args, Path(f'{done}.out').read_text())
    return Path(f'{done}.out').read_text()


def changes(w):
    folder = w.checkout('northwind')
    for title, branch, agent in (("Key charges by the webhook's event id", 'fix/double-charge', 'refund'),
                                 ('Keep recurring events in local time', 'fix/dst-drift', 'calsync')):
        for attempt in range(10):
            try:
                as_owner(w, 'diff', 'open', title, '--branch', branch, '--base', 'main', '--agent', w.key_of(agent), cwd=folder)
                break
            except AssertionError:
                if attempt == 9:
                    raise
                time.sleep(1)  # The diff plugin is still starting.


# A stand-in password manager (the product's tests/stand_in_secrets.py) with the world's items.
VAULTS = {'vaults': [{'id': 'v-agents', 'name': 'Agents', 'writable': True}, {'id': 'v-personal', 'name': 'Personal', 'writable': True}],
          'items': [{'id': 'i-stripe', 'vault': 'v-agents', 'title': 'Stripe test key', 'kind': 'custom', 'fields': {'token': 'stand-in-1'}},
                    {'id': 'i-cloudflare', 'vault': 'v-agents', 'title': 'Cloudflare deploy', 'kind': 'login', 'fields': {'password': 'stand-in-2'}},
                    {'id': 'i-npm', 'vault': 'v-agents', 'title': 'npm', 'kind': 'custom', 'fields': {'token': 'stand-in-3'}},
                    {'id': 'i-bank', 'vault': 'v-personal', 'title': 'Bank', 'kind': 'login', 'fields': {'password': 'stand-in-4'}}]}
SECRET = 'test://Agents/Stripe test key/token'


def secrets(w):
    """Confirms the stand-in provider as the owner would, then the refund agent asks for a key."""
    w.wait_for(lambda: (w.root / 'vault-secrets/ready').exists(), 'the stand-in password manager did not start', timeout=30)
    for _ in range(20):
        out = as_owner(w, 'secret', 'confirm', '--json')
        pending = json.loads(out) if out.strip().startswith('{') else None
        if isinstance(pending, dict) and pending.get('hash'):
            as_owner(w, 'secret', 'confirm', '--hash', pending['hash'])
            break
        time.sleep(1)
    Path(str(w.root / 'specs/refund.json') + '.spawn').touch()


def bring_up(app_url):
    agents = [dict(agent) for agent in N.AGENTS]
    w = W.World(relay=True, cast=N, agents=agents, app_url=app_url, preview_fps=5, extra_config=PLUGINS)
    vault = w.root / 'vault-secrets'
    vault.mkdir()
    (vault / 'items.json').write_text(json.dumps(VAULTS))
    w.extra_config += (f'[plugins.fake-secrets]\ncommand = {json.dumps([sys.executable, str(W.REPO / "tests/stand_in_secrets.py"), str(vault), "--scheme", "test", "--plugin", "fake-secrets"])}\n'
                       '[secrets]\nagent_vaults = ["test://Agents"]\n')
    # Asked again until answered: the worker may not list the agent yet, and a wait ends.
    next(a for a in agents if a['id'] == 'refund')['spawn'] = [
        'sh', '-c', 'until "$@"; do sleep 2; done', 'sh', str(W.BINARY), '--config', str(w.config), 'secret', 'request', SECRET,
        '--reason', "Replay October's webhooks against the Stripe test account", '--wait', '600']
    w.fake_claude_bin()
    w.start_server()
    w.tmux('set-option', '-g', 'default-size', '80x39')
    # The preview's size in the default layout, so it shows an agent's whole screen.
    w.add_agents(size=(63, 17))
    commit_work(w)
    w.record_origins()
    people(w)
    shutil.copytree(W.REPO / 'marketplace', w.data / 'marketplace/vendetta')
    w.start_worker()
    changes(w)
    secrets(w)
    w.end_agent((80, 39))

    def seen():
        history = w.call('list_history', {'limit': 50})
        return any(entry.get('tab', '').endswith(N.ENDED['window']) for entry in history.get('entries', []))
    w.wait_for(seen, 'history did not record the ended fixture', timeout=25)
    w.add_schedules()
    w.tmux('kill-window', '-t', w.panes[N.ENDED['id']])
    w.wait_for(lambda: any(entry.get('exited') for entry in w.call('list_history', {'limit': 50}).get('entries', [])),
               'history did not mark the fixture ended', timeout=25)
    return w


def has(*texts):
    return lambda w: all(text in w.screen() for text in texts)


HINT = re.compile(r'│\s*([0-9]|[a-z]{2})\s')
# The glyph before the selected row's hint.
CARET = '\uf0da'


def chosen(w, title):
    return any(line.startswith('│' + CARET) and title in line[:60] for line in w.screen().split('\n'))


def pick(title, enter=False):
    """Selects the first row naming `title` by the jump hint the row shows, then
    opens it with `enter`. The list may still be sorting itself, so it checks."""
    def step(w):
        for _ in range(8):
            if chosen(w, title):
                break
            for line in w.screen().split('\n'):
                at = line.find(title)
                found = HINT.match(line.replace(CARET, ' ')[:at]) if 0 < at < 60 else None
                if found:
                    for key in found.group(1):
                        w.key(key, pause=.2)
                    break
            time.sleep(1)
        else:
            raise AssertionError(f'could not select {title}\n{w.screen()}')
        if enter:
            w.key('Enter', pause=1)
    return step


def project(name):
    """Opens `name`'s agents from the projects list."""
    return pick(name + ' ', enter=True)


TREE = '[tui.layout]\ncolumns = [{ panels = ["tree", "history 30%"] }, { width = 48, panels = ["preview"] }]\n'


def shot(steps, wanted, alt, config='', flags=(), cols=COLS, rows=ROWS, pane=(63, 17)):
    return dict(steps=steps, wanted=wanted, alt=alt, config=config, flags=flags, cols=cols, rows=rows, pane=pane)


LABEL = re.compile(r'\s*([0-9]|[a-z][0-9])\s')


def label(title):
    """Presses the label a list row naming `title` starts with."""
    def step(w):
        w.wait_for(lambda: title in w.screen(), f'{title} did not show', timeout=20)
        for line in w.screen().split('\n'):
            at = line.find(title)
            found = LABEL.match(line[:at]) if 0 < at < 50 else None
            if found:
                for key in found.group(1):
                    w.key(key, pause=.3)
                time.sleep(1)
                return
        raise AssertionError(f'no label for {title}\n{w.screen()}')
    return step


def chat(title):
    """Opens a chat in Chats by its title."""
    return ['C-g', label(title)]


def wait(*texts):
    def step(w):
        w.wait_for(lambda: has(*texts)(w), f'{texts} did not show', timeout=20)
    return step


def page(name):
    """The overview's tab `name`, by Tab."""
    def step(w):
        w.wait_for(lambda: name in w.screen().split('\n')[0], f'no {name} tab', timeout=20)
        for _ in range(8):
            line = w.screen().split('\n')[1]
            if line.strip().startswith(name):
                return
            w.key('Tab', pause=1)
        raise AssertionError(f'{name} did not open\n{w.screen()}')
    return step


# A step is a key name, a list of strings typed as text, or a function of the world.
SHOTS = {
    'tui-projects': shot([project('northwind'), pick('Refund flow')], ('Refund flow', 'Preview'),
                         'The chooser: projects with their agents\' states counted, northwind\'s agents beneath with each '
                         'manager over its team, and a live preview of the selected agent\'s terminal'),
    'tui-checkouts': shot([project('northwind-site'), pick('Pricing page')], ('feat/team-plan',),
                          'A project in two checkouts: a row for each, its agents beneath, each row ending with its '
                          'folder and branch'),
    'tui-tree': shot([pick('Inbox triage')], ('Inbox triage', 'Preview'),
                     'The chooser\'s tree layout: every project\'s agents in one list with their managers and states, '
                     'activity history below, and the selected agent\'s question in the preview', config=TREE, pane=(55, 28)),
    'tui-search': shot(['/', ['refund']], ('Refund flow',),
                       'Searching the chooser for "refund": the agents whose names, folders, or states match',
                       config=TREE, pane=(55, 28)),
    'tui-switcher': shot(['C-k', ['pla']], ('Plan migration',),
                         'Ctrl+K in the chooser: jump to any agent or project by a few letters'),
    'tui-needs-you': shot(['!'], ('Inbox triage', 'VAT on exports'),
                          'The chooser showing only the agents that need you: two questions and a permission request',
                          config=TREE, pane=(55, 28)),
    'tui-history-attention': shot(['g', '!'], ('Inbox triage',),
                                  'The chooser\'s activity history showing only what agents asked for'),
    'tui-new-agent': shot([project('northwind'), 'n'], ('New agent', 'Place'),
                          'The new agent dialog: provider, project, the place it runs with its OS and checkout, '
                          'profile, model, effort, and whether it is an agent or a manager'),
    'tui-new-manager': shot([project('northwind'), pick('VAT on exports'), 't', pick('Plan migration'), 't', 'n'],
                            ('Manager',), 'A new manager over two tagged agents, with its team\'s model and effort'),
    'tui-tasks': shot(['p'], ('Pick the team plan price',), 'Personal tasks in the chooser, by project, with '
                      'priority and dates, and the selected task\'s details'),
    'tui-calendar': shot(['C', 'PageDown'], ('Week',), 'The week calendar of personal tasks in the chooser'),
    'tui-schedules': shot([project('northwind'), pick('cron monday'), 's'], ('Schedules',),
                          'The chooser\'s schedules: each with when it runs in words, the next run, its agent, '
                          'recent runs, and prompt'),
    'tui-schedule-new': shot([project('help-centre'), pick('Help centre'), 's'], ('New schedule',),
                             'A new schedule in the chooser for the selected agent'),
    'tui-overview': shot(['w'], ('Needs you',), 'The overview in the chooser: agents as cards in lanes by what they '
                         'need from you, with the next schedules and today\'s tasks below', cols=150, rows=36),
    'tui-overview-filter': shot(['w', wait('Needs you'), 'f'], ('Project',), 'Filtering the overview by project, '
                                'provider, and team', cols=150, rows=36),
    'tui-changes': shot(['w', page('Changes')], ('Key charges',), 'The agents\' changes in the chooser', cols=150),
    'tui-diff': shot(['w', page('Changes'), wait('Key charges'), 'Enter'], ('recurrence.ts',),
                     'A change\'s diff in the chooser, one column, by file', cols=150),
    'tui-issues': shot(['w', page('Issues')], ('Issues',), 'Issues and pull requests in the chooser', cols=150),
    'tui-apps': shot(['w', page('Apps')], ('marketplace',), 'Apps in the chooser: those in use and the marketplace', cols=150),
    'tui-secret-request': shot(['w'], ('Stripe test key',), 'An agent asking for a key from your password manager: '
                               'the request on its overview card, and a tab of open requests', cols=150),
    # The Secrets page reads the password managers each minute.
    'tui-secrets': shot([lambda w: time.sleep(65), ',', wait('Secrets'), 'Enter'], ('Agents',), 'The Secrets page in the chooser\'s Settings: '
                        'vaults, what agents may read, and the grants given'),
    'tui-chats': shot(['C-g'], ('Inbox triage',), 'Chats in the chooser: the Master, then each project\'s chats '
                      'under their managers, with state, unread count, and last words'),
    'tui-chat-question': shot(chat('Inbox triage'), ('Refund the double charge',),
                              'An agent\'s question in the chooser\'s Chats: a number picks an option, or Other for '
                              'your own answer'),
    'tui-chat-approval': shot(chat('Calendar sync'), ('db:migrate',), 'An agent asking to run a database migration, answered by number in '
                              'the chooser\'s Chats'),
    'tui-chat-turn': shot(chat('Refund flow'), ('Refund flow',), 'A working turn in the chooser\'s Chats: in-between '
                          'responses folded to one line, the tool running, and the turn\'s clock'),
    'tui-chat-menu': shot(chat('Refund flow') + ['M-.'], ('Usage',), 'A chat\'s actions in the chooser: search, interrupt, pin, '
                          'mute, keep, ephemeral, usage, rename, picture, managers, changes, restart, stop, delete'),
    'tui-chat-usage': shot(chat('Refund flow') + ['M-.', label('Usage')], ('MODEL',), 'Usage and context of a running '
                           'agent in the chooser: model, context, tokens, and plan limits'),
    'tui-chat-find': shot(chat('Refund flow') + ['f', ['webhook']], ('webhook',), 'Finding words in a chat in the chooser'),
    'tui-people': shot(['U', 'Down', 'Down'], ('Dana', 'Git'), 'People in the chooser: each person, what they have '
                       'from you, and their projects'),
    'tui-close': shot([project('northwind'), pick('Invoice expor'), 'x'], ('Close',),
                      'Closing an agent in the chooser: what closes and what is deleted, listed first'),
    'tui-rename': shot([project('northwind'), pick('Invoice expor'), 'R'], ('Rename',), 'Renaming an agent for '
                       'every client from the chooser'),
    'tui-edit-project': shot([pick('northwind '), 'Y'], ('Colour',), 'Editing a project in the chooser: its name, '
                             'colour, and default place'),
    'tui-preview-chat': shot([project('help-centre'), pick('Inbox triage'), 'M-v'], ('Refund the double',),
                             'The chooser\'s preview showing the selected agent\'s chat, its question answered by number'),
    # Last: the fold stays for the choosers after it.
    'tui-team-fold': shot([pick('[Manager] Engin'), 'Space'], ('\ueab65',),
                          'A manager\'s team folded in the chooser: how many it hides, and the icon of a question or '
                          'approval among them', config=TREE, pane=(55, 28)),
}


FAILED = []
# The stand-in password manager's names, as the company's would read.
STAND_IN = {'fixture@example.invalid': 'Ilya', 'Fixture Vault': 'Company vault'}


def stand_in(text):
    lines = []
    for line in text.split('\n'):
        for old, new in STAND_IN.items():
            while old in line:
                line = line.replace(old, new, 1) + ' ' * (len(old) - len(new))
        lines.append(line)
    return '\n'.join(lines)


def shoot(w, slug, draft):
    spec = SHOTS[slug]
    config = None
    if spec['config']:
        config = w.root / f'{slug}.toml'
        config.write_text(w.config.read_text() + spec['config'])
    cols, rows = spec['cols'], spec['rows']
    # Every agent still runs: a fixture that stopped says why beside its spec.
    alive = set(w.tmux('list-panes', '-a', '-F', '#{pane_id}').split('\n'))
    gone = [id for id, pane in w.panes.items() if pane not in alive and id != N.ENDED['id']]
    if gone:
        notes = {path.name: path.read_text() for path in (w.root / 'specs').iterdir() if path.suffix in ('.stopped', '.err')}
        print(f'===== {slug} FAILED: {gone} stopped: {notes}', flush=True)
        FAILED.append(slug)
        return
    # Each agent's pane at the preview's size, so the preview shows its whole screen.
    for pane in w.panes.values():
        subprocess.run(['tmux', '-L', w.server, 'resize-window', '-t', pane, '-x', str(spec['pane'][0]), '-y', str(spec['pane'][1])],
                       env=w.env, capture_output=True)
    w.open_chooser(cols, rows, *spec['flags'], config=config)
    try:
        w.wait_for(lambda: has('northwind', 'Activity history')(w), 'the chooser did not render', timeout=30)
        time.sleep(3)
        for step in spec['steps']:
            if callable(step):
                step(w)
            elif isinstance(step, list):
                for text in step:
                    w.tmux('send-keys', '-l', '-t', w.chooser, text, server=w.outer)
                    time.sleep(.4)
            else:
                w.key(step, pause=1)
        w.wait_for(lambda: has(*spec['wanted'])(w), f'{slug}: {spec["wanted"]} did not show', timeout=20)
        text = stand_in(w.settled_capture(quiet=1.5))
        if draft:
            print(f'===== {slug}\n{run.plain(text)}', flush=True)
        else:
            run.still(slug, text, cols, rows, spec['alt'])
    except AssertionError as error:
        print(f'===== {slug} FAILED: {error}', flush=True)
        print(w.tmux('list-windows', '-a', '-F', '#{session_name}:#{window_name}'), flush=True)
        FAILED.append(slug)
    finally:
        w.close_chooser()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--only', default=','.join(SHOTS), help='slugs to make, comma separated')
    parser.add_argument('--draft', action='store_true', help='print each screen instead of writing it')
    args = parser.parse_args()
    with Mock() as app_url:
        w = bring_up(app_url)
        try:
            for slug in args.only.split(','):
                shoot(w, slug, args.draft)
        finally:
            w.close()
    if FAILED:
        raise SystemExit(f'not made: {", ".join(FAILED)}')


if __name__ == '__main__':
    main()
