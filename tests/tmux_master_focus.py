#!/usr/bin/env python3
"""Actual M-A routing to the Master agent on an isolated server with two attached clients."""
import contextlib
import fcntl
import json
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

import plain_terminal_control
import owned_worker
from fixtures import chooser_rows  # noqa: E402
from fixtures import pane_input  # noqa: E402
from fixtures import build  # noqa: E402
from fixtures import git_env  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'
TUI = BINARY.with_name('vendetta-tui')
SERVER = f"vendetta-master-focus-{os.getpid()}"
ENV = {**os.environ, "TERM": "xterm-256color"}
ENV.pop("TMUX", None)
ENV.pop("TMUX_PANE", None)
clients = []


def tmux(*args):
    return subprocess.check_output(["tmux", "-L", SERVER, *args], env=ENV, text=True).strip()


def drain():
    for fd, _, _, wire in clients:
        while select.select([fd], [], [], 0)[0]:
            try:
                wire.extend(os.read(fd, 65536))
            except OSError:
                break


def wait_for(predicate, message):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        drain()
        if predicate():
            return
        time.sleep(0.06)
    raise AssertionError(message)


def attach(session):
    fd, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 44, 160, 0, 0))
    def controlling_terminal():
        os.setsid()
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
    process = subprocess.Popen(["tmux", "-L", SERVER, "attach-session", "-t", session],
                               stdin=slave, stdout=slave, stderr=slave, env=ENV,
                               preexec_fn=controlling_terminal)
    clients.append((fd, slave, process, bytearray()))
    name = os.ttyname(slave)
    wait_for(lambda: name in tmux("list-clients", "-F", "#{client_name}").splitlines(), "client did not attach")
    return fd, name, clients[-1][3]


def current(client):
    rows = [line.split("\t") for line in tmux(
        "list-clients", "-F", "#{client_name}\t#{client_session}\t#{pane_id}"
    ).splitlines()]
    matches = [row for row in rows if row[0] == client]
    if len(matches) != 1:
        drain()
        said = [(process.poll(), bytes(wire[-400:]).decode(errors='replace')) for _, _, process, wire in clients]
        raise AssertionError(f"Exact test client disappeared: {client} not in {rows}; clients {said}")
    return f"{matches[0][1]}:{matches[0][2]}"


def send(fd, value):
    os.write(fd, value)
    pane_input.read_through(tmux, next(os.ttyname(slave) for own, slave, *_ in clients if own == fd))
    drain()


stack = contextlib.ExitStack()
with tempfile.TemporaryDirectory(prefix="vt-mf-") as temporary:
    temp = Path(temporary)
    # Keep history and runtime files independent of the user's chooser state.
    ENV["XDG_STATE_HOME"] = str(temp / "state")
    ENV["XDG_RUNTIME_DIR"] = str(temp / "runtime")
    ENV["XDG_DATA_HOME"] = str(temp / "data")
    (temp / "runtime").mkdir(mode=0o700)
    config = temp / "config.toml"
    config.write_text('tui.view = "all"\nicons = "text"\ntui.expand = "sessions"\ntui.sort = "name"\ntui.refresh_ms = 250\ntui.focus = "tree"\n[tui.compact]\nmode = "never"\n' + owned_worker.master_start() + owned_worker.TREE_LAYOUT)
    try:
        # The Master's session is Chats; its agent runs in the Master's folder.
        folder = owned_worker.master_directory(ENV, make=True)

        def own(session):
            """A repository of the session's own, which names its project: a
            tmux session names none, and the checkout this test runs from
            would name it instead."""
            path = temp / "sessions" / session
            path.mkdir(parents=True)
            subprocess.run(["git", "init", "-q", str(path)], check=True, env=git_env.clean())
            return path
        for session in ["alpha", "other-client", "Chats"]:
            tmux("-f", "/dev/null", "new-session", "-d", "-s", session,
                 "-c", str(folder if session == "Chats" else own(session)), "sleep 300")
        # The Master agent runs in a background window; the project's selected
        # terminal stays an ordinary shell, which the shortcut must not choose.
        agent = temp / "codex"
        agent.write_text("import ctypes, signal\nctypes.CDLL(None).prctl(15, b'codex', 0, 0, 0)\n"
                         "while True: signal.pause()\n")
        target = tmux("new-window", "-d", "-t", "=Chats:", "-n", "Master agent", "-c", str(folder),
                      "-P", "-F", "#{pane_id}", f"python3 {shlex.quote(str(agent))}")
        socket = tmux("display-message", "-p", "#{socket_path}")
        # The chooser finds agents through an owned worker serving this server.
        worker_config = temp / "worker.toml"
        worker_config.write_text(f'[plugins.terminal-tmux]\nsocket = {socket!r}\n'
                                 + owned_worker.master_start() + owned_worker.TMUX_KEYS)
        stack.enter_context(owned_worker.worker(BINARY, socket, worker_config, ENV, temp / "worker.log"))
        # The Master is called Master wherever it is listed, and keeps that name.
        rpc = owned_worker.Control(ENV)
        master = plain_terminal_control.wait_for(lambda: next((agent for agent in rpc.call("list_agents")["agents"]
                                                     if agent["pane"] == target), None), "Master was not listed")
        assert master["title"] == "Master" and master.get("master") and master["project"] == "Chats", master
        entry = next(entry for entry in rpc.call("list_history")["entries"]
                     if entry["conversation_key"] == master["conversation_key"])
        assert entry["title"] == "Master", entry
        refused = rpc.call("rename_agent", {"id": master["id"], "name": "Other"}, error=True)
        assert "always called Master" in json.dumps(refused), refused
        rpc.close()
        print("PASS the Master is called Master in listings and history and refuses another name")
        first_fd, first_client, wire = attach("alpha")
        _, second_client, _ = attach("other-client")
        other_before = current(second_client)
        binding = temp / "binding.conf"
        binding.write_text(owned_worker.tmux_bindings(ENV, config))
        tmux("source-file", str(binding))
        command = shlex.join([str(TUI), "--socket", socket, "--config", str(config), "--picker"])
        chooser = tmux("new-window", "-P", "-F", "#{pane_id}", "-t", "alpha:", command)
        tmux("switch-client", "-c", first_client, "-t", chooser)
        def screen():
            return tmux("capture-pane", "-p", "-t", chooser).replace("\u00a0", " ")
        def selected(name):
            return name in chooser_rows.selected(screen())
        def master_selected():
            # The Master agent's own tab row, not the project header or its selected shell.
            row = chooser_rows.selected(screen())
            return "Codex" in row and " 1: " in row
        wait_for(lambda: "VENDETTA" in screen() and selected("alpha"), "startup selection did not remain on alpha")
        for prefix in [b"", b"g", b"/does-not-exist", b"f", b"x"]:
            send(first_fd, prefix)
            send(first_fd, b"\x1bA")
            try:
                wait_for(lambda: master_selected(), "M-A failed to select Master inside chooser")
            except AssertionError:
                print("MODE:", repr(prefix))
                print("CLIENT:", current(first_client))
                print("CHOOSER:", tmux("display-message", "-p", "-t", chooser, "#{pane_current_command} #{pane_dead}"))
                print(screen())
                raise
            assert current(first_client).endswith(chooser), "M-A closed full-screen chooser"
            # The Master has its own header, above Chats, which keeps its other terminals.
            lines = screen().splitlines()
            master_row = next((i for i, line in enumerate(lines) if "Master" in line and "Codex" not in line), None)
            chats_row = next((i for i, line in enumerate(lines) if "Chats" in line), None)
            assert master_row is not None and (chats_row is None or master_row < chats_row), screen()
            assert "Enter delete" not in screen(), "M-A did not cancel destructive confirmation"
            assert tmux("has-session", "-t", "=Chats") == ""
            # User navigation and periodic refresh must not snap back to Master.
            # Tab goes to the next header: Chats, right below the Master.
            send(first_fd, b"\t")
            wait_for(lambda: selected("Chats"), "navigation away from Master failed")
            time.sleep(0.4)  # sleep-ok: nothing may move the selection for longer than the chooser's 250 ms refresh
            assert selected("Chats"), "refresh reset user navigation"
        # Preview entry uses tmux's extended key encoding, then actual M-A must
        # leave interaction locally instead of sending the escape sequence onward.
        send(first_fd, b"\x1bA")
        wait_for(lambda: master_selected(), "preview target was not Master")
        tmux("send-keys", "-t", chooser, "S-Enter")
        wait_for(lambda: "Typing in terminal" in screen(), "preview interaction did not start")
        send(first_fd, b"\x1bA")
        wait_for(lambda: master_selected(), "M-A did not leave preview interaction")
        assert "Typing in terminal" not in screen(), "M-A was forwarded to preview instead of leaving it"
        assert current(first_client).endswith(chooser)
        clients_before = tmux("list-clients", "-F", "#{client_name}")
        send(first_fd, b"\r")
        wait_for(lambda: current(first_client) == f"Chats:{target}",
                 "direct chooser nested an attachment instead of switching the existing client")
        assert tmux("list-clients", "-F", "#{client_name}") == clients_before, "navigation created another tmux client"
        wait_for(lambda: chooser not in tmux("list-panes", "-a", "-F", "#{pane_id}").splitlines(), "chooser did not exit")
        tmux("switch-client", "-c", first_client, "-t", "=alpha")
        send(first_fd, b"\x1bA")
        try:
            wait_for(lambda: current(first_client) == f"Chats:{target}", "outside M-A did not switch exact Master client/pane")
        except AssertionError:
            print("OUTSIDE CLIENTS:", tmux("list-clients", "-F", "#{client_name} #{client_session} #{pane_id} #{pane_tty}"))
            raise
        assert current(second_client) == other_before, "M-A moved the unrelated client"
        print("PASS full-screen modes, safe cancellation, persistent navigation, outside M-A exact client")

        # Lowercase M-d still opens the history popup without switching to Master.
        tmux("switch-client", "-c", first_client, "-t", "=alpha")
        wire.clear()
        send(first_fd, b"\x1bd")
        wait_for(lambda: b"VENDETTA" in wire, "lowercase M-d did not open popup")
        before = current(first_client)
        assert before.startswith("alpha:"), "lowercase M-d switched the client"
        wire.clear()
        send(first_fd, b"\x1bA")
        # Popup keeps its terminal and selects Master; only explicit Enter opens.
        assert current(first_client) == before, "popup M-A opened Master prematurely"
        send(first_fd, b"\r")
        wait_for(lambda: current(first_client) == f"Chats:{target}", "popup M-A did not select Master")
        assert current(second_client) == other_before
        print("PASS lowercase M-d history unchanged and popup M-A selects without closing")

        tmux("switch-client", "-c", first_client, "-t", "=alpha")
        origin_pane = current(first_client).split(":", 1)[1]
        origin_env = {**ENV, "TMUX": tmux("display-message", "-p", "-t", origin_pane,
                                      "#{socket_path},#{pid},#{session_id}"),
                      "TMUX_PANE": origin_pane}
        clients_before = tmux("list-clients", "-F", "#{client_name}")
        subprocess.run([str(BINARY), "--socket", socket, "--config", str(config), "master-focus"],
                       env=origin_env, check=True, capture_output=True, timeout=10)
        assert current(first_client) == f"Chats:{target}"
        assert current(second_client) == other_before
        assert tmux("list-clients", "-F", "#{client_name}") == clients_before
        print("PASS implicit originating client switches without nesting")

        tmux("switch-client", "-c", first_client, "-t", "=alpha")
        _, third_client, _ = attach("alpha")
        before = current(first_client)
        result = subprocess.run([str(BINARY), "--socket", socket, "--config", str(config), "master-focus"],
                                env=origin_env, text=True, capture_output=True, timeout=10)
        assert result.returncode != 0 and "Multiple clients" in result.stderr, result.stderr
        assert current(first_client) == before and current(third_client) == before
        assert current(second_client) == other_before
        print("PASS ambiguous implicit client fails without switching anyone")

        # M-D toggles between the two most recently focused live agents on the
        # pressing client, starting from a shell and skipping exited agents.
        tmux("new-session", "-d", "-s", "worker", "-n", "shell", "-c", str(own("worker")), "sleep 300")
        worker = tmux("new-window", "-d", "-t", "=worker:", "-n", "Worker agent",
                      "-P", "-F", "#{pane_id}", f"python3 {shlex.quote(str(agent))}")
        # M-D names only agents the worker has found.
        plain_terminal_control.wait_for(lambda: any(agent["pane"] == worker for agent in rpc.call("list_agents")["agents"]),
                                        "the worker's agent was not listed")
        tmux("switch-client", "-c", first_client, "-t", worker)
        tmux("switch-client", "-c", first_client, "-t", target)
        tmux("switch-client", "-c", first_client, "-t", "=alpha")
        send(first_fd, b"\x1bD")
        wait_for(lambda: current(first_client) == f"Chats:{target}", "M-D from a shell did not open the latest agent")
        send(first_fd, b"\x1bD")
        wait_for(lambda: current(first_client) == f"worker:{worker}", "M-D did not open the previous agent")
        send(first_fd, b"\x1bD")
        wait_for(lambda: current(first_client) == f"Chats:{target}", "M-D did not toggle back")
        assert current(second_client) == other_before, "M-D moved the unrelated client"
        tmux("kill-pane", "-t", worker)
        send(first_fd, b"\x1bD")
        time.sleep(0.5)  # sleep-ok: the key's command may not move the client; nothing to wait on
        assert current(first_client) == f"Chats:{target}", "M-D left for a pane without an agent"
        result = subprocess.run([str(BINARY), "--socket", socket, "--config", str(config),
                                 "last-agent", "--client", first_client],
                                env=ENV, text=True, capture_output=True, timeout=10)
        assert result.returncode == 0 and not result.stderr, result.stderr
        print("PASS M-D toggles the exact client between recent live agents")

        # agent-focus opens the exact pane's live agent on the named client alone.
        tmux("switch-client", "-c", first_client, "-t", "=alpha")
        shell = current(first_client).split(":", 1)[1]
        result = subprocess.run([str(BINARY), "--socket", socket, "--config", str(config),
                                 "agent-focus", target, "--client", first_client],
                                env=ENV, text=True, capture_output=True, timeout=10)
        assert result.returncode == 0 and not result.stderr, result.stderr
        assert current(first_client) == f"Chats:{target}"
        assert current(second_client) == other_before, "agent-focus moved the unrelated client"
        tmux("switch-client", "-c", first_client, "-t", "=alpha")
        for pane, error in [(shell, "No live agent"), ("alpha", "by its ID")]:
            result = subprocess.run([str(BINARY), "--socket", socket, "--config", str(config),
                                     "agent-focus", pane, "--client", first_client],
                                    env=ENV, text=True, capture_output=True, timeout=10)
            assert result.returncode != 0 and error in result.stderr, result.stderr
            assert current(first_client) == f"alpha:{shell}", "a refused agent-focus moved the client"
        print("PASS agent-focus opens only a live agent's exact pane on the named client")

        # An absent configured Master fails without creating sessions or moving clients.
        tmux("kill-pane", "-t", target)
        rpc = owned_worker.Control(ENV)
        plain_terminal_control.wait_for(lambda: not any(agent.get("master") for agent in rpc.call("list_agents")["agents"]),
                                  "The stopped Master was still listed")
        rpc.close()
        before_sessions = tmux("list-sessions", "-F", "#{session_id}")
        before = current(first_client)
        result = subprocess.run([str(BINARY), "--socket", socket, "--config", str(config),
                                 "master-focus", "--client", first_client], env=ENV, text=True, capture_output=True)
        assert result.returncode != 0 and "not running" in result.stderr, result.stderr
        assert tmux("list-sessions", "-F", "#{session_id}") == before_sessions
        assert current(first_client) == before and current(second_client) == other_before
        print("PASS absent Master fails without launch or client mutation")
    finally:
        stack.close()
        subprocess.run(["tmux", "-L", SERVER, "kill-server"], env=ENV, capture_output=True)
        for fd, slave, process, _ in clients:
            process.wait(timeout=5)
            os.close(fd)
            os.close(slave)
