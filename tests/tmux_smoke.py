#!/usr/bin/env python3
"""Real TUI and navigation checks on a disposable, isolated tmux server."""
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import shlex
import struct
import subprocess
import tempfile
import termios
import time

import owned_worker
from fixtures import chooser_rows  # noqa: E402
from fixtures import pane_input  # noqa: E402
from fixtures import build  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')
SERVER = f"codex-tui-vendetta-smoke-{os.getpid()}"
ENV = {**os.environ, "TERM": "xterm-256color"}
ENV.pop("TMUX", None)
ENV.pop("TMUX_PANE", None)
wire = bytearray()


def tmux(*args):
    return subprocess.check_output(["tmux", "-L", SERVER, *args], env=ENV, text=True).strip()


def wait_for(fn, description, timeout=8):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        drain()
        result = fn()
        if result:
            return result
        time.sleep(0.06)
    try:
        description += "\n" + screen()
    except Exception:
        pass
    raise AssertionError(description)


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            wire.extend(os.read(master, 65536))
        except OSError:
            break


def screen():
    return tmux("capture-pane", "-p", "-t", chooser).replace("\u00a0", " ")


def key(*keys):
    tmux("send-keys", "-t", chooser, *keys)
    pane_input.read_by(tmux, chooser)
    drain()


def text(value):
    tmux("send-keys", "-t", chooser, "-l", "--", value)
    pane_input.read_by(tmux, chooser)


def popup_tty():
    """The terminal of a chooser in a popup of this server, once it reads keys: no pane's."""
    server = int(tmux("display-message", "-p", "#{pid}"))
    panes = set(tmux("list-panes", "-a", "-F", "#{pane_tty}").split())
    for process in Path("/proc").iterdir():
        try:
            if not process.name.isdigit() or (process / "comm").read_text().strip() != "vendetta-tui":
                continue
            tty = os.readlink(process / "fd/0")
            pid = int(process.name)
            while pid > 1 and pid != server:
                pid = int(Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[1])
        except (OSError, ValueError):
            continue
        if pid == server and tty.startswith("/dev/pts/") and tty not in panes:
            if "-icanon" in subprocess.run(["stty", "-F", tty, "-a"], capture_output=True, text=True).stdout.split():
                return tty
    return None


def current():
    return tmux("display-message", "-p", "-c", client_name, "#{session_name}:#{window_name}:#{pane_id}")


def start(expanded=True, width=160, confirm_jumps=None, relative_jumps=False, keys="",
          origin_client=True, inherited_pane=None, origin_pane=None, layout=owned_worker.TREE_LAYOUT,
          history=False, compact="never"):
    global chooser
    confirmation = "" if confirm_jumps is None else f"tui.confirm_jumps = {str(confirm_jumps).lower()}\n"
    relative = "" if relative_jumps is None else f"tui.relative_jumps = {str(relative_jumps).lower()}\n"
    config.write_text(f'tui.view = "all"\nicons = "text"\ntui.expand = "{"panes" if expanded else "sessions"}"\ntui.sort = "name"\ntui.refresh_ms = 250\n' + confirmation + relative + f"\n[tui.history]\nenabled = {str(history).lower()}\n[tui.compact]\nmode = '{compact}'\n" + ("\n[tui.keys]\n" + keys if keys else "") + "\n" + layout)
    tmux("switch-client", "-c", client_name, "-t", "chooser-home")
    arguments = [str(TUI), "--socket", socket, "--config", str(config)]
    if origin_client:
        arguments += ["--client", client_name]
    if inherited_pane is not None:
        arguments = ["env", f"TMUX_PANE={inherited_pane}", *arguments]
    command = shlex.join(arguments)
    chooser = tmux("new-window", "-P", "-F", "#{pane_id}", "-t", "chooser-home:", "-n", "chooser", command)
    # A popup leaves the client on its pane; a direct chooser is the client's pane.
    tmux("switch-client", "-c", client_name, "-t", origin_pane or chooser)
    tmux("resize-window", "-t", chooser, "-x", str(width), "-y", "44")
    wait_for(lambda: ("VENDETTA" in screen() or compact == "always") and "chooser-home" in screen(),
             "chooser did not render")
    wait_for(lambda: any(line.lstrip("│ ").startswith("›") and (origin_pane or "chooser-home") in line
                         for line in screen().splitlines()),
             "chooser did not initially select its originating pane or project")
    # Navigation scenarios below start from an explicit, deterministic position.
    key("Home")


def find(query):
    key("/")
    text(query)
    key("Enter")
    wait_for(lambda: f"/{query}" in screen(), "search did not update")


def selected_hint(label):
    wait_for(lambda: any(re.match(r"^[│ ]?›\s+" + re.escape(label) + r"\s", line)
                         for line in screen().splitlines()), f"hint {label} did not select its row")
    assert current().endswith(chooser), "hint opened the target before Enter"
    assert "Type the hint" not in screen(), "completed hint did not leave jump mode"


def finish_hint(label, confirm_jumps):
    if confirm_jumps is not False:
        selected_hint(label)
        key("Enter")


def selected_position(position):
    wait_for(lambda: re.search(r"Projects / tabs / panes\s+" + str(position) + r"/", screen().splitlines()[3]),
             f"selection did not reach row {position}")
    selected_hint("0")


master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 44, 160, 0, 0))
client = host = None
with tempfile.TemporaryDirectory(prefix="vendetta-smoke-") as temp:
    # Schedules and history are per user; keep the user's own out of the fixture.
    ENV["XDG_STATE_HOME"] = str(Path(temp) / "state")
    config = Path(temp) / "config.toml"
    # Searches match pane directories too: keep the checkout's path out of them.
    panes = Path(temp) / "panes"
    panes.mkdir()
    here = ("-c", str(panes))
    try:
        tmux("-f", "/dev/null", "new-session", "-d", *here, "-s", "alpha", "-n", "editor", "sleep 300")
        first = tmux("display-message", "-p", "-t", "alpha:editor", "#{pane_id}")
        second = tmux("split-window", "-h", *here, "-t", first, "-P", "-F", "#{pane_id}", "sleep 300")
        tmux("new-window", *here, "-t", "alpha:", "-n", "server", "sleep 300")
        tmux("new-session", "-d", *here, "-s", "beta", "-n", "terminal", "sleep 300")
        tmux("new-session", "-d", *here, "-s", "chooser-home", "-n", "home", "sleep 300")
        socket = tmux("display-message", "-p", "#{socket_path}")
        host = owned_worker.tmux_terminal(BINARY, socket, ENV, temp)
        host.__enter__()

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(["tmux", "-L", SERVER, "attach-session", "-t", "chooser-home"],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux("list-clients", "-F", "#{client_name}"), "no test client")
        start(origin_client=False)
        key("q")
        start(inherited_pane=first)
        key("q")
        print("PASS initial project from direct pane and explicit client over conflicting inherited pane")
        start(origin_pane=second)
        key("q")
        print("PASS initial selection of the popup client's exact pane")


        start()
        assert "Preview" in screen() and first in screen() and second in screen()
        key("3")
        selected_hint("3")
        key("Tab")
        selected_hint("6")  # beta, skipping alpha's remaining tab and pane.
        key("Tab")
        selected_hint("9")  # chooser-home.
        key("Tab")
        selected_hint("0")  # Wrap to alpha.
        key("BTab")
        selected_hint("9")
        key("3")
        key("BTab")
        selected_hint("9")  # Reverse from a pane skips its own project header.
        key("/")
        text("alpha")
        key("Tab")
        selected_hint("0")  # The only filtered project, while still searching.
        key("Enter")
        key("Escape")
        key("Home")
        print("PASS Tab/Shift+Tab skip project children, wrap, and respect search")
        key("?")
        key("Escape")
        key("v")
        wait_for(lambda: "Preview" not in screen(), "v did not hide the preview")
        key("v")
        wait_for(lambda: "Preview" in screen(), "v did not show the preview")
        key("-")
        wait_for(lambda: " └ " not in screen().split("Preview")[0] and "▸ alpha" in screen(), "- did not collapse")
        key("Home")
        key("Tab")
        selected_hint("1")
        key("BTab")
        selected_hint("0")
        key("+")
        wait_for(lambda: first in screen() and second in screen(), "+ did not expand")
        find(second)
        key("End")
        key("Enter")
        wait_for(lambda: current().endswith(second), "pane jump did not select the requested split")
        print("PASS expanded hierarchy, help, preview, collapse, search, exact pane jump")

        start()
        find("alpha server")
        key("Home")
        key("Down")
        key("Enter")
        wait_for(lambda: current().startswith("alpha:server:"), "window jump selected wrong tab")
        print("PASS exact window jump")

        start()
        find("beta")
        key("Home")
        key("Enter")
        wait_for(lambda: current().startswith("beta:"), "session jump selected wrong session")
        print("PASS exact session jump")

        hint_target = None
        for confirm_jumps in [None, False]:
            start(confirm_jumps=confirm_jumps)
            key("Home")
            key("Tab")
            selected_hint("6")  # Project navigation never opens, in either mode.
            if hint_target is None:
                # Each at an index of its own: an earlier chooser's window may close between the two, and
                # the second would take its place, before the first.
                tmux("new-window", "-d", "-t", "chooser-home:20", "-n", "hint-one", "sleep 300")
                hint_target = tmux("new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "chooser-home:21", "-n", "hint-two", "sleep 300")
            key("1")
            if confirm_jumps is not False:
                selected_hint("1")
                key("2")
                selected_hint("2")
                wait_for(lambda: f"Preview · {first}" in screen(), "numeric selection did not update preview")
                key("f")
                key("1")
            finish_hint("1", confirm_jumps)
            wait_for(lambda: current().startswith("alpha:editor:"), "number shortcut failed")

            start(confirm_jumps=confirm_jumps)
            key("!")
            wait_for(lambda: "NEEDS YOU" in screen(), "! did not filter to waiting agents")
            key("!")
            wait_for(lambda: "NEEDS YOU" not in screen(), "! did not leave the waiting filter")
            key("a")
            wait_for(lambda: "Type the hint" in screen() and "a█" in screen(), "a did not start a direct jump")
            assert "NEEDS YOU" not in screen()
            key("a")
            finish_hint("aa", confirm_jumps)
            wait_for(lambda: current().startswith("chooser-home:home:"), "direct aa hint failed")

            start(confirm_jumps=confirm_jumps)
            key("f")
            text("aa")
            finish_hint("aa", confirm_jumps)
            wait_for(lambda: current().startswith("chooser-home:home:"), "two-letter hint failed")

            start(confirm_jumps=confirm_jumps)
            wait_for(lambda: any("ah" in line and hint_target in line for line in screen().splitlines()), "ah target did not render")
            key("a")
            key("h")
            if confirm_jumps is not False:
                selected_hint("ah")
                key("1")
                selected_hint("1")
                key("a")
                key("h")
            finish_hint("ah", confirm_jumps)
            wait_for(lambda: current().endswith(hint_target), "direct ah hint was intercepted by fold shortcut")
            mode = "default confirmation" if confirm_jumps is None else "immediate opening"
            print(f"PASS {mode}: numeric, direct aa/ah, and f-prefixed hints")

        start(relative_jumps=None)  # An omitted setting enables relative numbering.
        key("5")
        selected_position(6)
        assert any(re.match(r"^[│ ]?\s+1\s+▾ beta", line) for line in screen().splitlines())
        key("1")
        selected_position(7)
        key("1")
        selected_position(8)
        beta_pane = tmux("display-message", "-p", "-t", "beta:terminal", "#{pane_id}")
        wait_for(lambda: f"Preview · {beta_pane}" in screen(), "relative selection did not update preview")
        key("f")
        key("1")
        selected_position(9)
        key("Home")
        key("a")
        key("h")
        selected_position(18)
        key("1")
        selected_position(1)  # Wrap from the last visible row to the first.
        key("q")

        start(relative_jumps=None, confirm_jumps=False)
        key("Down")
        selected_position(2)
        key("1")
        wait_for(lambda: current().endswith(first), "immediate relative hint opened the wrong pane")
        print("PASS relative hints rebase after 5/1/1, update preview, wrap, and support immediate opening")

        remapped = """down = ['n']
up = ['p']
new_agent = ['F4']
confirm = ['Ctrl+y']
cancel = ['Ctrl+e']
search = ['F2']
help = ['F1']
jump = ['F3']
quit = ['Ctrl+q']
jump_digits = '1234567890'
"""
        start(keys=remapped)
        key("n")
        selected_hint("2")
        key("F1")
        wait_for(lambda: "Ctrl+y" in screen() and "F2" in screen(), "F1 did not show the remapped help")
        key("Escape")
        key("C-e")
        key("F2")
        text("alpha " + second)
        key("C-y")
        key("End")
        key("C-y")
        wait_for(lambda: current().endswith(second), "remapped search/confirm opened wrong target")
        start(keys=remapped)
        key("F3")
        key("2")
        selected_hint("2")
        key("C-q")
        print("PASS custom shortcuts, help, search, confirmation, cancellation, and reordered jump digits")

        # The default layout: the projects, the selected one's agents beneath
        # them, history on the right; the preview only over an agent, and these
        # panes run none.
        start(layout="", history=True, width=200)  # Selects chooser-home, then Home.
        wait_for(lambda: "Projects  1/3" in screen() and "alpha · tabs / panes  0/5" in screen(),
                 "the first project's agents are not listed beneath the projects")
        lines = screen().splitlines()
        assert "Projects" in lines[3] and "Activity history" in lines[3], lines[3]
        assert "Preview" not in screen()
        assert "editor" in screen() and "terminal" not in screen()
        key("Down")
        wait_for(lambda: "beta · tabs / panes  0/2" in screen() and "terminal" in screen()
                 and "editor" not in screen(), "moving through the projects did not show each one's agents")
        key("Right")
        wait_for(lambda: "beta · tabs / panes  1/2" in screen(), "Right did not move into the project's agents")
        key("Down")
        key("Down")
        wait_for(lambda: "beta · tabs / panes  2/2" in screen(), "the agents list did not keep to its project")
        key("Left")
        wait_for(lambda: "beta · tabs / panes  1/2" in screen(), "Left did not move to the pane's tab")
        key("Left")
        wait_for(lambda: "beta · tabs / panes  1/1" in screen(), "Left did not fold the tab")
        key("Left")
        wait_for(lambda: "Projects  2/3" in screen(), "Left did not return to the projects")
        key("Right")
        wait_for(lambda: "beta · tabs / panes  1/1" in screen(), "Right did not return to the row last selected")
        key("Tab")
        wait_for(lambda: "Projects  3/3" in screen(), "Tab did not select the next project from its agents")
        key("0")
        selected_hint("0")
        assert "Projects  1/3" in screen()
        key("Enter")
        wait_for(lambda: "alpha · tabs / panes  1/5" in screen(), "Enter did not move into the project's agents")
        assert "Preview" not in screen()
        key("End")
        wait_for(lambda: "alpha · tabs / panes  5/5" in screen(), "End did not reach the project's last row")
        key("Enter")
        wait_for(lambda: current().startswith("alpha:server:"), "Enter in the agents list opened the wrong target")
        start(layout="", history=True, width=200)
        key("/")
        text("beta")
        key("Enter")
        key("Right")
        wait_for(lambda: "beta · tabs / panes  1/" in screen(), "search did not keep the projects view")
        # Esc goes back from the agents to the projects, the search kept; then shows every project.
        key("Escape")
        wait_for(lambda: "Projects  1/1" in screen() and "/beta" in screen(), "Esc did not return to the projects")
        key("Escape")
        wait_for(lambda: "Projects  2/3" in screen() and "/beta" not in screen(), "Esc did not show every project")
        key("g")
        wait_for(lambda: "Activity history  0/0" in screen() and "g projects/history" in screen(),
                 "g did not switch to history")
        key("g")
        wait_for(lambda: "beta" in chooser_rows.selected(screen()),
                 "g did not return to the projects")
        key("q")
        print("PASS projects view: each project's agents beneath it, Enter/Right/Left, Tab, hints, search, Esc, g, open")

        start(layout="", history=True, compact="always", width=60)
        key("Home")
        wait_for(lambda: "Projects" in screen() and "alpha" in screen() and "beta" in screen()
                 and "editor" not in screen(), "compact projects view did not list the projects alone")
        key("Right")
        wait_for(lambda: "editor" in screen() and "beta" not in screen(),
                 "compact projects view did not show the project's agents alone")
        key("Left")  # Folds the tab, then leaves.
        key("Left")
        wait_for(lambda: "beta" in screen() and "editor" not in screen(), "compact Left did not return to the projects")
        key("q")
        print("PASS compact projects view shows the projects or one project's agents, with history below")

        start(expanded=False, width=80)
        assert "Preview" not in screen() and "▸ alpha" in screen()
        assert " └ " not in screen()
        key("Right")
        wait_for(lambda: "editor" in screen(), "Right did not expand alpha")
        key("x")
        # The dialog shows once the worker's deletion plan comes back: wait for it, not a fixed delay.
        wait_for(lambda: "Enter close" in screen(), "x did not ask to close the tab")  # No conversation is deleted.
        key("Escape")
        wait_for(lambda: "Enter close" not in screen(), "Escape did not cancel closing the tab")
        assert tmux("has-session", "-t", "alpha") == ""
        key("q")
        print("PASS TOML collapsed default, narrow layout, close confirmation cancellation")

        # Popups must launch directly, without loading the session's shell config.
        tmux("set-option", "-t", "chooser-home", "default-shell", "/bin/false")
        # Exercise the actual Alt+s popup and originating client, not just the TUI.
        binding = Path(temp) / "binding.conf"
        # The bindings the tmux host keeps, with this chooser's settings.
        binding.write_text(owned_worker.tmux_bindings(ENV, config))
        tmux("source-file", str(binding))
        tmux("switch-client", "-c", client_name, "-t", "chooser-home:home")
        drain()
        wire.clear()
        os.write(master, b"\x1bs")
        try:
            wait_for(lambda: b"VENDETTA" in wire, "Alt+s popup did not open")
        except AssertionError:
            import re
            print("OPEN OUTPUT:", re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", wire.decode(errors="replace"))[-3000:])
            raise
        popup = wait_for(popup_tty, "the popup's chooser never read keys")
        for typed in (b"/alpha", b"\r", b"\x1b[H", b"\r"):
            os.write(master, typed)
            # tmux reads the client's terminal, then writes the keys to the popup's.
            pane_input.read(os.ttyname(slave))
            tmux("display-message", "-p", "")
            pane_input.read(popup)
            drain()
        try:
            wait_for(lambda: current().startswith("alpha:"), "popup did not switch originating client")
        except AssertionError:
            print("POPUP CLIENT:", current())
            print("POPUP OUTPUT:", repr(bytes(wire[-5000:])))
            raise
        print("PASS actual Alt+s popup bypasses default-shell and navigates its originating client")
    finally:
        if host:
            host.__exit__(None, None, None)
        # This unique server contains only sessions created by this test.
        subprocess.run(["tmux", "-L", SERVER, "kill-server"], env=ENV, capture_output=True)
        if client:
            client.wait(timeout=5)
        os.close(master)
        os.close(slave)
