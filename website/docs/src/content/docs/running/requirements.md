---
title: Requirements and platforms
description: What Vendetta runs on, what each feature needs installed, and what each provider supports.
---

What to have on the host your agents run on before you install. The clients (a browser, an iPhone, Telegram, Discord) need nothing installed on that host beyond what is listed here.

## The minimum

- Linux, or macOS 13 or newer.
- A stable [Rust toolchain](https://rustup.rs). Vendetta is built from source by `install.sh`.
- At least one :term[provider] from the [table below](#providers), installed and logged in. Vendetta brings no agent of its own.

On Linux the build also needs a C toolchain, pkg-config, clang, and the ALSA and PipeWire development files.

Then follow [Install](/start/install/).

## What each feature needs

| For | You need |
| --- | --- |
| Panes, live previews, and agents Vendetta starts in tmux | tmux 3.3 or newer; 3.5 or newer for `extended-keys-format`. Tested with 3.5a and 3.8. On macOS, tmux from Homebrew. |
| Kitty as the terminal | Kitty with a remote-control socket (`listen_on` in `kitty.conf`). See [Terminals](/running/terminals/). |
| The web client | [Bun](https://bun.sh), Rust's `wasm32-unknown-unknown` target, and `wasm-bindgen-cli` at the version `crates/kit/Cargo.toml` pins, at install time. `wasm-opt` from binaryen makes it smaller. Without Bun or `wasm-bindgen`, `install.sh` skips the web client and says so. |
| Reaching the apps away from the host | A private address for the app port: a tailnet or your own reverse proxy. See [Publish the apps privately](/running/publish/). |
| A QR code when pairing | `qrencode`. Without it, pairing prints a link and a code. |
| iPhone push and Live Activities | An app build signed by your own team, its APNs key in `[plugins.app.apns]`, and `curl` with HTTP/2. See [The iPhone app](/running/iphone-app/#push-notifications). |
| Voice notes and dictation | A transcription provider in `[plugins.speech.transcription]`: a local command or a service. `ffmpeg` 6.0 or newer converts recordings that are not 16-bit mono WAV; `install.sh` installs it. Without it, those are refused, naming the host that lacks it. See [Voice](/using/voice/). |
| Voice calls with agents | An ElevenLabs API key, a Claude login for the call's brain, and an internet-facing path back to the host: Tailscale Funnel through `[plugins.tailscale] public`, or your own proxy. See [Voice calls](/using/voice/#voice-calls). |
| Replies read in a voice of your choice | `[plugins.speech.narration]`. Without it, the apps read with the device's own voice. |
| The desktop HUD | Hyprland with GTK 4.20 and gtk4-layer-shell 1.3 or newer (from a release, also glibc 2.42), or macOS with the Vendetta app. |
| Desktop dictation | On Hyprland: the HUD's requirements, `hyprctl` with the Lua API, and `wl-copy`. On macOS: the Vendetta app. |
| Desktop-wide shortcuts | Hyprland with its Lua config, or macOS with the Vendetta app. |
| Desktop notifications | `[plugins.desktop-alerts]`. On Linux, `notify-send` and a notification daemon. On macOS, Notification Center. |
| `vendetta://` links that open an agent | `xdg-mime`, on Linux. |
| The scheduler from login | A systemd user manager on Linux; launchd on macOS. See [Run at login](/running/run-at-login/). |
| Sandboxes | Docker or Podman. See [Sandboxes](/running/sandboxes/). |
| Sandboxes and hosts in a VM | A writable `/dev/kvm` and `passt`, plus libvirt with QEMU for a full VM or Cloud Hypervisor for a micro VM. See [Hosts](/running/hosts/). |
| Sandboxes on an SSH host | SSH to it with a known SSH key for the host, and Docker or Podman there. See [On another host](/running/sandboxes/#on-another-host). |
| Several hosts as one | Vendetta on each, and one always-on host for the coordinator, reachable over TLS: a tailnet or your own proxy. See [Coordinator](/running/coordinator/). |
| People | Rootless Podman and `loginctl enable-linger`. See [People](/running/people/). |
| Icons | A Nerd Font, optional. Every glyph has a text fallback. |

## Linux and macOS

| | Linux | macOS 13+ |
| --- | --- | --- |
| Worker, scheduler, chooser, app endpoint | Yes | Yes |
| tmux as the terminal | Yes | Yes, with tmux from Homebrew |
| Worker and scheduler from login | Scheduler by `install.sh`; the worker with a unit you enable | Both by `install.sh`, through launchd |
| Claude Code, Codex, Antigravity CLI state | Yes | Yes |
| omp and OpenCode state | Yes | No. Their integrations read `/proc`, so those agents report no state. |
| Desktop HUD | Hyprland | Drawn by the Vendetta app |
| Kitty HUD | Hyprland | No |
| Dictation | Hyprland: sends to the focused agent, or pastes | The Vendetta app: always pastes, never sends to an agent |
| Desktop-wide shortcuts | Hyprland | While the Vendetta app runs |
| Sockets | Under `XDG_RUNTIME_DIR` | In `~/.local/state`, as macOS has no `XDG_RUNTIME_DIR` |

## Providers

| Provider | Version | Live state from | Replies in chat | Questions as buttons | Started and resumed by Vendetta |
| --- | --- | --- | --- | --- | --- |
| Claude Code | 2.1.326 or newer | Its native Mod | From its transcript | Yes | Yes |
| Codex | | Hooks, or its rollout files | From its transcript | No | Yes |
| omp | 18.1.14 or newer for questions | Extension | From its transcript | Yes | Yes |
| OpenCode | v2 SDK APIs for questions | Plugin | Terminal snapshot | Yes | Yes |
| Antigravity CLI | | Hooks and its transcript | From its transcript | Yes, in tmux | Yes |

Notes by platform and setup:

- **macOS:** omp and OpenCode agents are found but report no state.
- **Without tmux or Kitty:** Claude Code, omp, and OpenCode still take prompts, questions, and interrupts through their own integrations. Prompts to Codex and Antigravity CLI are typed into a terminal, so they need a terminal.
- **Approvals from the apps:** Claude Code's and omp's permission dialogs show as a card with Allow once and Deny; Antigravity CLI's permission prompt shows as a card with its own options, in tmux. Other providers' approvals, a Claude subagent's, and omp's while it has more than one open, are answered at the terminal.
- **:term[Sandboxes]{id=sandbox}** run Claude Code and omp only, and have no Master.
- **OpenCode with `opencode attach`:** the plugin runs in the server, so that pane shows as a process only.

## Clients

| Client | Needs |
| --- | --- |
| Chooser and overview | A terminal. Compact layout down to 20×6. |
| Web client | A current browser that reaches the app address over HTTPS. |
| iPhone and iPad app | iOS 17 or newer. |
| Telegram | A bot token and your user ID. See [Telegram and Discord](/using/messaging/). |
| Discord | A bot, a private category, and a control channel. |
