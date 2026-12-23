"""A stand-in for Hyprland's request socket, for the shortcuts plugin's binds.

It never reaches the owner's desktop: it serves `RUNTIME/hypr/SIGNATURE/.socket.sock`
under a runtime directory the test owns, records every `eval` and `dispatch`, answers
the keepalive the way Hyprland does, failing it once the binds are gone, answers a script
that ran but named a key in `unknown` with an error, its other binds held, and answers
`j/clients` and `j/activewindow` from `windows`, the focused one first.
"""
import contextlib
import json
import os
import re
from pathlib import Path
import socket as sockets
import threading
import time

ARM = "-- Vendetta's desktop-wide keys"
ALIVE = 'assert(vendetta_shortcuts, "gone").alive = true'
MARKED = r'assert\(vendetta_shortcuts and vendetta_shortcuts\.mark == "(\w+)", "gone"\)'
STOP = 'if vendetta_shortcuts then vendetta_shortcuts.stop() end'


class Hyprland:
    def __init__(self, runtime, signature='owned'):
        self.signature = signature
        directory = Path(runtime) / 'hypr' / signature
        directory.mkdir(parents=True, mode=0o700)
        self.path = directory / '.socket.sock'
        self.arms = []
        self.alives = 0
        self.stops = 0
        self.armed = False
        self.unknown = set()
        self.dispatches = []
        self.windows = []
        self.lock = threading.Lock()
        self.server = sockets.socket(sockets.AF_UNIX)
        self.server.bind(str(self.path))
        self.server.listen(16)
        self.running = True
        threading.Thread(target=self.serve, daemon=True).start()

    def env(self):
        """What a process needs to find this one: its signature, and the
        runtime directory holding `hypr`."""
        return {'HYPRLAND_INSTANCE_SIGNATURE': self.signature,
                'XDG_RUNTIME_DIR': str(self.path.parent.parent.parent)}

    def serve(self):
        while self.running:
            try:
                connection, _ = self.server.accept()
            except OSError:
                return
            # A probe connects and leaves at once, as Hyprland's clients do.
            with connection, contextlib.suppress(OSError):
                connection.settimeout(0.2)
                request = b''
                while True:
                    try:
                        chunk = connection.recv(65536)
                    except TimeoutError:
                        break
                    if not chunk:
                        break
                    request += chunk
                if request:
                    connection.sendall(self.answer(request.decode()))

    def answer(self, request):
        with self.lock:
            if request == 'j/clients':
                return json.dumps(self.windows).encode()
            if request == 'j/activewindow':
                return json.dumps(self.windows[0] if self.windows else {}).encode()
            if request.startswith('dispatch '):
                self.dispatches.append(request[len('dispatch '):])
                return b'ok'
        if not request.startswith('eval '):
            return b'ok'
        code = request[len('eval '):]
        with self.lock:
            if code.startswith(ARM):
                self.arms.append(code)
                self.armed = True
                refused = [key for key in sorted(self.unknown) if f'hl.bind("{key}",' in code]
                if refused:
                    return f'error: Unknown key: {", ".join(refused)}'.encode()
            elif marked := re.fullmatch(MARKED, code):
                if not self.armed or f'mark = "{marked[1]}"' not in self.arms[-1]:
                    return b'error: [string "..."]:1: gone'
            elif code == ALIVE:
                if not self.armed:
                    return b'error: [string "..."]:1: gone'
                self.alives += 1
            elif code == STOP:
                self.stops += 1
                self.armed = False
        return b'ok'

    def reload(self):
        """As Hyprland reloading its config: every bind it had is gone."""
        with self.lock:
            self.armed = False

    def last(self):
        with self.lock:
            return self.arms[-1] if self.arms else ''

    def close(self):
        self.running = False
        self.server.close()
        with contextlib.suppress(OSError):
            os.unlink(self.path)


def wait_for(predicate, description, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if value := predicate():
            return value
        time.sleep(0.05)
    raise AssertionError(description)
