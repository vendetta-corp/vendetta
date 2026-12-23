---
title: Voice mode and Listen
description: Have a reply read aloud with Listen, hold a hands-free conversation with an agent in voice mode, talk its work over in a voice call, or run your agents through the Master in command mode, in the web client and the iPhone app.
---

Ways to hear your agents in the apps, for anyone using the web client or the iPhone app. **Listen** reads one reply aloud. **Voice mode** is a spoken conversation: you talk, it sends when you pause, reads the reply, and listens again. Where the admin set up [voice calls](#voice-calls), voice mode on the admin's devices is a real-time call instead.

For :term[voice notes]{id=voice-note}, transcription setup, and :term[dictation] at the desk, see [Voice](/using/voice/).

::clip{slug=listen-web}

## Listen to a reply

| | Where |
| --- | --- |
| Web client | Hover a reply and press the speaker button, **Listen**, or pick **Listen** from the reply's menu |
| iPhone | Touch and hold a reply, then **Listen** |

Reading starts after the first piece is ready, so a long reply does not wait for the whole of it. Listen is there in Simple and Advanced alike.

### What is read

Listen reads the prose of a reply and leaves out what does not work spoken:

- code blocks, tables, quotes, and tool-call lines are skipped;
- thinking is never read;
- a link is read as its text, and a bare address as the word "link".

A reply with nothing left to read says so on iPhone: "Nothing to read aloud".

### The player

A bar titled **Reading aloud** shows in the reply's chat, with a line of the text being read.

| Control | Does |
| --- | --- |
| **Play** / **Pause** | Pauses and goes on |
| **Back 15 seconds**, **Forward 15 seconds** | Skip within the reading |
| The scrubber | Shows elapsed and remaining time; drag to move |
| Speed | Cycles 1×, 1.25×, 1.5×, 2×. The device remembers it. |
| **Stop** | Ends the reading and closes the bar |

The scrubber and the 15-second skips need the server's voice. With the device's own voice, the back button becomes **From the start** and forward is off.

Listen reads one reply and stops. It keeps playing if you open another chat; the bar stays in the chat it belongs to. One sound plays at a time: starting another reading, a video, or voice mode stops it.

### Which voice reads

There is no voice picker in the apps. The :term[admin] chooses:

- With `[plugins.speech.narration]` set on the host, replies are read in that voice: a local program such as Piper, or an ElevenLabs voice. Each device caches what it has played, so a replay is instant.
- Without it, the device reads with its own voice. The iPhone picks its best installed voice for the reply's language; the browser picks a voice for its language, or a Cyrillic one for mostly Cyrillic text.

If the server's voice fails or a reply is over its limit, the device's voice reads instead, with no message.

### A rewrite for listening

The admin can have a small model rewrite each reply for the ear before it is read. Nothing in the apps turns it on or off. When the rewrite fails before anything was heard, the reply's own prose is read. [Reading aloud](/using/voice/#reading-aloud) has the setting, `[plugins.app.narration.rewrite]`.

## Voice mode

Voice mode needs [transcription](/using/voice/#transcription) set up on the host, or [voice calls](#voice-calls) for the admin; without either, its buttons are not shown.

### Start it

| | Where |
| --- | --- |
| Web client | **Voice mode**, the waveform in the message box, or in the chat's menu |
| iPhone | **Voice**, the waveform in the message box, or **Voice mode** in the chat's menu |

A panel replaces the message box: an orb that moves with your voice, a status line, and a hint.

### Talk

| The panel says | What is happening |
| --- | --- |
| **Speak now** | It is listening and has not heard you yet |
| **Listening** | It hears you. Pause when you are done; it sends by itself. |
| **Sending** | What you said goes to the agent as a voice note |
| **The agent is working** | It waits for the reply |
| **The agent is speaking** | It reads the reply, then listens again |
| **Paused** | The microphone didn't start: it is not allowed, or a call has it. Replies are still read. |
| **Muted** (iPhone) | A phone call or Siri has the microphone. It goes on when they end; what you had finished saying is still sent. |
| **The agent needs you on screen** | See [below](#when-the-agent-asks-something) |

- It sends once you stop: on the iPhone 0.8 seconds after its speech recognition hears your last word, elsewhere after about 1.4 seconds of quiet, judged against the room's background noise. Noise alone sends nothing. **Send now** sends at once.
- One turn of speech is sent after 90 seconds even if you have not paused.
- What you say arrives as a voice note with its transcript, like any other.
- Every final reply the agent gives in that chat is read. If the agent is still working after a reply, voice mode waits for the next one; once the agent stops, it listens again.

### Keep going in another chat

Voice mode stays with its chat while you look elsewhere. In another chat a small pill shows the chat's name and what voice mode is doing; on other screens the panel floats. On iPhone, tap the name to go back to the chat.

### End it

- Press the close button, **End voice mode**.
- Drag the panel down.
- In the web client, press <kbd>Esc</kbd>.

### When the agent asks something

Voice mode does not answer questions or approvals for you.

| The agent | Voice mode says | Then |
| --- | --- | --- |
| Asks a question | "The agent has a question for you on screen." | Shows **The agent needs you on screen** |
| Needs an approval | "The agent needs your approval in its terminal." | Shows **The agent needs you on screen** |

Answer the card in the chat (or the approval where it is asked). Until then voice mode does not listen or read. Once it is answered, voice mode goes on: it waits while the agent works, and listens when the agent is done.

A question you leave open in the agent's terminal still needs you there. If the agent stops or exits without a reply, voice mode goes back to listening.

## Voice calls

A voice call talks an agent's work over with you in real time. The voice knows the agent's recent prompts and replies, its plan, its progress, and its open question, and answers from that. It reads no files. Setup and privacy: [Voice calls](/using/voice/#voice-calls).

It starts from the same buttons as voice mode, and the panel replaces the message box.

| The panel says | What is happening |
| --- | --- |
| **Connecting** | The call is starting. Allow the microphone if asked. |
| **Listening** | Talk any time. While the agent works, ask how it is going. |
| **Thinking** | It is working out what to say |
| **Speaking** | It talks. Talk over it to cut in. |
| **Muted** | It does not hear you. It still speaks. |

- It sends the agent work only when you ask, or when you agree to what it proposed. What it sends shows in the chat labelled **Voice**.
- While the agent works it tells you how it is going when there is news, and it speaks up when the agent finishes or asks something.
- "Stop it" stops the agent's turn. Approvals are never given by voice.
- Say another agent's name, or "Master", or pick one under **Talk To** (iPhone), to talk about that agent.
- **Mute** stops it hearing you. **End**, the close button, dragging the panel down, or <kbd>Esc</kbd> in the web client ends the call.

In another chat the call shows as a small bar with its state, Mute, and End; tap the name to go back. One call runs at a time, and a dropped connection ends it.

## Talk to Master

**Talk to Master** starts voice mode with the Master's chat, without leaving the screen you are on.

| | Where |
| --- | --- |
| Web client | **Talk to Master** in <kbd>Ctrl</kbd>+<kbd>K</kbd>, or <kbd>V</kbd> ([keys](/using/search-keyboard/#go-to)); on a phone, **Voice** in the tab bar |
| iPhone | **Voice** in the tab bar |

It needs transcription, as voice mode does, and is hidden in Simple. See [Master, managers, teams](/using/master/) for what the Master can do.

## Command mode

Command mode is an open line to the Master: you talk, it answers aloud, and between your turns it tells you what your agents did. It needs a [Master](/using/master/) and transcription on the host.

| | Where |
| --- | --- |
| Web client | **Command mode** in <kbd>Ctrl</kbd>+<kbd>K</kbd>, or <kbd>K</kbd>; on a phone, in **More** |
| iPhone | **Command mode** in **More** |

While any device is in command mode, the worker sends the Master the command feed: the questions, approvals, errors, finished turns, and exits of agents that would alert you, managers' own turns, and every agent's approvals. Questions, approvals, and errors arrive within seconds, finished turns about a minute later, grouped. The Master says what needs you, after a short tone and never over you; that device's other notifications stay silent meanwhile. Your words reach the Master marked as heard aloud, with the agent you have open, so "tell it…" means that one, and "what's new?" hears everything still pending.

The screen shows the Master's latest reply large and earlier ones smaller above. Each agent the reply names on a line of its own is a live row (state, project, what it does now); open one to see its chat beside the Master, with its own message box. **Master's chat** ends command mode and opens the Master's own chat.

| The line says | What is happening |
| --- | --- |
| **Listening** | It hears you |
| **Thinking** | The Master works on its answer; a quiet tick plays every few seconds |
| **Speaking** | It reads the reply; talk over it to take your turn |
| **Muted** | Nothing is heard or sent; replies wait and are read when you unmute |

### Questions and approvals

Every open question and approval the feed covers shows as a card pinned at the top until answered, with **Open** for its chat. A new one plays a tone and is read at once, after you finish speaking. An approval card has **Allow once** and **Deny** (<kbd>A</kbd> and <kbd>D</kbd> for the agent open beside the Master, else for the only one waiting). Say "allow" or "deny": the app reads it back ("Allowing Bash: git push… for Release notes") and sends your answer 3 seconds later unless you say "cancel" or "stop", or press **Cancel**. With several waiting, say the agent's name; when one agent has several, no word or key picks among them: press the answer on the card. "Allow" answers a request that you could see, or that had been read to you whole, as you began to speak; any other comes to the screen first, and you say it again. One that can't be shown whole has **Open** instead: allow it in its chat. The Master never answers approvals. **Back to call** sets the waiting cards aside until a new one comes; on the iPhone a question or approval takes the screen with its answers.

### Words it handles itself

Said on their own, these never reach the Master: mute, unmute, repeat, stop (ends the reading, or the Master's turn while it thinks, and takes back an "allow" or "deny" not yet sent), end, cancel, allow, deny. Everything else, "what's new" included, goes to the Master. The device recognises them with its own speech recognition; without it, Vendetta transcribes anything up to 6 seconds long first.

### Ending it

**End**, saying "end", <kbd>Esc</kbd> in the web client, or a swipe down on the iPhone ends command mode, back where you were. On the iPhone a Live Activity shows the line's state and the Master's last line with Mute, Repeat, and End, so it works from the lock screen; swiping it away in the background ends command mode. Talking over the Master uses echo cancellation: **Settings → Talk Over Replies** on the iPhone, `vendetta.voiceBargeIn` set to `false` in the browser's storage, turns it off.

## Limits

| | Limit |
| --- | --- |
| One reading | 20,000 characters of read text; longer replies fall back to the device's voice |
| One piece of a reading | 4,500 characters |
| Speeds | 1×, 1.25×, 1.5×, 2× |
| One spoken turn in voice mode | 90 seconds |
| Quiet before a turn is sent | 0.8 seconds on the iPhone with speech recognition, else about 1.4 seconds |
| A reading for a person through the admin's voice | 40,000 characters, two readings open at once |
| One voice call | 60 minutes, or the admin's `max_minutes` |
