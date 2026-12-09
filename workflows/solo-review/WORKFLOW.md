---
title: Solo with review
docs: using/workflows
---
For an agent working on its own. Before it reports a change done, it starts a reviewer that has none of its context, only the branch and your request. It fixes what the reviewer finds or says why a point stands, for up to three rounds, then reports with what it left open.

## Use it

Ask any agent for a change as you would. Set your checks so both run them:

```sh
vendetta workflow param solo-review checks "make test"
vendetta workflow param solo-review review_rounds 2
```
