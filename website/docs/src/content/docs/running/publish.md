---
title: Publish the apps privately
description: Make the iPhone app and the web client reach your host over a tailnet, the Tailscale plugin, or your own reverse proxy, and see what listens where.
---

How to make the :term[app endpoint] reachable from your phone and browser without opening it to the internet. Vendetta listens on loopback only; you put a private HTTPS address in front of it and tell Vendetta what that address is.

The commonest setup is a :term[tailnet] with `tailscale serve`, below. The [Tailscale plugin](#let-the-tailscale-plugin-serve-it) does the serving for you, and [any HTTPS reverse proxy](#another-reverse-proxy) works too.

## On a tailnet

::::path
### Turn on the app endpoint

```toml title="~/.config/vendetta/config.toml"
[plugins.app]
public_url = "wss://workstation.example.ts.net:8743/v1"
```

`public_url` is the address your devices use. Pairing codes, QR links, and page links are made from it. The endpoint itself listens on `127.0.0.1:8743` unless `listen` names another loopback address.

### Serve the port

```sh
tailscale serve --bg --https=8743 http://127.0.0.1:8743
```

Tailscale provides the certificate and limits the address to your tailnet.

### Pair a device

```sh
vendetta app pair
```

Scan the QR in the iPhone app. For browsers, put up the [web app](#the-web-app). [Connect your phone or browser](/start/connect/) walks through each screen.
::::

## The web app

`vendetta-web` serves the :term[web client] from one host, for all of them, on `127.0.0.1:8742`:

```sh
vendetta plugin install web
vendetta web setup
```

A browser on that host opens `http://127.0.0.1:8742`. For other devices, serve the port and name its address:

```sh
tailscale serve --bg --https=443 http://127.0.0.1:8742
```

```toml title="~/.config/vendetta/config.toml"
[plugins.app]
web_address = "https://workstation.example.ts.net"
```

Every host the web app is to reach needs the same `web_address`; it refuses a page from any other. [The web app](/using/apps/#web-app) has the lines for a coordinator.

## Let the Tailscale plugin serve it

```toml
[plugins.tailscale]
```

Once, so the plugin can run `tailscale serve` as you:

```sh
sudo tailscale set --operator=$USER
```

With `web = "vendetta-web"`, it serves the web app too. The plugin serves the app port, and each [person](/running/people/)'s, with no `tailscale serve` line of your own. It changes only the entries it made and never touches another.

### A name of its own

On a tagged machine, the plugin also offers the endpoint as a Tailscale Service at its own name on port 443: `vendetta-HOST`, and `vendetta-HOST-NAME` for each person, where HOST is this host's tailnet name. A name answers only after a tailnet admin has defined its Service and approved this machine as its host. Until then devices keep the port address, and `vendetta people list` says what each name waits for.

When a name answers, the worker makes it the address in use: new pairing codes, QR links, page links, and web addresses carry it. The port stays served, so devices paired at it keep working. A name that stops answering goes back to the port.

[Plugins](/running/plugins/#tailscale) has the Service definition, the policy snippet, and the plugin's settings.

## Another reverse proxy

Any reverse proxy that terminates HTTPS and forwards to `127.0.0.1:8743` works. Set `public_url` to the address it gives you, with the `wss://` scheme and the `/v1` path:

```toml
[plugins.app]
public_url = "wss://vendetta.example.com/v1"
```

The proxy must:

- forward the WebSocket upgrade on `/v1`;
- forward plain `GET` and `HEAD` requests on the same origin: under `/media/` they are photos, videos, and audio, with byte ranges, and at `/` the page that leads a browser to the web app;
- let long-lived connections stay open, and not cap WebSocket messages below a few megabytes: uploads travel over the WebSocket in chunks of up to 4 MiB;
- be reachable only by you. Every connection still needs a paired device, but the proxy decides who can try.

A plugin of your own can take over the exposing job from the Tailscale plugin (the `exposes` role); see [Plugins](/running/plugins/#roles).

:::caution
`listen` must stay a loopback address; the plugin refuses anything else. Keep the public side on a network you control, such as a tailnet or a VPN. A paired device can start and prompt your agents and answer their approvals, so it reaches whatever they can on this computer.
:::

## What listens where

| What | Listens on | Reached by | Turned on by |
| --- | --- | --- | --- |
| The worker's control socket | A private Unix socket | The chooser, plugins, and `vendetta` commands, as you | `vendetta notify start` |
| App endpoint: WebSocket `/v1`, `/media/` | `127.0.0.1:8743` | Whatever you put in front of it | `[plugins.app]` |
| The web client | `127.0.0.1:8742` | The same | `vendetta web setup` |
| Each person's app endpoint | A loopback port of their own, from 8744 | The same, per person | `vendetta people add` |
| Webhooks: `/hooks/NAME` | `127.0.0.1:8787` | Whatever you put in front of it | `[plugins.webhooks]` |
| Claude and git proxies for sandboxes | Unix sockets, one per sandbox | That sandbox's container | `[plugins.claude-proxy]`, `[plugins.git-proxy]` |
| The coordinator | `127.0.0.1:8760` | Your other hosts' workers, through the Tailscale plugin or your own TLS proxy | `vendetta coordinator setup` |
| Voice calls' provider: `/voice` | `127.0.0.1:8749` | ElevenLabs, from the internet, through Funnel on port 8443 or your own proxy | `[plugins.app.voice]`, `[plugins.tailscale] public` |

With no `[plugins.app]`, web client, `[plugins.webhooks]`, coordinator, or voice calls, nothing listens on a TCP port. Only plugins named in `[plugins.tailscale] public` are published on the internet; see [Public paths](/running/plugins/#public-paths).

## Devices

```sh
vendetta app devices    # list paired devices
vendetta app revoke ID  # disconnect one; its connections close within seconds
```

Up to 16 devices can be paired. Each browser and each phone is its own device. Revoke a lost one at once.

## Webhooks from outside

Webhooks are separate from the apps and usually need to be reachable by a service on the internet. [Webhooks](/using/webhooks/) covers exposing that port and signing its requests.
