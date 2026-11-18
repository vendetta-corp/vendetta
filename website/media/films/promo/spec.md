# Promo: design spec

## Look, from the product

| | Value | Source |
| --- | --- | --- |
| Type | IBM Plex Sans 400/500 for words; JetBrains Mono 400 only for commands and figures | `shared/fonts`, `--font-body`, `--font-mono` |
| Captions | Plex Sans 500, 60 px, tracking −0.015em, one line | Quiet type scale, enlarged for video |
| Stage | `#0b0b0d` under paper `#171719`; hairlines `#262628`, `#3a3a3c` | `--q-paper`, `--q-rule`, `--color-terminal` |
| Ink | `#eeeeef`, secondary `#a4a4a6` | `--q-ink`, `--q-ink-2` |
| Day paper | `#fbfbfc` with ink `#151619`, for the opening only | Day tokens |
| Chroma | Only the four state tones and the logo's cursor red | `--tone-live/ready/ask/alarm`, `shared/logo.svg` |
| Radius | 4, 6, 8 px on anything drawn; device slabs follow the captures | `--radius-*` |
| Materials | Flat surfaces, 1 px hairlines, one soft shadow under a lifted object. Light is neutral white; no coloured glows, no gradients on type |

The opening stands on Day paper so the dark interface reads through the headline's letters; the plunge through them lands in the night interface, where the rest of the film stays.

## Motion

Between "professional" and "bold": the product is calm and exact, the film is a launch.

| Token | Value |
| --- | --- |
| Curves | The product's `--ease-out` (0.16, 1, 0.3, 1) and `--ease-in-out` (0.65, 0, 0.35, 1) |
| Durations | 6 / 12 / 20 / 36 frames |
| Overshoot | None on fades and slides; up to 1.04 where something lands with weight |
| Camera | No handheld shake. One whole-frame impact each at beats 16, 48, 116 |
| Holds | A landed caption or card rests at least 30 frames; the wordmark at least 45 |

## Music

"Cat Walk" by Arulo (Mixkit Stock Music Free License), cut on bar lines by
`audio/build-bgm.sh`: track bars 4–31, then 56–63 (its own ending). 130.0 BPM, a beat
every 0.46155 s. `analysis/bed/grid_drift.json` holds the candidates and the acceptance:
99.2% of beats 16–136 within 25 ms of a drum transient, mean error 4.2 ms, drift 0.5 ms.

| Beats | Time | Music | Film |
| --- | --- | --- | --- |
| 0–16 | 0–7.4 s | Pads, no drums; a rise in the last bar | open |
| 16–48 | 7.4–22.2 s | Drums in; a build in the last bar | left, the first half of adds |
| 48–112 | 22.2–51.7 s | Full mix; one thinner bar at 80–84 | the answer, harness, apps |
| 112–116 | 51.7–53.5 s | Thinner bar | outro gathers |
| 116–128 | 53.5–59.1 s | Full mix | the mark lands and holds |
| 128–144 | 59.1–66.5 s | The track's fade | the line and the address rest |

## Shot cards

Structure, timing, and curves come from each card's reference source; type, colour, and
materials are the product's.

| Shot | Card | Kept from the card | Changed for this film |
| --- | --- | --- | --- |
| open | `opening/text-as-mask` | Thick headline cut as a window onto the moving product, the breath before the plunge, the exponential zoom through a letter | Day paper stage, Plex Sans, the real chooser inside the letters |
| left | `camera/terminal-3d` | Terminal windows at different places in one dark space, the camera flying window to window with a pull-out on the way, each window alive when the camera arrives | The windows are captures: the chooser, a Claude Code pane, an omp pane that asks its question as the camera rests on it. Nothing is typed by the film |
| adds | `transition/shot-transitions` (whip-pan) into `camera/crash-zoom-punch` | A pan that brakes hard on the new subject; a wide hold, a six-frame punch to the target, a long hold on the close-up | The target is the answer options in the native iPhone capture; the tap happens in the close-up |
| harness | `ui-entrance/deck-deal-flyin` | Stack close-up with an orbit, the light moving to the board, cards dealt faster and faster into their real slots, the camera rising to a full board, half a second of rest | The `dev` world's nine agent cards, run by three different harnesses, into the real overview's lanes |
| apps | `camera/depth-layer-moves` (multiplane) | A rail of layers at three depths sliding at three speeds, the hero lifting when the rail stops | Seven stops on the bar lines, each a capture that plays while it is lifted |
| outro | `outro/outro-group-photo-launch` | One element from each shown point flying in around the mark, crane, stage light, the hold | Neutral light and dust; the VT monogram, the wordmark, one line, the address |
