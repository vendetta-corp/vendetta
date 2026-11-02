#!/usr/bin/env python3
"""The shortcuts plugin binds Muxscope's keys and those other plugins ask for,
on a stand-in Hyprland the test owns: again after the config changes and after
Hyprland reloads, and it removes them as it ends. Nothing reaches the desktop."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import owned_worker
from stand_in_hyprland import Hyprland, wait_for

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'target/release/muxscope'

# A plugin that asks for one key, and asks for none once `quiet` exists.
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
call('set_shortcuts', {'shortcuts': [{'key': 'super+shift+ctrl+alt+g', 'run': ['/bin/true', 'asked'],
                                      'description': 'Asked for by a plugin'}]})
call('report_health', {'state': 'running'})
threading.Thread(target=lambda: (sys.stdin.read(), os._exit(0)), daemon=True).start()
while not quiet.exists():
    time.sleep(0.05)
call('set_shortcuts', {'shortcuts': []})
threading.Event().wait()
'''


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
            config.write_text(
                f'[plugins.shortcuts]\n[plugins.shortcuts.keys]\n{keys}'
                f'[plugins.key-asker]\ncommand = {json.dumps([sys.executable, str(asker), str(quiet)])}\n')

        write('agents = ""\n')
        try:
            with owned_worker.worker(BINARY, socket, config, env, temp / 'worker.log'):
                lua = wait_for(lambda: (last := hyprland.last()) and 'SUPER + SHIFT + CTRL + ALT + G' in last
                               and last, 'The plugin did not bind its keys and the asked-for one')
                program = f"'{BINARY}' '--config' '{config}' 'shortcut' 'chooser' '--key' 'alt+s'"
                assert f'hl.bind("ALT + S", hl.dsp.exec_cmd("{program}")' in lua, lua
                for key in ('ALT + D', 'ALT + W', 'ALT + SHIFT + A', 'ALT + SHIFT + D'):
                    assert f'hl.bind("{key}",' in lua, (key, lua)
                assert "'agents'" not in lua and "'/bin/true' 'asked'" in lua, lua
                saved = Path(env['XDG_STATE_HOME']) / 'muxscope/shortcuts/hyprland.lua'
                assert saved.read_text() == lua
                alives = hyprland.alives
                wait_for(lambda: hyprland.alives >= alives + 3, 'The binds were not kept alive')
                print('PASS Muxscope\'s keys and a plugin\'s asked-for key are bound, and kept alive')

                write('chooser = "alt+x"\nagents = ""\n')
                wait_for(lambda: 'hl.bind("ALT + X",' in hyprland.last(), 'A changed key was not bound')
                assert 'hl.bind("ALT + S",' not in hyprland.last(), hyprland.last()
                quiet.touch()
                wait_for(lambda: 'SUPER + SHIFT' not in hyprland.last(), 'A key no longer asked for stayed bound')
                print('PASS a changed key and a key no longer asked for are bound again within a second')

                arms = len(hyprland.arms)
                hyprland.reload()
                wait_for(lambda: len(hyprland.arms) > arms and hyprland.armed, 'Binds Hyprland dropped did not come back')
                print('PASS binds Hyprland dropped on a reload are bound again')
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
