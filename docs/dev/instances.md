# Instances: several workers in one process

A test runs a host and its sandbox's worker, or a coordinator and its workers, in one
nextest process. Each is a `vendetta_instance::Instance`; a thread working for one has
entered it (`instance.enter()`, `instance.run(..)`). The `vendetta-instance` crate has
no dependencies, so every crate can use it.

## Rules

- State one worker keeps (registries, caches, sockets it serves, started-once flags) is
  `vendetta_instance::instance_local! { static NAME: T = INIT; }`, used as the static
  was. State true of the process (its boot ID, a parsed constant table) stays `static`.
- Threads a worker starts use `vendetta_instance::spawn`, `Builder`, or `scoped`, so they
  work for the same instance; `std::thread`'s start one of none. Once a process made an
  instance, an instance local read on a thread of none panics, naming the local.
- The environment a worker reads is `vendetta_instance::var`/`var_os`: an instance's own
  variables over the process's. Vendetta's folders already come from
  `vendetta_protocol::dirs::var_os`, which reads them so, as `timer` reads
  `VENDETTA_TEST_*_MS`. Children it starts come from `vendetta_instance::command`,
  which gives them the instance's variables.
- A process of no instance, as every installed one, keeps one of each local: nothing
  changes outside tests.

- Heavy work the worker or a plugin starts (image builds and pulls, git maintenance and merge
  checks, a harness's model probe) runs through `vendetta_instance::own_unit`: under systemd,
  a transient scope in `vendetta-jobs.slice`, so neither its memory nor its page cache is
  charged to the worker's service; elsewhere the command as it was.

## Workers in a test

`world::worker::Worker::start(name, toml)` (in the `vendetta` crate's tests) starts a
worker's real main loop in an instance of its own, with its own `HOME` and XDG folders
and no tmux server. `call` reaches its control socket, `run(|| ..)` runs code as its
code runs, `configure` rewrites and applies its config, and dropping it stops it.
`world::coordinator::Coordinator::start(name, toml)` runs a coordinator's real `serve`
the same way, on a loopback port of its own; `Worker::join(&coordinator, name)` joins it
through an invite as `vendetta coordinator join` does and waits until it is linked. A
coordinator's `serve::stop` ends its instance's main loop; `run` alone takes signals and
exits on a panic.
`world::sandbox::Host::start(name, projects, toml)` is a worker whose `[sandboxes] runtime`
is `world`, an in-process provisioner (`vendetta_provision::install`): a container is a
`Worker` in the sandbox's environment, its home the container's folder with its volumes
moved in, and its reporter `report::serve_with` on a socket pair, served by that worker as its
reporter's. `create(name)` makes one as `vendetta sandbox create` does; `inside(name)` is its
worker. The clone and inbox are the same folders on both sides; other mounts, images, limits,
and tmux in the image are not modelled.
What only these tests call (`vendetta_provision::install`, `report::serve_with`,
`cli::install_as`, a coordinator's `serve::stop`) is behind each crate's `test-hooks` feature,
which only the `vendetta` crate's dev-dependencies enable; the worker's reporter connections
are `#[cfg(test)]`.
The worker side's statics are `instance_local!`, so a process's workers share only process
facts (boot, namespace), install-once code tables, static data, and signal handling.

## Time

- A product pace or delay is `vendetta_protocol::timer(NAME, real)`: `VENDETTA_TEST_<NAME>_MS`
  when a test sets it, else `real` times the instance's time scale. An unnamed pace (a loop's
  tick) is `vendetta_protocol::scaled(real)`. A deadline or silence, how long something may take
  before it is given up on, is `vendetta_protocol::deadline(NAME, real)`: never scaled, since
  work under load does not speed up with the clock.
- Scaled time never goes below `SCALED_FLOOR` (20 ms), so a loop never spins.
- The scale is `Instance::set_time_scale`, and `set_process_time_scale` for threads of no
  instance, behind `vendetta-instance`'s `test-hooks` feature: an installed Vendetta reads
  scale 1. World runs at `world::TIME_SCALE` (0.05): a 1 s pass takes 50 ms.
- Configured durations (`idle_timeout`, `[teams]` windows) are never scaled: a test sets
  short ones.
- A test waits on what it checks (`world::wait`); it sleeps only to show nothing happens,
  for a span named after the timer it outlasts.
