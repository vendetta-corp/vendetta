"""Vendetta inside Kitty: routes its keys and types into pinned windows.

Runs in Kitty's own process, starts nothing to decide, and never blocks for long.
`foreground_processes` is empty for a tmux client (Kitty's /proc parser splits on
the space in `tmux: client`), so this reads the foreground process group itself.
"""
import json
import os
import subprocess

from kittens.tui.handler import result_handler
from kitty.fast_data_types import get_os_window_size

# Over a connection to another host, the key belongs to that host.
REMOTE = {'ssh', 'mosh-client', 'et', 'autossh'}
# The chooser's popups: their command line comes from terminal-kitty whole.
POPUPS = ('chooser', 'history', 'overview')
NAVIGATION = {
    'master': 'master-focus',
    'previous': 'last-agent',
    'agents': 'agents-focus',
    'layout': 'agents-layout',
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
        '--app-id=vendetta-popup', '-o', 'tab_bar_style=hidden',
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
        '--var=vendetta_chooser=1', *command,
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
    if name in REMOTE or name in ('vendetta', 'vendetta-tui') or window.child_is_remote or window.ssh_kitten_cmdline():
        forward(window, key)
        return {'forwarded': name}
    place = viewport(boss, window)
    environment = {name: value for name, value in os.environ.items() if name not in ('TMUX', 'TMUX_PANE')}
    if action in POPUPS:
        return {'popup': popup(boss, window, [*program, '--client', place], style)}
    boss.run_background_process([*program, '--client', place, NAVIGATION[action]], env=environment)
    return {'navigate': action}


def typed(window, pid, start, kind, payload):
    """Type only if the window still runs the pinned process, in Kitty's own
    event loop, so nothing can replace it between the check and the write."""
    if window.child.pid != pid or not same_start(pid, start):
        return {'error': 'The preview pane closed or restarted.'}
    if kind == 'key':
        window.send_key(payload)
        return {}
    if kind == 'submit':
        if payload.rstrip('\r\n').endswith('\\'):
            payload += ' '
    bracketed = window.screen.in_bracketed_paste_mode
    text = payload.encode()
    if bracketed:
        text = b'\x1b[200~' + text.replace(b'\x1b[201~', b'') + b'\x1b[201~'
    if kind == 'submit':
        text += b'\r'
    window.write_to_child(text)
    return {}


def shown(window):
    """The window's screen, however far its owner scrolled back: Kitty's own
    get-text follows the scroll, where what waits at the bottom is out of view."""
    lines = []
    window.screen.as_text_non_visual(lines.append, False, False)
    return {'text': ''.join(lines)}


def drawn(window):
    """The same with its colours, each row ending in a carriage return, its cursor,
    and the title its program set, which one the owner gave the window hides."""
    screen, lines = window.screen, []
    screen.as_text_non_visual(lines.append, True, True)
    return {'text': ''.join(lines), 'width': screen.columns, 'height': screen.lines, 'cursor_x': screen.cursor.x,
            'cursor_y': screen.cursor.y, 'cursor_visible': screen.cursor_visible, 'title': window.child_title}


@result_handler(no_ui=True)
def handle_result(args, answer, target_window_id, boss):
    try:
        window = boss.window_id_map.get(target_window_id)
        if window is None:
            return json.dumps({'error': 'The window is gone.'})
        command = args[1]
        if command == 'route':
            return json.dumps(route(boss, window, args[2], args[3], args[4], args[5:]))
        if command == 'typed':
            return json.dumps(typed(window, int(args[2]), args[3], args[4], args[5]))
        if command == 'screen':
            return json.dumps(shown(window))
        if command == 'drawn':
            return json.dumps(drawn(window))
        if command == 'popup':
            return json.dumps({'popup': popup(boss, window, args[3:], args[2])})
        return json.dumps({'error': f'Unknown command {command}'})
    except Exception as error:
        return json.dumps({'error': str(error)})
