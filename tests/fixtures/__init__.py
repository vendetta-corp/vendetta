"""Shared pieces for the integration tests: waiting, ports, stand-in models, and where the
binaries are. Importing them starts the reaper, which stops every process the test started
once the test ends, however it ends (reaper.py)."""

from fixtures import git_env as _git_env
from fixtures import reaper as _reaper

_git_env.guard()
_reaper.start()
