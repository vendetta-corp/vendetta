#!/usr/bin/env python3
"""The diff plugin's pages in the chooser, on an owned tmux server and worker
with the real dashboard and diff plugins: a fixture agent in a fixture repo
opens a change with `vendetta diff open`; the agent card's actions menu has
the plugin's Changes item, which opens the agent's changes; the change draws
as a document: its file tree, its files' unified lines with their numbers,
and the lockfile folded until Enter opens it; a line marked with `m` and a
note, sent with `M` and a message, reaches the agent as the apps' marks do;
a new commit's revision is picked from the revision picker in the page's
place; Esc goes back through the pages opened. Screens go to --shots when given.

Usage, after cargo build --profile itest --locked: tests/tmux_diff_pages.py [--shots DIR]
"""
import argparse
import contextlib
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time

import owned_worker
from fixtures import pane_input  # noqa: E402
from fixtures import build, codex_screen  # noqa: E402
from fixtures import git_env  # noqa: E402

# The fixture agent: what it is sent goes to a file; a command the test
# leaves runs as its child, as an agent's tool would.
AGENT = r'''
import ctypes, json, os, pathlib, select, subprocess, sys, tty
ctypes.CDLL(None).prctl(15, b"codex", 0, 0, 0)
command, received, fixtures = map(pathlib.Path, sys.argv[1:])
sys.path.append(str(fixtures))
from codex_screen import Screen
tty.setraw(0)
screen = Screen()
typed, pasting = "", False


def draw():
    """Codex's prompt with what is typed in it: Vendetta types only into one it sees."""
    screen.draw(["diff fixture agent ready", "", *screen.composer(typed.replace("\n", "\r\n  ")), "  gpt-6 xhigh"])


draw()
while True:
    if select.select([0], [], [], .1)[0]:
        data = os.read(0, 65536)
        if not data:
            break
        with received.open("ab") as out:
            out.write(data)
        for part in data.decode(errors="replace").replace("\x1b[200~", "\0(").replace("\x1b[201~", "\0)").split("\0"):
            if part[:1] in ("(", ")"):
                pasting, part = part[0] == "(", part[1:]
            for key in part:
                if key in "\r\n":
                    typed = typed + "\n" if pasting or key == "\n" else ""
                elif key == "\x7f":
                    typed = typed[:-1]
                elif key >= " ":
                    typed += key
        draw()
    if command.exists():
        argv = json.loads(command.read_text())
        command.unlink()
        run = subprocess.run(argv, capture_output=True, text=True)
        result = command.with_name("agent-command.tmp")
        result.write_text(json.dumps(dict(code=run.returncode, out=run.stdout, err=run.stderr)))
        result.replace(command.with_name("agent-result.json"))
'''

BOOT = Path('/proc/sys/kernel/random/boot_id').read_text().strip()
ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')
SERVER = f'vendetta-diff-pages-{os.getpid()}'
ENV = {**os.environ, 'TERM': 'xterm-256color'}
for name in ('TMUX', 'TMUX_PANE', 'NO_COLOR', 'VENDETTA_SESSION_PROFILE'):
    ENV.pop(name, None)
parser = argparse.ArgumentParser()
parser.add_argument('--shots', type=Path, help='Write each checked screen here')
args = parser.parse_args()


def tmux(*arguments):
    return subprocess.check_output(['tmux', '-L', SERVER, *arguments], env=ENV, text=True).strip()


def git(repo, *arguments):
    return subprocess.run(['git', '-C', str(repo), '-c', 'user.name=T', '-c', 'user.email=t@example.invalid',
                           '-c', 'commit.gpgsign=false', *arguments], check=True, capture_output=True,
                          text=True, env={**git_env.clean(ENV), 'GIT_CONFIG_GLOBAL': '/dev/null'}).stdout.strip()


def commit(repo, name, text, message):
    (repo / name).write_text(text)
    git(repo, 'add', name)
    git(repo, 'commit', '-q', '-m', message)


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            os.read(master, 65536)
        except OSError:
            break


def screen():
    return tmux('capture-pane', '-p', '-t', chooser).replace(' ', ' ')


def wait_for(fn, description, timeout=30):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        drain()
        result = fn()
        if result:
            return result
        time.sleep(0.06)
    raise AssertionError(f'{description}\n{screen()}')


def key(*keys):
    tmux('send-keys', '-t', chooser, *keys)
    pane_input.read_by(tmux, chooser)
    drain()


def text(value):
    tmux('send-keys', '-t', chooser, '-l', '--', value)
    pane_input.read_by(tmux, chooser)


def selected(menu=False):
    """The row the focus is on, drawn with the focus bar: the page's, or in the `menu` open over
    it, below the row it was opened from."""
    marked = [line.split('▌', 1)[1] for line in screen().splitlines() if '▌' in line]
    return marked[-1 if menu else 0] if marked else ''


def show(name):
    if args.shots:
        args.shots.mkdir(parents=True, exist_ok=True)
        (args.shots / f'{name}.txt').write_text(screen() + '\n')


def stat_start(pid):
    return Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()[19]


for name in ('vendetta', 'vendetta-tui', 'vendetta-dashboard', 'vendetta-diff'):
    assert BINARY.with_name(name).is_file(), f'Build {name} first: cargo build --profile itest --locked'
master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 50, 160, 0, 0))
client = None
chooser = None
stack = contextlib.ExitStack()
with tempfile.TemporaryDirectory(prefix='vt-dp-') as temp:
    temp = Path(temp)
    state = temp / 'state'
    ENV['XDG_STATE_HOME'] = str(state)
    # Its own config home: what runs in its panes never reads the owner's config.
    ENV['XDG_CONFIG_HOME'] = str(temp / 'config')
    (temp / 'config').mkdir()
    vendetta_state = state / 'vendetta'
    vendetta_state.mkdir(parents=True)
    vendetta_state.chmod(0o700)
    state.chmod(0o700)
    config = temp / 'config.toml'
    try:
        # The fixture repo: a branch of two commits off main.
        project = temp / 'login'
        project.mkdir()
        git(project, 'init', '-q', '-b', 'main')
        commit(project, 'app.rs', 'fn main() {\n    run();\n}\n', 'Start')
        git(project, 'checkout', '-q', '-b', 'retry')
        commit(project, 'app.rs', 'fn main() {\n    let tries = 3;\n    run(tries);\n}\n', 'Retry three times')
        commit(project, 'Cargo.lock', 'version = 4\n' * 30, 'Lock')
        # More files than a view's first diffs: with views, the last load lazily.
        (project / 'many').mkdir()
        for n in range(45):
            (project / 'many' / f'f{n:02}.txt').write_text(f'many line {n}\n')
        git(project, 'add', 'many')
        git(project, 'commit', '-q', '-m', 'Many files')

        agent_script = temp / 'agent.py'
        agent_script.write_text(AGENT)
        command_file, received = temp / 'agent-command.json', temp / 'received.txt'
        tmux('-f', '/dev/null', 'new-session', '-d', '-s', 'login', '-n', 'agents', '-c', str(project),
             '-x', '160', '-y', '50', f'exec {sys.executable} {agent_script} {command_file} {received} {Path(codex_screen.__file__).parent}')
        pane = tmux('display-message', '-p', '-t', 'login:agents', '#{pane_id}')
        tmux('new-session', '-d', '-s', 'chooser-home', '-n', 'home', 'sleep 600')
        socket = tmux('display-message', '-p', '#{socket_path}')

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(['tmux', '-L', SERVER, 'attach-session', '-t', 'chooser-home'],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux('list-clients', '-F', '#{client_name}'), 'no test client')

        worker_config = temp / 'worker.toml'
        worker_config.write_text(owned_worker.tmux_table(socket) + '[plugins.dashboard]\n[plugins.diff]\n')
        # The agents in its panes read the same config: `vendetta diff` is the diff plugin's command.
        (temp / 'config/vendetta').mkdir()
        (temp / 'config/vendetta/config.toml').write_text(worker_config.read_text())
        stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, ENV, temp / 'worker.log'))
        server = tmux('display-message', '-p', '#{socket_path},#{pid}')
        server += ',' + stat_start(server.rsplit(',', 1)[1]) + ',' + BOOT
        pid = int(tmux('display-message', '-p', '-t', pane, '#{pane_pid}'))
        tmux('select-pane', '-t', pane, '-T', 'Login fixer')
        record = dict(boot=BOOT, server=server, pane=pane,
                      tmux_session=tmux('display-message', '-p', '-t', pane, '#{session_id}'),
                      provider='codex', pid=pid, process_start=stat_start(pid),
                      session_id=f'diff-pages-{pid}', state='idle', detail='Ready',
                      updated_ms=int(time.time() * 1000), title='Login fixer', project='login',
                      tab='agents', cwd=str(project), session_file='')
        (vendetta_state / f'{pid}.json').write_text(json.dumps(record))
        control = owned_worker.Control(ENV, 'diff-pages-test')
        # Listed with its record's session: found before it, its conversation key is its process
        # key, and a change opened then belongs to no conversation the overview shows.
        agent = wait_for(lambda: next((a for a in control.call('list_agents')['agents']
                                       if a.get('pid') == pid and a.get('session_id') == record['session_id']),
                                      None), 'the fixture agent listed with its session')
        wait_for(lambda: any(c['plugin'] == 'diff' and c['slot'] == 'chat_menu'
                             for c in control.call('ui_contributions')['contributions']),
                 'the diff plugin serving its pages')

        # The agent opens a change, as its tool would.
        command_file.write_text(json.dumps([str(BINARY), 'diff', '--json', 'open', 'Retry the run']))
        result = temp / 'agent-result.json'
        wait_for(result.exists, 'the agent running vendetta diff open')
        ran = json.loads(result.read_text())
        assert ran['code'] == 0, ran
        change = json.loads(ran['out'])
        assert change['owner'] == agent['conversation_key'], change
        print('PASS a fixture agent in the owned server opens a change with vendetta diff open')

        def open_chooser(*extra):
            global chooser
            config.write_text('tui.view = "all"\nicons = "text"\ntui.refresh_ms = 250\n'
                              '[tui.compact]\nmode = "never"\n' + owned_worker.TREE_LAYOUT)
            command = ['env', f'XDG_STATE_HOME={state}', str(TUI), '--socket', socket,
                       '--client', client_name, '--config', str(config), *extra]
            chooser = tmux('new-window', '-P', '-F', '#{pane_id}', '-t', 'chooser-home:', '-n', 'chooser', *command)
            tmux('switch-client', '-c', client_name, '-t', chooser)
            tmux('resize-window', '-t', chooser, '-x', '160', '-y', '50')

        open_chooser('--overview')
        wait_for(lambda: 'Login fixer' in screen() and 'Changes' in screen(),
                 'the overview with the agent and the Changes tab')
        # The card's actions have the plugin's Changes, which opens the agent's.
        key('a')
        wait_for(lambda: 'Changes' in screen() and 'Stop' in screen(), 'the card menu')
        show('card-menu')
        menu = screen()
        assert menu.rindex('Changes') > menu.index('Close its terminal'), menu
        for _ in range(12):
            if 'Changes' in selected(menu=True):
                break
            key('Down')
        assert 'Changes' in selected(menu=True), screen()
        key('Enter')
        wait_for(lambda: "Login fixer's changes" in screen() and 'Retry the run' in screen(),
                 "the menu's Changes did not open the agent's changes")
        show('agent-changes')
        print("PASS the agent card's menu has the plugin's chat menu item, which opens the agent's changes")

        # The change: its tree, its files, their lines; the lockfile folded.
        for _ in range(6):
            if 'Retry the run' in selected():
                break
            key('Down')
        key('Enter')
        wait_for(lambda: 'Retry the run' in screen() and 'many/' in screen(),
                 'the change did not draw its commits and tree')
        show('change-top')
        assert 'Views' in screen(), 'the change did not draw its views\n' + screen()
        # ] goes from file to file; the lockfile starts folded, app.rs shows its lines.
        for _ in range(60):
            if 'Cargo.lock' in selected():
                break
            key(']')
        assert '▸ A Cargo.lock  Lockfile' in selected(), screen()
        assert 'version = 4' not in screen(), 'the lockfile starts folded\n' + screen()
        key(']')
        assert 'app.rs' in selected(), screen()
        wait_for(lambda: 'let tries = 3;' in screen(), 'app.rs did not show its lines')
        shown = screen()
        assert shown.splitlines()[1].lstrip('▌ ').startswith('▾ M app.rs'), 'the file came on top\n' + shown
        added = next(line for line in shown.splitlines() if 'let tries = 3;' in line)
        assert added.split('let tries')[0].split() == ['2', '+'], added
        show('change')
        print('PASS the change draws as a document: its tree, unified lines with numbers, the lockfile folded')

        # m on a line, then m again, writes its note.
        key('Home')
        for _ in range(60):
            if 'app.rs' in selected():
                break
            key(']')
        for _ in range(30):
            if 'let tries = 3;' in selected():
                break
            key('Down')
        assert 'let tries = 3;' in selected(), screen()
        key('m')
        wait_for(lambda: 'write the note' in screen(), 'm did not start a mark')
        key('m')
        wait_for(lambda: 'Mark 1 · app.rs · new 2' in screen(), 'the note did not open')
        text('Read tries from the config')
        show('note')
        key('Enter')
        wait_for(lambda: '1 mark' in screen() and 'M send' in screen(), 'the mark was not kept')
        print('PASS m marks a line and writes its note; the marks wait in a strip')

        # The lockfile opens with Enter on its header, and folds with Left.
        key('Home')
        for _ in range(30):
            if 'Cargo.lock' in selected():
                break
            key(']')
        assert 'Cargo.lock' in selected(), screen()
        key('Enter')
        wait_for(lambda: 'version = 4' in screen(), 'Enter did not open the lockfile')
        key('Left')
        wait_for(lambda: 'version = 4' not in screen(), 'Left did not fold the lockfile')
        print('PASS a folded file opens with Enter and folds with Left; ] goes from file to file')

        # M sends the marks with a message; the agent reads them as the apps send them.
        key('M')
        wait_for(lambda: 'Send 1 mark' in screen(), 'M did not open the marks')
        text('Two things')
        show('send')
        key('Enter')
        wait_for(lambda: 'Sent 1 mark to Login fixer.' in screen(), 'the marks were not sent')
        got = wait_for(lambda: received.exists() and 'Read tries from the config' in received.read_text()
                       and received.read_text(), 'the agent did not get the marks')
        assert 'Two things' in got, got
        assert 'Vendetta page marks: the owner marked 1 place on pages. Act on each numbered note.' in got, got
        assert '· app.rs", new 2' in got and '+     let tries = 3;' in got, got
        assert 'M send' not in screen(), 'the sent marks left the page'
        print('PASS M sends the marks with a message; the agent gets the block the apps send')

        # The change's views: Commits and one commit,
        # Uncommitted, and a file past the first diffs loading as it opens.
        key('Home')
        for _ in range(60):
            if 'many/f44.txt' in selected():
                break
            key(']')
        assert 'many/f44.txt' in selected(), screen()
        # Past the first diffs, a file's lines load once it is in view.
        wait_for(lambda: 'many line 44' in screen(), 'a lazy file did not load in view')
        show('lazy-file')
        held = control.call('ui_page', {'plugin': 'diff', 'page': f'change-{change["id"]}'})
        lazy = next(node for node in held['nodes'].values()
                    if node['kind'] == 'diff_file' and node['path'] == 'many/f44.txt')
        assert lazy.get('lazy'), 'f44 is past the first diffs, so its lines came on request'
        key('Home')  # The first option that opens a view: This turn; Commits is the third.
        key('Right')
        key('Right')
        key('Enter')
        wait_for(lambda: 'Retry three times' in screen() and 'Many files' in screen()
                 and 'let tries' not in screen(), 'the Commits view did not open')
        show('commits')
        for _ in range(10):
            if 'Retry three times' in selected():
                break
            key('Down')
        key('Enter')
        wait_for(lambda: 'let tries = 3;' in screen() and 'Cargo.lock' not in screen(),
                 'a commit did not open its own diff')
        key('Escape')
        key('Escape')
        wait_for(lambda: 'Views' in screen() and 'many/' in screen() and 'Many files' not in screen(),
                 'Esc did not come back to the change')
        (project / 'app.rs').write_text('fn main() {\n    let tries = 4;\n    run(tries);\n}\n')
        key('Home')
        key('Right')  # Uncommitted, after This turn.
        key('Enter')
        wait_for(lambda: 'let tries = 4;' in screen(), 'the Uncommitted view did not show the work tree')
        show('uncommitted')
        key('Escape')
        wait_for(lambda: 'Views' in screen() and 'many/' in screen() and 'let tries = 4;' not in screen(),
                 'Esc did not come back from Uncommitted')
        print('PASS the views: Commits and a commit, Uncommitted, and a lazy file loading as it opens')

        # A new commit is revision 2: the page shown, revision 1's, says so and has the
        # revision picker, which opens from the keyboard and picks in this page's place.
        git(project, 'commit', '-qam', 'Four tries')
        wait_for(lambda: 'r2 is newer' in screen() and 'Revision  Revision 1 ▾' in screen(),
                 'revision 2 did not reach the change and its picker')
        show('revision-picker-closed')
        key('Home')  # Commits, then down to the picker.
        for _ in range(6):
            if 'Revision 1 ▾' in selected():
                break
            key('Down')
        assert 'Revision  Revision 1 ▾' in selected(), screen()
        key('Enter')
        wait_for(lambda: 'Revision 1 ▴' in screen() and 'Revision 2 · latest' in screen(),
                 'Enter did not open the picker')
        assert '✓ Revision 1' in selected(menu=True), 'it opens on the revision shown\n' + screen()
        shown = screen()
        assert shown.index('Revision 2 · latest') < shown.index('✓ Revision 1'), 'newest first\n' + shown
        show('revision-picker')
        key('Up')
        assert 'Revision 2 · latest' in selected(menu=True), screen()
        key('Enter')
        wait_for(lambda: 'Revision  Revision 2 · latest ▾' in screen() and 'is newer' not in screen(),
                 'picking revision 2 did not open it')
        show('revision-2')
        print("PASS a new commit is revision 2; its picker opens from the keyboard and picks it in the page's place")

        # Esc goes back through the pages opened, past those picked in their place, then leaves.
        key('Escape')
        wait_for(lambda: "Login fixer's changes" in screen(), 'Esc did not go back to the changes')
        key('Escape')
        wait_for(lambda: 'Needs you' in screen() and 'Login fixer' in screen(), 'Esc did not go back to the overview')
        key('Escape')
        wait_for(lambda: chooser not in tmux('list-panes', '-a', '-F', '#{pane_id}'), 'Esc did not close the chooser')
        print('PASS Esc goes back through the pages opened from others, then closes')
    finally:
        stack.close()
        if client:
            with contextlib.suppress(subprocess.CalledProcessError):
                tmux('detach-client', '-a')
            client.terminate()
            with contextlib.suppress(subprocess.TimeoutExpired):
                client.wait(timeout=5)
        with contextlib.suppress(subprocess.CalledProcessError):
            tmux('kill-server')
