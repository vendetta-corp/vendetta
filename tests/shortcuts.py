#!/usr/bin/env python3
"""The shortcuts plugin binds the keys its config gives actions the worker and its
plugins offer, on a stand-in Hyprland the test owns: again after the config or the
actions change and after Hyprland reloads, and it removes them as it ends. Then the
same on macOS's terms, with a stand-in for the Vendetta app that holds the keys and
says which was pressed. Nothing reaches the owner's desktop."""
import json
import os
from pathlib import Path
import socket as sockets
import subprocess
import sys
import tempfile
import time
from fixtures import build  # noqa: E402

import owned_worker
from stand_in_hyprland import Hyprland, wait_for

ROOT = Path(__file__).resolve().parents[1]
BINARY = build.BIN / 'vendetta'

# A plugin that offers one action, which writes the app in front and its key to
# `ran`, and offers none once `quiet` exists.
ASKER = r'''
import json, os, socket, sys, threading, time
from pathlib import Path
quiet, ran = Path(sys.argv[1]), sys.argv[2]
control = socket.socket(socket.AF_UNIX)
control.connect(os.environ['VENDETTA_CONTROL_SOCKET'])
lines = control.makefile('rw')
number = 0
def call(method, params):
    global number
    number += 1
    lines.write(json.dumps({'type': 'request', 'id': number, 'method': method, 'params': params}) + '\n')
    lines.flush()
    answer = json.loads(lines.readline())
    assert 'error' not in answer, answer
call('hello', {'plugin': 'key-asker', 'protocol': 1})
call('set_actions', {'actions': [{'name': 'asker:ping', 'description': 'Offered by a plugin',
                                  'run': ['/bin/sh', '-c', f'echo "$VENDETTA_FOCUSED_PID $0" > {ran}', '{key}']}]})
call('report_health', {'state': 'running'})
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
while not quiet.exists():
    time.sleep(0.05)
call('set_actions', {'actions': []})
threading.Event().wait()
'''

KEYS = {
    'vendetta:chooser': 'alt+s',
    'vendetta:history': 'alt+d',
    'vendetta:overview': 'alt+w',
    'vendetta:master': 'alt+shift+a',
    'vendetta:previous': 'alt+shift+d',
    'asker:ping': 'super+shift+ctrl+alt+g',
    'nobody:offers': 'super+f12',
}


def asker_table(asker, temp):
    command = [sys.executable, str(asker), str(temp / 'quiet'), str(temp / 'ran')]
    return f'[plugins.key-asker]\ncommand = {json.dumps(command)}\n'


def hyprland():
    with tempfile.TemporaryDirectory(prefix='vt-s-') as temporary:
        temp = Path(temporary)
        runtime = temp / 'runtime'
        runtime.mkdir(mode=0o700)
        desktop = Hyprland(runtime)
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE', 'WAYLAND_DISPLAY')}
        env.update(desktop.env(), XDG_STATE_HOME=str(temp / 'state'))
        asker = temp / 'asker.py'
        asker.write_text(ASKER)
        socket = temp / 'tmux.sock'
        config = temp / 'config.toml'

        def write(keys):
            table = ''.join(f'{json.dumps(name)} = {json.dumps(key)}\n' for name, key in keys.items())
            config.write_text(f'[plugins.shortcuts]\n[plugins.shortcuts.keys]\n{table}' + asker_table(asker, temp))

        write(KEYS)
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                lua = wait_for(lambda: (last := desktop.last()) and 'SUPER + SHIFT + CTRL + ALT + G' in last
                               and last, 'The plugin did not bind the keys of offered actions')
                program = f"'{BINARY}' '--config' '{config}' 'shortcut' 'chooser' '--key' 'alt+s'"
                assert f'hl.bind("ALT + S", hl.dsp.exec_cmd("{program}")' in lua, lua
                for key in ('ALT + D', 'ALT + W', 'ALT + SHIFT + A', 'ALT + SHIFT + D'):
                    assert f'hl.bind("{key}",' in lua, (key, lua)
                # The key that ran an action fills its {key}; a name nothing offers gets none.
                assert "'/bin/sh' '-c'" in lua and "'super+shift+ctrl+alt+g'" in lua, lua
                assert 'SUPER + F12' not in lua and "'agents'" not in lua, lua
                saved = Path(env['XDG_STATE_HOME']) / 'vendetta/shortcuts/hyprland.lua'
                assert saved.read_text() == lua
                alives = desktop.alives
                wait_for(lambda: desktop.alives >= alives + 3, 'The binds were not kept alive')
                print('PASS the keys of offered actions are bound by name, and kept alive')

                write({**KEYS, 'vendetta:chooser': 'alt+x'})
                wait_for(lambda: 'hl.bind("ALT + X",' in desktop.last(), 'A changed key was not bound')
                assert 'hl.bind("ALT + S",' not in desktop.last(), desktop.last()
                (temp / 'quiet').touch()
                wait_for(lambda: 'SUPER + SHIFT' not in desktop.last(), 'An action no longer offered kept its key')
                print('PASS a changed key and an action no longer offered are bound again within a second')

                desktop.unknown = {'SUPER + pageup'}
                arms = len(desktop.arms)
                write({**KEYS, 'vendetta:chooser': 'super+pageup'})
                wait_for(lambda: 'hl.bind("SUPER + pageup",' in desktop.last(), 'The new keys were not sent')
                time.sleep(2)  # sleep-ok: a window in which the same binds must not be sent again
                assert len(desktop.arms) == arms + 1, f'Binds sent {len(desktop.arms) - arms} times'
                said = (temp / 'worker.log').read_text(errors='replace').count('Unknown key: SUPER + pageup')
                assert said == 1, f'The refused key was logged {said} times'
                write({**KEYS, 'vendetta:chooser': 'alt+x'})
                wait_for(lambda: 'hl.bind("ALT + X",' in desktop.last(), 'A key was not bound after a refused one')
                print('PASS a key Hyprland refuses is logged once, and the binds are not sent again')

                arms = len(desktop.arms)
                write({**KEYS, 'vendetta:chooser': 'alt+x', 'vendetta:history': 'alt+x'})
                time.sleep(2)  # sleep-ok: a window in which a key set twice must not change the binds
                assert len(desktop.arms) == arms, 'A key set twice changed the binds'
                write({**KEYS, 'vendetta:chooser': 'alt+x'})
                # Applied now, and the restart it asks for over before going on: a call
                # made while the old process is still stopping fails with service_gone.
                def restarts():
                    return (temp / 'worker.log').read_text(errors='replace').count(
                        'Plugin shortcuts: config changed; restarted')
                before = restarts()
                reloaded = subprocess.run([str(BINARY), '--config', str(config), 'config', 'reload'], env=env,
                                          check=True, capture_output=True, text=True, timeout=60)
                if 'shortcuts' in reloaded.stdout:
                    wait_for(lambda: restarts() > before, f'The plugin did not restart: {reloaded.stdout}')
                desktop.reload()
                wait_for(lambda: len(desktop.arms) > arms and desktop.armed, 'Binds Hyprland dropped did not come back')
                print('PASS a key set twice keeps the binds, and binds Hyprland dropped come back')

                # The worker brings windows forward through the plugin's desktop service.
                me = os.getpid()
                with desktop.lock:
                    desktop.windows = [
                        {'address': '0x2b', 'pid': 1, 'focusHistoryID': 0},
                        {'address': '0x1a', 'pid': os.getppid(), 'focusHistoryID': 2},
                        {'address': '0x3c', 'pid': os.getppid(), 'focusHistoryID': 1},
                    ]
                control = owned_worker.Control(env)
                listed = control.call('services')['services']
                desktop_service = next(service for service in listed if service['name'] == 'desktop')
                assert desktop_service['plugin'] == 'shortcuts', desktop_service
                assert all(method['callers'] == [] for method in desktop_service['methods']), desktop_service
                control.call('focus_window', {'pid': me})
                assert desktop.dispatches[-1] == 'hl.dsp.focus({ window = "address:0x3c" })', desktop.dispatches
                refused = control.call('service_call', {'service': 'desktop', 'method': 'focus_window',
                                                        'args': {'pid': me}}, error=True)
                assert 'service_refused' in refused, refused
                with desktop.lock:
                    desktop.windows = [{'address': '0x2b', 'pid': 7, 'focusHistoryID': 0}]
                failed = control.call('focus_window', {'pid': me}, error=True)
                assert 'No desktop window holds that process' in failed, failed
                control.close()
                print('PASS the worker brings forward the window most recently focused that holds a process')
            assert desktop.stops >= 1, 'The plugin did not remove its binds as it ended'
            print('PASS the plugin removes its binds as it ends')
        except BaseException:
            print((temp / 'worker.log').read_text(errors='replace')[-3000:])
            print('arms:', len(desktop.arms), 'alives:', desktop.alives, (desktop.last() or '')[:600])
            raise
        finally:
            desktop.close()


def absent():
    """With no Hyprland the plugin says it is unavailable, and why, and binds the
    keys once one starts."""
    with tempfile.TemporaryDirectory(prefix='vt-sa-') as temporary:
        temp = Path(temporary)
        runtime = temp / 'runtime'
        runtime.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE', 'WAYLAND_DISPLAY')}
        env.update(HYPRLAND_INSTANCE_SIGNATURE='owned', XDG_RUNTIME_DIR=str(runtime),
                   XDG_STATE_HOME=str(temp / 'state'))
        socket = temp / 'tmux.sock'
        config = temp / 'config.toml'
        config.write_text('[plugins.shortcuts]\n[plugins.shortcuts.keys]\n"vendetta:chooser" = "alt+s"\n')
        log = temp / 'worker.log'
        notify = [str(BINARY), '--socket', str(socket), '--config', str(config), 'notify', 'status']

        def status():
            return subprocess.run(notify, env=env, capture_output=True, text=True, timeout=20).stdout

        desktop = None
        try:
            with owned_worker.worker(BINARY, socket, config, env, log):
                wait_for(lambda: 'shortcuts=unavailable' in status(), 'No Hyprland did not read unavailable')
                wait_for(lambda: 'No running Hyprland' in log.read_text(errors='replace'),
                         'The log did not say why the keys are unavailable')
                desktop = Hyprland(runtime)
                wait_for(lambda: 'hl.bind("ALT + S",' in desktop.last(), 'Keys were not bound once Hyprland started')
                wait_for(lambda: 'shortcuts=running' in status(), 'A started Hyprland did not read running')
            print('PASS with no Hyprland the plugin is unavailable, and binds once one starts')
        except BaseException:
            print(log.read_text(errors='replace')[-3000:])
            raise
        finally:
            if desktop:
                desktop.close()


def macos():
    """The keys as the Vendetta app gets them on macOS: a line of keys, again
    on each change, and a press that runs the action told the app in front."""
    with tempfile.TemporaryDirectory(prefix='vt-sm-') as temporary:
        temp = Path(temporary)
        runtime = temp / 'runtime'
        runtime.mkdir(mode=0o700)
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE', 'WAYLAND_DISPLAY', 'HYPRLAND_INSTANCE_SIGNATURE')}
        env.update(XDG_RUNTIME_DIR=str(runtime), XDG_STATE_HOME=str(temp / 'state'))
        asker = temp / 'asker.py'
        asker.write_text(ASKER)
        ran = temp / 'ran'
        config = temp / 'config.toml'

        def write(key):
            config.write_text(
                f'[plugins.shortcuts]\nplatform = "macos"\n[plugins.shortcuts.keys]\n'
                f'"asker:ping" = {json.dumps(key)}\n"vendetta:chooser" = "alt+s"\n' + asker_table(asker, temp))

        write('alt+p')
        path = runtime / 'vendetta/shortcuts/hotkeys.sock'
        app = sockets.socket(sockets.AF_UNIX)
        try:
            with owned_worker.worker(BINARY, temp / 'tmux.sock', config, env, temp / 'worker.log'):
                wait_for(lambda: path.exists() and app.connect_ex(str(path)) == 0,
                         'The plugin served no socket for the app')
                app.settimeout(15)
                lines = app.makefile('rw')

                def keys(predicate):
                    while True:
                        message = json.loads(lines.readline())
                        assert message['type'] == 'keys', message
                        found = {key['key']: key for key in message['keys']}
                        if predicate(found):
                            return found

                found = keys(lambda found: 'alt+p' in found)
                assert found['alt+s']['description'] == 'Vendetta chooser', found
                assert set(found['alt+p']) == {'id', 'key', 'description'}, 'The app was sent what actions run'
                lines.write(json.dumps({'type': 'pressed', 'id': found['alt+p']['id'], 'pid': 4242}) + '\n')
                lines.flush()
                wait_for(lambda: ran.exists() and ran.read_text() == '4242 alt+p\n',
                         'A press did not run the action, told the app in front')
                print('PASS the Mac app gets the keys, and a press runs its action told the app in front')
                control = owned_worker.Control(env)
                control.call('focus_window', {'pid': os.getpid()})
                activate = json.loads(lines.readline())
                assert activate['type'] == 'activate' and activate['pids'][:2] == [os.getpid(), os.getppid()], activate
                control.close()
                print('PASS the worker asks the Mac app to bring forward the app holding a process')
                write('alt+o')
                keys(lambda found: 'alt+o' in found and 'alt+p' not in found)
                print('PASS a changed key reaches the Mac app within a second')
            # The worker stopped: the app was told to drop every key, then let go.
            assert any(json.loads(line)['keys'] == [] for line in lines if line.strip())
            print('PASS the Mac app drops the keys as the plugin ends')
        except BaseException:
            print((temp / 'worker.log').read_text(errors='replace')[-3000:])
            raise
        finally:
            app.close()


def main():
    assert BINARY.is_file() and BINARY.with_name('vendetta-shortcuts').is_file(), 'Build the test binaries first'
    hyprland()
    absent()
    macos()


if __name__ == '__main__':
    main()
