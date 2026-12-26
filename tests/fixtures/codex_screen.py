"""How a stand-in for Codex draws its composer: as 0.179 does, by what its terminal tells of itself.

- `ruled`: between two rules, where the terminal does not say its background: a detached tmux.
- `shaded`: on a shade of the background, where it does: a tmux with such a terminal attached, or Kitty.
- `bare`: on neither, in a terminal of 16 colours.

`each_form` runs a test once in each, and `start` a stand-in in a pane of the form it runs in. The stand-in
imports this file for `Screen`, or for `Box` when all it does is take what is typed."""
import fcntl
import os
import pty
import re
import select
import shutil
import signal
import struct
import subprocess
import sys
import termios
import textwrap
import threading
import tty

FORMS = {'ruled': 'tmux-256color', 'shaded': 'tmux-256color', 'bare': 'screen'}
FORM = os.environ.get('TEST_FORM')
VIEWERS = []


def each_form():
    """Runs this test again in every form at once, and ends with how that went; returns in each."""
    if FORM:
        return
    runs = {form: subprocess.Popen([sys.executable, *sys.argv], env={**os.environ, 'TEST_FORM': form},
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True) for form in FORMS}
    said = {}
    readers = [threading.Thread(target=lambda form=form, run=run: said.update({form: run.communicate()[0]}))
               for form, run in runs.items()]
    for reader in readers:
        reader.start()
    for reader in readers:
        reader.join()
    for form, text in said.items():
        print(f'-- {form}\n{text}', end='', flush=True)
    sys.exit(any(run.returncode for run in runs.values()))


def start(tmux, server, name, folder, command, env, size=(120, 30), more=()):
    """Runs `command` in a new session of `server`, in a pane of the form this test runs in."""
    width, height = size
    tmux('-f', '/dev/null', 'new-session', '-d', '-s', name, '-x', str(width), '-y', str(height), '-c', folder,
         *more, 'cat')
    if FORM == 'shaded':
        attach(server, name, env, width, height + 1)
    tmux('respawn-pane', '-k', '-t', f'={name}:', '-c', folder, 'env', f'TERM={FORMS[FORM]}', *command)


def attach(server, session, env, width, height):
    """A terminal attached to `session` that says its colours when asked, as an owner's does."""
    pid, terminal = pty.fork()
    if not pid:
        os.execvpe('tmux', ['tmux', '-L', server, 'attach', '-t', f'={session}'], {**env, 'TERM': 'xterm-256color'})
    fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack('4H', height, width, 0, 0))
    VIEWERS.append(pid)
    answers = {b'\x1b[c': b'\x1b[?62;22c', b'\x1b]10;?': b'\x1b]10;rgb:dddd/dddd/dddd\x1b\\',
               b'\x1b]11;?': b'\x1b]11;rgb:1111/1111/1818\x1b\\'}

    def serve():
        asked = b''
        while True:
            try:
                asked += os.read(terminal, 65536)
                for ask, answer in answers.items():
                    if ask in asked:
                        asked = asked.replace(ask, b'')
                        os.write(terminal, answer)
            except OSError:
                return
            asked = asked[-16:]
    threading.Thread(target=serve, daemon=True).start()


def detach():
    """Ends the terminals `attach` started."""
    for pid in VIEWERS:
        os.kill(pid, signal.SIGTERM)
        os.waitpid(pid, 0)


class Screen:
    """What a stand-in draws, its terminal in raw mode by now."""

    def __init__(self):
        self.shade = None
        self.bare = os.environ['TERM'] == 'screen'
        # Codex asks once. Here a terminal just attached may not have told tmux yet.
        while FORM == 'shaded' and not self.shade:
            sys.stdout.write('\x1b]11;?\x1b\\\x1b[c')
            sys.stdout.flush()
            said = ''
            while not re.search(r'\x1b\[\?[\d;]*c', said) and select.select([0], [], [], 5)[0]:
                said += os.read(0, 4096).decode(errors='replace')
            if told := re.search(r'\]11;rgb:(\w\w)\w*/(\w\w)\w*/(\w\w)', said):
                mixed = [str(int(int(part, 16) * .88 + 255 * .12)) for part in told.groups()]
                self.shade = f'\x1b[48;2;{";".join(mixed)}m'

    def composer(self, text):
        """Its rows with `text` in it, over the line under it; the cursor goes where `\\0` is."""
        held = f'{text}\0' if text else '\0\x1b[2mAsk Codex to do anything\x1b[22m'
        columns = shutil.get_terminal_size().columns
        rows = f'\x1b[1m\u203a\x1b[22m {held}'.replace('\n', '\n  ').split('\n')
        if self.shade:
            def shaded(row):
                shown = len(re.sub('\x1b\\[\\d*m|\0', '', row))
                return f'{self.shade}{row}{" " * (columns - shown)}\x1b[49m'
            return [shaded(row) for row in ['', *rows, '']]
        edge = '' if self.bare else '\u2500' * columns
        return [edge, *rows, edge]

    def draw(self, rows, title=''):
        """`rows`, with the cursor at the `\\0` in them, hidden when there is none."""
        text = '\r\n'.join(rows)
        above = text.partition('\0')[0]
        column = len(re.sub('\x1b\\[[\\d;]*m', '', above.rpartition('\n')[2]))
        cursor = f'\x1b[{above.count(chr(10)) + 1};{column + 1}H\x1b[?25h' if '\0' in text else ''
        sys.stdout.write(f'{title}\x1b[?25l\x1b[H\x1b[2J{text.replace(chr(0), "")}{cursor}')
        sys.stdout.flush()


class Box:
    """A composer under whatever a stand-in printed: Vendetta types into no Codex without one.
    What is typed shows in it, a long paste by its size, until Enter sends it or Ctrl+C clears it."""

    def __init__(self):
        tty.setraw(0)
        self.screen, self.text, self.typed, self.above = Screen(), '', '', 0
        sys.stdout.write('\x1b[?2004h')
        self.draw()

    def draw(self):
        width = shutil.get_terminal_size().columns - 3
        lines = [textwrap.wrap(line, width, drop_whitespace=False) or [''] for line in self.text.split('\n')]
        rows = self.screen.composer('\n'.join(sum(lines, [])))
        above, _, below = '\r\n'.join(rows).partition('\0')
        column = len(re.sub('\x1b\\[[\\d;]*m', '', above.rpartition('\n')[2]))
        up = f'\x1b[{self.above}A' if self.above else ''
        down = below.count('\n')
        back = f'\x1b[{down}A' if down else ''
        sys.stdout.write(f'\x1b[?25l{up}\r\x1b[J{above}{below}{back}\r\x1b[{column}C\x1b[?25h')
        sys.stdout.flush()
        self.above = above.count('\n')

    def take(self, data):
        """Shows what `data`, read from the terminal, does to it."""
        self.typed += data.decode(errors='replace')
        # A paste comes whole.
        while self.typed and not ('\x1b[200~' in self.typed and '\x1b[201~' not in self.typed):
            paste = re.match('\x1b\\[200~(.*?)\x1b\\[201~', self.typed, re.S)
            key = paste[0] if paste else self.typed[0]
            self.typed = self.typed[len(key):]
            text = paste[1] if paste else key
            text = text if len(text) <= 1000 else f'[Pasted Content {len(text)} chars]'
            self.text = '' if key in ('\r', '\x03') else self.text + text
        self.draw()

    def serve(self, log):
        """Writes what is typed to `log`, as it came, until the terminal closes."""
        while data := os.read(0, 4096):
            log.write(data)
            self.take(data)
