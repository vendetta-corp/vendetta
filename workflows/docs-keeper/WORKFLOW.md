---
title: Docs keeper
docs: using/workflows#agents-and-schedules
install: --project PROJECT
---
Keeps the docs true to the code. Every agent in the project updates the pages its change makes wrong, in the same change. Each Monday a keeper agent reads what merged that week, checks the docs against it, and fixes what drifted on a branch of its own. It alerts you only when it fixed something.

## Use it

Say where the docs live. The project needs a trusted `vendetta.toml`; its agent starts as `docs-keeper.keeper`.

```sh
vendetta workflow param docs-keeper docs "README.md docs/ website/"
```
