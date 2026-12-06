---
title: omp
summary: omp's agents: launches, live model changes, and questions
category: Agents
platforms: linux, macos
requires: omp
docs: start/install#provider-integrations
turn-on: On when installed and `omp` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-omp]` table, whatever `PATH` holds; `[plugins.harness-omp] enabled = false` turns it off
---

omp's agents: launched, resumed, and changed to another model live, their transcripts read, their questions, images, and reports answered through the extension `vendetta install omp` puts in `~/.omp/agent/extensions`.
