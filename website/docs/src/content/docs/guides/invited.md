---
title: You've been invited
description: How to open Vendetta on your phone when someone has invited you, and what you can do there.
---

Someone you know runs Vendetta on their computer and has invited you. This page gets
you in and shows you around. You need a phone, or a computer with a browser.

They should have sent you two things: a **pairing code**, and either a QR code or a
**web address**.

:::::path
### Join their network

Their computer is private, so your phone has to be allowed to reach it. They will
send you a Tailscale invitation. Install the Tailscale app, sign in, and accept it.
You do this once.

### Open Vendetta and enter the code

::::tabs
:::tab[iPhone]
Install Vendetta from the TestFlight link on
[vendetta.sh/install](https://vendetta.sh/install) and open it. TestFlight is Apple's
app for installing apps like this one; the link walks you through it.

Tap **Scan pairing code** and point the camera at the QR code they sent.

With no QR code, type the code under **Or enter it**. Then open **Server** and type
the web address they sent, without the `https://` at its start.
:::
:::tab[Any other phone or a computer]
Open the web address in your browser. The page says **Pair with Vendetta**. Type the
code into **Pairing code or link** and press **Pair**.
:::
::::

A code works once and runs out after ten minutes. If yours has run out, ask for a new
one.
:::::

## What you see

A list of chats, grouped by project. Each chat is an agent: an AI assistant that works
on their computer. A project someone shared with you carries their name.

A chat shows one of three things: the agent is working, it needs you, or it is idle.

## Talk to it

Open a chat and type. You can also:

- hold the microphone and talk, then let go to send;
- attach a photo;
- on an iPhone, share a photo from Photos to Vendetta and pick the chat.

If there is no microphone, voice isn't set up on their computer. Type your message.

## Answer when it asks

When the agent needs a decision, the chat shows a card with choices. Tap one. To
answer in your own words, choose **Other / custom** and type it, or reply to the
card. A message you send while it asks waits until you answer.

::clip{slug=question-buttons-web}

## Start something new

Tap **New Agent**, pick a project, write what it should do, and tap **Start**.

## Pages

Sometimes the answer is a small page: a checklist, a comparison, a form. It opens in
the chat. Choose **Pin to chat** to keep one you use often at the top.

What you tick on a page is saved for you. Other people don't see your ticks, so tell
the agent what you did.

## Write to a person instead of the agent

In a shared chat, mention the person with `@` and their name. Only people see that
message; the agent doesn't.

## When it says Offline

Their computer is off, asleep, or out of reach. Tap the bar to try again. A message
that says **Offline. Not sent.** has a **Retry** button; nothing is sent again by
itself.

## What you can't do

- **Stop, delete, or rename an agent** in a project shared with you. Ask the person
  who shared it.
- **Get a timer or an alarm from an agent.** An agent here can't ring your phone.

To leave a shared project, choose **Leave** in its menu.

## More, if you want it

The app starts in Simple. **Settings** has one switch, **Advanced**, that adds
history, schedules, and model choices. You never need it.
