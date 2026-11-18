# Positioning

Everything else in this plan follows from this file. Change it first.

## What Vendetta is, in one sentence

Vendetta shows every coding agent running on your computer and puts each one in a chat
on your phone, your browser, and your terminal, so you can answer, approve, and start
work from anywhere, alone or with people you add.

## The owner's line, and my recommendation

Owner's draft: "The agents remote control harness for Developers|Founders|Friends|Families
that doesn't get in the way".

Keep from it: **remote control**, the **four audiences**, and **doesn't get in the way**.
Change three things:

| In the draft | Problem | Do instead |
| --- | --- | --- |
| "harness" | Jargon. A founder or a family member doesn't know the word, and developers use it for the agent itself. | Drop it. "Remote control for the agents on your computer". |
| Rotating audience word | A typewriter headline that swaps one word is one of the most copied landing page patterns. It also hides three of four audiences at any moment. | A static headline. The four audiences are four tabs under the hero, and each swaps the hero film and one line of copy. The switch does a job. |
| "that doesn't get in the way" | An unprovable claim in the headline. | Make it a section with the facts that prove it: agents keep their own terminals, logins, and settings; quit Vendetta and they keep running. |

## Headline

Decided 2026-11-17: A.

| | Headline | For | Against |
| --- | --- | --- | --- |
| A (recommended) | Remote control for the agents on your computer | Names the category in six words. True for all four audiences. | One provider ships a feature with a similar name; the subhead must say "every agent, any provider" at once. |
| B | See every agent you run. Answer the one that needs you. | The current README line, proven, concrete. | Speaks to developers only. |
| C | Your agents keep working. You don't have to sit there. | Names the feeling. | Says nothing about what the product is. |

Subhead for A: "Vendetta finds every Claude Code, Codex, and OpenCode session on your
machine and gives each one a chat on your phone. Answer its question, approve a command,
or start new work from wherever you are."

## Audiences

One product, four entry points. Each has a page, a film, a guide, and a demo world
([use-cases.md](use-cases.md)).

| Audience | Who | The moment they recognise | What they do first |
| --- | --- | --- | --- |
| Developers (primary) | Runs several coding agents at once, lives in a terminal | An agent sat on a question for an hour in a pane they weren't looking at | Install, open the chooser, pair a phone |
| Founders | Technical founder or solo operator who wants agents doing the company's recurring work | They are the bottleneck that every agent waits on | Write a `vendetta.toml` with leads and teams, add a Monday schedule |
| Friends | Two or three people building something together, one of them hosts | Passing prompts and screenshots through a group chat | Host adds each friend as a person and shares the project |
| Families | A technical person and the people they live with | "Can you ask your AI to…" | Host adds a family member, who only ever sees the app in Simple mode |

Launch order: developers first. They install, they star, they file issues. The other
three pages ship at launch but the launch posts lead with the developer story.

The buyer of every use case is the same person: a technical person who builds Vendetta
from source on a Linux or Mac computer that stays on, and administers it. Friends and family are people that person invites.
The copy must never suggest a family member installs anything.

## The four selling points (owner, 2026-11-18)

The landing page and the films lead with these, in this order:

- **Your agents are where you left them.** They keep running on your computer, in the
  terminal you started them in.
- **It doesn't change your workflow, it adds to it.** Nothing is wrapped or replaced; the
  same keys, panes, and logins.
- **It doesn't depend on one harness.** Claude Code, Codex, omp, OpenCode, Gemini CLI,
  and Aider, side by side.
- **The apps go far beyond chatting and approving.** Voice notes, Listen, marks on a
  video frame, diffs, pages, schedules, timers, the share sheet: work you can do on the go.

## Sharing is plugins too (owner, 2026-11-18)

When you share a project with someone, what goes with it is yours to choose, per person,
and each piece is a plugin:

- **Claude:** they use your Claude login through the proxy, or sign in with their own.
- **MCP servers and skills:** shared one by one. A shared server runs on your side, as you.
- **Git:** your login for a host, or their own GitHub.
- **Passwords and secrets:** in design (branches `secrets-*`). Not on the site until it ships.

The owner now wants the shared Claude login in public copy. Say "your Claude login or
their own", and keep the sentence the docs already have: a consumer subscription is for
one person, so check your plan before serving someone else from it.

## What sets it apart

Use these, in this order. Each is checkable in the repo.

1. **Any provider, one place.** Claude Code, Codex, omp, OpenCode, Gemini CLI, Aider.
2. **It doesn't replace anything.** Agents run in their own terminals with their own
   logins. Vendetta finds them from the process list.
3. **One conversation on every screen.** The agent keeps running on the computer, so
   the terminal, the browser, and the phone show the same conversation. A prompt typed
   in one appears in the others, and you pick up on whichever is nearest. Never written
   as "seamless": the copy shows the same turn on three screens instead.
4. **Every screen you own.** Terminal chooser, web, iPhone, Telegram, Discord, a desktop
   HUD, the lock screen.
5. **Agents that lead agents.** A Master, managers with teams, declared in a file.
6. **Plugins.** Most of Vendetta is plugins: messaging, the HUD, dictation, tmux and
   Kitty, webhooks, the overview board. Each is a separate program on the worker's
   socket, and yours can be written in any language, add pages and buttons to the apps,
   and serve commands agents call.
7. **Sharing.** Share a whole project with someone and you both prompt, answer, and
   start agents in it, each from your own phone, with every message signed. Stopping
   and deleting stay with the sharer, who can end the share at any time. This is what
   the friends and family use cases stand on, so it leads the People section.
8. **People.** A second person gets their own Vendetta on your computer, in containers,
   with their own chats and Master. Neither sees the other's chats unless a project is
   shared.
9. **Yours.** Self-hosted, AGPL, nothing on the network until you publish it.

## Alternatives a visitor compares with

Describe these in copy by what they are, never by name.

| Alternative | Honest comparison |
| --- | --- |
| The provider's own phone or web access | Works for that one provider. Vendetta lists all of them together, adds teams, schedules, people, and the terminal chooser. |
| SSH and tmux from a phone | Free and already there. You still hunt for the pane, and a question is a terminal dialog on a 6-inch screen. Vendetta's compact chooser works over the same SSH. |
| Hosted agent platforms | No machine to keep on. Your code and logins live on their servers and you use their agent. Vendetta runs the agents you already use, on your disk. |
| A chat bot wired to one agent | Fine for one agent. No state, no approvals, no history, no restore. |

## Voice

- Written by the person who built it for their own desk. First person plural is avoided;
  the product is the subject ("Vendetta finds…") or the reader is ("You answer…").
- Short declarative sentences with a fact in each. A scene beats an adjective: "an agent
  asks whether to drop a table and waits" beats "never miss a blocker".
- Product words stay fixed: agent, chat, question, approval, project, Master, manager,
  team, schedule, page, person, machine (container), chooser, overview. One meaning each.
  A glossary page defines them ([docs.md](docs.md)).
- Honest limits are part of the voice. The README's "It isn't" list stays.

### Banned

- Contrast reveals ("it's not X, it's Y"), negation lists ("no X, no Y, no Z"), groups of
  three used for rhythm, self-answered questions, colon reveals.
- Em dashes in headlines, subheads, buttons, captions.
- supercharge, seamless, unlock, powerful, robust, effortless, magic, reimagined,
  next-level, game-changing, AI-powered, "10x", "in today's…", "whether you're…".
- Exclamation marks. Emoji. Greeting headlines.
- Numbered steps on any page ("01 / 02 / 03", "Step 1"). Sequences are shown as a path
  with a line and dots, as before → after, or as the film itself.
- Claims without a source: user counts, "loved by", speed multiples, time-to-install
  figures nobody measured.

Every line passes three checks before it ships: can the reader picture it, can it be
shown true or false, and would it be wrong on another product's site.

## Claims that need a decision or proof before they appear

| Claim | Status |
| --- | --- |
| "Install in N minutes" | Not measured. Don't say it. |
| People use the host's Claude login through the proxy | Works. Public copy says "your Claude login or their own" (owner, 2026-11-18), with the docs' note that a consumer subscription is for one person. |
| "Your agents keep running if Vendetta stops" | True by design (agents are separate processes). Verify once on a clean install for managed agents and container projects before it goes in a headline. |
| iPhone app | Launches on a public TestFlight link. Copy says "iPhone app on TestFlight" and links it; the web client covers every other phone. |
| "Hosted version later" | Owner's stated intent. Copy promises one email when it opens and nothing else. |
