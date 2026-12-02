---
title: Run several agents and answer from your phone
description: Keep agents in several projects moving from the chooser at your desk and from the app when you leave it.
---

This guide is for a day with agents in several projects at once. At the desk, the
:term[chooser] and the :term[overview] show which one needs you. Away from it, the
same questions reach your phone.

The examples follow Mara, a backend developer with agents in `atlas-api`, `atlas-web`,
`infra`, and `hub`. You need a [paired phone or browser](/start/connect/), with
**Advanced** turned on in its Settings.

::still{slug=still-overview}

## Find the agent that needs you

Press :kbd[Alt+s] in tmux, or run `vendetta tui`. Each project shows
how many of its agents are waiting, working, ready, and exited. Then:

- <kbd>!</kbd> shows only agents that need you;
- every row has a :term[jump hint]: type it and press <kbd>Enter</kbd> to go to that pane;
- <kbd>/</kbd> searches names, paths, providers, and states;
- <kbd>Tab</kbd> moves to the next project.

Press <kbd>w</kbd> for the overview. **Needs you** lists questions and approvals, the
longest waiting first. Answer a simple one on its card with its number.

## Start work in two projects

In the chooser, select `atlas-api` and press <kbd>n</kbd> to start an agent there,
then do the same in `atlas-web`. Give each its task in its pane, or with
<kbd>i</kbd> on its overview card.

From the phone, **New Agent** does the same: pick the project, write the first
message, and choose the provider, model, and effort or leave the provider's own.

## Leave the desk

Nothing needs switching on. The agents keep running in their terminals on the
host, and each is a chat in the app.

When an agent asks a question, its chat shows a card with the options, the
recommended one marked. Tap one. A question with several parts walks you through
them and ends on a review page with **Submit**.

When Claude Code asks permission for a tool call, the card shows the command or the
edit and why Claude asks. Read it, then tap **Allow once** or **Deny**. Other
providers' :term[approvals]{id=approval}, and a Claude subagent's, wait at the terminal.

The app's **Overview** shows the same four lanes as the terminal, and you can answer
on the cards there too.

## Send a follow-up

Type in the agent's chat, or hold the microphone and talk; release to send. A voice
note reaches the agent as its transcript, which needs
[transcription](/using/voice/) set up on the host.

A message to a working agent is a normal prompt. Under it, the mark says what
happened to it:

| Mark | Meaning |
| --- | --- |
| Waiting | The agent has not taken it yet; **Cancel**, when shown, takes it back |
| Read | It started a turn or joined the running one |
| Not delivered | The agent will never read it; **Resend** sends it as a new message |
| Cancelled | You took it back; it was never sent |

To hold messages until the agent's turn ends, use the :term[queue]. It keeps up to 50,
and you can reorder, edit, or remove them.

## Read what it changed

When an agent commits work on a branch and opens a :term[change] for it, the chat
links the change, and **Changes** lists them all. Open one for the diff against its base, its
commits, and what is still uncommitted.

Select a line or a range, write a note, and send your notes together. The agent gets
them numbered and answers with new commits on the same change.

For a screen recording or a render, see
[Review an agent's video](/guides/review-video/).

## Put a manager over them

To follow three agents on one release through one chat, give them a
:term[manager]. In the app, choose **Select Agents**, tick the three, and tap **New
Manager**. Write the **Request**,
such as "Finish the 2.4 release", and start it.

The three fold under the manager in the chat list. They are :term[muted] from then on:
their finished turns and questions go to the manager, and the manager tells you what
matters, with links into each agent's reply. An approval still needs you: the manager
reports it, and it shows under **Needs you** in the overview.

In the chooser, tag the agents with <kbd>t</kbd> and press <kbd>n</kbd> for the same
thing. More in [Master, managers, teams](/using/master/).

## Pick up yesterday's conversation

Ended conversations stay listed for seven days. In the chooser, they are the gray
rows in a project and in the history; <kbd>Enter</kbd> restores that exact
conversation in a new pane. In the app, open **History** and choose **Resume**, or
send a message in the ended chat.

## Let recurring work run itself

A check you run every night belongs in a :term[schedule], which records each run and
stops after a failed one. See [A nightly job with run history](/guides/nightly-job/).

## Without tmux, without the iPhone app

- **No tmux:** agents in any terminal are listed, and Claude Code, omp, and OpenCode
  take prompts and answers from the apps. Codex and Gemini CLI need tmux or
  Kitty for remote prompts, and so do agents Vendetta starts for you. See
  [Without a terminal](/using/chooser/#without-a-terminal).
- **No iPhone:** the web client does the same in any phone's browser. Pair it as a
  browser.
- **Only SSH:** below 100 columns the chooser switches to a compact layout that works
  from a phone's terminal, down to 20×6.
