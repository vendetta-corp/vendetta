---
title: Reviewed pull requests
docs: using/review-workflow
install: --project PROJECT
---
How Vendetta itself is built. A general manager starts a manager for each GitHub issue you hand it. That manager runs the work with its own team and opens a pull request. A fresh reviewer, posting as your GitHub App's bot, reviews every new head with inline comments until it approves or the round limit passes. The general manager merges, deploys, and cleans up.

## Use it

It needs a reviewer GitHub App, a webhook, and a few params; the guide walks through each. The project needs a trusted `vendetta.toml`; its general manager starts as `vendetta.general`. Hand it an issue:

```text
Work on #42.
```
