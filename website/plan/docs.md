# Documentation

## Where it lives

The product repo's `docs/` stays the only source. The site checks that repo out at the
released tag and renders `/docs` from it, with the site's layout and search. A docs fix
is a commit next to the code it describes, and GitHub still renders every page.

Each page gets front matter (title, one-line description, audience, order). Relative
links and images keep working on GitHub and are rewritten by the build.

## Three readers

| Reader | Knows | Wants |
| --- | --- | --- |
| Using it | The app, maybe a terminal | To do one thing: answer, schedule, share |
| Running it | Linux or macOS, a shell | To install, publish, add people, upgrade, back up, and know what is exposed |
| Building on it | Rust or any language with a socket | To write a plugin or a client, or to contribute |

A fourth, the invited person, gets one page with no terminal in it.

## Structure

Existing pages are kept and placed. **New** marks pages to write.

```
Start
  What Vendetta is                         new (from the README's top and "Is it for you")
  Install                                  install.md
  Your first agent                         new tutorial: start, see state, answer
  Connect your phone or browser            new tutorial, from the README quickstart and apps.md#connecting
  Words Vendetta uses                      new glossary

Guides (one per played use case)
  Run several agents and answer from your phone     new
  Run recurring work with leads and teams           new
  Share a project with a friend                     new
  Add a family member and share a list              new
  You've been invited                               new, for the invited person
  Review an agent's video from your phone           new
  Answer agents from Telegram or Discord            new, from messaging.md's setup
  A nightly job with run history                    new, from scheduling.md
  A checklist page you reuse                        new, from the pages skill

Using it
  In the terminal: chooser, overview        chooser.md, overview.md
  In the apps                               apps.md, split (see below)
  Telegram and Discord                      messaging.md
  HUD and tab labels                        hud.md, hud-sections.md
  Voice: notes, Listen, voice mode, dictation   voice.md + new (voice mode and the Listen player are undocumented)
  Marks on photos, video, audio             new, from apps.md and the code
  Following an agent's progress             new: working line, plan, settings, usage
  Simple and Advanced                       new (undocumented today)
  Search and keyboard                       new
  Schedules, webhooks                       scheduling.md, webhooks.md
  Tasks                                     tasks.md
  Changes                                   changes.md
  Master, managers, teams                   master.md
  Managed agents                            agents.md
  Notifications                             notifications.md

Running it
  Requirements and platforms                new, from install.md's table
  Publish the apps privately                new: tailnet, the Tailscale plugin, other reverse proxies
  The iPhone app                            TestFlight first, building it yourself second
  People                                    instances.md
  Sandboxes                                 sandboxes.md
  Project file                              project-file.md (user half)
  Configuration reference                   configuration.md + generated from config.example.toml
  Command reference                         new, generated from each command's --help
  Terminals: tmux, Kitty                    terminals.md, terminal-protocol.md
  Upgrade                                   new, from install.md#upgrading
  Back up and move                          new: what is in the state and config folders
  Run at login                              from notifications.md
  Security                                  new: the README's Safety, every outbound connection, pairing, approvals
  Troubleshooting                           new: "agent shows unknown", pairing fails, no push, worker won't start

Building on it
  Architecture                              new: worker, terminals, plugins, clients, one diagram
  Plugins that ship                         plugins.md (the first half), under Running it too
  Write a plugin                            plugins.md (the second half)
  Plugin UI                                 dev/plugin-ui*.md, as a reader's guide
  Plugin protocol                           protocol.md
  App protocol                              app-protocol.md
  Write a client                            new, short, on top of app-protocol.md
  Agent skills: what an agent can send you  new, from the three skills
  Contribute                                new: build, tests (`tests/run.py --changed`), AGENTS.md map, commit rules
  Design rules                              new: the look the apps keep, for contributors

Reference
  FAQ                                       from the README, grown from issues
  Changelog                                 new
  Licence and commercial licence
```

## Rewrites the existing pages need

- **apps.md** is one 350-line page of dense paragraphs. Split by task: chats and
  messages, media and marks, pages, alerts and Live Activities, new agents and managers,
  connecting. Keep every fact.
- **project-file.md** mixes the user's file format with internal state and wire details.
  The user half goes to "Running it", the rest to `docs/dev/`.
- **install.md** stays a source install for the person administering it. Add the
  TestFlight link and the approval default once it changes ([release.md](release.md)).
- Every page opens with one sentence on what it's for and who needs it, then the
  commonest task. Reference tables go below.
- Replace the owner's hostnames in examples with `workstation.example.ts.net`.
- `docs/dev/plans/` and `docs/superpowers/` are working notes: move out of the published
  tree or mark them unpublished.

## Rules for every page

- The product repo's writing rules hold: terse, user-facing, no history, no "supported
  workflow" commentary.
- A tutorial is something the reader does from start to finish and it works. A guide
  solves one problem. A reference lists. One page never does two.
- Every command on a page was run on a clean install on the release tag. CI runs the
  tutorial commands in a container where it can.
- Screenshots and clips come from the media pipeline ([media.md](media.md)), light and
  dark, never taken by hand.
- Words from the glossary only.
- Guides and tutorials are checked with the humanizer skill, like the site copy.
  Reference pages aren't prose and are checked for accuracy only.
- Generated pages (commands, configuration) are built from the binary and the example
  config, and CI fails when they drift.

## Acceptance

- Someone who has never seen Vendetta goes from the landing page to a paired phone
  answering a real agent using only the Start pages. Tested with one person who isn't
  the owner, on a clean machine, watched and not helped.
- The invited-person page is tested the same way with a non-technical person.
- Every feature in the README's "What you get" has a Using it page and a link from
  /features.
- No dead links; a link check runs in CI for both repos.
