# Deploying a checkout

How the team's deploy rounds put a revision of `main` on the owner's hosts. Users install with
`install.sh` (`docs/install.md`); this is the extra a deploy needs on top.

## Web client

`install.sh` builds the web client only when its tools are present: Bun, the pinned
`wasm-bindgen` CLI, and the `wasm32-unknown-unknown` target. Without them it leaves the
installed client as it was and says so in its notes. A toolchain update that drops the wasm32
target would leave every later deploy serving an old client.

So each round runs, after `install.sh` and from the round's checkout:

```sh
tests/slot scripts/deploy-web.sh --remote HOST   # one --remote per other host that serves the apps
```

The script fails, never skips:

- It fails when a build tool is missing, or when `web/` has uncommitted changes.
- It builds `web/dist` from this revision and installs it where the app plugin serves it.
- It copies the build to each `--remote`.
- It checks that this host's app endpoint (`--url`, default `http://127.0.0.1:8743/`) and each remote's folder hold this build's `index.html`. That file names the hashed bundle, so a stale client can't pass.

A round that touched `web/` and doesn't see the bundle name change has failed.
