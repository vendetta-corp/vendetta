# The clips' scripts, read by clip.py. Coordinates are points on an iPhone 17 Pro (402 x 874).

# The hero film's take: the agent works, asks, Redis is tapped, it works on.
ASK = """
wait 3
openurl vendetta://topic/t-question
wait 5
state {before}
wait 14
mark asked
state {asked}
mark tapped
mark answered 0.15
tap {tap}
wait 3
# The simulator's chat does not follow new messages down; opening it again shows its end.
tapid isim-nav-back
wait 2
openurl vendetta://topic/t-question
wait 4
state 1.6
wait 10
tapid isim-nav-back
wait 2
openurl vendetta://topic/t-question
wait 4
state {after}
"""
# tapid finds no `option-1` in the simulator's tree (it has option-2 and option-3), so the first option is tapped by place.
clip("question-arrives", "dev-hero", ASK.format(before=2.3, asked=4.4, after=3.6, tap="120 458"), poster=1)
clip("question-buttons", "dev-ask", ASK.format(before=2.0, asked=3.8, after=3.6, tap="120 540"), poster=1)

clip("approval", "dev", """
wait 3
openurl vendetta://topic/t-approval
wait 4
state 3.5
tap 104 659
wait 3
state 1.8
wait 8
state 4.0
""")
clip("working-line", "dev", """
wait 3
openurl vendetta://topic/t-running
wait 4
tapid working-bar
wait 2
state 3.0
tapid working-bar
wait 2
state 6.0
""", poster=1)
clip("listen", "dev", """
wait 3
openurl vendetta://topic/t-review
wait 6
state 2.0
holdid message-{id 9 2.5} 1
wait 3
state 1.5
tap 60 416
wait 3
state 2.5
wait 3
state 2.5
""", env={"MUX_NARRATION": os.path.join(ASSETS, "listen.mp3")}, poster=2)
clip("marks-video", "video-review", """
wait 3
openurl vendetta://topic/t-media
wait 5
tapid video-expand
wait 4
state 1.8
tapid viewer-mark
wait 5
tapid marks-cues-toggle
wait 3
state 1.2
tap 319 600
wait 4
state 1.2
drag 150 280 352 322 1
wait 6
state 2.6
tap 170 600
wait 3
tapid marks-in
wait 2
state 1.0
tap 271 600
wait 3
tapid marks-out
wait 3
state 3.2
""", env=dict(MEDIA, CAPTURE_NOTES="Wrong logo here|Cut this in half"), poster=3)
clip("share-project", "friends-share", """
wait 3
openurl vendetta://project/trail-maps
wait 4
state 2.0
tapid project-actions
wait 2
state 1.4
tap 183 168
wait 4
state 1.8
tap 318 182
wait 2
state 1.2
tap 188 268
wait 2
# Share itself is not shown: neither a tap on it nor its identifier got an answer from the mock.
state 3.6
""", env={"MUX_SHARING": "1"}, poster=4)
clip("simple-advanced", "dev", """
wait 4
state 3.0
openurl vendetta://settings
wait 3
state 1.8
tapid advanced-mode
wait 3
state 1.6
tapid isim-nav-back
wait 3
state 4.0
""", env={"MUX_SIMPLE": "1"})
clip("screen-iphone", "dev-ask", """
wait 5
state 3.5
wait 13
state 5.5
""", poster=1)

# A real recording: the mic is held with a spoken file as the microphone (ISIM_AUDIO_INPUT).
clip("voice-note", "dev-voice", """
wait 3
openurl vendetta://topic/t-checkout
wait 5
state 3.5
holdid record 1
wait 2
tapid alert-Allow
wait 2
holdid record 4
# No state while it sends: the simulator's haptic ring and an unloaded play glyph are on screen then.
wait 13
state 5.5
""", env={"ISIM_AUDIO_INPUT": os.path.join(ASSETS, "voice-mara-flag.wav")}, poster=1)
clip("cue-sheet", "video-review", """
wait 3
openurl vendetta://topic/t-media
wait 5
tapid video-expand
wait 4
tapid viewer-mark
wait 5
state 4.0
tapid cue-menu-1
wait 3
state 4.5
""", env=MEDIA)
clip("new-agent", "dev", """
wait 4
tapid new-agent
wait 4
state 4.0
tapid new-chat-provider
wait 3
state 4.0
""", env={"CAPTURE_NO_KEYBOARD": "1", "CAPTURE_DRAFT": "Add pagination to /v2/invoices, 50 a page, newest first."})
