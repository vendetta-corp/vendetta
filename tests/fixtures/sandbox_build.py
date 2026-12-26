"""Builds the sandbox image's binaries for the tests that build an image (`[before] sandbox`).

`vendetta sandbox image build --local` copies the running vendetta and the vendetta-terminal-tmux,
vendetta-diff, vendetta-apps, vendetta-harness-claude, vendetta-harness-omp, vendetta-harness-codex, and
vendetta-harness-agy beside it into the image, so they must run on its
Fedora. A host with a newer glibc builds binaries the image cannot run, so there this builds those from this tree
with the itest profile in the image's own Rust base (the Dockerfile's `build` stage, as CI
does), into `target/sandbox/itest`; on any other, as GitHub's Ubuntu, it takes the itest build's. It puts
them in `target/sandbox/bin` beside links to every other `target/itest` binary: tests run that folder's vendetta, on the host and in the
image alike. Run it after the itest build; Podman, else Docker.

Either way these are itest builds, with `test-hooks`: the real image is built by sandbox-image.yml."""

import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

try:
    from fixtures import build
except ImportError:  # run as a script
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import build  # noqa: E402

IMAGE_BINARIES = ('vendetta', 'vendetta-terminal-tmux', 'vendetta-diff', 'vendetta-apps', 'vendetta-harness-claude',
                  'vendetta-harness-omp', 'vendetta-harness-codex', 'vendetta-harness-agy')
TARGET = build.ROOT / 'target/sandbox'
SANDBOX_BIN = Path(os.environ.get('VENDETTA_SANDBOX_BIN') or TARGET / 'bin')


def base():
    """The Rust image the Dockerfile builds its binaries in."""
    dockerfile = (build.ROOT / 'integrations/sandbox/Dockerfile').read_text()
    return re.search(r'^FROM (\S+) AS build$', dockerfile, re.M).group(1)


def runs_in_image(runtime):
    """Whether what this host builds runs in the image: its glibc is no newer than the image's."""
    dockerfile = (build.ROOT / 'integrations/sandbox/Dockerfile').read_text()
    image = re.search(r'^FROM (\S+) AS sandbox$', dockerfile, re.M).group(1)
    said = subprocess.run([runtime, 'run', '--rm', '--entrypoint', 'getconf', image, 'GNU_LIBC_VERSION'],
                          stdout=subprocess.PIPE, text=True)
    there, here = (tuple(map(int, re.findall(r'\d+', text))) for text in (said.stdout, os.confstr('CS_GNU_LIBC_VERSION') or ''))
    print(f'sandbox_build: glibc {here} here, {there} in the image')
    return bool(here) and here <= there


def main():
    runtime = shutil.which('podman') or shutil.which('docker')
    if not runtime:
        sys.exit('sandbox_build: needs Podman or Docker')
    built = Path(build.BIN)
    if not runs_in_image(runtime):
        build_in_base(runtime)
        built = TARGET / 'itest'

    bin_dir = SANDBOX_BIN
    if bin_dir.exists():
        shutil.rmtree(bin_dir)
    bin_dir.mkdir(parents=True)
    for path in Path(build.BIN).iterdir():
        if path.is_file() and os.access(path, os.X_OK) and path.name not in IMAGE_BINARIES:
            (bin_dir / path.name).symlink_to(path)
    for name in IMAGE_BINARIES:
        shutil.copy2(built / name, bin_dir / name)
    print(f'sandbox binaries in {bin_dir}')


def build_in_base(runtime):
    cargo_home = TARGET / 'cargo-home'
    cargo_home.mkdir(parents=True, exist_ok=True)
    # Rootless Podman's root is this user; Docker's runs as this user.
    user = [] if runtime.endswith('podman') else ['--user', f'{os.getuid()}:{os.getgid()}']
    packages = [arg for name in IMAGE_BINARIES for arg in ('-p', name)]
    subprocess.run([
        runtime, 'run', '--rm', *user,
        '-v', f'{build.ROOT}:/src:ro', '-v', f'{TARGET}:/target', '-v', f'{cargo_home}:/cargo',
        '-e', 'CARGO_TARGET_DIR=/target', '-e', 'CARGO_HOME=/cargo',
        '-e', 'PATH=/usr/local/cargo/bin:/usr/bin:/bin',
        *(['-e', f'CARGO_BUILD_JOBS={os.environ["CARGO_BUILD_JOBS"]}'] if 'CARGO_BUILD_JOBS' in os.environ else []),
        '-w', '/src', base(),
        'cargo', 'build', '--profile', 'itest', '--locked', *packages,
    ], check=True)


if __name__ == '__main__':
    main()
