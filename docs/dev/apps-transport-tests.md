# Apps: transport tests

What changes to the app transport (`plugins/app`) run beside its unit tests, from
[Apps](apps.md). Each pairs with the real plugin on owned state.

App transport changes also run `python3 tests/app_transport.py`, which pairs with and
talks to the real plugin's loopback endpoint on owned state.
Changes to an app's `agents create` with photos or voice also run
`python3 tests/app_create_attachments.py`, which has an owned worker and the real plugin start a
fixture agent with a captioned photo and checks the agent gets both, and that refused
attachments start nothing.
Live Activity changes also run `python3 tests/app_live_activity.py`, which pairs with the real
plugin against a stand-in worker and a stand-in APNs on loopback and checks each start, update,
and end push.
Web Push changes also run `python3 tests/web_push.py`, which pairs with the real plugin
against a stand-in worker and a stand-in push service on loopback, and decrypts and checks
each push with WebCrypto in Bun (`tests/web_push_browser.ts`).
App media or marks changes also run `python3 tests/app_media.py`, which has real OMP on
synthetic loopback model traffic link a photo, a video, audio files, and a video's subtitle
tracks, streams their ranges, sends marks and cue suggestions and checks the exact prompt, and
checks the history copies after a restart;
then spoken marks through a stand-in `[plugins.speech.transcription] command`, a failing and a slow clip.
Media serving changes also run `python3 tests/app_media_link.py`, which streams an 8 MiB
owner photo from the real plugin to readers that pause, through a throttling relay that cuts
connections, and in a burst of 20 at once, and checks every byte arrives.
Job changes in messaging also run `python3 tests/app_jobs.py`, which has the real plugin carry a
stand-in worker's just-started `instance_add` to a device, listed and through its events.
Messaging changes for sandboxes also run `python3 tests/app_sandbox.py`, which runs
the real plugin against a stand-in worker listing a sandbox agent. With Docker, also run
`python3 tests/app_sandbox_live.py`, which pairs a device with an owned worker linking an owned
sandbox (as `tests/sandboxes.py` builds it) and checks a chat, reply, image, `/photo`, page, and a
refused and a resuming prompt.
Changes to how a message resumes an exited conversation also run `python3 tests/app_resume.py`,
which stops real OMP through the app and sends its chat a message: the exact conversation
resumes in the same chat, the model gets it once, and the reply arrives, on synthetic loopback
model traffic.
Mute or reference changes in messaging also run `python3 tests/app_mute_references.py`,
which mutes real OMP through the CLI, the app, and `/mute`, and checks a long reply's
anchor live and in history, with an isolated model configuration and loopback model.
