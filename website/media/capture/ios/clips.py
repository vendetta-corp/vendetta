# The clips' scripts, read by clip.py. Coordinates are points on an iPhone 17 Pro (402 x 874).

# The hero film's take: the agent works, asks, Redis is tapped, it works on.
ASK = """
until Master
wait 10
openurl vendetta://topic/t-question
until {said}
wait 1
state {before}
until {option}
wait 2
mark asked
state {asked}
mark tapped
mark answered 0.15
tapat {option}
until You answered
wait 3
state 1.6
until {then}
wait 2
state {after}
"""
clip("question-arrives", "dev-hero", ASK.format(before=2.3, asked=4.4, after=3.6, said="three times the configured rate", option="Redis", then="sliding window"), poster=1)
clip("question-buttons", "dev-ask", ASK.format(before=2.0, asked=3.8, after=3.6, said="audit_log", option="Drop it", then="foreign key in one migration"), poster=1)

clip("approval", "dev", """
until Master
wait 10
openurl vendetta://topic/t-approval
until approval-Deny
wait 2
state 3.5
tapat Allow once
gone Allow once
wait 3
state 1.8
until 48,210 sessions
wait 2
state 4.0
""")
clip("listen", "dev", """
until Master
wait 10
openurl vendetta://topic/t-review
until Webhook retries
wait 2
state 2.0
holdid message-{id 9 2.5} 2
until Listen
wait 1
state 1.5
tapat Listen
until listen-bar
gone Preparing the voice
wait 3
state 2.5
wait 3
state 2.5
""", env={"MUX_NARRATION": os.path.join(ASSETS, "listen.mp3")}, poster=2)
clip("marks-video", "video-review", """
until Teaser cut
wait 10
openurl vendetta://topic/t-media
until video-expand
wait 1
tapid video-expand
until viewer-mark
wait 3
state 1.8
tapid viewer-mark
until marks-cues-toggle
wait 12
tapid marks-cues-toggle
wait 3
state 1.2
tap 319 600
wait 12
state 1.2
drag 150 280 352 322 1
until Wrong logo here
wait 3
state 2.6
tap 170 600
wait 3
tapid marks-in
wait 2
state 1.0
tap 271 600
wait 3
tapid marks-out
until Cut this in half
wait 2
state 3.2
""", env=dict(MEDIA, CAPTURE_NOTES="Wrong logo here|Cut this in half"), poster=3)
clip("screen-iphone", "dev-ask", """
until Nightly dependency audit
wait 2
state 3.5
until Drop sessions_old
wait 3
state 5.5
""", poster=1)

# A real recording: the mic is held with a spoken file as the microphone (ISIM_AUDIO_INPUT).
clip("voice-note", "dev-voice", """
until Master
wait 10
openurl vendetta://topic/t-checkout
until reaches production
wait 2
state 3.5
holdid record 1
wait 2
tapid alert-Allow
wait 2
holdid record 4
# No state while it sends: the simulator's haptic ring and an unloaded play glyph are on screen then.
until off by default, and the old one stays
wait 5
state 5.5
""", env={"ISIM_AUDIO_INPUT": os.path.join(ASSETS, "voice-mara-flag.wav")}, poster=1)
clip("cue-sheet", "video-review", """
until Teaser cut
wait 10
openurl vendetta://topic/t-media
until video-expand
wait 1
tapid video-expand
until viewer-mark
wait 2
tapid viewer-mark
until Suggest a change to cue 1
wait 12
state 4.0
tapat Suggest a change to cue 1
until Add at play head
wait 1
state 4.5
""", env=MEDIA)
clip("new-agent", "dev", """
until new-chat-provider
until atlas-api
wait 2
state 4.0
tapid new-chat-provider
until OpenCode
wait 1
state 4.0
""", env={"CAPTURE_NO_KEYBOARD": "1", "MUX_NEW_AGENT": "atlas-api", "MUX_NEW_AGENT_DRAFT": "Add_pagination_to_/v2/invoices,_50_a_page,_newest_first."})
