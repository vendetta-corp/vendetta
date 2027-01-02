---
title: Changelog
description: What each Vendetta release contains, newest first.
---

What each release contains. `vendetta --version` names yours; `vendetta release` packs an install as a signed release for other hosts. To upgrade, see [Upgrade](/running/upgrade/).

Vendetta makes no compatibility guarantee between releases: a release may change the config, the protocols, and the state it keeps.

## Latest changes

- Plugins that run once for all your computers, such as Telegram, webhooks or voice, are placed by rules, and another computer takes over when one goes away.
- When another computer takes over Telegram, Discord, the Telegram group or the Personal Hub, their chats and topics go on there.
- `vendetta plugin list` says which key a plugin can't read on this computer, and how to give it.
- The shared skills and MCP servers, and every other plugin but the apps' connection, run on one of your computers, no longer on the coordinator. `coordinator.toml` takes no `[plugins]` tables any more.
- The apps reach your chats through the coordinator also when no computer is linked. Its app is set in `[app]` of `coordinator.toml` (was `[plugins.app]`).
- Your Claude and git logins can be lent to all your computers by any one of them (`[plugins.shared-logins]`, `[plugins.git-proxy]`), no longer only by the coordinator's.
- `ntfy` runs on each computer and sends its own alerts, also while the coordinator is away. `webhooks` and a placement program of your own run on one of your computers.
- A worker on the coordinator's computer is now like any other: it joins with a code, runs agents unless a placement rule says otherwise, and takes its plugins from `[[shared]]` or its own config.
- A plugin of your own with `runs = "once"` can list files in `state` that go along when another computer takes it over.
- Browser notifications also show while a Vendetta tab is open in a browser that refuses push, as Brave does until its push setting is on. Settings has one Notifications switch in place of two, and says whether they also come with no tab open.
- If you had only Desktop notifications on in the web app, you now get pushes too.
- A chat you opened in the web app before it was connected, or read while offline, counts as read everywhere once it connects, and its notifications go.
- A file of a message that was cancelled, or that went to another computer with its chat, no longer stays behind when the worker stops at that moment.
- The New agent form always shows the model and effort an agent will start with, also on Auto, instead of "Chosen by Claude".
- A turn that ends because Claude's login was refused is no longer reported as finished.
- A chat deleted just as its agent was starting no longer comes back in the list.
- A sandbox that answers slowly no longer holds up messages to other chats.
- An agent's messages show at once again after its transcript folder was moved and made anew.
- A paste with a Ctrl+C in it that arrives slowly no longer answers the next question of a setup prompt.
- Vendetta uses less CPU while agents work.
- Group chats, on iPhone, web and in the terminal: put several of your agents in one chat, and people on your computer with them. An agent answers when you name it with @ or reply to it, agents can ask each other, and Stop ends the group's turns.
- A Claude Code without a terminal reads the files you attach without asking.
- An agent in a sandbox no longer loses the alert of an answer now and then.
- New agents on the coordinator's Claude login, and on a Codex with no saved model list, show the model and effort they start with by name.
- Stopping the worker or going back to an earlier version on Linux no longer closes shell panes in tmux.
- New-agent screens start on the real model and effort by name instead of "Default model" and "Default effort", and Antigravity's effort is chosen beside its model.
- A headless Claude no longer asks before removals you turned the check off for when `--disallowedTools` names other tools. Running agents take this at their next restart.
- Send now ends the running turn also when that turn had already taken an earlier message. Claude and Antigravity sessions already running take this at their next restart.
- Usage shows a Claude login's current 5-hour and weekly limits for every agent on it, headless ones too, and says how old a reading is.
- Each subscription has one card in Usage, named by its plan, with the account email of Claude and Antigravity, and the rail names the one near its limit instead of showing a bare percentage.
- The line under the message box is one button, and its details open right above it.
- A manager's ring keeps its dot whenever its team works, and pinned chats show a pin.
- After an update or restart you are no longer asked again about the same `[secrets]` settings and references: an open question stays one card with one alert, and a no stays a no.
- A schedule that comes due just as Vendetta restarts now reaches its chat, also when the chat's agent program isn't connected yet.
- Scheduled runs waiting for their agent's program no longer hold up project files or restart the worker.
- A running agent, or the Master, can change its login and go on in the same conversation: **Login** in its details, `l` in the terminal app's Usage & context, or `vendetta agent restart KEY --login PROVIDER=SOURCE`.
- The Master starts on the login your other agents use.
- The @ menu, on web, iPhone and in the chooser's chat, has a project bar: it starts on the chat's project, reaches every other one, and shows working chats first and older and ended ones behind one row.
- A tool call's collapsed row shows its description, where it has one, instead of the command.
- An Antigravity chat in a terminal can be moved to another computer.
- A chat's move is refused before its agent is stopped when the other computer is off or can't take the chat, and a move that gets stuck later alerts you.
- A computer's changed `[secrets]` can be confirmed from your other computers and the coordinator's app.
- A link to an agent's page opens in the app again, on iPhone and web, and the message shows the page's card, in older messages too.
- Confirm cards of your other computers no longer go missing after a restart or when a computer has just joined.
- Antigravity chats move to another of your computers and go on there, also from the coordinator's copy when their computer is away.
- A manager's chat names the team member that works or waits for you, and a tap opens it; a muted member's sign-in screen alerts you.
- A headless Claude no longer asks before removals when `CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS=1` is set and no Claude mod is loaded. Running agents take this at their next restart.
- A chat no longer says its agent ended in the middle of its turn when the turn was done or Vendetta stopped it for being idle.
- After a short outage of the Master's computer, the app goes back to it by itself, without cutting off anything under way.
- Chats show in the app, Telegram and Discord even when one computer has no harness.
- Telegram and Discord on a worker show the agents of every harness your computers have, and no longer close the chat of one whose harness only another computer has.
- A message to Antigravity no longer shows twice when its agent ends right after taking it, and the chat's next move no longer waits on it.
- The chooser no longer stays garbled after its terminal is resized and back while it is busy.
- Antigravity agents can run without a terminal, with questions, plans, permissions, live replies and messages during a turn in every app, and can switch to a terminal and back in the same conversation.
- Antigravity agents show their background commands, timers and sub-agents, with what each does and its latest output.
- Antigravity agents show replies as they grow in a terminal too, tell when they compact, and no longer report a message as failed when it arrived.
- Antigravity agents without a terminal go on by themselves after a usage limit or a passing server fault.
- With a coordinator, new agents' chats and harness logos no longer go missing in the app after a computer was briefly away.
- A new agent's chat shows in the app even when Vendetta was restarted at the moment the chat was made.
- A new chat no longer refuses messages when Vendetta restarts twice while it starts.
- A chat and its open approval no longer close while the sandbox its agent runs in is only out of reach.
- An agent whose start was cut short by a restart of Vendetta can be resumed again, once nothing of that start runs.
- A Claude agent's plan can be approved or rejected from any app also with every prompt turned off.
- Interrupt ends a turn that waits on an approval, so the agent can be stopped or deleted.
- An approval, question or limit that soon follows an agent's previous alert is no longer dropped.
- A card of a computer that can't be reached is hidden until the computer is back.
- A manager hears every finished turn of its members, also one that ends shortly after another or just like it, and starts for an update though the worker restarts meanwhile.
- A reminder or other schedule runs on time even if another schedule for the same chat failed earlier.
- A schedule due while another schedule's run takes long runs right after it instead of being skipped.
- A reminder due while the Master is starting waits for it instead of being lost.
- Scheduled runs reach a Codex chat that is open in a terminal, was resumed, or whose terminal went on to another chat, instead of failing and pausing.
- Queue keeps your words in the message box until Vendetta has them, on the web and the iPhone, so they are no longer lost if the app closes or the link drops.
- The same words sent twice around a restart of the app server show as two messages at once.
- A message to a chat you left with `/clear` continues that chat instead of saying its saved conversation is gone.
- A message waiting for Claude's turn to end is dropped when `/clear` or `/resume` comes first, and no longer runs in the next conversation.
- Deleting an old chat you left with `/clear` no longer removes the conversation that came after it.
- A sandbox you stop stays stopped when a message was still waiting in it; your next message starts it and both go.
- A chat that moves to another project group keeps its open delete confirmation, a half-sent album and a new session's first message.
- Moving a chat no longer starts a second copy of a Claude without a terminal that was resumed just before.
- On the coordinator's app, a project can be set to the computer the app is relayed through.
- With several clones of a project on one computer, new agents start in the first one, not in the clone an agent last ran in.
- `vendetta agent create --login PROVIDER` takes that provider's other source where a placement rule denies the configured one, instead of being refused.
- A Claude session that starts during an update no longer loads a half-updated Vendetta integration, and one that keeps an older version gets a note in its chat.
- Web: a chat's text runs the full width of the chat.
- Web: an open tab no longer uses more and more memory.
- A voice note Vendetta refused stays in the chat, with its audio and the reason, even when the page is reloaded right away.
- Pictures and files in chats stay until they take 2 GiB together, however many there are.
- iPhone: started by iOS before the first unlock after a reboot, the app keeps its chats, drafts and unsent messages.
- After a crash or restart while a reply was being posted, a Telegram or Discord chat takes your messages at once instead of refusing them for 15 minutes.
- A Discord message you edited before Vendetta read it reaches the agent.
- On a Mac, program status is read again from tmux panes that were open before Vendetta started or updated.
- See an agent's background jobs, and open one for its command and latest output, on the web, the iPhone and in the terminal app.
- The coordinator's computer can run every plugin: name it in `coordinator.toml`, and that computer's worker is joined and started by itself.
- No agent starts on the coordinator's computer unless `[coordinator] agents = true` is set: set it if you run agents there today.
- `vendetta coordinator worker` and `vendetta coordinator setup --no-worker` are gone.
- Starting an agent with a photo works again after other files were sent to a chat on the same computer.
- Logins on `auto`: the menu says when neither the coordinator nor the computer has a login, new agents choose rightly just after a restart, and Google logins fall back too.
- A changed master harness or login reaches the coordinator at once.
- Switching an agent between headless and a terminal says where it goes on, and a switch that fails leaves the chat as it was.
- Headless agents close as idle after a failed wake-up, keep a cleared title cleared, and show no outdated context use while compacting.
- A wrapper script works as Claude's command for headless agents.
- Deleting `vendetta.toml` ends its workflows without a restart.
- A half-written link or code block in a reply can't be pressed or copied.
- In the terminal app, Enter on an agent opens its chat ready to write, also with the preview off.
- Web: an update that can't be read no longer stops the ones after it, and shows one message instead of one each.
- OpenCode: a failed turn shown in two terminals leaves one failure note, not two.
- A Claude Code chat can go on at another of your computers, also while its agent runs: pick the computer under Details → Host in the apps, or run `vendetta agent move KEY COMPUTER`. A busy one moves when its turn ends, or at once with "Move now". Its name, team, schedules, model and effort go along, and its links open it there.
- A plugin's buttons, pages and voice work in the apps whichever of your computers runs it. When that computer is off, they say so by name.
- Replies flow smoothly while they are written, on the web and the iPhone.
- The Telegram group's plugin no longer ends right after its start when several computers share a coordinator, and dictation and the voice assistant see the agents of all of them.
- An agent started with Auto right after a computer joined goes where it should.
- A Notices screen, opened by a bell in the chat list, shows what waits for your decision and the alerts that belong to no agent. Each says which computer it came from and opens what it is about. The chat "Vendetta" it replaces is gone.
- When the secrets in a computer's config change, that computer asks for your confirm on a card in the apps, once for each change.
- Every setting can be set on the coordinator for all computers, or for those you name. One that starts programs, opens an address or gives access waits for your confirm on a card. A computer's own `config.toml` wins.
- `vendetta coordinator leave --keep-settings` copies the coordinator's settings into this computer's `config.toml`; without it they go with the coordinator.
- A press on a question's or an approval's button on the web is no longer lost while the chat scrolls.
- Headless Claude agents go on by themselves after a passing server fault.
- Claude agents no longer show "turn.step hook skipped" in their terminal.
- New agent offers Regular or Headless for Claude Code. A headless agent runs without a terminal and is used from the apps like a regular one: messages, commands, pictures, questions, plans, approvals, background work, context use and limits. Regular stays the default.
- Change a running Claude chat to headless, or back to a terminal, from its menu or with `H` in the chooser. Its conversation goes on.
- Headless can be set per computer, team, declared agent and schedule, or with `vendetta agent create --headless`. Such an agent follows your workflows and can manage a team.
- Claude's replies show while they are written, on the web, the iPhone and in the terminal app.
- Approval cards can offer "Always allow", with the exact rule it saves shown first, and Deny can take a few words on why.
- "After this turn" keeps its messages over restarts, for every agent. One that may have reached the agent says Not confirmed, with Send again. What you write while a new agent starts waits on your device and goes once it is ready.
- An agent that ended soon after it started can always be resumed, and a project file's agent on another computer waits for that computer instead of being started on this one.
- `vendetta agent wait` and `send` find a chat by the process key it had before a message started it again.
- App protocol: the `messages` event and `copy_of` are gone; every message comes as `message`, and a chat's rows from its log.
- A message you sent that waits, was refused or cancelled, or may not have arrived says so, instead of showing as accepted.
- Send again on a message that may have arrived sends it as a new one, after a warning, instead of doing nothing.
- A message put into another chat after its own was gone shows there, with Send again.
- An agent tagged right after it started can be given a manager once its conversation has a name.
- Claude Code: a session no longer stays "unknown" after its helper was ended while starting.
- Usage: Antigravity's limits show in an app at the coordinator whichever of your linked computers is signed in, one card per login.
- Chats come whole from the message log on every device. One whose earlier messages are missing says why, also when its computer is away.
- Claude Code: agents use less CPU for each tool call when many Claudes are open. Needs Claude Code 2.1.336 or later.
- agy installed with Homebrew is listed and gets its first message.
- Each agent uses 2.5 MB less memory for its shared tools.
- Auto can follow a rule of your own: `[plugins.places]` in `coordinator.toml` names the computer for each new agent.
- New agent offers Auto: your computers take turns. Every project starts on Auto until you set its place again; set it for a project that must stay on one computer.
- Claude agents use a little less of the processor while they write.
- After a restart, a computer joined to a coordinator that can't be reached gives the messages that waited there after a minute instead of at once.
- A message you write stays on the device until it is seen to have arrived: it goes again by itself after the app closed, the server restarted, or an answer was lost, and runs once. In the terminal it also outlives closing the chooser.
- A message sent while the Master restarts, or behind one that waits for the agent, is kept over a restart of Vendetta.
- A chat's last answer reaches the coordinator's copy within seconds of the end of the turn, also in a new chat.
- A schedule for an existing chat no longer fails because another agent on the computer is busy, and a one-time schedule waits up to a minute for what passes by itself.
- Telegram and Discord: a message you send while Vendetta restarts or crashes reaches its agent, once.
- An app connected to one computer shows that computer's agents, projects, timers and approvals alone, and starts agents only there. Connected to the coordinator, it shows every computer's. Chats of other computers' agents that it had are hidden, not deleted.
- `vendetta agent create --place auto` starts an agent on your computers in turn, as the coordinator picks.
- The coordinator's copy of a Claude chat has its plan, and its project's memory once for all the project's chats.
- A run asked for just after Vendetta starts is no longer refused as an unknown place.
- A Claude chat whose folder was renamed or moved goes on with `vendetta agent resume KEY --cwd FOLDER`.
- Starting an agent or cancelling an alert right after a computer connects waits for that computer, instead of being refused.
- `claude -p` ends with its answer again, not up to a minute after it.
- Web: just after a chat opens, opening a tool call or scrolling up no longer jumps back toward the end.
- Right after a restart, a message to a chat that just ended, or whose sandbox or computer isn't linked yet, waits with its reason and goes by itself, instead of being refused or cut short.
- Team updates that wait while a Claude manager works, or waits for an approval, reach it as one message instead of one turn each. Updates about agents it deleted meanwhile are dropped, and a restart of Vendetta loses none.
- A voice note to a Claude is saved the moment it arrives, also when that Claude has stopped, and goes once it is transcribed, through any restart of Vendetta. While speech can't be reached, the note waits, says so, and can be cancelled; after two minutes your later messages go ahead of it.
- What you ask of a new Claude in a project sandbox by command, and of a new manager anywhere, is saved before it starts. A restart of Vendetta while it starts loses neither, and sends neither twice.
- `vendetta agent send` to a Claude that has exited saves the message, starts Claude for it, and answers at once with `delivery: "waiting"`. A restart of Vendetta in between loses nothing and sends nothing twice. `vendetta agent wait` waits for an agent that is starting.
- With several computers, each reads the others' chats, dashboard, projects, and timers from the coordinator, which has them already. One that is slow or hangs no longer holds up the lists on the rest.
- Older chats of a [sandbox](/running/sandboxes/#its-chats) are saved on your computer too, once it runs. A chat is saved up to 4 GB, and says so in the chat where saving stopped.
- Deleting an agent that just started, in the chooser, asks again with the chat it got meanwhile, instead of only refusing.
- A Claude turn that fails at once, as when its login expired, says so in its chat and alerts you.
- A picture that an agent on another computer sends with its reply stays in the chat after a restart or an update.
- The project of a [sandbox](/running/sandboxes/) keeps its folder and its Git origin when the sandbox holds another repository too, or lists its own twice.
- A chat of a sandbox that was just removed can be deleted at once, instead of being refused because its sandbox "is stopped".
- The web app opens chats with less work. With Match project colors on, the color changes at once instead of fading.
- The iPhone app keeps a message on the phone, with its files, the moment you tap Send. If the app ends right after, the message goes by itself at the next start, once. What agents write is saved at least once a minute, also while they work without a pause.
- Web: a tap that began before a page was shown no longer presses what is under it once it is.
- The iPhone app shows its chats sooner after a start, and stays responsive while it catches up, most with many unread messages. Swiping back from a chat is smoother.
- A message to a Claude in a [sandbox](/running/sandboxes/#its-chats) is saved on your computer first, as for any other Claude. It waits there through restarts and while the sandbox is stopped, and is sent once. A message to a chat that ended starts its sandbox and its Claude. Update your sandboxes to have it.
- A chat whose agent goes on with no new message now says "Continued by itself".
- A message written while the server can't be reached waits and goes by itself, once, when it answers: in the iPhone and web apps and the chooser, with its photos, files, and voice notes, in the order written. It shows what it waits for, stays over a restart of the app, and can be cancelled.
- The apps stay on the server they are connected to. When it can't be reached, they say so, keep showing what they had, and offer your other computers; they move only when you choose one. A message on its way goes to its own server, once.
- [Chats in the chooser](/using/chooser/#chats) opens on the coordinator when it runs an app, so a computer that is away doesn't take its chats with it. What you pick with Ctrl+t is remembered.
- OpenCode's replies, tool calls, and questions come into its chat as they are said, like Claude's, in place of snapshots of its terminal. A chat keeps them, with the history from before you opened it here. Run `vendetta install opencode`: open terminals load it. The chat of a terminal without the plugin, or with an older one, says so.
- Agents of OpenCode in your projects are stopped when idle for the time you set, and schedules reach them, as Claude's, omp's, and Codex's.
- OpenCode 2: each terminal is an agent with its own chat, state, and questions, also on macOS. A message starts a conversation on its start screen, and stopping the agent ends what it runs. It needs OpenCode 2.6 or newer. `OPENCODE_PERMISSION` in your config no longer works: use `args = ["--auto"]` under `[harnesses.opencode]`.
- A message to a Claude that has stopped is saved first, then starts it. A restart of Vendetta in between loses nothing and sends nothing twice. After three starts that fail, the chat says that it was not sent. A message that was already waiting when you closed the chat doesn't start it again.
- The first message of a new Claude chat is saved before Claude starts. After a restart of Vendetta in between, the start goes on and the message goes once; if Claude can't start, the chat says that it was not sent.
- A picture an agent sends with its reply no longer leaves its `![…](/path)` in the text: the reply shows the picture's description, or its file's name.
- A message sent while an agent is between two steps, or while Claude checks a command, waits and goes by itself instead of failing. The chat says what it waits for. `/stop` waits the same way. If the agent exits meanwhile, the message restores the conversation.
- After Escape in Claude's terminal, your message from the apps, Telegram, or Discord continues the chat, as if you typed it there. A draft in the terminal's message box stays. Messages from agents and schedules still don't go through until you write.
- A Claude agent that stays unknown after an update reads its state again by itself. If it can't, it is restarted at rest, in the same conversation. An agent you started by hand is left alone, and its chat says what you can do; so is one whose login was renewed.
- The apps no longer miss new messages, or a whole chat, after a worker's link to the coordinator drops. The coordinator's app, ntfy, and webhooks keep running when a link drops or hangs.
- The coordinator's app answers from the lists it keeps of every worker, so the apps stay full while any one worker is away or restarts. A worker whose Vendetta is older than the coordinator's shows in the apps as needing the update, and so does a [host you made](/running/hosts/): update it with `vendetta host update NAME`.
- What is said in a [sandbox](/running/sandboxes/#its-chats) is kept on its computer, as other chats are: you read it while the sandbox is stopped and after it is removed, until you delete the chat. Update your sandboxes to have it.
- After a restart, a chat whose history isn't loaded yet says "Loading history" instead of "No messages yet". The chat you open loads first.
- The same words sent twice, as "continue" or "yes", show each time in the apps after a reconnect.
- A GitHub run on `ubuntu-24.04` no longer sometimes fails with "The agent ended, and how is not known" once its agent has ended.
- [`vendetta coordinator rollout`](/running/coordinator/#update-every-host) leaves out the [hosts you made](/running/hosts/) and names them. With one in the fleet, every rollout failed and went back. Once it is done, update each with `vendetta host update NAME`.
- Notes to the people you share a chat with work from the app, Telegram, or Discord on any of your computers, whichever one runs the chat. Before, only that one took them.
- `vendetta agent send` to an agent whose computer is just starting waits for it, instead of saying that Vendetta can't see where it runs.
- A computer that joined a moment ago and doesn't answer is named beside the open requests.
- When the coordinator restarts, the apps no longer show your computers as offline: you can go on writing in every chat, and a computer reads as unreachable only once it doesn't come back.
- A message written while the coordinator restarts waits for its chat's computer too, for up to 30 seconds, instead of failing when the coordinator is back first.

## 0.3.0

The current version.

### Agents

- [GitHub Actions](/running/hosts/#github-actions): an agent can run on a runner of its project's repository, with `vendetta agent create --place github` or **New GitHub run** in the apps and the chooser.
- A plugin can add [runs](/building/plugin-reference/#runs) of its own: machines another service starts for an agent.

### With a coordinator

- An app or chooser on one worker works in every worker's chats. It showed the other workers' as read-only before.
- [Approval cards for secrets](/using/secrets/) show in every worker's apps, chats, and chooser, and your answer goes to the worker whose agent asks.
- Receipts, **Cancel**, cancelling a timer, and `/delete` work for agents on other workers.
- `vendetta sandbox` commands take [`--at WORKER`](/running/sandboxes/): the sandboxes of another of your workers start, stop, update, and are added or removed from here.
- A sandbox or host command with `--at` keeps following its work for up to 2 minutes while the link is down. It ended before, though the work went on.

### Fixes

- When an app moves to another server, a message nobody confirmed no longer goes again by itself. It reads "Not confirmed", and **Send again** says when it may run twice.
- A model or effort you switch in the agent's own terminal shows in the apps by itself.
- On iPhone, holding a link in a chat lifts the link, not the whole message.
- A stop no longer waits for a Telegram or Discord request that hangs. A reply it cuts goes on at the next start, or the chat says the rest could not be sent.
- Your answer to a sandbox agent's request for a secret arrives even if the sandbox lost its link meanwhile.
- Back from the background or a lost network, the apps go to the coordinator at once. The iPhone app could show every worker as offline for about 20 seconds.
- A message sent right after Claude Code refused one is no longer refused with it.
- An agent on another worker is listed under its manager on yours.
- The effort shown for a Claude model is your organization's default where it sets one.
- A worker reaches its coordinator when only some of the addresses its name has answer: it tries each of them.

### Updating and going back

- 0.2.0 and 0.3.0 link with each other, so [`vendetta coordinator rollout`](/running/coordinator/#update-every-host) can make this update. From 0.1.0, or with a [host you made](/running/hosts/) in the fleet, it can't: update the coordinator and every worker with [the installer](/start/install/), and each such host with `vendetta host update NAME`.
- GitHub Actions needs 0.3.0 on the coordinator and on the worker that starts the run.
- What is new under With a coordinator needs 0.3.0 on the coordinator and on each worker it involves.
- 0.3.0 reads what 0.2.0 saved. To go back, end every run first with `vendetta host destroy NAME`: 0.2.0's coordinator does not start with one in its list.
- 0.2.0 refuses chat state saved while a reply was partly sent in a chat that shows the Master's tasks. Its chats then stop until you install 0.3.0 again.

## 0.2.0

### Agents

- Antigravity CLI replaces Gemini CLI: `vendetta install agy` adds its hooks. `harness-gemini` is gone.
- [Workflows](/using/workflows/): instructions by role and team settings, installed from a Git repository. The `vendetta` workflow runs a project's issues as reviewed pull requests.
- [Skills and MCP servers](/using/skills-and-tools/) live in one library that every harness on every host uses: `vendetta skill`, `vendetta mcp`.
- A new agent starts on the login you pick, and [placement rules](/running/configuration/#placement) say which harnesses and logins run where.
- `args` and `env` under `[harnesses.NAME]` reach every agent of that harness Vendetta starts, resumed and restarted ones too.
- Model lists stay current by themselves.
- Conversations resume at any age while their transcript exists.

### Web client and iPhone app

- A new look: the list by state or by project, and what there is to know about an agent behind its chat's title.
- Snooze a chat until later, or settle it when you are done with it.
- File edits show as diffs while the agent works, and a tool call opens to its input and output.
- Each open approval has its own card, a Claude subagent's too. omp's approvals are answered from the apps as well.
- Pins and the order of chats are the same on every device.
- A [Usage](/using/usage/) page with each login's plan limits, and documents from agents as files in the chat.
- The iPhone's bottom bar holds the screens you choose.
- Sharing, people, secrets, and plugins are now set up with commands, and Simple mode is gone.

### Terminal

- `vendetta status` says what is wrong on this host and which command fixes it.
- `vendetta config` and `vendetta plugin` change settings and turn plugins on and off.
- The chooser lists agents by state (<kbd>U</kbd>), and answers a question or an approval in place (<kbd>K</kbd>).

### Messaging and teams

- [Telegram groups](/using/messaging/#telegram-group): people you list prompt one agent from a group chat.
- A manager's replies to its team's updates are quiet unless it flags them or you turn on **Manager updates**.
- Webhooks run only for the forge events you list, and a coordinator can serve them for every worker.

### Secrets, sandboxes, and hosts

- `local-secrets` keeps passwords and tokens sealed on your host, with no account.
- An agent can ask you for a one-time code (`vendetta secret ask`) or use a GitHub App's token.
- Sandboxes run omp, Codex, and Antigravity too, on the logins you share.
- A coordinator shares settings and plugins with every worker, and its Codex and Google logins as well as Claude's.
- On a Mac: Resources figures, Proton Pass, and logs for the worker, the scheduler, and the coordinator.

### Fixes

- The worker on a VM host that Vendetta made could ask other workers for more than its own work needs, through the coordinator. It is now [limited to that](/running/hosts/#what-its-agents-can-do).
- A message sent while a dialog or menu is open in the agent's terminal waits, and the chat says why.
- Codex terminals that share one background server are each an agent of their own.
- An omp agent that leaves a server running in the background reads finished once its turn ends, and you hear of it.
- One conversation has one chat, and a link to it opens from any host or sandbox.
- A link made before an agent has its session still opens its conversation later.
- A turn that failed says so, and why. After a stop or a restart, the chat says what became of waiting messages.
- Sandboxes keep their Claude and Git logins when the worker restarts.

### Updating and going back

- Update the coordinator and every worker, each with [the installer](/start/install/), and each host you made with `vendetta host update NAME`: 0.1.0 and 0.2.0 don't link with each other, so `vendetta coordinator rollout` can't make this update.
- An earlier release refuses the chat state 0.2.0 saves. If you go back to one, Telegram, Discord, and app chats stop until you install 0.2.0 again; the saved state stays as it is.

## 0.1.0

It contains:

### Agents

- Finds Claude Code, Codex, omp, OpenCode, and Gemini CLI sessions from the process list, in tmux or in any terminal, and identifies each by boot, PID, and start time.
- Each provider as a harness plugin, its integration installed with `vendetta install ID`. Live state from its hooks, extension, plugin, or Mod: working, waiting on a question, waiting on an approval, out of usage, ready, or exited.
- Restart onto a newer harness build, resuming the conversation; a first prompt to an agent still starting is held and sent once it takes input.
- Questions as buttons for Claude Code, omp, and OpenCode. Claude Code's permission dialog as a card in the apps, with Allow once and Deny.
- Agents Vendetta starts on your computer ask before they run commands. Agents in a sandbox project don't ask.
- Managed agents in a pinned Agents tab per project, with launch arguments, models, and efforts per provider, and an idle timeout that pauses agents and a message that resumes them.
- History of ended conversations, restored into a new pane or by a message in their chat.
- Auto-delete for stopped conversations, with a dry run, and ephemeral agents.

### Terminal

- The chooser, `vendetta tui`: projects with counts per state, jump hints, a live preview you can type into, search, filters, multi-select, history, and layouts you arrange. A compact layout below 100 columns, down to 20×6.
- The overview: agents in lanes by what they need, answered on their cards.
- Schedules, tasks, and changes as screens in the chooser.
- tmux and Kitty as terminal hosts, with rebindable keys and agent states in tmux tab labels.
- Desktop-wide shortcuts on Hyprland and macOS.

### Web client and iPhone app

- Every agent as a chat, with replies as they stream, the working line, and the agent's todo list.
- Voice notes, replies read aloud, a hands-free voice mode, and voice calls with an agent through ElevenLabs.
- Photos, videos, and audio from the agent, with marks on places and moments, and suggested changes to a video's narration and on-screen text tracks.
- Pages an agent writes, shown in the chat, which send to the agent and keep their state. Pinned pages.
- Alerts and timers that sound with notifications muted, and Live Activities on the iPhone's lock screen.
- New agents and managers from the phone, a queue for after the agent's turn, schedules, tasks, and settings.
- Simple and Advanced modes.
- Web Push in the browser and push on the iPhone.

### Telegram and Discord

- A topic or channel per conversation, progress edited into one message, questions as buttons, and photos and voice notes as prompts.
- Only the configured owner can send input.

### Master, managers, and teams

- `vendetta agent`: list, read, prompt, answer, start, resume, restart, and rename agents. It never answers an approval.
- A Master agent, and managers that lead teams. Teams nest, and members start muted while their manager relays what matters.
- `vendetta.toml`: always-running agents, teams, and schedules declared per project, run only once you trust the folder.

### Schedules and webhooks

- Prompts on a cron schedule, once at a set time, or on demand, to a new agent, the same agent, or one exact conversation.
- A history of 1,000 runs. A failed or uncertain run stops its schedule until you check it.
- Webhooks: URLs that run a schedule when a service calls them.

### People, sandboxes, and hosts

- Sandbox projects: a project's agents in a Docker or Podman container, a VM, or a micro VM, on a private clone, on this computer or one reached over SSH.
- Hosts made as VMs, each with a worker that joins your coordinator (`vendetta host`).
- Projects across checkouts: one project per repository, wherever it is checked out, with a place picker for new agents, a project file read from the pushed default branch, trust per project, and placement by OS, tag, or place.
- A coordinator that links the workers on several computers: one list of agents, projects, schedules, and teams, apps that fall back to a worker while it is down, signed releases (`vendetta release`, `vendetta update`) rolled out to every computer, and credentials synced sealed end to end.
- People: a Vendetta of their own on your computer, with their agents in sandboxes.
- Sharing a whole sandbox project with another person, with each prompt naming who sent it.
- The Claude proxy and git proxy, which serve your logins to sandboxes through sockets without copying them in.
- Skills and MCP servers shared one by one.

### Plugins

- These plugins ship: `telegram`, `discord`, `app`, `apps`, `forges`, `github`, `proton-pass`, `hud`, `hud-kitty`, `terminal-tmux`, `terminal-kitty`, `shortcuts`, `speech`, `voice-brain`, `voice-elevenlabs`, `dictation`, `dictation-hyprland`, `ntfy`, `desktop-alerts`, `webhooks`, `claude-proxy`, `git-proxy`, `tools`, `resources`, `scopes`, `personal-hub`, `dashboard`, `diff`, `tui`, `tailscale`, the harnesses `harness-claude`, `harness-codex`, `harness-omp`, `harness-opencode`, and `harness-gemini`, and the provisioners `provision-docker`, `provision-podman`, `provision-ssh`, `provision-vm`, and `provision-microvm`.
- Plugins from a Git repository: `vendetta plugin install`, and a public index to search.
- Ready apps for the chat from the marketplace, and passwords from your password manager behind your approval.
- The control protocol, version 1: agent tools, events, services a plugin serves, plugin schedules, and commands a plugin adds to `vendetta`.
- Plugin UI, version 1: contributions to slots and pages of nodes, drawn natively by the web client, the iPhone app, and the chooser.
- Changes: an agent's committed work by revision, with diffs and the owner's line comments.

### Desktop

- A HUD of cards over your windows on Hyprland and macOS, with your own sections from any program that prints JSON, and a Kitty HUD.
- Dictation into the focused agent or window, with a Hyprland frontend and a macOS app.
- Alerts in the HUD, on the desktop, and through ntfy.

### For agents

- Three skills, `vendetta`, `vendetta-pages`, and `vendetta-alerts`, that tell an agent what reaches its owner and how to send it.

### Platforms

- Linux (x86_64, arm64) and macOS 13 or newer on Apple silicon, from a signed release (`curl -fsSL https://vendetta.sh/install.sh | bash`) or built from source with `install.sh`.
- Licensed under AGPL-3.0.
