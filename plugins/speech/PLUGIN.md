---
title: Speech
summary: Voice notes as text, and replies read aloud
category: Voice
platforms: linux, macos
requires: A transcription and a voice provider, local or hosted
media: voice-note, listen
docs: using/voice#transcription
turn-on: `[plugins.speech]`, with its `transcription` and `narration` tables
---

Turns voice notes from the apps, Telegram, and Discord into prompts, and gives dictation its words. It also reads replies aloud in the apps. Transcription runs a local program such as whisper.cpp, or ElevenLabs or your ChatGPT login; reading aloud runs a local voice such as Piper, or ElevenLabs.
