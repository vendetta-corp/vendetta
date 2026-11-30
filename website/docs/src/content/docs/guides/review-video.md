---
title: Review an agent's video from your phone
description: Play an agent's cut in the chat, mark frames, segments, wording, and sounds, and send the notes back in one reply.
---

This guide is for reviewing a video an agent made without sitting at the computer.
You watch the cut in the chat, point at what is wrong with :term[marks]{id=mark}, and
the agent gets numbered notes it can act on.

The examples follow Lena, who has an agent cut a 40-second film in her project
`launch-film`. Everything here works the same in the iPhone app and the web client.

::clip{slug=marks-video-web}

## Review a cut

::::path
### Ask for the cut

Open the agent's chat, hold the microphone, and say what you want; release to send.
Slide left to cancel, or slide up to lock and keep talking. The transcript shows under
the waveform once the agent has the note.

> A 40-second cut from the screen recordings in `footage/`, with a voice-over.

While the agent works, the :term[working line] above the message box shows how long
it has been at it, the tool call running now, and its todo list, such as `todo 4/6`
with the current step. Tap the line for the whole plan.

### Watch it

The video arrives as a message with its first frame and length. Alone in its message,
it plays in place. The full-screen button opens the viewer, which has:

- a filmstrip to scrub;
- **Previous frame** and **Next frame**, which repeat while held;
- **Speed**: 0.25×, 0.5×, 1×, 1.5×, 2×;
- **Captions**, when the agent sent text tracks.

### Mark a frame

In the viewer, tap **Mark**. The player pauses and the Marks editor opens on the frame
you were on.

Choose **Box** or **Highlight** and draw on the frame, here around a wrong logo. Then
write the note under it, or hold the microphone and say it: "wrong logo here".

### Mark a stretch

Scrub to where the slow part starts and tap **In**. Scrub to where it ends and tap
**Out**. Give the segment its note: "cut this in half".

**Frame** marks a single moment with no drawing on it.

### Change the wording

When the agent sends its narration and on-screen text as :term[tracks]{id=track}, the
editor lists them under **Cues**, each line with a small frame from where it starts. With more than one
track, **Track** switches between them.

::clip{slug=cue-sheet-web}

Open a cue's menu to:

- **Change** it to your exact wording;
- **Remove** it;
- **Add after**, or **Add at play head**, for a new line;
- leave a **Note** on it.

The editor shows how long your new wording takes to say against the cue's length.

### Mark a sound

An audio file in the chat has its own **Mark** button. On its waveform, **Time** marks
one moment and **In** and **Out** mark a stretch. A note on a sound effect names the
exact file it is about.

### Send the marks

Tap **Send**. Add a message if you like, typed or spoken, and send. One reply carries
up to 20 marks, numbered across everything you marked.

The agent gets each mark's time or segment, where on the frame it is, and your note,
with a picture per marked frame showing the numbers. For a cue it gets the current text
and your suggested text. If the send fails, the draft stays and **Retry** sends it
whole.

### Check the next cut

The agent sends a new render as a new message. The earlier cut stays in the chat as
you saw it, so you can compare the two.
::::

## What the agent needs

- **To render:** whatever it uses on your computer, such as `ffmpeg`. Vendetta plays
  files; it doesn't make them.
- **A video file:** MP4, MOV, WebM, MKV, or AVI, linked in its final reply. The app
  converts one that isn't H.264 or HEVC with AAC, with `ffmpeg` installed.
- **Text tracks for the Cues list:** SRT or WebVTT files named after the video, such as
  `intro.narration.srt` and `intro.onscreen.srt`, linked next to it. A video takes up
  to 6 tracks.

The `vendetta` skill, which `install.sh` installs for your agents, tells them all of
this.

## Limits

A video holds up to 256 MiB, and one reply carries up to 20 marks.
[Marks](/using/marks/#limits) lists the limits on what you send, and
[Agent skills](/building/agent-skills/#media-in-a-reply) the limits on what an agent
sends.

A video you have played once is kept on the device, so it plays again without loading.

:::note
Videos and audio from an agent in a [container project](/running/machines/) are not
attached; the chat shows them as links. Run video work in a project outside a
container.
:::

Spoken notes need [transcription](/using/voice/) on the computer. Without it the
microphone is unavailable and you type the notes.
