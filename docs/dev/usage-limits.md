# Usage limits

An agent whose turn ended on its provider's usage limit: `State::Limited` and `limit_resets_ms`, from each harness (the Claude helper's `src/bridge/limit.rs`, Codex's `src/status.rs`, omp's `usageLimited`, Antigravity's `src/faults.rs`) to every client. Resuming: `agents::limit_resume`.

## Behavior to preserve

- Limited is no error and no turn's end: alerts say it once with the reset; idle stops and ephemeral deletion leave it; sends reach it; queued sends wait.
- It reads idle (`Usage limit reset`) once the reset has passed.
- Resuming is off unless `[harnesses] resume_after_limit`. On, the worker prompts only an agent seen limited with a known reset, a grace after it, once, and only while it still reads idle on that reset with no question: anything since is someone's, and wins.
