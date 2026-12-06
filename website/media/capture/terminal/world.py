"""The demo world on an owned tmux server, worker, and state directory."""
import datetime as dt
import hashlib
import itertools
import json
import os
from pathlib import Path
import shutil
import socket as sockets
import subprocess
import sys
import tempfile
import time
import uuid

SRC = Path(__file__).resolve().parent
# Scratch files; set CAPTURE_SCRATCH to keep them somewhere else.
SCRATCH = Path(os.environ.get('CAPTURE_SCRATCH') or Path.home() / '.cache/vendetta-site-capture/terminal')
RUN = SCRATCH / 'run'
# The product checkout is only read: tests/owned_worker.py starts and stops the owned worker.
REPO = Path(os.environ.get('VENDETTA_REPO') or Path(__file__).resolve().parents[4])
sys.path.insert(0, str(REPO / 'tests'))
sys.dont_write_bytecode = True
import owned_worker  # noqa: E402

BINARY = Path(os.environ.get('VENDETTA_BIN') or Path.home() / '.local/bin/vendetta')
BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()
PROJECT_PATHS = {'hub': '~/projects/atlas-hub', 'atlas-api': '~/projects/atlas-api',
                 'atlas-web': '~/projects/atlas-web', 'infra': '~/projects/atlas-infra'}
MIN, HOUR = 60, 3600
# id, project, tmux window, provider, title, state, seconds since last change, launched by, branch
AGENTS = [
    dict(id='master', project='hub', window='master', provider='claude', title='Master', state='idle', ago=18 * MIN, branch='main'),
    dict(id='auth', project='atlas-api', window='auth-tests', provider='claude', title='Fix flaky auth tests', state='running', ago=7, by='master', branch='fix/auth-flake'),
    dict(id='rate', project='atlas-api', window='rate-limit', provider='omp', title='Add rate limiting', state='input', ago=4 * MIN, question=True, detail='Where should the limiter keep its counters?', branch='feat/rate-limit'),
    dict(id='prs', project='atlas-api', window='reviews', provider='codex', title='Review open PRs', state='idle', ago=37 * MIN, branch='main'),
    dict(id='checkout', project='atlas-web', window='checkout', provider='claude', title='Checkout redesign', state='approval', ago=2 * MIN, by='master', branch='feat/one-page-checkout'),
    dict(id='react', project='atlas-web', window='react-19', provider='codex', title='Upgrade to React 19', state='running', ago=48, by='checkout', branch='chore/react-19'),
    dict(id='pg', project='infra', window='postgres', provider='omp', title='Postgres 17 upgrade', state='running', ago=23, by='master', branch='chore/postgres-17'),
    dict(id='audit', project='infra', window='audit', provider='claude', title='Nightly dependency audit', state='idle', ago=3 * HOUR + 12 * MIN, schedule='nightly-audit', branch='main'),
]
# A conversation that ended, for "Recently ended" and the history's exited entries.
ENDED = dict(id='images', project='infra', window='Bump base images', provider='codex', title='Bump base images', state='idle', ago=1 * HOUR + 26 * MIN, branch='chore/base-images')
TITLE_PREFIX = {'omp': 'π ', 'claude': '✳ ', 'codex': ''}
TODAY = dt.datetime.now(dt.timezone.utc).date()
TASKS = [
    {'id': '1', 'hash': 'a', 'title': 'Rotate the staging API keys', 'status': 'open', 'priority': 'urgent',
     'deadline': {'date': TODAY.isoformat(), 'zone': 'UTC'}, 'project_ids': ['infra']},
    {'id': '2', 'hash': 'b', 'title': 'Decide the rate limit tiers', 'status': 'in_progress', 'priority': 'high',
     'deadline': {'date': TODAY.isoformat(), 'zone': 'UTC'}, 'project_ids': ['atlas-api']},
    {'id': '3', 'hash': 'c', 'title': 'Review the checkout copy with design', 'status': 'open',
     'deadline': {'date': (TODAY + dt.timedelta(days=2)).isoformat(), 'zone': 'UTC'}, 'project_ids': ['atlas-web']},
    {'id': '4', 'hash': 'd', 'title': 'Write the Postgres 17 runbook', 'status': 'open', 'project_ids': ['infra']},
]
# A plugin the owned worker supervises, so it may arrange the board: it passes
# each request sent to its socket on to the worker (tests/tmux_canvas.py).
RELAY = r"""
import json, os, select, socket, sys
worker = socket.socket(socket.AF_UNIX)
worker.connect(os.environ['VENDETTA_CONTROL_SOCKET'])
stream = worker.makefile('rw')
calls = 0
def call(method, params):
    global calls
    calls += 1
    stream.write(json.dumps({'type': 'request', 'id': calls, 'method': method, 'params': params}) + '\n')
    stream.flush()
    while True:
        frame = json.loads(stream.readline())
        if frame.get('type') == 'response' and frame.get('id') == calls:
            return frame
hello = call('hello', {'plugin': 'canvas-relay', 'protocol': 1})
if hello.get('error') is not None:
    sys.exit(f'hello failed: {hello}')
path = sys.argv[1]
if os.path.exists(path):
    os.unlink(path)
server = socket.socket(socket.AF_UNIX)
server.bind(path)
server.listen()
while True:
    ready = select.select([server, sys.stdin], [], [])[0]
    if sys.stdin in ready and not os.read(sys.stdin.fileno(), 1):
        break
    if server in ready:
        client, _ = server.accept()
        with client, client.makefile('rw') as lines:
            request = json.loads(lines.readline())
            lines.write(json.dumps(call(request['method'], request['params'])) + '\n')
            lines.flush()
"""


def launch_key(*parts):
    h = hashlib.sha256()
    for part in parts:
        data = part.encode()
        h.update(len(data).to_bytes(8, 'little'))
        h.update(data)
    return h.hexdigest()


def serialized_key(kind, *values):
    key = f'vendetta:{kind}:v1'
    for value in values:
        key += f'/{len(value.encode())}:{value}'
    return key


WORLDS = itertools.count(1)


class Cast:
    """The developer world above, as a cast; northwind.py is the company world's."""
    PROJECT_PATHS, AGENTS, ENDED, TASKS = PROJECT_PATHS, AGENTS, ENDED, TASKS
    WORKTREES, ORIGINS = {}, {}
    PROJECT_NAMES = {'atlas-api': 'atlas-api', 'atlas-web': 'atlas-web', 'infra': 'infra'}


def git(folder, *args):
    subprocess.run(['git', '-c', 'init.defaultBranch=main', '-c', 'user.name=Demo', '-c', 'user.email=demo@example.invalid',
                    '-c', 'commit.gpgsign=false', *args], cwd=folder, check=True, capture_output=True, text=True,
                   env={**{k: v for k, v in os.environ.items() if not k.startswith('GIT_')},
                        'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null'})


class World:
    def __init__(self, *, name='vtcap', extra_config='', agents=None, tasks=True, foot=True, relay=False, preview_fps=5, host_config='',
                 cast=Cast, app_url=None, chooser_config=''):
        self.server = f'{name}-{os.getpid()}-{next(WORLDS)}'
        # The chooser runs on a server of its own, as if outside tmux, so the
        # world's server holds nothing but the demo's projects.
        self.outer = self.server + '-view'
        self.foot = foot
        self.relay = relay
        self.scheduler = False
        self.preview_fps = preview_fps
        self.host_config = host_config
        self.view = None
        self.cast = cast
        self.agents = cast.AGENTS if agents is None else agents
        self.app_url = app_url
        self.chooser_config = chooser_config
        self.extra_config = extra_config
        self.tasks = tasks
        self.root = RUN / self.server
        shutil.rmtree(self.root, ignore_errors=True)
        self.root.mkdir(parents=True)
        self.bin = self.root / 'bin'
        self.bin.mkdir()
        # Sockets need short paths; everything else stays in the scratch directory.
        self.runtime = Path(tempfile.mkdtemp(prefix='vtc-', dir='/tmp'))
        # Project directories too: the preview names an agent's directory, and a short
        # one is shown whole, where capture swaps it for the demo's path.
        self.projects = self.runtime / 'projects'
        # The Claude helper's socket is under the state directory, so that is short too.
        self.state = self.runtime / 'state'
        self.config_home = self.root / 'config'
        (self.state / 'vendetta').mkdir(parents=True, mode=0o700)
        (self.config_home / 'vendetta').mkdir(parents=True, mode=0o700)
        (self.root / 'cache').mkdir()
        (self.root / 'vault').mkdir()
        self.config = self.config_home / 'vendetta/config.toml'
        # Nothing here reaches the owner's password manager or Vendetta.
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(('VENDETTA', 'PROTON_PASS'))}
        for key in ('TMUX', 'TMUX_PANE', 'NO_COLOR', 'WAYLAND_DISPLAY', 'HYPRLAND_INSTANCE_SIGNATURE', 'DISPLAY',
                    'DBUS_SESSION_BUS_ADDRESS', 'CLAUDECODE', 'CLAUDE_CODE_ENTRYPOINT'):
            self.env.pop(key, None)
        self.env.update(TERM='xterm-256color', COLORTERM='truecolor', XDG_STATE_HOME=str(self.state),
                        XDG_CONFIG_HOME=str(self.config_home), XDG_CACHE_HOME=str(self.root / 'cache'),
                        XDG_RUNTIME_DIR=str(self.runtime),
                        PATH=f'{self.bin}{os.pathsep}{os.environ["PATH"]}', LANG='C.UTF-8', LC_ALL='C.UTF-8', TZ='UTC')
        # Under the runtime folder, which capture shows as ~, so the Master's folder reads as it would.
        self.env['XDG_DATA_HOME'] = str(self.runtime / '.local/share')
        # The worker's data (the Master's and chats' folders) is the world's own.
        self.data = owned_worker.own_data(self.env)
        self.panes = {}
        self.worker_cm = None
        self.chooser = None
        self.socket = None
        self.now = time.time()

    def tmux(self, *args, server=None):
        return subprocess.check_output(['tmux', '-L', server or self.server, *args], env=self.env, text=True, timeout=10).rstrip('\n')

    def write_config(self, **extra):
        hub = self.root / 'hub.py'
        shutil.copy(SRC / 'hub_fixture.py', hub)
        hub.chmod(0o700)
        Path(f'{hub}.tasks.json').write_text(json.dumps(self.cast.TASKS))
        Path(f'{hub}.projects.json').write_text(json.dumps(self.cast.PROJECT_NAMES))
        hub_table = (f'[plugins.personal-hub]\nexecutable = {json.dumps(str(hub))}\n'
                     f'vault = {json.dumps(str(self.root / "vault"))}\npoll_seconds = 3600\n') if self.tasks else ''
        self.config.write_text(f'''icons = "nerd"
[tui]
view = "agents"
large_icons = false
refresh_ms = 500
[tui.preview]
fps = {self.preview_fps}
min_width = 100
[tui.compact]
mode = "never"
[plugins.terminal-tmux]
socket = {json.dumps(self.socket)}
{self.host_config}
[plugins.dashboard]
[auto_delete]
enabled = false
{'[master.start]' + chr(10) if any(a.get('master') for a in self.agents) else ''}{hub_table}{self.extra_config}
''')
        if self.relay:
            script = self.root / 'relay.py'
            script.write_text(RELAY)
            with self.config.open('a') as file:
                file.write('[plugins.canvas-relay]\ncommand = '
                           f'{json.dumps([sys.executable, str(script), str(self.runtime / "relay.sock")])}\n')

    def display_path(self, agent):
        return '~/.local/share/vendetta/master' if agent.get('master') else self.cast.PROJECT_PATHS[agent['project']]

    def folder(self, agent):
        """The agent's working folder: its project's checkout, a git repository (a folder in
        none is in Chats), or the Master's own folder."""
        if agent.get('master'):
            return owned_worker.master_directory(self.env, make=True)
        return self.checkout(agent['project'])

    def checkout(self, project):
        name = self.cast.PROJECT_PATHS[project].rsplit('/', 1)[1]
        folder = self.projects / name
        if folder.exists():
            return folder
        if project in self.cast.WORKTREES:
            main, branch = self.cast.WORKTREES[project]
            git(self.checkout(main), 'worktree', 'add', '-q', '-b', branch, str(folder))
            return folder
        folder.mkdir(parents=True)
        git(folder, 'init', '-q')
        if project in self.cast.ORIGINS:
            git(folder, 'remote', 'add', 'origin', self.cast.ORIGINS[project])
        git(folder, 'commit', '-q', '--allow-empty', '-m', 'start')
        return folder

    def session_of(self, agent):
        return owned_worker.CHATS if agent.get('master') else agent['project']

    def spec_for(self, agent, session_ids):
        path = self.root / 'specs' / f'{agent["id"]}.json'
        path.parent.mkdir(exist_ok=True)
        path.write_text(json.dumps(dict(
            provider=agent['provider'], state=agent['state'], session_id=session_ids[agent['id']],
            updated_ms=int((self.now - agent['ago']) * 1000), detail=agent.get('detail', ''),
            question=agent.get('question', False), screen=agent.get('screen', agent['id']),
            title_raw=TITLE_PREFIX[agent['provider']] + agent['title'],
            display_path=self.display_path(agent), branch=agent['branch'],
            binary=str(BINARY), config=str(self.config), foot=self.foot,
            interactive=agent.get('interactive', False), options=agent.get('options'), spawn=agent.get('spawn'))))
        return path

    def start_server(self, status=False):
        self.session_ids = {a['id']: str(uuid.uuid5(uuid.NAMESPACE_DNS, 'vendetta-demo-' + a['id'])) for a in self.agents}
        self.session_ids[self.cast.ENDED['id']] = str(uuid.uuid5(uuid.NAMESPACE_DNS, 'vendetta-demo-' + self.cast.ENDED['id']))
        # A holding session lets options be set before the first project exists.
        self.tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'holding', '-x', '120', '-y', '40', 'sleep 3600')
        self.socket = self.tmux('display-message', '-p', '#{socket_path}')
        self.tmux('set-option', '-g', 'status', 'on' if status else 'off')
        self.tmux('set-option', '-g', 'automatic-rename', 'off')
        self.tmux('set-option', '-g', 'window-size', 'manual')
        self.tmux('set-option', '-g', 'history-limit', '2000')
        self.tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'holding', '-x', '120', '-y', '40', 'sleep 3600', server=self.outer)
        self.tmux('set-option', '-g', 'status', 'off', server=self.outer)
        self.tmux('set-option', '-g', 'window-size', 'manual', server=self.outer)
        self.tmux('set-option', '-g', 'default-terminal', 'tmux-256color', server=self.outer)
        # Shift+Enter reaches the chooser as its own key.
        self.tmux('set-option', '-g', 'extended-keys', 'always', server=self.outer)
        self.tmux('set-option', '-g', 'extended-keys-format', 'csi-u', server=self.outer)
        self.write_config()

    def add_agents(self, size=(84, 30), sizes=None, agents=None):
        sizes = sizes or {}
        cmd = [sys.executable, str(SRC / 'fixture_agent.py')]
        known = set(self.tmux('list-sessions', '-F', '#{session_name}').split('\n'))
        agents = self.agents if agents is None else agents
        for agent in agents:
            spec = self.spec_for(agent, self.session_ids)
            w, h = sizes.get(agent['id'], size)
            project_dir = self.folder(agent)
            session = self.session_of(agent)
            if session not in known:
                pane = self.tmux('new-session', '-d', '-s', session, '-n', agent['window'], '-x', str(w), '-y', str(h),
                                 '-c', str(project_dir), '-P', '-F', '#{pane_id}', *cmd, str(spec))
                known.add(session)
            else:
                pane = self.tmux('new-window', '-d', '-t', '=' + session + ':', '-n', agent['window'],
                                 '-c', str(project_dir), '-P', '-F', '#{pane_id}', *cmd, str(spec))
            self.tmux('resize-window', '-t', pane, '-x', str(w), '-y', str(h))
            agent['pane'] = pane
            self.panes[agent['id']] = pane
        if 'holding' in known:
            subprocess.run(['tmux', '-L', self.server, 'kill-session', '-t', 'holding'], env=self.env, capture_output=True)

    def stat_start(self, pid):
        return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]

    def server_key(self):
        server = self.tmux('display-message', '-p', '#{socket_path},#{pid}')
        return server + ',' + self.stat_start(server.rsplit(',', 1)[1]) + ',' + BOOT

    def record_origins(self):
        """What launched each agent, as Vendetta's launch journal records it."""
        store = self.state / 'vendetta/conversation-launches'
        store.mkdir(mode=0o700, exist_ok=True)
        server = self.server_key()
        by_id = {a['id']: a for a in self.agents}
        for agent in self.agents:
            launcher, schedule = agent.get('by'), agent.get('schedule')
            if not launcher and not schedule:
                continue
            pid = int(self.tmux('display-message', '-p', '-t', agent['pane'], '#{pane_pid}'))
            saved = dict(provider=agent['provider'], cwd=str(self.root), command=[agent['provider']])
            if launcher:
                parent = by_id[launcher]
                saved['launched_by'] = serialized_key('conversation', parent['provider'], self.session_ids[launcher])
            if schedule:
                saved['scheduled_by'] = schedule
            path = store / f'process-{launch_key(server, str(pid), self.stat_start(pid))}.json'
            fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, 'w') as file:
                file.write(json.dumps(saved))

    def wait_for(self, fn, message, timeout=20):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            value = fn()
            if value:
                return value
            time.sleep(.08)
        raise AssertionError(f'{message}\n{self.screen() if self.chooser else ""}')

    def key_of(self, agent_id):
        agent = next(a for a in self.agents if a['id'] == agent_id)
        return serialized_key('conversation', agent['provider'], self.session_ids[agent_id])

    def write_flags(self):
        """Teams, mutes, and kept conversations, as the worker saves them."""
        state = self.state / 'vendetta'
        def private(name, value):
            fd = os.open(state / name, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
            with os.fdopen(fd, 'w') as file:
                file.write(json.dumps(value))
        managers, joined = {}, itertools.count(1)
        for agent in self.agents:
            if agent.get('team'):
                members = [self.key_of(member) for member in agent['team'] if any(a['id'] == member for a in self.agents)]
                managers[self.key_of(agent['id'])] = dict(members=members, joined={m: next(joined) for m in members}, briefed=True)
        if managers:
            private('teams.json', dict(managers=managers, next=next(joined)))
        for flag, name in (('muted', 'mutes.json'), ('kept', 'kept.json')):
            keys = sorted(self.key_of(a['id']) for a in self.agents if a.get(flag))
            if keys:
                private(name, keys)

    def start_worker(self):
        self.write_flags()
        self.worker_cm = owned_worker.worker(BINARY, self.socket, self.config, self.env, self.root / 'worker.log')
        return self.worker_cm.__enter__()

    def fake_claude_bin(self):
        """Anything the worker might launch finds a harmless stand-in first: a
        resumed demo conversation is its fixture again, anything else waits."""
        specs = self.root / 'specs'
        for name in ('claude', 'codex', 'omp', 'opencode', 'gemini'):
            path = self.bin / name
            path.write_text(f"""#!{sys.executable}
import json, os, sys, time
from pathlib import Path
for spec in sorted(Path({str(specs)!r}).glob('*.json')):
    known = json.loads(spec.read_text())
    if known['provider'] == {name!r} and any(known['session_id'] in arg for arg in sys.argv[1:]):
        os.execv(sys.executable, [sys.executable, {str(SRC / 'fixture_agent.py')!r}, str(spec)])
time.sleep(3600)
""")
            path.chmod(0o755)

    def attach_view(self, session, cols, rows):
        """A terminal attached to the world's tmux server, as the owner's would be."""
        self.tmux('set-option', '-g', 'terminal-features', ',*:RGB:extkeys')
        for _ in range(5):
            self.view = self.tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'holding:', '-n', 'view', 'env', '-u', 'TMUX',
                                  '-u', 'TMUX_PANE', 'tmux', '-L', self.server, 'attach-session', '-t', session, server=self.outer)
            self.tmux('resize-window', '-t', self.view, '-x', str(cols), '-y', str(rows), server=self.outer)
            time.sleep(1)
            alive = self.view in self.tmux('list-panes', '-a', '-F', '#{pane_id}', server=self.outer).split()
            if alive and self.tmux('list-clients', '-F', '#{client_name}'):
                break
        else:
            raise AssertionError('the view did not attach')
        self.chooser = self.view
        time.sleep(.5)

    def call(self, method, params=None):
        """A worker method's result, through the relay plugin."""
        deadline = time.monotonic() + 15
        while True:
            connection = sockets.socket(sockets.AF_UNIX)
            try:
                connection.connect(str(self.runtime / 'relay.sock'))
                break
            except (FileNotFoundError, ConnectionRefusedError):
                connection.close()
                if time.monotonic() > deadline:
                    raise AssertionError('the relay plugin did not start')
                time.sleep(.1)
        with connection, connection.makefile('rw') as lines:
            lines.write(json.dumps({'method': method, 'params': params or {}}) + '\n')
            lines.flush()
            frame = json.loads(lines.readline())
        assert frame.get('error') is None, frame
        return frame['result']

    def open_chooser(self, cols, rows, *flags, config=None):
        command = ['env', '-u', 'TMUX', '-u', 'TMUX_PANE', f'XDG_STATE_HOME={self.state}', f'XDG_CONFIG_HOME={self.config_home}',
                   f'XDG_RUNTIME_DIR={self.runtime}', f'XDG_DATA_HOME={self.env["XDG_DATA_HOME"]}', 'TZ=UTC', f'PATH={self.env["PATH"]}',
                   *([f'VENDETTA_TUI_APP_URL={self.app_url}', 'VENDETTA_TUI_APP_TOKEN=mock-token'] if self.app_url else []),
                   str(BINARY), '--socket', self.socket,
                   '--config', str(config or self.config), 'tui', *flags]
        self.chooser = self.tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'holding:', '-n', 'chooser', *command, server=self.outer)
        self.tmux('resize-window', '-t', self.chooser, '-x', str(cols), '-y', str(rows), server=self.outer)
        time.sleep(.3)

    def close_chooser(self):
        if self.chooser:
            subprocess.run(['tmux', '-L', self.outer, 'kill-pane', '-t', self.chooser], env=self.env, capture_output=True)
            self.chooser = None
            time.sleep(.2)

    def screen(self):
        return self.tmux('capture-pane', '-p', '-t', self.chooser, server=self.outer).replace('\u00a0', ' ')

    def ansi(self, target=None, server=None):
        return self.tmux('capture-pane', '-e', '-p', '-N', '-t', target or self.chooser, server=server or self.outer)

    def key(self, *keys, pause=.25):
        self.tmux('send-keys', '-t', self.chooser, *keys, server=self.outer)
        time.sleep(pause)

    def settled_capture(self, target=None, server=None, quiet=.8, timeout=15):
        """The pane's ANSI once it has stopped changing."""
        deadline = time.monotonic() + timeout
        last = self.ansi(target, server)
        since = time.monotonic()
        while time.monotonic() < deadline:
            time.sleep(.1)
            now = self.ansi(target, server)
            if now != last:
                last, since = now, time.monotonic()
            elif time.monotonic() - since >= quiet:
                return last
        return last

    def schedule_cli(self, *args):
        return subprocess.check_output([str(BINARY), '--socket', self.socket, '--config', str(self.config), 'schedule', *args],
                                       env=self.env, text=True, timeout=60)

    def add_schedules(self):
        """Two schedules well in the future, and the schedule worker, as Coming up shows them."""
        cwd = self.root / 'projects'
        soon = dt.datetime.now(dt.timezone.utc) + dt.timedelta(hours=5)
        schedules = getattr(self.cast, 'SCHEDULES', (
            ('nightly-audit', 'infra', 'claude', 'Run the nightly dependency audit', 'soon'),
            ('pr-sweep', 'atlas-api', 'codex', 'Sweep stale PRs and summarize what needs a reviewer', '0 9 * * 1'),
        ))
        for sid, project, provider, prompt, cron in schedules:
            cron = f'0 {soon.hour} * * *' if cron == 'soon' else cron
            directory = self.checkout(project)
            self.schedule_cli('add', '--id', sid, '--provider', provider, '--cwd', str(directory), '--tmux-session', project,
                              '--prompt', prompt, '--cron', cron, '--new')
        self.schedule_cli('start')
        self.scheduler = True

    def end_agent(self, size=(80, 30)):
        """An agent the worker saw, then saw end."""
        self.add_agents(sizes={self.cast.ENDED['id']: size}, agents=[self.cast.ENDED])
        pane = self.panes[self.cast.ENDED['id']]
        pid = int(self.tmux('display-message', '-p', '-t', pane, '#{pane_pid}'))
        return pid

    def close(self):
        if self.scheduler:
            try:
                self.schedule_cli('stop')
            except Exception as error:  # noqa: BLE001
                print('schedule stop:', error, file=sys.stderr)
        if self.worker_cm:
            try:
                self.worker_cm.__exit__(None, None, None)
            except Exception as error:  # noqa: BLE001
                print('worker stop:', error, file=sys.stderr)
        # Clients leave before their sessions go.
        subprocess.run(['tmux', '-L', self.server, 'detach-client', '-a'], env=self.env, capture_output=True)
        for client in subprocess.run(['tmux', '-L', self.server, 'list-clients', '-F', '#{client_name}'], env=self.env,
                                     capture_output=True, text=True).stdout.split():
            subprocess.run(['tmux', '-L', self.server, 'detach-client', '-t', client], env=self.env, capture_output=True)
        subprocess.run(['tmux', '-L', self.server, 'kill-server'], env=self.env, capture_output=True)
        subprocess.run(['tmux', '-L', self.outer, 'kill-server'], env=self.env, capture_output=True)
        shutil.rmtree(self.runtime, ignore_errors=True)
        tmp = Path(self.env.get('TMUX_TMPDIR', '/tmp')) / f'tmux-{os.getuid()}'
        for name in (self.server, self.outer):
            (tmp / name).unlink(missing_ok=True)
        shutil.rmtree(self.root, ignore_errors=True)
