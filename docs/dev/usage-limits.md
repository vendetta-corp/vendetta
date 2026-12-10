# Usage limits

An agent whose turn ended on its provider's usage limit: `State::Limited` and its reset time
(`limit_resets_ms`), from each harness to every client. Agents in general: [Agents](agents.md).

## Files

- Harnesses: the Claude Mod's `limitHit` (`register.js`'s StopFailure) and the helper's
  `src/bridge/limit.rs`, which reads the reset from the window Claude's words name, else their
  time in their zone, else the latest exhausted window; Codex's `src/status.rs`
  (`usage_limit_exceeded`, its exhausted window's reset); omp's `usageLimited`, with the reset its extension reads from omp's usage reports (`limitResets`).
- `agents::discovery`: `limit_shown`, the detail with the reset in the worker's time, and
  idle (`Usage limit reset`) once it has passed.
- `agents::limit_resume`: `[harnesses] resume_after_limit`, the watched thread that
  prompts an agent once its limit has reset.
- Clients: the app wire's `TopicState::Limited` and `limit_resets_ms`, the kit's
  `AgentState::Limited` and `words::limit_resets`, the chooser's `Shown::Limited`.

## Behavior to preserve

- Limited is no error and no turn's end: alerts say it once with the reset; idle stops and
  ephemeral deletion leave it; sends reach it; queued sends wait.
- Resuming is off unless `[harnesses] resume_after_limit`. On, it prompts, as the worker, only
  an agent seen limited with a known reset, a grace after it, once, and only while it still
  reads idle on that reset with no question: anything since is someone's, and wins.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

`python3 tests/limit_resume.py` (owned worker, fixture agents) for the worker's side;
`python3 tests/claude_limit.py` for the Claude Mod and helper.
