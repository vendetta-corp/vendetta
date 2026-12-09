---
title: Bug triage
docs: using/workflows#agents-and-schedules
install: --project PROJECT
---
A triage agent for a GitHub repository. On each new issue it searches for duplicates, tries to reproduce a bug on the default branch, labels it, and asks the reporter for what is missing. It sweeps unlabelled issues each weekday morning, and alerts you only when it confirms a serious bug.

## Use it

Name the repository and a token that may label and comment, then send it GitHub's issue events through the [webhooks plugin](https://docs.vendetta.sh/using/webhooks/). The project needs a trusted `vendetta.toml`; its agent starts as `bug-triage.triage`.

```sh
vendetta workflow param bug-triage repo me/shop
vendetta workflow param bug-triage github_token "pass://Agents/GitHub token"
```

```toml
[plugins.webhooks.hooks.issues]
schedule = "workflow:bug-triage/issue@shop"
secret = { secret = "pass://Agents/Issues webhook secret" }
auth = "github"
body = true
events = ["issues.opened", "issues.reopened"]
```
