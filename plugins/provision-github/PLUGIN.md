---
title: GitHub Actions
summary: Agents on GitHub's runners, each gone with its work
category: People, sandboxes and hosts
platforms: linux, macos
requires: GitHub's `gh`, logged in, and a coordinator
media: pick-place-focus
docs: running/hosts#github-actions
---

Starts an agent on a GitHub Actions runner instead of your own machine: 4 cores and 16 GB, free for public repositories, or 2 cores and 8 GB for private ones. Your project keeps one workflow file, and the runner leaves when its last agent is done.
