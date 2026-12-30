"""The Claude Mod installed in an owned config."""
import json


def modules(config):
    """The folder with the modules Claude loads, by the Mod's `hooks.json`."""
    hooks = config / 'skills/vendetta/hooks'
    return (hooks / json.loads((hooks / 'hooks.json').read_text())['modules'][0]).resolve().parent
