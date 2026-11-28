"""Git's repository variables, which a wrapper exports to what it runs (`git bisect run`,
a hook): with them set, a test's own `git init` or `git commit` acts on the repository they
name, the checkout the test runs from, and not on the one the test made. Tests refuse to
start with them set (`guard`, from `fixtures/__init__.py`), and every environment a shared
fixture hands git leaves them out (`clean`)."""

import os

REPOSITORY = ('GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE', 'GIT_COMMON_DIR')


def guard():
    """Stops the test before anything runs when git's repository variables are inherited."""
    named = [f'{name}={os.environ[name]}' for name in REPOSITORY if name in os.environ]
    if named:
        raise SystemExit(f'Refusing to run: {", ".join(named)} is set, so this test\'s git would '
                         'change that repository. Run tests outside `git bisect run` and git hooks, '
                         'or unset it first.')


def clean(env=None):
    """`env` (this process's when none) without git's repository variables."""
    env = dict(os.environ if env is None else env)
    for name in REPOSITORY:
        env.pop(name, None)
    return env
