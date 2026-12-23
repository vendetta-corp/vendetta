# People, sharing, sandboxes, and providers: tests

How to run `people.md`'s area checks where `tests/map.toml` doesn't say. The integration tests run nightly, not in the gate; run one by hand when you change it.

- Sandbox checks (`sandbox_logic`, `sandbox_omp`, `sandbox_codex_agy`, `tmux_sandboxes`, `secrets_sandboxes`, `remote_services`) run on the fake provisioner unless `--runtime` names Docker or Podman. The fake needs bwrap.
- People's image, limits, and isolation need `python3 tests/sandboxes.py --runtime podman --people`.
- The link's host side runs in seconds: `cargo nextest run -p vendetta-people link::scripted`.
