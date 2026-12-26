# Instances: several workers in one process

A test may run a host and its sandbox's worker, or a coordinator and its workers, in one nextest process. Each is a `vendetta_instance::Instance`; a thread working for one has entered it.

## Rules

- Per-worker state (registries, caches, served sockets, started-once flags) is `instance_local! { static NAME: T = INIT; }`. Process facts (boot ID, constant tables) stay `static`.
- Threads a worker starts use `vendetta_instance::spawn`, `Builder`, or `scoped`. A `std::thread` belongs to no instance, and reading an instance local there panics once any instance exists.
- Environment reads use `vendetta_instance::var`/`var_os`; child processes use `vendetta_instance::command`.
- Heavy work (image builds and pulls, git maintenance and merge checks, model probes) runs through `vendetta_instance::own_unit`, a transient scope in `vendetta-jobs.slice` under systemd, so its memory and page cache are not charged to the worker's service.
- Test-only entry points (`vendetta_provision::install`, `report::serve_with`, `cli::install_as`, a coordinator's `serve::stop`) stay behind each crate's `test-hooks` feature, enabled only by the `vendetta` crate's dev-dependencies.

## Workers in a test

- `world::worker::Worker::start`, `world::coordinator::Coordinator::start`, and `world::sandbox::Host::start` run real main loops in their own instances, with their own `HOME` and XDG folders and no tmux server.
- `world::sandbox` does not model mounts other than clone and inbox, images, limits, or tmux in the image.

## Time

- A product pace or delay is `vendetta_protocol::timer(NAME, real)` (`VENDETTA_TEST_<NAME>_MS` overrides, else scaled); an unnamed pace is `scaled(real)`. A deadline (how long something may take) is `deadline(NAME, real)`: never scaled, since work under load does not speed up.
- World runs at `world::TIME_SCALE` (0.05). Configured durations (`idle_timeout`, `[teams]` windows) are never scaled: a test sets short ones.
- A test waits on what it checks (`world::wait`); it sleeps only to show nothing happens, for a span named after the timer it outlasts.
