"""Muxscope inside Kitty: routes its keys, does what Kitty has no action for, and
types into pinned windows.

Runs in Kitty's own process, starts nothing to decide, and never blocks for long.
`foreground_processes` is empty for a tmux client (Kitty's /proc parser splits on
the space in `tmux: client`), so this reads the foreground process group itself.
"""
import json
import os
import shlex
import subprocess

from kittens.tui.handler import result_handler
from kitty.fast_data_types import get_os_window_size

# Over a connection to another machine, the key belongs to that machine.
REMOTE = {'ssh', 'mosh-client', 'et', 'autossh'}
# With one of these in front, tabs and panes are its own; Muxscope's keys stay Kitty's.
MULTIPLEXERS = {'tmux: client', 'tmux', 'zellij', 'screen'}
PREFIX_MODE = 'muxscope-prefix'
PROJECT_VAR = 'muxscope_project'
POPUPS = {
    'chooser': [],
    'history': ['--focus', 'history'],
    'overview': ['--overview'],
}
NAVIGATION = {
    'master': 'master-focus',
    'previous': 'last-agent',
    'agents': 'agents-focus',
}


def main(args):
    pass


def foreground(window):
    """The name of what runs in front. A tmux client's name has a space in it,
    which is what Kitty's own list stumbles on; this asks for the group leader."""
    group = os.tcgetpgrp(window.child.child_fd)
    if os.path.exists(f'/proc/{group}/comm'):
        with open(f'/proc/{group}/comm') as comm:
            return comm.read().strip()
    from kitty.child import cmdline_of_pid
    return os.path.basename((cmdline_of_pid(group) or [''])[0])


def same_start(pid, start):
    """Whether `pid` still started when pinned. Without /proc, a window's process
    is its own for the window's life, which the pid already pins."""
    if not os.path.exists(f'/proc/{pid}/stat'):
        return True
    with open(f'/proc/{pid}/stat') as stat:
        return stat.read().rsplit(')', 1)[1].split()[19] == start


def viewport(boss, window):
    address = boss.listening_on.removeprefix('unix:')
    return f'kitty:{address}:{window.id}'


def hyprland_geometry(window):
    """Margins and size in layout pixels over this terminal, or None elsewhere."""
    if 'HYPRLAND_INSTANCE_SIGNATURE' not in os.environ:
        return None
    try:
        query = lambda name: json.loads(subprocess.run(
            ['hyprctl', '-j', name], capture_output=True, text=True, timeout=1).stdout)
        active, monitors = query('activewindow'), query('monitors')
        monitor = next(found for found in monitors if found['id'] == active['monitor'])
        left, top = active['at'][0] - monitor['x'], active['at'][1] - monitor['y']
        width, height = active['size']
    except Exception:
        return None
    return {
        'output': monitor['name'],
        'left': int(left + width * 0.025),
        'top': int(top + height * 0.025),
        'width': int(width * 0.95),
        'height': int(height * 0.95),
    }


def popup_command(window, command):
    """A floating panel over this terminal: nothing behind it switches or moves."""
    size = get_os_window_size(window.os_window_id)
    panel = [
        'kitten', 'panel', '--layer=overlay', '--focus-policy=exclusive',
        '--app-id=muxscope-popup', '-o', 'tab_bar_style=hidden',
        '-o', 'confirm_os_window_close=0',
    ]
    geometry = hyprland_geometry(window)
    if geometry:
        scale = size['xscale'] or 1
        cell_width = size['cell_width'] / scale
        cell_height = size['cell_height'] / scale
        panel += [
            '--edge=none', f"--output-name={geometry['output']}",
            f"--margin-left={geometry['left']}", f"--margin-top={geometry['top']}",
            f"--columns={max(int(geometry['width'] / cell_width), 20)}",
            f"--lines={max(int(geometry['height'] / cell_height), 6)}",
        ]
    else:
        columns = max(int(size['framebuffer_width'] * 0.95 / size['cell_width']), 20)
        lines = max(int(size['framebuffer_height'] * 0.95 / size['cell_height']), 6)
        panel += ['--edge=center-sized', f'--columns={columns}', f'--lines={lines}']
    return panel + command


def panels_work():
    """Layer panels need a compositor with the protocol; GNOME has none."""
    desktop = os.environ.get('XDG_CURRENT_DESKTOP', '').lower()
    return 'WAYLAND_DISPLAY' in os.environ and 'gnome' not in desktop


def popup(boss, window, command, style):
    environment = {name: value for name, value in os.environ.items() if name not in ('TMUX', 'TMUX_PANE')}
    if style == 'panel' or (style == 'auto' and panels_work()):
        boss.run_background_process(popup_command(window, command), env=environment)
        return 'panel'
    boss.call_remote_control(window, (
        'launch', '--type=overlay', f'--match=id:{window.id}',
        '--var=muxscope_chooser=1', *command,
    ))
    return 'overlay'


def forward(window, key):
    """The key as what runs there reads it. Kitty encodes Alt+Shift+letter as CSI u
    even for a program that never asked for that; tmux and readline read ESC and the
    capital."""
    modifiers, _, letter = key.rpartition('+')
    if modifiers == 'alt+shift' and letter.isascii() and letter.isalpha() and not window.screen.current_key_encoding_flags():
        window.write_to_child(b'\x1b' + letter.upper().encode())
    else:
        window.send_key(key)


def route(boss, window, key, action, style, program):
    name = foreground(window)
    if name in REMOTE or name == 'muxscope' or window.child_is_remote or window.ssh_kitten_cmdline():
        forward(window, key)
        return {'forwarded': name}
    place = viewport(boss, window)
    environment = {name: value for name, value in os.environ.items() if name not in ('TMUX', 'TMUX_PANE')}
    if action in POPUPS:
        return {'popup': popup(boss, window, [*program, '--client', place, *POPUPS[action]], style)}
    boss.run_background_process([*program, '--client', place, NAVIGATION[action]], env=environment)
    return {'navigate': action}


def passes_on(window):
    """Whether a terminal key belongs to what runs in this window, by name."""
    name = foreground(window)
    if name in REMOTE or name in MULTIPLEXERS or name == 'muxscope' or window.child_is_remote or window.ssh_kitten_cmdline():
        return name
    return None


def own(boss, window, key, action):
    name = passes_on(window)
    if name is not None:
        forward(window, key)
        return {'forwarded': name}
    return perform(boss, window, action)


def prefix(boss, window, key):
    name = passes_on(window)
    if name is not None:
        forward(window, key)
        return {'forwarded': name}
    boss.push_keyboard_mode(PREFIX_MODE)
    return {'prefix': True}


def perform(boss, window, action):
    """An action for this window: Kitty's own, or one it has none for."""
    if action[0] == 'tab':
        return numbered_tab(boss, window, int(action[1]))
    if action[0] == 'split':
        return split(boss, window, action[1])
    if action[0] == 'session-previous':
        return previous_session(boss, window)
    if action[0] == 'session-new':
        return new_session(boss, window)
    boss.combine(' '.join(action), window_for_dispatch=window)
    return {'done': action[0]}


def manager_of(window):
    return window.tabref().tab_manager_ref()


def numbered_tab(boss, window, number):
    """The Nth tab beside the Agents tab, which has Alt+A, as a tmux window 0 does."""
    manager = manager_of(window)
    tabs = [tab for tab in manager.tabs_to_be_shown_in_tab_bar
            if not any(PROJECT_VAR in member.user_vars for member in tab)]
    if number > len(tabs):
        return {'tab': None}
    manager.set_active_tab(tabs[number - 1])
    return {'tab': tabs[number - 1].id}


def split(boss, window, location):
    """Splits need the layout that has them; a zoomed or tall tab changes to it."""
    tab = window.tabref()
    if tab.current_layout.name != 'splits':
        tab.goto_layout('splits')
    boss.combine(f'launch --location={location} --cwd=current', window_for_dispatch=window)
    return {'split': location}


def session_of(tab):
    active = tab.active_window
    return (active.created_in_session_name if active else '') or tab.created_in_session_name


def previous_session(boss, window):
    """The last tab this OS window showed from another session, however it got there."""
    manager = manager_of(window)
    current = session_of(window.tabref())
    for tab_id in reversed(manager.active_tab_history):
        tab = manager.tab_for_id(tab_id)
        if tab is not None and session_of(tab) != current:
            manager.set_active_tab(tab)
            return {'session': session_of(tab)}
    return {'session': None}


def new_session(boss, window):
    def chosen(name):
        if name:
            boss.combine(f'launch --type=tab --cwd=current --add-to-session={shlex.quote(name)}',
                         window_for_dispatch=window)
    boss.get_line('New session name:', chosen, window=window)
    return {'asking': True}


def typed(window, pid, start, kind, payload):
    """Type only if the window still runs the pinned process, in Kitty's own
    event loop, so nothing can replace it between the check and the write."""
    if window.child.pid != pid or not same_start(pid, start):
        return {'error': 'The preview pane closed or restarted.'}
    if kind == 'key':
        window.send_key(payload)
        return {}
    bracketed = window.screen.in_bracketed_paste_mode
    text = payload.encode()
    if bracketed:
        text = b'\x1b[200~' + text.replace(b'\x1b[201~', b'') + b'\x1b[201~'
    if kind == 'submit':
        text += b'\r'
    window.write_to_child(text)
    return {}


@result_handler(no_ui=True)
def handle_result(args, answer, target_window_id, boss):
    try:
        window = boss.window_id_map.get(target_window_id)
        if window is None:
            return json.dumps({'error': 'The window is gone.'})
        command = args[1]
        if command == 'route':
            return json.dumps(route(boss, window, args[2], args[3], args[4], args[5:]))
        if command == 'own':
            return json.dumps(own(boss, window, args[2], args[3:]))
        if command == 'prefix':
            return json.dumps(prefix(boss, window, args[2]))
        if command == 'do':
            return json.dumps(perform(boss, window, args[2:]))
        if command == 'typed':
            return json.dumps(typed(window, int(args[2]), args[3], args[4], args[5]))
        if command == 'popup':
            return json.dumps({'popup': popup(boss, window, args[3:], args[2])})
        return json.dumps({'error': f'Unknown command {command}'})
    except Exception as error:
        return json.dumps({'error': str(error)})
