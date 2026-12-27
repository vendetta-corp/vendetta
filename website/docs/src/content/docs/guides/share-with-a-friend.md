---
title: Share a project with a friend
description: Add a friend as a person on your host, run a project in a sandbox, and share it so you both prompt its agents from your own phones.
---

This guide is for the :term[admin]: the one whose host runs Vendetta. You add each
friend as a :term[person], put the project in a sandbox, and :term[share] it. Each
of you then prompts and answers the same agents from your own app.

The examples follow Dessi, who runs `trail-maps`, a hiking route app, on her host
for Tom and Rui. Send each friend [You've been invited](/guides/invited/).

## Set it up

::::path
### Prepare the host, once

People's projects always run in sandboxes, in your rootless Podman, under your
account. Nothing needs `sudo` after this:

- Install rootless Podman.
- Run `loginctl enable-linger`, so their Vendetta keeps running when you log out.
- Turn on the Tailscale plugin, which serves each person's address on your tailnet:

  ```toml
  # ~/.config/vendetta/config.toml
  [plugins.tailscale]
  ```

  ```sh
  sudo tailscale set --operator=$USER   # once, so the plugin can serve as you
  ```

- Turn on sandbox projects and the :term[Claude proxy], which serves your Claude
  login to sandboxes without copying it into them:

  ```toml
  [sandboxes]
  runtime = "podman"   # or "docker", for your own projects

  [plugins.claude-proxy]
  ```

### Add each friend

In a shell on your host, give each a name (lowercase) and a display name (what the
others see). It prints each step as your worker runs it:

```sh
vendetta people add tom --display-name "Tom"
vendetta people add rui --display-name "Rui"
```

Each friend now has a Vendetta of their own on your host: their own chats,
paired devices, and sandbox projects. You never see their chats, and they never
see yours, apart from what one of you shares.

### Let them reach your host

A friend's phone must reach your host over your :term[tailnet]. In Tailscale, either
invite them to your tailnet or share this one machine with their Tailscale account.
They install Tailscale on the phone and sign in.

A friend who reaches the host through a share, and is not a member of your
tailnet, may not reach the name the Tailscale plugin gives their server. In the iPhone
app they open **Server** and type the port address, such as
`workstation.example.ts.net:8744`. A browser opens the web app by the link you send.

:::caution
This is the slowest part of the setup: each friend needs a Tailscale account and the
Tailscale app before they can pair.
:::

### Send the pairing code

```sh
vendetta people connect tom
```

It prints a QR code, the pairing code, their server's address, and, once you
[serve the web client](/running/publish/#the-web-app), a link for a browser. Send them the
code and the address, or the link. The code works once and expires; run it again for another.

A friend with an iPhone installs the app from the TestFlight link on
[vendetta.sh/install](https://vendetta.sh/install) and scans the QR code or types the
code. Anyone else opens the link in their phone's browser and presses **Pair**.

### Put the project in a sandbox

```sh
vendetta sandbox project add --existing ~/projects/trail-maps   # or --new NAME, --clone URL
```

It prints each step. The first sandbox gets its image, which can take a few minutes.

The agents work on a private clone inside the sandbox, never your checkout. Bring
their branches into your repository with `vendetta sandbox fetch trail-maps`.
Sandbox projects run Claude Code, omp, Codex, and Antigravity CLI. Codex and Antigravity
use your login once you share it with the project
(`vendetta share trail-maps --codex --agy`), else one signed in inside the sandbox.

### Share it

```sh
vendetta people list                    # who you can share with
vendetta share trail-maps --with tom
vendetta share trail-maps --with rui
```

A share covers the whole project: every conversation in it now and later. Only
sandbox projects can be shared.
::::

## Work in it together

The project appears in each friend's app, marked with your name. In it, each of you
can:

- prompt any agent, with text, a voice note, or a photo;
- answer its questions;
- interrupt a turn, and resume an ended conversation;
- start a new agent.

Each message shows who sent it, as **From Tom**. The agent is told the sender's name
on every prompt, so it can answer that person.

A message that mentions someone with `@Name` is a note between people. The composer
says so: only people see it, and it never reaches the agent.

On an iPhone, a friend can also send from the share sheet: pick a photo in Photos,
choose Vendetta, then the chat.

## What stays with you

- **Stopping, deleting, and renaming** agents in the project. A friend who tries is
  told only the person who shares the project can.
- **Teams and schedules** in the project.
- **The Claude login.** The project's agents run in your sandbox on your login, so
  your friends' prompts count against your plan's limits. Their own projects can use
  their own Claude account: turn yours off for them
  (`vendetta share tom --claude --off`), then log in to it with
  `vendetta person tom sandbox login NAME`.

Agents in a sandbox never ask for approval; the sandbox is the boundary. Share
only a project whose agents you would let run unattended.

Agents in a sandbox also can't sound alerts or timers on anyone's phone, and their
videos and audio arrive as links. See
[What differs from local agents](/running/sandboxes/#what-differs-from-local-agents).

## When your host is unreachable

Your friends' apps keep the last state they received and say your Vendetta is not
reachable. Agents refuse input until the link is back, and nothing is queued or
repeated.

## End a share

```sh
vendetta share --list                     # shares you gave and received
vendetta share trail-maps --with tom --off
```

The project's chats leave their devices at once. A turn they started runs on.

To remove a person altogether, with their Vendetta and their own projects, run
`vendetta people remove NAME`. See
[People](/running/people/).
