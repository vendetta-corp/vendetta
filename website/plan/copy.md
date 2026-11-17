# Copy

First drafts of every page's words, written to the rules in
[positioning.md](positioning.md). Lines marked `[VERIFY]` state something that must be
checked on a clean install before it ships. Lines marked `[NEED]` are missing a fact.

Scenes with numbers ("five agents", "forty minutes") are illustrations, not claims.

## How the copy gets finished

- A draft is written per page from the played use case, in the words that were typed and
  seen during the run.
- Each page then gets two passes by a fresh reviewer who hasn't seen the brief: the
  humanizer skill's list, then the copy-editing skill's AI-tell search. The reviewer
  returns line numbers, not rewrites.
- Read aloud once. Any sentence over 20 words is cut or split.
- The owner reads the landing page and the four use case pages before anything else is
  written in that voice.

## Landing page

**Title tag:** Vendetta: remote control for the agents on your computer
**Meta description:** See every Claude Code, Codex, and OpenCode session running on your
machine, and answer the one that needs you from your phone. Free, open source,
self-hosted.

### Hero

> # Remote control for the agents on your computer
>
> Vendetta finds every Claude Code, Codex, and OpenCode session on your machine and
> gives each one a chat on your phone. Answer its question, approve a command, or start
> new work from wherever you are.
>
> **[Install Vendetta]**  [Watch the tour, 90 seconds]
>
> Free and open source. Linux and macOS. iPhone app on TestFlight.

### Audience switch

Label: "Who's it for"

| Tab | Line |
| --- | --- |
| Developers | Eight agents across four projects. See which one is waiting and answer it from the train. |
| Founders | Give each part of the company a lead agent with a team under it, and get one report on Monday. |
| Friends | Share a project with two friends. Each of you prompts the same agents from your own phone. |
| Families | A grocery list that an agent keeps, on both your phones. |

Link under each: "See how it goes".

### The waiting agent

> ## The agent that needs you is in a pane you aren't looking at
>
> You start five agents and go make coffee. One finishes. One asks whether it may drop
> a table, and waits. Forty minutes later you find it.
>
> Vendetta sorts every agent by what it needs from you. The one that is waiting is the
> first thing you see, on whichever screen is in front of you.

### Questions as buttons

> ## Its question arrives as buttons
>
> When Claude Code, omp, or OpenCode asks you something, the question shows on your
> phone as a card with its options. Tap one or type your own answer. It goes to that
> exact process and nowhere else.
>
> Claude Code's permission prompts arrive the same way. You see the command and why
> Claude wants to run it, then choose Allow once or Deny.

### One conversation

> ## Start at your desk and carry on from your phone
>
> The agent runs on your computer the whole time, and the terminal, the browser, and
> the phone all show that one conversation. A prompt you type in the terminal appears
> in the chat. An answer you tap on the train is in the terminal when you sit back
> down.
>
> Open whichever screen is nearest and keep going.

### Talk and listen

> ## Talk to it, and have it read the answer back
>
> Hold the mic and say what you want. The agent gets your words as a prompt, and the
> transcript sits under your voice note. Tap Listen on any reply to hear it read aloud,
> with code and tables skipped.
>
> Voice mode makes it a conversation: it sends when you pause, reads the reply, and
> listens again. Start it with the Master and ask what's blocked while you drive.

### Point at the frame

> ## Mark the frame that's wrong
>
> When an agent sends a video, scrub to the frame, draw a box on it, and say what's
> off. Mark an In and an Out to name a stretch. Open the narration and change a line
> to your exact words. The agent gets every mark numbered, fixes them, and sends the
> next cut.
>
> Photos, audio files, and diffs take marks the same way.

### See what it's doing

> ## See the step it's on
>
> Above the message box, a line shows how long the agent has been working, the command
> it is running, and where it is in its own list: "3 of 7, writing the migration".
> Open it for the whole plan.
>
> Your lock screen keeps count of the agents that need you and shows the question that
> has waited longest.

### Your agents stay where they are

> ## Your agents stay where they are
>
> Vendetta doesn't wrap your agents or stand in for their interface. They run in your
> terminal, in tmux or outside it, with their own logins and their own settings.
> Vendetta finds them in the process list and reads what they report.
>
> Stop Vendetta and they keep running. `[VERIFY]`

### Every screen

> ## On every screen you own
>
> | | |
> | --- | --- |
> | Terminal | One key opens the chooser. One more jumps to the agent. |
> | Browser | Every agent is a chat, with the overview board beside it. |
> | iPhone | The same chats, with voice notes and the share sheet. |
> | Lock screen | How many agents need you, and the question that has waited longest. |
> | Telegram and Discord | A topic or channel per conversation, with questions as buttons. |
> | Desktop | Cards over your windows that never take the keyboard. |

### What else it does

Heading: "What else it does". Eight cards, each a clip, a title, and one sentence. Voice
and marks have their own sections above. The full list is in [features.md](features.md).

| Title | Sentence |
| --- | --- |
| Pages in the chat | An agent can answer with a checklist, a comparison, or a form that opens in the chat and sends your choices back. |
| Read the diff | Committed work shows as a change. Mark a line and the agent gets your comment. |
| Prompts on a schedule | Every night, once on Friday, or when a webhook calls. Each run is recorded, and a failed one stops until you look. |
| Pick up where it ended | Ended conversations stay listed. Enter, or a message in the chat, restores the exact one. |
| Alerts and timers | An agent can ring your phone in 20 minutes or count down a break, heard even with notifications muted. |
| Share from any app | Send a photo, a file, or a link from the iPhone share sheet into a chat. |
| Dictate at your desk | Press a shortcut and talk. The words go to the agent in the window you're in. |
| Agents in containers | Run a project's agents in a container on a private clone of the repository. |

Link: "All features".

### Agents that lead agents

> ## One agent to run the others
>
> The Master is an agent you trust to list the others, read their replies, give them
> work, and answer their questions. Ask it what is blocked while you walk the dog.
>
> A manager does the same for one project. Its team sits under it, and it tells you
> what you need to know. Approvals never go to either. Those stay with you.

### Plugins

> ## Most of Vendetta is plugins, and you can write your own
>
> Telegram and Discord, the desktop HUD, dictation, tmux and Kitty, webhooks, and the
> overview board are each a separate program that Vendetta starts and keeps running.
> A plugin of yours uses the same socket they do, in any language.
>
> It can add a page or a button to the apps, serve a command your agents call, and
> react when an agent asks, finishes, or fails. The example in the docs is one short
> Python file.
>
> [Write a plugin]

### Sharing and people

> ## Share a project and work in it together
>
> Share a project with someone and you both prompt its agents, answer their questions,
> and start new ones, each from your own phone. Every message says who sent it, and
> the agent answers that person. Stopping and deleting stay with you, and you can end
> the share whenever you like.
>
> The people you add get a Vendetta of their own on your computer, with their own
> chats and their own Master. You don't see their chats and they don't see yours,
> apart from what you share.
>
> Their app starts in Simple mode: their chats, by project, and nothing about models
> or providers. One switch in Settings shows everything.

### Yours

> ## It runs on your computer
>
> Nothing listens on the network until you publish it, and then only paired devices
> connect. The history Vendetta keeps holds states and times. It never stores your
> prompts, the agents' messages, or tool arguments.
>
> What leaves your machine is what you turn on: a Telegram bot, a transcription
> provider, push notifications. [What goes where]

### Works with

Heading: "Works with the agents you already run". The README's provider table, as is.

### Hosted later

> ## Free now. A hosted version later.
>
> Vendetta is open source under AGPL-3.0, and you run it yourself. A hosted version is
> planned for people who would rather not keep a computer on.
>
> [your@email] **[Tell me when it opens]**
>
> One email, when it opens.

### Install

> ## Install
>
> ```sh
> git clone https://github.com/[NEED: org]/vendetta.git
> cd vendetta && bash install.sh
> vendetta notify start
> vendetta tui
> ```
>
> You need Linux or macOS and a Rust toolchain. Then pair your phone:
> `vendetta messaging app pair`. [The full guide]

### FAQ

Reuse the README's six, in this order, plus two:

- Do I need tmux?
- What leaves my machine?
- Can I approve a tool call from my phone?
- Is there an iPhone app? *(new: "Yes, on TestFlight" with the link; the web client
  works on any phone)*
- Do the people I add need their own Claude or Codex account? *(new: answer after the
  terms check)*
- What happens if I message an agent while it's working?
- Does a Master have to run?
- An agent shows as unknown. Why?

### Footer line

"Vendetta is built by [NEED: name or handle] and runs the agents that build it."
`[VERIFY: owner is happy to say this]`

## Use case pages

### /developers

**H1:** Run eight agents and answer them from the train
**Sub:** Vendetta lists every agent across your projects by what it needs. The ones that
wait for you reach your phone.
**Path beats** (verb-led labels, one sentence each): Open the chooser · See who's
waiting · Answer on your phone · Approve the command · Read the diff · Restore
yesterday's conversation · Schedule the nightly check.
**Close:** "Install it and open the chooser" + commands.

### /founders

**H1:** Give the company's recurring work to a team of agents
**Sub:** Declare a lead for each part of the business in one file. Each lead runs its
own agents and reports up. You read one message on Monday and answer what only you can.
**Path beats:** Write the file · Trust it · Watch the team start · Get Monday's report ·
Choose on a page · Ask the Master by voice · Approve what's yours to approve.
**Honest note on the page:** "These are the coding agents you already know, given
briefs. They are good at work that lives in files and repositories: code, docs, site
copy, reports, support drafts."
**Close:** the `vendetta.toml` from [use-cases.md](use-cases.md), copyable.

### /friends

**H1:** Build something together, each from your own phone
**Sub:** One of you runs Vendetta. The others get an invite, their own chats, and the
shared project. Everyone prompts the same agents, and every message says who sent it.
**Path beats:** Add your friends · Share the project · Send them the code · Work in the
same chat · Keep stop and delete to yourself.
**What it needs:** one computer that stays on, a way for your friends to reach it
`[NEED: the exact steps, from the played run]`, a provider account for each person.

### /video (new use case page)

**H1:** Edit a video with an agent, and review every cut from your phone
**Sub:** The agent renders. You scrub, mark the frames that are wrong, and rewrite the
narration line by line. It sends the next cut.
**Path beats:** Ask for the cut · Watch it in the chat · Mark a frame · Mark a stretch ·
Change a narration line · Get the next cut.
**Proof on the page:** "The films on this site were reviewed this way."
`[VERIFY: true once the films are made]`

### /families

**H1:** A grocery list an agent keeps, on both your phones
**Sub:** Say what you've run out of. The agent keeps the list, and the checklist in the
chat ticks on both phones while one of you is at the shop. `[VERIFY: live on a second
device]`
**Path beats:** Add them in Settings · Share the list · Say what you need · Tick it at
the shop · Get asked on Friday.
**What it needs:** written to the host. "You install Vendetta. They open a link and
enter a code."

## Other pages

| Page | H1 | Sub |
| --- | --- | --- |
| /features | Everything Vendetta does | Grouped by where you are: at your desk, away from it, with other people, on a schedule, and what you can add with plugins (a table of the plugins that ship, from the docs). |
| /tour | Ninety seconds of Vendetta | The film, then every clip by capability. |
| /install | Install Vendetta | Linux or macOS, a Rust toolchain, a provider you already use, and a phone to pair. |
| /pricing | Free, and you run it | The whole product is open source under AGPL-3.0. A hosted version is planned. A commercial licence is available if AGPL doesn't suit your company. |
| /security | What runs where | Your agents run with your privileges on your machine. This page says what Vendetta can do, what it can't, and what leaves the computer. |
| /invited | You've been invited to Vendetta | Someone you know runs Vendetta and has added you. Open their link, enter the code they sent, and you're in. |
| /changelog | Changes | Dated entries, newest first. |
| /press | Press kit | Logo, screenshots, films, and a paragraph you can paste. |

### /pricing body

Three columns of unequal weight, the first widest.

| | Self-hosted | Hosted | Commercial licence |
| --- | --- | --- | --- |
| Price | Free | Not open yet | Ask |
| What | Everything. Every feature on this site. | The same Vendetta, run for you. | The same code without the AGPL's source-sharing condition. |
| Action | Install Vendetta | Tell me when it opens | Write to [NEED: address] |

Below: "You pay your providers. Vendetta brings no agent of its own and never sees
your billing."

### /security body outline

Lift the README's Safety section, then add: a table of every outbound connection and
what turns it on; that agents ask for approval unless you turn it off, and how to; how pairing and revoking work; what a person you add can and cannot reach; how to
report a vulnerability.

## Microcopy

| Place | Text |
| --- | --- |
| Primary button | Install Vendetta |
| Secondary, hero | Watch the tour, 90 seconds |
| GitHub link | Source on GitHub |
| Copy button | Copy, then "Copied" |
| Waitlist button | Tell me when it opens |
| Waitlist success | Saved. You'll get one email when the hosted version opens. |
| Waitlist error | That didn't save. Try again, or write to [NEED: address]. |
| Video, reduced motion | Play |
| 404 | This page doesn't exist. The docs and the install guide do. |
| Docs search placeholder | Search |
| Docs "edit" link | Edit this page |
| Docs feedback | Wrong or unclear? Open an issue. |

## Captions and alt text

Every film has an on-screen text track and every still has alt text that says what is
on screen, in the style the README already uses ("The overview dashboard in the web
client: agents in lanes by what they need"). Captions on films are labels, four words or
fewer, sentence case: "A question arrives", "Tap an answer", "The agent continues".

## Repository strings

| Place | Text |
| --- | --- |
| GitHub description | Remote control for the coding agents on your computer: terminal, web, iPhone, Telegram, Discord. Self-hosted. |
| Topics | claude-code, codex, opencode, coding-agents, tmux, tui, self-hosted, rust, ios, remote-control |
| Social preview | The overview board with one question card, the wordmark, the headline |
| Release title | Vendetta 1.0 `[NEED: version]` |

## Launch posts

Drafted after the films exist, from the developer story only. One long post for a
developer forum (what it is, why it was built, what it doesn't do), one short post with the hero film, one thread walking the developer
beats with a clip each. Written in the first person by the owner; the plan provides a
draft and the owner rewrites it in their own words before posting.
