# Marketplace

An app is a page an agent can pick up ready-made: a gym log, a tracker, a checklist,
with notes that tell the agent how to fill it and what to do with what you send back.
Agents look in the marketplace before writing a page of their own, so a tool that works
for you once is there the next time, for every agent. The `apps` plugin
(`[plugins.apps]`) provides it.

An app runs where [pages](apps.md) run, in the chat of the agent using it: you tick,
type, and send from it, and it keeps its state. It has no network and no storage of its
own. The page stays the same between uses; the agent writes each use into its state,
such as today's session for a gym log, so an update to the app keeps what you entered.
Agents read and write that state with `vendetta apps state PAGE` and `--set FILE`, the
same in a container project. Each side writes its own keys: an agent's write keeps the
keys the page writes, such as the gym log's `log`, as you last saved them.

## Official apps

These ship with Vendetta as the source `vendetta`.

| App | For |
| --- | --- |
| `gym-log` | A training session set by set: tick sets, edit kg and reps, rest countdown; the session goes to your trainer |
| `checklist` | Groups of items to tick, with your own added: groceries, packing, release steps |
| `decisions` | A plan's open decisions with options, pros and cons, and the agent's pick; choose them all and send |
| `review` | Pictures or text variants judged one by one: approve, reject, a note on each |
| `table` | Rows to sort, filter, and search; tick the ones you want |
| `form` | Fields to fill in, required ones marked; the draft is kept as you type |
| `tracker` | A few numbers or habits a day against targets, with a chart each: weight, sleep, steps |
| `meal-log` | The day's planned meals to tick and your own added, totals against kcal and macro targets |
| `dashboard` | Numbers with their change, small charts, and lists from your agent; ask about anything shown |
| `triage` | One item at a time: keep, drop, or later, one-handed, with undo |
| `board` | Columns of cards to move and reorder by tap or keyboard |
| `timeline` | Dated milestones with today marked; mark each done or slipped with a new date |
| `flashcards` | Flip a card, say whether you knew it; the missed ones go back to your agent |
| `sheet` | A small grid of text, numbers, and money with sums and a quantity × price column |

## The Apps screen

Apps in the menu of the web client, and a tab of the overview in `vendetta tui` (`w`, then
Tab). Turning the plugin off removes it. In the terminal, an app in use opens in your
browser by its web link, and `o` opens its agent's chat.

- **In use**: every app an agent is using, one row each: the app, the page's title, its
  agent and project, and when it was last used. Tap a row to open the page beside its
  chat (under it on a phone). Row actions: **Open chat**, **Update** when the app has a
  newer version, **Close**, which ends that use and keeps its files.
- **Marketplace**: every app you can use, searchable, with a filter by source. Each card
  shows the app itself, small, with its starting state. An app waiting for your Allow,
  from a source whose apps you review, shows its icon and "Waiting for you" until you
  open it.
- **Sources**: where apps come from, each with its app count and when it was last
  fetched, or its error. An added source's row offers **Refresh**, **Review each app** or
  **Stop reviewing**, and **Remove**.

## Give an app to an agent

Open an app from the Marketplace to see what it does, its version, source, and files,
with the app drawn beside it.

- **Send to an agent** opens a draft to an agent you pick: `Use the Vendetta app
  vendetta/gym-log ("Gym log") for this: run "vendetta apps use vendetta/gym-log" and
  follow its notes.` Add why, such as "plan my push day", and send.
- **New agent with it** starts an agent with the same draft.
- **Preview** opens the page with its starting state, sending and saving off.

Agents also find apps themselves: asked for a training log, an agent runs `vendetta
apps list` and uses the gym log instead of writing a page. Each chat gets its own copy,
under a name that stays the same across updates, so a pinned page and its link keep
working.

## Sources

A source is one public JSON file listing apps. The official one, `vendetta`, ships with
Vendetta and needs no network. Your own apps are the source `local`. To add another,
use **Add source** on the Sources tab, or:

```sh
vendetta apps source add ana https://ana.example/apps/index.json [--review]
vendetta apps source review ana on|off
vendetta apps source list
vendetta apps source remove ana
```

or in the config:

```toml
[plugins.apps]
sources = [{ name = "ana", url = "https://ana.example/apps/index.json", review = false }]
```

An app's full name is `SOURCE/ID`: `vendetta/gym-log`, `local/meal-plan`, `ana/budget`.

## What is trusted

- Agents use official apps and your own freely.
- Adding a source is trusting it: agents can use its apps, and their updates, as soon as
  it is added, and they follow those apps' notes.
- With **Review each app before agents use it** on (in Add source, or later from the
  source's row), each app waits for your **Allow** on its page, which names the source and
  the files' hashes. Until then an agent's `use` fails and the agent asks you. When the
  source changes an allowed app, **Review update** asks again; agents keep the allowed
  version until you accept. Turning review on keeps the apps in use allowed at their
  current version; turning it off lets agents use every app as listed.
- Only you add, remove, or change a source; an agent cannot.
- An app's notes reach the agent as notes from the app, not as your words.
- Every file is checked against its hash, and the page must pass the same checks as any
  page, so an app cannot load anything from the network.

## Make your own

Ask an agent to turn a page you like into an app, or start one yourself:

```sh
vendetta apps new ~/apps/meal-plan     # app.json, index.html, AGENT.md
vendetta apps check ~/apps/meal-plan   # what to fix, one a line
vendetta apps add ~/apps/meal-plan     # now local/meal-plan
```

`vendetta apps add --from-page PAGE` starts one from a page already in a chat, with its
state and notes for the agent to fill in. An app added this way, by you or an agent, is
listed under Yours for every agent of yours, with the chat that added it and when;
adding it again with a higher `version` updates it. Remove one from its page.

An app is a folder:

- `app.json`: `id` (lowercase letters, digits, and `-`), `name`, `version`, a one-line
  `summary`, `icon`, `tags`, which files are the `entry` page, the `agent` notes,
  and the starting `state`, and `page_keys`: the state's keys the page writes, which an
  agent's `vendetta apps state --set` keeps. Without it, a write replaces the whole state.
- `index.html` and any CSS, JavaScript, and images it uses by relative path. They are
  inlined into one page when an agent uses the app.
- `AGENT.md`: what the app is for, the state's shape, what the page sends, and what the
  agent does with it.
- `state.json`: the state a new copy starts with.
- `preview_state` in `app.json` (optional): a state file the app's preview shows instead,
  such as a day half logged; new copies still start from `state.json`.
- `glance` in the state (optional): a short line a Home Screen pin shows under the app's
  name, such as "Arms + Core · 9/22 sets". The page saves it (list it in `page_keys`), or
  the agent writes it. The pin's icon is the manifest's `icon`.

Your own apps live in `~/.local/share/vendetta/marketplace/local/`. The gym log in the
repository's `marketplace/gym-log/` is a complete example.

## Publish a source

Put a folder of apps on any `https` host and write its index:

```sh
vendetta apps index ~/apps
```

That writes `~/apps/index.json` with each app's files, sizes, and hashes, beside the
apps' folders (`ID/FILE`). Upload the folder and share the index's URL; whoever adds it
can use its apps at once, or review each first. Raise an app's `version` when you change it,
and run `index` again.

Limits: 32 files and 1 MiB per app once assembled, 256 apps per source, `https` only.
