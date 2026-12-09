# Reviewed pull requests

The `vendetta` [workflow](workflows.md) is how Vendetta itself is built, and it works for any
project on GitHub. Work arrives as issues and leaves as pull requests that an independent
reviewer has gone over:

- A **general manager** runs the project, always: it starts an **issue manager** for each
  issue you hand it.
- The issue manager runs the issue with its own team, in a worktree on a branch
  `issue-NUMBER-NAME`, and opens a pull request.
- Each pull request gets a **reviewer**: a fresh agent with none of the work's context,
  posting as a GitHub App's bot. It reviews every new head, with inline comments, until it
  approves or the round limit (10) passes.
- The issue manager fixes or answers each comment, then decides whether to merge and says
  why. The general manager merges, deploys, and cleans up the agents and worktrees.

The general manager hears of pull requests from GitHub through a [webhook](webhooks.md). Its
turns for them alert you only when something needs you: a decision, a failure, what shipped.

## Set it up

Once per project. You need the project's repository on GitHub, a Proton Pass vault agents
may use ([Secrets](secrets.md)), and the project's checkout with a
[project file](project-file.md).

### Expose the webhooks plugin

GitHub must reach the webhooks plugin. With [Tailscale Funnel](webhooks.md#reaching-it-from-outside):

```toml
[plugins.webhooks]
listen = "127.0.0.1:8787"
```

```sh
tailscale funnel --bg --https=8443 http://127.0.0.1:8787
# https://HOST.TAILNET.ts.net:8443/hooks/NAME, from anywhere; only /hooks/NAME answers
```

With a [coordinator](coordinator.md), serve the hook there instead, so it works whichever
worker runs the project ([Webhooks](webhooks.md#on-a-coordinator)); its secret then comes
from `env` or a `command`.

### Create the reviewer App

The reviewer posts as a GitHub App, so its reviews are its own and its tokens last an hour.
From a checkout of [vendetta](https://github.com/vendetta-corp/vendetta), in a terminal on the
host Vendetta runs on:

```sh
python3 workflows/vendetta/setup/reviewer-app.py --org YOUR-ORG \
  --webhook-url https://HOST.TAILNET.ts.net:8443/hooks/github-pr --vault Agents
```

It opens a page that creates the App on GitHub (allow it as an owner of the organization;
`--user` for your own account) and saves the App's private key and webhook secret in the
vault with `vendetta secret save`; you approve each save. It prints the App's ID, its bot's
login, and an install link. Install the App on the repository: it asks for pull requests
(write), contents and issues (read).

The App's name must be unique on GitHub: pass `--name "Shop reviewer"` for a second one.

### Install the workflow

```sh
vendetta workflow install vendetta-corp/vendetta/workflows/vendetta
```

Set its params for your project:

```toml
[workflows.vendetta]
source = "vendetta-corp/vendetta/workflows/vendetta"
projects = ["shop"]

[workflows.vendetta.params]
repo = "me/shop"
main_branch = "main"
checks = "make test"
github_token = "pass://Agents/GitHub token"         # yours: push, pull requests, merges
reviewer_key = "pass://Agents/Vendetta reviewer key"
reviewer_app_id = "1234567"
reviewer_login = "vendetta-reviewer[bot]"          # the bot login it printed
deploy_agent = ""                                  # an agent's title to merge and deploy, if you have one
review_rounds = 10
```

Let agents read the App's key without asking, and see the token's vault:

```toml
[secrets]
agent_vaults = ["pass://Agents"]

[[secrets.allow]]
item = "pass://Agents/Vendetta reviewer key"
projects = ["shop"]
```

### Turn on the webhook

```toml
[plugins.webhooks.hooks.github-pr]
schedule = "workflow:vendetta/pull-request@shop"
secret = { secret = "pass://Agents/Vendetta reviewer webhook secret" }
auth = "github"
body = true
per_minute = 30
events = ["pull_request.opened", "pull_request.reopened", "pull_request.ready_for_review",
          "pull_request.synchronize", "pull_request.closed"]
```

Run `vendetta secret confirm` for the references. The general manager is one of the
project's declared agents, so the project needs a [project file](project-file.md) you
trust; `project = "shop"` alone will do. Once trusted, the general manager starts as
`vendetta.general`. Hand it work by issue: "Work on #42."

## How it decides

- **Rounds**: the reviewer numbers each review, `Round N of 10.`; `review_rounds` sets the
  limit. Past it, the issue manager merges only if each open comment can wait, opening an
  issue for each.
- **Independence**: the reviewer gets the pull request alone, and talks to the issue manager
  only through review threads on GitHub.
- **Forks**: a pull request from a fork gets no reviewer; the general manager tells you.
- **Merging**: the general manager hands merges to `deploy_agent` when you name one, which
  it keeps in its team; otherwise it merges with your token. It never overrules an issue
  manager's decision not to merge: it asks you.
