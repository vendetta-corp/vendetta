#!/usr/bin/env python3
"""Parse and validate the [deploy] section from Vendetta's config.toml, deriving
worktrees, paths, and app URL from the repository and config."""

import argparse
import json
import os
import subprocess
import sys
import tomllib
from pathlib import Path

VALID_ROLES = {"local", "ssh", "agent"}


def default_config_path() -> Path:
    xdg = os.environ.get("XDG_CONFIG_HOME")
    base = Path(xdg) if xdg else Path.home() / ".config"
    return base / "vendetta" / "config.toml"


def default_state_dir() -> Path:
    xdg = os.environ.get("XDG_STATE_HOME")
    base = Path(xdg) if xdg else Path.home() / ".local" / "state"
    return base / "vendetta" / "deploy"


def expand(val: str) -> str:
    return os.path.expanduser(os.path.expandvars(val))


def derive_repo() -> str:
    """The main checkout of the repository holding this script, also when it runs from one of
    its worktrees (or a copy of scripts/deploy, which names it in VENDETTA_DEPLOY_REPO)."""
    if os.environ.get("VENDETTA_DEPLOY_REPO"):
        return os.environ["VENDETTA_DEPLOY_REPO"]
    res = subprocess.run(
        ["git", "-C", str(Path(__file__).resolve().parent), "rev-parse",
         "--path-format=absolute", "--git-common-dir"],
        capture_output=True,
        text=True,
    )
    if res.returncode != 0:
        return ""
    common = Path(res.stdout.strip())
    return str(common.parent if common.name == ".git" else common)


def derive_worktree(repo: str, name: str) -> str:
    base = os.environ.get("VENDETTA_WORKTREES")
    if base:
        return str(Path(expand(base)) / name)
    r = Path(repo)
    return str(r.parent / f"{r.name}-wt" / name)


def wait_setting(deploy: dict, key: str, default: int) -> int:
    value = deploy.get(key, default)
    if type(value) is not int or value < 0:
        raise SystemExit(f"[deploy] {key} must be a whole number, 0 or more; got {value!r}")
    return value


def _merge_tables(base: dict, over: dict) -> dict:
    out = dict(base)
    for key, value in over.items():
        if isinstance(out.get(key), dict) and isinstance(value, dict):
            out[key] = _merge_tables(out[key], value)
        else:
            out[key] = value
    return out


def load_layered_toml(config_path: Path) -> dict:
    with config_path.open("rb") as f:
        own = tomllib.load(f)
    if "coordinator" not in own:
        return own
    shared_path = config_path.with_name("shared.toml")
    if not shared_path.is_file():
        return own
    try:
        with shared_path.open("rb") as f:
            shared = tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError) as error:
        print(
            f"Warning: ignoring unreadable {shared_path}: {error}",
            file=sys.stderr,
        )
        return own
    return _merge_tables(shared, own)


def load_deploy_config(config_path: Path) -> dict:
    if not config_path.is_file():
        raise SystemExit(f"deploy config not found: {config_path}")
    raw = load_layered_toml(config_path)
    deploy = raw.get("deploy")
    if not isinstance(deploy, dict):
        raise SystemExit(f"missing [deploy] table in {config_path}")

    repo = expand(deploy["repo"]) if "repo" in deploy else derive_repo()
    if not repo:
        raise SystemExit("cannot derive [deploy] repo; set repo in config.toml")
    worktree = expand(deploy["worktree"]) if "worktree" in deploy else derive_worktree(repo, "deploy")
    bin_dir = expand("~/.local/bin")
    state_dir = str(default_state_dir())

    cfg = {
        "repo": repo,
        "worktree": worktree,
        "bin_dir": bin_dir,
        "state_dir": state_dir,
        "commit_file": f"{bin_dir}/.vendetta-commit",
        "worker_unit": "vendetta-notify.service",
        "remote_branch": "refs/heads/main",
        "slice": "vendetta_tests.slice",
        # Cargo jobs for every build in a round: half the cores unless [deploy] build_jobs says.
        "load_jobs": int(deploy.get("build_jobs", max(2, (os.cpu_count() or 4) // 2))),
        # The switch waits this long for no active request, then `busy_wait_secs` more for at
        # most `busy_max_active` of them.
        "quiet_wait_secs": wait_setting(deploy, "quiet_wait_secs", 300),
        "busy_max_active": wait_setting(deploy, "busy_max_active", 4),
        "busy_wait_secs": wait_setting(deploy, "busy_wait_secs", 1800),
        "hosts": {},
        "probes": deploy.get("probes", {}),
        "people": deploy.get("people", {}),
        "testflight": deploy.get("testflight", {}),
    }

    hosts = deploy.get("hosts", {})
    if not isinstance(hosts, dict) or not hosts:
        raise SystemExit("[deploy.hosts] must define at least one host")

    for name, host in hosts.items():
        if not isinstance(host, dict):
            raise SystemExit(f"[deploy.hosts.{name}] must be a table")
        role = host.get("role")
        if role not in VALID_ROLES:
            raise SystemExit(
                f"[deploy.hosts.{name}] invalid role {role!r}; expected one of {sorted(VALID_ROLES)}"
            )
        if role == "ssh" and not host.get("ssh"):
            raise SystemExit(f"[deploy.hosts.{name}] role='ssh' requires 'ssh'")
        if role == "agent" and (not host.get("place") or not host.get("worker_id")):
            raise SystemExit(
                f"[deploy.hosts.{name}] role='agent' requires 'place' and 'worker_id'"
            )
        cfg["hosts"][name] = host

    return cfg


def main() -> int:
    parser = argparse.ArgumentParser(description="Read and validate [deploy] config")
    parser.add_argument("--config", type=Path, default=None, help="Path to config.toml")
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("dump-json", help="Validate and print resolved config as JSON")
    sub.add_parser("check", help="Validate config and exit 0")
    sub.add_parser("repo", help="Print the repository these scripts belong to")
    args = parser.parse_args()
    if args.cmd == "repo":
        print(derive_repo())
        return 0

    path = args.config or Path(os.environ.get("VENDETTA_DEPLOY_CONFIG") or default_config_path())
    cfg = load_deploy_config(path)
    if args.cmd == "dump-json":
        print(json.dumps(cfg, indent=2, sort_keys=True))
    elif args.cmd == "check":
        print(f"deploy config ok: {len(cfg['hosts'])} host(s) in {path}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
