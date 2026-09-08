"""Send a key through Kitty's configured mapping and encoder to an owned test window."""
from kittens.tui.handler import result_handler
from kitty.fast_data_types import GLFW_MOD_ALT, GLFW_MOD_CONTROL, GLFW_MOD_SHIFT, GLFW_PRESS, KeyEvent
from kitty.keys import get_shortcut
from kitty.options.utils import parse_shortcut


def main(args):
    pass


@result_handler(no_ui=True)
def handle_result(args, result, target_window_id, boss):
    window = boss.window_id_map[target_window_id]
    shortcut = parse_shortcut(args[1])
    # Physical shifted letters have text and a shifted key from the keyboard
    # layout. send-key's synthetic events omit these and can encode differently.
    text = ''
    shifted = 0
    if ord('a') <= shortcut.key <= ord('z') and shortcut.mods & GLFW_MOD_SHIFT:
        shifted = ord(chr(shortcut.key).upper())
        if not shortcut.mods & (GLFW_MOD_CONTROL | GLFW_MOD_ALT):
            text = chr(shifted)
    event = KeyEvent(key=shortcut.key, mods=shortcut.mods, action=GLFW_PRESS,
                     shifted_key=shifted, text=text)
    definitions = get_shortcut(boss.mappings.keyboard_modes[''].keymap, event) or []
    for definition in reversed(definitions):
        if definition.is_sequence or definition.options.when_focus_on:
            continue
        if boss.combine(definition.definition, window, raise_error=True):
            return
        break
    window.send_key_sequence(event)
