---
title: Following an agent's progress
description: See the step an agent is on from the working line, its plan, the overview, the lock screen, and its usage and context figures.
---

Where to look to see what an agent is doing without reading every line it writes, for anyone using the web client or the iPhone app. The quickest answer is the :term[working line] above the message box; the rest of this page covers the :term[plan], what the chat shows of a turn, the overview, the lock screen, and :term[usage].

Most of this is in Advanced. [Simple](/using/simple-advanced/) folds in-between responses and hides thinking, tool calls, usage, and the terminal view.

::clip{slug=working-line-web}

## The working line

While an agent works, a line sits above the message box:

| Part | Shows |
| --- | --- |
| Label | **Working** |
| Elapsed time | How long this turn has run: `12s`, `1m 20s`, `1h 3m` |
| Tool call | The call running now, when **Show live tool** is on |
| `todo 3/7` | How many of the plan's items are done, when the agent has a plan |
| Current step | The item in progress, else the next pending one |
| Queue | How many of your messages wait for the turn to end |

On a narrow iPhone line the parts shorten to fit, and the step shows only while no tool call is in flight.

Tap or click the line to open it in place: the whole tool call and the plan as a list of steps. The device remembers whether you left it open.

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

A plan lasts while the agent's process runs that conversation. In Telegram and Discord, `/todo` in the agent's topic prints it.

## What the chat shows of a turn

Between your prompt and its :term[final reply] an agent writes :term[in-between responses]{id=in-between-response}, thinks, and calls tools. Settings → **Chats** decides how much of that the chat shows:

| Setting | On | Off |
| --- | --- | --- |
| **Show in-between responses** | Every response shows as its own message | They fold into one row that still shows the newest line while the agent works |
| **Show thinking** | The agent's reasoning shows dimmed, under its own label | Hidden |
| **Show tool calls** | One line per tool call, between replies | Hidden |
| **Show live tool** | The working line names the call in flight | The working line leaves it out |

All four start on. They belong to the device: each browser and each phone keeps its own. **Show in-between responses** is also in a chat's menu, where it flips the same setting.

The final reply of a turn is always outlined, so it stands out from what led to it. Thinking is never read aloud by [Listen](/using/voice-mode/).

## On the overview

Each card on the [overview](/using/overview/) shows a thin bar and done of total for its agent's plan, next to what the agent asks, does, or last said. Agents sort themselves into Needs you, Working, Ready, and Ended today as their state changes.

## On the lock screen

On an iPhone, a status :term[Live Activity] sits on the lock screen and in the Dynamic Island. It needs push set up on the computer, which the TestFlight build can't use with a key of your own: see [The iPhone app](/running/iphone-app/#push-notifications). It shows:

- how many agents need you, or else how many work;
- a row per busy project in its colour, those needing you first, up to three and "+N more";
- with room left, the question or approval waiting longest;
- how much usage is left, a row per window, such as "62% left · 5h resets 14:20";
- "All quiet" when nothing is going on.

Tap it to open the chat. Settings → Notifications → **Live Activities** turns it off on that iPhone.

An agent can show an activity of its own with `vendetta live start`: a title, a subtitle, a status badge, progress as `3/5`, a countdown or a count-up, and up to three counters. It ranks above the status activity and ends with its agent. At most four activities show at once.

## Usage and context

### One chat's figures

**Usage & Context** in a chat's menu opens that agent's figures, read from the agent's own records on your computer:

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
| Web client, overview strip | The Master's provider with its first two limits as meters, on a wide screen. Click it for the full figures. |
| iPhone lock screen | With one provider, its weekly and 5-hour windows; with Claude and Codex both, each one's weekly. Under 20% left it takes the attention colour. |

The iPhone app's overview and the terminal overview do not show the strip.

## Look at its terminal

**View terminal** in a chat's menu shows a read-only :term[terminal snapshot]: the last 200 lines of the agent's screen as they were when you asked. **Refresh** takes a new one; it does not update by itself. It needs the agent to run in a [terminal host](/running/terminals/); an agent outside one has no terminal Vendetta can read.

For a terminal you can watch and type into, use the preview in [the chooser](/using/chooser/).
