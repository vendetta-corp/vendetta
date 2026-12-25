"""OpenCode's plugin package, installed once per OpenCode version and copied into each
test's config folder: on its first start OpenCode installs it from npm, which took past
three minutes on a loaded runner, while a folder that has it starts at once."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
CACHE = ROOT / 'target' / 'opencode-plugin'


def _version(opencode):
    return subprocess.run([opencode, '--version'], capture_output=True, text=True, check=True,
                          timeout=60).stdout.strip()


def _template(opencode):
    """The installed package for this OpenCode, made once: as OpenCode writes it."""
    version = _version(opencode)
    template = CACHE / version
    if (template / 'package.json').is_file():
        return template
    # CI's build cache keeps the folders under target/ without their files.
    shutil.rmtree(template, ignore_errors=True)
    CACHE.mkdir(parents=True, exist_ok=True)
    making = Path(tempfile.mkdtemp(prefix=f'{version}.', dir=CACHE))
    (making / 'package.json').write_text(
        '{\n  "dependencies": {\n    "@opencode-ai/plugin": "%s"\n  }\n}\n' % version)
    # npm, as OpenCode installs it; bun where npm is missing.
    command = (['npm', 'install', '--no-audit', '--no-fund', '--ignore-scripts', '--loglevel=error']
               if shutil.which('npm') else ['bun', 'install', '--ignore-scripts'])
    subprocess.run(command, cwd=making, check=True, timeout=600, capture_output=True)
    try:
        os.rename(making, template)
    except OSError:
        # Another test made it meanwhile.
        shutil.rmtree(making, ignore_errors=True)
    return template


def install(opencode, config):
    """Puts OpenCode's plugin package into `config` (its OPENCODE_CONFIG_DIR)."""
    template = _template(opencode)
    for name in ('package.json', 'package-lock.json', 'bun.lock'):
        if (template / name).exists():
            shutil.copy2(template / name, Path(config) / name)
    shutil.copytree(template / 'node_modules', Path(config) / 'node_modules', symlinks=True)
