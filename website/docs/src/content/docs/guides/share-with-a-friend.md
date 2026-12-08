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

In the app or the web client, open **Sharing**, and choose **Add
person**. Fill in **Name** (lowercase, such as `tom`) and **Display name** (what the
others see, such as `Tom`). The app shows each step as your worker runs it.

::still{slug=still-settings-people-focus}

From a shell, the same is:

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
tailnet, connects at the port address, such as
`https://workstation.example.ts.net:8744/`.

:::caution
This is the slowest part of the setup: each friend needs a Tailscale account and the
Tailscale app before they can pair.
:::

### Send the pairing code

Adding a person ends on **Pair NAME**: a QR code, the pairing code, and the **Web
address** of their web client. Send them the code and the address. The code works
once and expires; **New pairing code** on their row makes another, as does:

```sh
vendetta people connect tom
```

A friend with an iPhone installs the app from the TestFlight link on
[vendetta.sh/install](https://vendetta.sh/install) and scans the QR code or types the
code. Anyone else opens the web address in their phone's browser.

### Put the project in a sandbox

Open **New project** and start from **Empty**, **Clone URL**, or **Existing
folder**; or open an existing project and choose **Run in a sandbox**. The steps
show as they run. The first one builds the image, which takes a few minutes.

```sh
vendetta sandbox project add --existing ~/projects/trail-maps
```

The agents work on a private clone inside the sandbox, never your checkout. Bring
their branches into your repository with `vendetta sandbox fetch trail-maps`.
Sandbox projects run Claude Code and omp only.

### Share it

On the project's screen choose **Share** (on iPhone, **Share…** in the project's
menu). Pick the person and confirm. Repeat for the second friend.

::clip{slug=share-project-web}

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
  their own Claude account: turn off **Claude** under **Takes from you** on their row in
  Sharing (`vendetta share tom --claude --off`), then log in to it from the project's
  terminal in the app or with `vendetta sandbox login NAME`.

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

Open **Share** on the project and remove the person, or:

```sh
vendetta share --list                     # shares you gave and received
vendetta share trail-maps --with tom --off
```

The project's chats leave their devices at once. A turn they started runs on. A
friend can also leave a share themselves, with **Leave** in the project's menu.

To remove a person altogether, with their Vendetta and their own projects, use
**Remove** in People or `vendetta people remove NAME`. See
[People](/running/people/).
