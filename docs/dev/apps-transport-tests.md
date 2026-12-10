# Apps: transport tests

What changes to the app transport (`plugins/app`) run beside its unit tests, from
[Apps](apps.md). Each pairs with the real plugin on owned state.

The plugin's tests in `plugins/app/src/app_server/tests/` run the whole plugin in process
against a stand-in worker on a control socket (`plugin.rs`): pairing and the transport,
`agents create` with photos and documents (`starting.rs`), Live Activities against a loopback
APNs, Web Push, media serving to slow and cut readers, jobs, person notes, sandbox chats, and
voice calls. `python3 tests/app_transport.py` (nightly) keeps the worker-side parts: options and
models, history, stop, delete and keep, teams, alerts and timers through the CLI, project
colours, rename.
App media or marks changes also run `python3 tests/app_media.py`, which has real OMP on
synthetic loopback model traffic link a photo, a video, audio files, and a video's subtitle
tracks, streams their ranges, sends marks and cue suggestions and checks the exact prompt, and
checks the history copies after a restart;
then spoken marks through a stand-in `[plugins.speech.transcription] command`, a failing and a slow clip.
Changes to how a message resumes an exited conversation also run `python3 tests/app_resume.py`,
which stops real OMP through the app and sends its chat a message: the exact conversation
resumes in the same chat, the model gets it once, and the reply arrives, on synthetic loopback
model traffic.
Mute or reference changes in messaging also run `python3 tests/app_mute_references.py`,
which mutes real OMP through the CLI, the app, and `/mute`, and checks a long reply's
anchor live and in history, with an isolated model configuration and loopback model.
