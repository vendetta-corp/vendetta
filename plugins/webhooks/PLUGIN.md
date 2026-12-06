---
title: Webhooks
summary: URLs that run a schedule when a service calls them
category: Integrations
platforms: linux, macos
requires: An address the service can reach
media: webhook-run
docs: using/webhooks
turn-on: `[plugins.webhooks]` and its `hooks`
---

Gives a schedule a URL. When a service calls it, say a deploy finishing or a form being sent, Vendetta checks the request's signature and runs the schedule's prompt in an agent.
