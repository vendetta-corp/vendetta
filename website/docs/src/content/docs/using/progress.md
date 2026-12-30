---
title: Following an agent's progress
description: See the step an agent is on from the working line, its plan, the overview, the lock screen, and its usage and context figures.
---

Where to look to see what an agent is doing without reading every line it writes, for anyone using the web client or the iPhone app. The quickest answer is the :term[working line] on the message box; the rest of this page covers the :term[plan], what the chat shows of a turn, the overview, the lock screen, and :term[usage].

::clip{slug=working-line-web}

## The working line

Whenever an agent isn't simply ready, the message box's top edge says what it is at:

| Part | Shows |
| --- | --- |
| Words | The plan's step in hand, else the tool call running now, such as `Running cargo test`; or what it waits for: your answer, your approval, its limit to reset, its team, its host to come back |
| Time | How long it has worked, or waited: `12s`, `1m`, `1h 3m` |
| Subagents | How many it runs |
| Queue | `2 queued`: how many of your messages wait |
| Background | `1 background job`: what it left running, such as a server |
| Plan | `3/7`: how many of its items are done, and any that are blocked |

Tap or click the line for the plan as a list of steps, the messages that wait, the subagents, and the [background jobs](/using/apps/#background-jobs). The device remembers whether you left it open.

## The plan

The plan is the agent's own todo list, kept live. Each item is pending, in progress, done, blocked, or abandoned.

It shows:

- in the opened working line;
- in the chat, as a checklist on the turn's progress message, headed with done of total;
- in the web client on a wide screen, in the **Plan** section beside the chat;
- on the agent's [overview card](#on-the-overview).

| Provider | Where its plan comes from |
| --- | --- |
| Claude Code | Its own todo and task tools |
| omp | Its own todo tool |
| Any agent | `vendetta agent plan set`, which an agent runs to keep a plan of its own when its provider has no todo tool |

A plan lasts while the agent's process runs that conversation. In Telegram and Discord, `/progress` in the agent's topic prints it.

## What the chat shows of a turn

Between your prompt and its :term[final reply] an agent writes :term[in-between responses]{id=in-between-response}, thinks, and calls tools. A chat's **view** decides how much of that shows: **Reply** shows your prompts, final replies, questions and approvals; **Normal** adds the agent's text and folds the work between two of its texts into one line, `Worked 9m` with how much it read, edited, ran and thought and the lines it changed; **All** opens every call. A switch at the top of the chat changes it, on a phone the menu under its title, and each browser and each phone keeps its own. Settings → **Chats** decides what Normal and All draw:

| Setting | On | Off |
| --- | --- | --- |
| **Show thinking** | The agent's reasoning shows dimmed, under its own label | Hidden |
| **Show tool calls** | One line per tool call, between replies | Hidden |
| **Show live diffs** | Each file an agent edits shows as a card with its path and +N −M, opening to the changed lines, with a link to the turn's full uncommitted changes | The edits show as tool lines |

All three start on. Thinking is never read aloud by [Listen](/using/voice-mode/).

## On the overview

Each card on the [overview](/using/overview/) shows a thin bar and done of total for its agent's plan, next to what the agent asks, does, or last said. Agents sort themselves into Needs you, Working, Ready, and Ended today as their state changes.

## On the lock screen

On an iPhone, a status :term[Live Activity] sits on the lock screen and in the Dynamic Island. It needs push set up on the host, which the TestFlight build can't use with a key of your own: see [The iPhone app](/running/iphone-app/#push-notifications). It shows:

- how many agents need you, with how many work beside it, or else how many work, or "Nothing running";
- the two longest waits, each with its agent, machine, wait, and question; one that waits alone has up to two answer buttons and Open, and with two you tap a row to open its chat or hold the island to answer there. Allow sits behind Face ID, and a failed answer says so on the activity;
- how much of each plan is used, a row per plan with a bar and when it resets, such as "Claude week 72% Wed 16:00". While agents wait it takes one line, if there is room.

Tap it to open the chat. Settings → Notifications → **Live Activities** turns it off on that iPhone.

An agent can show an activity of its own with `vendetta live start`: a title, a subtitle, a status badge, progress as `3/5`, a countdown or a count-up, and up to three counters. It ranks above the status activity and ends with its agent. At most four activities show at once.

## Usage and context

### One chat's figures

**Details** in the menu under a chat's title shows the agent's host, model, effort, context and plan limits at a glance. **Usage details** there, or **Usage & context** in the same menu, opens every figure, read from the agent's own records on your host:

::clip{slug=usage}

| Section | Shows |
| --- | --- |
| Model | The model, and its effort when set |
| Context | How full the context window is: tokens used of the window, and a percentage |
| This session | Input, output, and cache tokens, the number of responses, and cost when the provider records it |
| Limits | Each plan limit with its percentage used and when it resets |

It refreshes while open, and **Refresh** reads it again.

| Provider | Model, context, session | Plan limits |
| --- | --- | --- |
| Claude Code | Yes | Yes |
| Codex | Yes | Yes |
| omp | Yes | No |
| Others | No | No |

### The limits at a glance

| Where | Shows |
| --- | --- |
| Web client, foot of the rail | How much of the fullest limit is used. Click it for the rest. |
| Web client, overview strip | The Master's provider with its first two limits as meters, on a wide screen. Click it for the full figures. |
| iPhone lock screen | With one provider, its weekly and 5-hour windows; with several, each one's weekly. The bar turns amber at 80% used and red at 95%, as everywhere. |

The iPhone app's overview and the terminal overview do not show the strip.

## Look at its terminal

**View terminal** in a chat's menu shows a read-only :term[terminal snapshot]: the last 200 lines of the agent's screen as they were when you asked. **Refresh** takes a new one; it does not update by itself. It needs the agent to run in tmux or Kitty, a [terminal](/running/terminals/) Vendetta can read; an agent outside one has none.

For a terminal you can watch and type into, use the preview in [the chooser](/using/chooser/).
