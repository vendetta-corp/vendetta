---
title: Connect your phone or browser
description: Publish the app port on your tailnet, pair an iPhone, and put up the web app for your browsers.
---

This tutorial puts your agents on a second screen: an iPhone, a browser, or both.
You publish one port privately and pair each device once.

You need the [worker running](/start/first-agent/) and Tailscale on both the host
and the device, in the same :term[tailnet]. The examples use
`workstation.example.ts.net`; put your host's tailnet name in its place. For a
reverse proxy of your own, see [Publish the apps privately](/running/publish/).

::still{slug=still-chat-focus}

::::path
### Set the address

The :term[app endpoint] listens on `127.0.0.1:8743`. Tell Vendetta the address your
devices will use for it:

```toml title="~/.config/vendetta/config.toml"
[plugins.app]
public_url = "wss://workstation.example.ts.net:8743/v1"
```

Saving the table starts the app plugin:

```sh
vendetta notify status   # plugins: app=running, …
```

### Publish the port

Have Tailscale serve the port over HTTPS inside your tailnet:

```sh
tailscale serve --bg --https=8743 http://127.0.0.1:8743
```

Nothing outside your tailnet reaches it. Tailscale provides the certificate; the apps
accept only `wss://` addresses.

:::note
The `[plugins.tailscale]` plugin runs this for you and keeps it in place. See
[Let the Tailscale plugin serve it](/running/publish/#let-the-tailscale-plugin-serve-it).
:::

### Pair an iPhone

Install the app from the TestFlight link on
[vendetta.sh/install](https://vendetta.sh/install).

On the host, ask for a pairing code. It prints a QR code (when `qrencode` is
installed), the server, and a code:

```console
$ vendetta app pair
Server: wss://workstation.example.ts.net:8743/v1
Pairing code: ABCDE-FGHJK-LMNPQ-RSTUV
Scan this in the Vendetta app within 10 minutes. The code works once.
```

In the app, tap **Scan pairing code** and point the phone at the QR code in your terminal.

Without a QR code, use **Or enter it**: type the code into **Pairing code or link**,
open **Server**, enter `workstation.example.ts.net:8743`, and tap **Pair**.

Push notifications on the iPhone take more setup: see
[The iPhone app](/running/iphone-app/#push-notifications).

Your agents appear as chats, the ones that need you first. Open one and send it a
message; the same prompt shows in the agent's terminal.

### Pair a browser on the host

The :term[web client] is a program of its own. Install it and start it:

```sh
vendetta plugin install web
vendetta web setup
```

Open `http://127.0.0.1:8742` in a browser on the host. The page says **Pair with
Vendetta**. A code works once, so run `vendetta app pair` again, paste the
`vendetta://pair` link it prints into **Pairing code or link**, and press **Pair**.

### Pair a browser on another device

Serve the web app on your tailnet too:

```sh
tailscale serve --bg --https=443 http://127.0.0.1:8742
```

Then tell Vendetta its address:

```toml title="~/.config/vendetta/config.toml"
[plugins.app]
public_url = "wss://workstation.example.ts.net:8743/v1"
web_address = "https://workstation.example.ts.net"
```

`vendetta app pair` now prints a link for browsers as well. Open it on the device, within
10 minutes, and press **Pair**. A phone that isn't an iPhone uses the web app this way. With
several hosts, one of them serves the web app for all: see
[The web app](/using/apps/#web-app).

### Answer from the device

When an agent asks a question, its chat shows a card with the options; tap one. When
Claude Code asks permission for a tool call, the card shows the command or the edit
with **Allow once** and **Deny**.

::still{slug=still-approval-focus}

If the device can't reach the host, a bar says **Reconnecting…** and then
**Offline · tap to retry**. A message you send then reads **Offline. Not sent.** with
**Retry**; nothing is sent again by itself.

### See and revoke devices

```sh
vendetta app devices   # every paired device
vendetta app revoke ID # disconnect one
```

Revoke a lost device at once. A paired device of yours can start and prompt your agents
and answer their approvals, so it reaches whatever they can on this computer.
::::

Next: [Run several agents and answer from your phone](/guides/several-agents/).
