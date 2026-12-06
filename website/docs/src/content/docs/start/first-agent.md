---
title: Your first agent
description: Start an agent from the chooser, watch its state change, and answer its question without hunting for its pane.
---

This tutorial starts one agent, shows you what Vendetta knows about it, and answers
what it asks. It takes one terminal with tmux and one :term[provider] that is installed
and logged in. The examples use Claude Code.

You need Vendetta [installed](/start/install/) first.

::clip{slug=chooser-jump}

::::path
### Start the worker

The :term[worker] is the background process the chooser, the apps, and every plugin
talk to.

```sh
vendetta notify start
vendetta notify status
```

A second `start` does no harm. To have it start at login, see
[Run at login](/running/run-at-login/).

### Bind the keys

Vendetta binds no tmux key until you name it. Add the two this tutorial uses:

```toml title="~/.config/vendetta/config.toml"
[plugins.terminal-tmux.keys]
chooser = "alt+s"
overview = "alt+w"
```

The worker binds them in your tmux server within a moment; `tmux.conf` needs nothing.

### Open the chooser

Start tmux in a project folder and press :kbd[Alt+s]:

```sh
cd ~/projects/atlas-api
tmux new -s atlas-api
```

The :term[chooser] opens as a popup. Your projects are on the left, with the one you
came from selected. `vendetta tui` opens the same screen in any terminal.

### Start an agent

Press <kbd>n</kbd>. The form is filled in with your provider, this project, and its
folder; change the model or effort if you like. Press <kbd>Enter</kbd> to review, and
at **Launch this agent?** press <kbd>Enter</kbd> again.

The agent starts in the project's :term[Agents tab], a tmux window Vendetta keeps for
the agents it starts, and the chooser selects it. Its row shows a pause icon (`○`):
ready for its first prompt.

:::note
An agent you start yourself, by running `claude` in any terminal, is listed the same
way. If its state shows as unknown (`◇`), the provider was running before you
installed Vendetta: restart it.
:::

### Give it something to ask about

Press <kbd>Enter</kbd> on the agent to go to its pane, and type a prompt that makes
it stop for you:

```text
Before you write anything, ask me whether the notes file should be Markdown or plain text.
```

Now leave it. Switch to another tmux window, or stay and watch.

### See its state

Press :kbd[Alt+s] from anywhere in tmux. The agent's row and its project's counts
follow what it is doing:

| Icon | Meaning |
| --- | --- |
| `▶` | Working |
| `?` | Waiting for you: a question, or its next prompt |
| `!` | Asking permission for a tool call |
| `○` | Ready |
| `◇` | Found, but its state is unknown |
| `×` | Exited, ready to restore |

With a Nerd Font installed these show as icons. The preview on the right mirrors the
agent's terminal live. <kbd>q</kbd> closes the chooser.

### Answer it

Press :kbd[Alt+w] for the :term[overview]. Agents sit in four lanes: Needs you,
Working, Ready, and Ended today. Yours is in **Needs you**, with its question and the
options on its card.

::still{slug=screen-terminal}

Press the option's number, <kbd>1</kbd> or <kbd>2</kbd>. The answer goes to that exact
agent, and its card moves to **Working**.

An agent you start this way asks before it runs a command. That request is an
:term[approval], and you answer it on the same card: <kbd>1</kbd> approves and
<kbd>2</kbd> denies. A Claude Code approval also shows in the iPhone and web apps, with
**Allow once** and **Deny**.

A question with several parts opens in the agent's pane instead; <kbd>Enter</kbd> on
the card takes you there.

### Send it a message

On the agent's card in the overview, press <kbd>i</kbd>, type a follow-up, and send
it. A message reaches a working agent as a normal prompt; it never interrupts the
turn.

### Stop it and bring it back

In the chooser, select the agent, press <kbd>S</kbd>, and confirm **Stop this agent?**. Its conversation
stays in the history as an exited row. Select that row and press <kbd>Enter</kbd>:
the same conversation comes back in a new pane.
::::

Next: [Connect your phone or browser](/start/connect/), to answer the same card away
from the terminal.
