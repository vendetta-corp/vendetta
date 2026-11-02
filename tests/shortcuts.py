#!/usr/bin/env python3
"""The shortcuts plugin binds the keys its config gives actions the worker and its
plugins offer, on a stand-in Hyprland the test owns: again after the config or the
actions change and after Hyprland reloads, and it removes them as it ends. Nothing
reaches the owner's desktop."""
import json
import os
from pathlib import Path
import sys
import tempfile
import time

import owned_worker
from stand_in_hyprland import Hyprland, wait_for

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/release/muxscope'

# A plugin that offers one action, and none once `quiet` exists.
ASKER = r'''
import json, os, socket, sys, threading, time
from pathlib import Path
quiet = Path(sys.argv[1])
control = socket.socket(socket.AF_UNIX)
control.connect(os.environ['MUXSCOPE_CONTROL_SOCKET'])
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
call('set_actions', {'actions': [{'name': 'asker:ping', 'run': ['/bin/true', 'pinged', '{key}'],
                                  'description': 'Offered by a plugin'}]})
call('report_health', {'state': 'running'})
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
while not quiet.exists():
    time.sleep(0.05)
call('set_actions', {'actions': []})
threading.Event().wait()
'''

KEYS = {
    'muxscope:chooser': 'alt+s',
    'muxscope:history': 'alt+d',
    'muxscope:overview': 'alt+w',
    'muxscope:master': 'alt+shift+a',
    'muxscope:previous': 'alt+shift+d',
    'asker:ping': 'super+shift+ctrl+alt+g',
    'nobody:offers': 'super+f12',
}


def main():
    assert BINARY.is_file() and BINARY.with_name('muxscope-shortcuts').is_file(), 'Build the release binaries first'
    with tempfile.TemporaryDirectory(prefix='muxscope-shortcuts-') as temporary:
        temp = Path(temporary)
        runtime = temp / 'runtime'
        runtime.mkdir(mode=0o700)
        hyprland = Hyprland(runtime)
        env = {key: value for key, value in os.environ.items()
               if key not in ('TMUX', 'TMUX_PANE', 'WAYLAND_DISPLAY')}
        env.update(hyprland.env(), XDG_STATE_HOME=str(temp / 'state'))
        asker = temp / 'asker.py'
        asker.write_text(ASKER)
        quiet = temp / 'quiet'
        socket = temp / 'tmux.sock'
        config = temp / 'config.toml'

        def write(keys):
            table = ''.join(f'{json.dumps(name)} = {json.dumps(key)}\n' for name, key in keys.items())
            config.write_text(
                f'[plugins.shortcuts]\n[plugins.shortcuts.keys]\n{table}'
                f'[plugins.key-asker]\ncommand = {json.dumps([sys.executable, str(asker), str(quiet)])}\n')

        write(KEYS)
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                lua = wait_for(lambda: (last := hyprland.last()) and 'SUPER + SHIFT + CTRL + ALT + G' in last
                               and last, 'The plugin did not bind the keys of offered actions')
                program = f"'{BINARY}' '--config' '{config}' 'shortcut' 'chooser' '--key' 'alt+s'"
                assert f'hl.bind("ALT + S", hl.dsp.exec_cmd("{program}")' in lua, lua
                for key in ('ALT + D', 'ALT + W', 'ALT + SHIFT + A', 'ALT + SHIFT + D'):
                    assert f'hl.bind("{key}",' in lua, (key, lua)
                # The key that ran an action fills its {key}; a name nothing offers gets none.
                assert "'/bin/true' 'pinged' 'super+shift+ctrl+alt+g'" in lua, lua
                assert 'SUPER + F12' not in lua and "'agents'" not in lua, lua
                saved = Path(env['XDG_STATE_HOME']) / 'muxscope/shortcuts/hyprland.lua'
                assert saved.read_text() == lua
                alives = hyprland.alives
                wait_for(lambda: hyprland.alives >= alives + 3, 'The binds were not kept alive')
                print('PASS the keys of offered actions are bound by name, and kept alive')

                write({**KEYS, 'muxscope:chooser': 'alt+x'})
                wait_for(lambda: 'hl.bind("ALT + X",' in hyprland.last(), 'A changed key was not bound')
                assert 'hl.bind("ALT + S",' not in hyprland.last(), hyprland.last()
                quiet.touch()
                wait_for(lambda: 'SUPER + SHIFT' not in hyprland.last(), 'An action no longer offered kept its key')
                print('PASS a changed key and an action no longer offered are bound again within a second')

                arms = len(hyprland.arms)
                write({**KEYS, 'muxscope:chooser': 'alt+x', 'muxscope:history': 'alt+x'})
                time.sleep(2)
                assert len(hyprland.arms) == arms, 'A key set twice changed the binds'
                write({**KEYS, 'muxscope:chooser': 'alt+x'})
                hyprland.reload()
                wait_for(lambda: len(hyprland.arms) > arms and hyprland.armed, 'Binds Hyprland dropped did not come back')
                print('PASS a key set twice keeps the binds, and binds Hyprland dropped come back')
            assert hyprland.stops >= 1, 'The plugin did not remove its binds as it ended'
            print('PASS the plugin removes its binds as it ends')
        except BaseException:
            print((temp / 'worker.log').read_text(errors='replace')[-3000:])
            print('arms:', len(hyprland.arms), 'alives:', hyprland.alives, (hyprland.last() or '')[:600])
            raise
        finally:
            hyprland.close()


if __name__ == '__main__':
    main()
