#!/usr/bin/env python3
"""Real TUI and navigation checks on a disposable, isolated tmux server."""
import fcntl
import os
from pathlib import Path
import pty
import select
import shlex
import struct
import subprocess
import tempfile
import termios
import time

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / "target/release/muxscope"
SERVER = f"codex-tui-muxscope-smoke-{os.getpid()}"
ENV = {**os.environ, "TERM": "xterm-256color"}
ENV.pop("TMUX", None)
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
    raise AssertionError(description)


def drain():
    while select.select([master], [], [], 0)[0]:
        try:
            wire.extend(os.read(master, 65536))
        except OSError:
            break


def screen():
    return tmux("capture-pane", "-p", "-t", chooser)


def key(*keys):
    tmux("send-keys", "-t", chooser, *keys)
    time.sleep(0.16)  # Separate Escape from following characters (Alt encoding).
    drain()


def text(value):
    tmux("send-keys", "-t", chooser, "-l", "--", value)
    time.sleep(0.16)


def current():
    return tmux("display-message", "-p", "-c", client_name, "#{session_name}:#{window_name}:#{pane_id}")


def start(expanded=True, width=160):
    global chooser
    config.write_text(f'view = "all"\nicons = "text"\nexpand = "{"panes" if expanded else "sessions"}"\nsort = "name"\nrefresh_ms = 250\n')
    command = shlex.join([str(BINARY), "--socket", socket, "--client", client_name, "--config", str(config)])
    chooser = tmux("new-window", "-P", "-F", "#{pane_id}", "-t", "chooser-home:", "-n", "chooser", command)
    tmux("switch-client", "-c", client_name, "-t", chooser)
    tmux("resize-window", "-t", chooser, "-x", str(width), "-y", "44")
    wait_for(lambda: "MUXSCOPE" in screen() and "alpha" in screen(), "chooser did not render")


def find(query):
    key("/")
    text(query)
    key("Enter")
    wait_for(lambda: f"/{query}" in screen(), "search did not update")


master, slave = pty.openpty()
fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 44, 160, 0, 0))
client = None
with tempfile.TemporaryDirectory(prefix="muxscope-smoke-") as temp:
    config = Path(temp) / "config.toml"
    try:
        tmux("-f", "/dev/null", "new-session", "-d", "-s", "alpha", "-n", "editor", "sleep 300")
        first = tmux("display-message", "-p", "-t", "alpha:editor", "#{pane_id}")
        second = tmux("split-window", "-h", "-t", first, "-P", "-F", "#{pane_id}", "sleep 300")
        tmux("new-window", "-t", "alpha:", "-n", "server", "sleep 300")
        tmux("new-session", "-d", "-s", "beta", "-n", "terminal", "sleep 300")
        tmux("new-session", "-d", "-s", "chooser-home", "-n", "home", "sleep 300")
        socket = tmux("display-message", "-p", "#{socket_path}")

        def controlling_terminal():
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

        client = subprocess.Popen(["tmux", "-L", SERVER, "attach-session", "-t", "chooser-home"],
                                  stdin=slave, stdout=slave, stderr=slave, env=ENV,
                                  preexec_fn=controlling_terminal)
        client_name = wait_for(lambda: tmux("list-clients", "-F", "#{client_name}"), "no test client")

        start()
        assert "Preview" in screen() and first in screen() and second in screen()
        key("?")
        assert "Cycle all / agents / Codex / omp" in screen() and "Close selected / tagged" in screen()
        key("Escape")
        assert "Close selected / tagged" not in screen()
        key("v")
        assert "Preview" not in screen()
        key("v")
        assert "Preview" in screen()
        key("-")
        assert " └ " not in screen().split("Preview")[0] and "▸ alpha" in screen()
        key("+")
        assert first in screen() and second in screen()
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

        start()
        key("0")
        wait_for(lambda: current().startswith("alpha:"), "number shortcut failed")
        start()
        key("!")
        assert "NEEDS YOU" in screen()
        key("!")
        assert "NEEDS YOU" not in screen()
        key("a")
        assert "NEEDS YOU" not in screen()
        wait_for(lambda: "Type the hint" in screen() and "a█" in screen(), "a did not start a direct jump")
        key("a")
        wait_for(lambda: current().startswith("chooser-home:home:"), "direct aa hint failed")
        start()
        key("f")
        text("aa")
        wait_for(lambda: current().startswith("chooser-home:home:"), "two-letter hint failed")
        start()
        tmux("new-window", "-d", "-t", "chooser-home:", "-n", "hint-one", "sleep 300")
        hint_target = tmux("new-window", "-d", "-P", "-F", "#{pane_id}", "-t", "chooser-home:", "-n", "hint-two", "sleep 300")
        wait_for(lambda: any("ah" in line and hint_target in line for line in screen().splitlines()), "ah target did not render")
        key("a")
        key("h")
        wait_for(lambda: current().endswith(hint_target), "direct ah hint was intercepted by fold shortcut")
        print("PASS waiting filter, numeric jumps, direct aa/ah hints, and f-prefixed hints")

        start(expanded=False, width=80)
        assert "Preview" not in screen() and "▸ alpha" in screen()
        assert " └ " not in screen()
        key("Right")
        assert "editor" in screen()
        key("x")
        assert "Type yes" in screen()
        key("Escape")
        assert tmux("has-session", "-t", "alpha") == ""
        key("q")
        print("PASS TOML collapsed default, narrow layout, close confirmation cancellation")

        # Exercise the actual Alt+s popup and shell/client quoting, not just the TUI.
        binding = Path(temp) / "binding.conf"
        binding.write_text((ROOT / "integrations/tmux.conf").read_text().replace(
            '"$HOME/.local/bin/muxscope"', shlex.quote(str(BINARY))).replace("--client", f"--config {shlex.quote(str(config))} --client"))
        tmux("source-file", str(binding))
        tmux("switch-client", "-c", client_name, "-t", "chooser-home:home")
        drain()
        wire.clear()
        os.write(master, b"\x1bs")
        try:
            wait_for(lambda: b"MUXSCOPE" in wire, "Alt+s popup did not open")
        except AssertionError:
            import re
            print("OPEN OUTPUT:", re.sub(r"\x1b\[[0-?]*[ -/]*[@-~]", "", wire.decode(errors="replace"))[-3000:])
            raise
        time.sleep(0.5)
        os.write(master, b"/alpha")
        time.sleep(0.3)
        os.write(master, b"\r")
        time.sleep(0.2)
        os.write(master, b"\x1b[H")
        time.sleep(0.2)
        os.write(master, b"\r")
        try:
            wait_for(lambda: current().startswith("alpha:"), "popup did not switch originating client")
        except AssertionError:
            print("POPUP CLIENT:", current())
            print("POPUP OUTPUT:", repr(bytes(wire[-5000:])))
            raise
        print("PASS actual Alt+s popup and originating-client navigation")
    finally:
        # This unique server contains only sessions created by this test.
        subprocess.run(["tmux", "-L", SERVER, "kill-server"], env=ENV, capture_output=True)
        if client:
            client.wait(timeout=5)
        os.close(master)
        os.close(slave)
