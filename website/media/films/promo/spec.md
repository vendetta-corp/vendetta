# Promo: design spec

## Look, from the product

| | Value | Source |
| --- | --- | --- |
| Type | Inter: 640 for words, 800 for the opening's letters; JetBrains Mono 400 only for commands and figures | `shared/look.css`, `shared/fonts` |
| Captions | Inter 640, 60 px, tracking −0.03em, one line | The sites' headings, enlarged for video |
| Stage | `#0b0c10` under cards of `#111214`; hairlines `#24272b`, `#3b3f45` | The app's dark grounds, `web/src/styles/tokens.css` |
| Ink | `#f3f4f6`, secondary `#a4a9b1` | `--ink`, `--ink-2` |
| Day paper | White with ink `#15171b`, for the opening only | The light grounds |
| Colour | A use-case film's stage is lit in its page's tone (`FilmDef.tone`), the promo's in blue; states keep the app's colours, and the cursor its red | `shared/look.css`, `shared/logo.svg` |
| Radius | 6, 10, 14 px on anything drawn; device slabs follow the captures | `--r-*` |
| Materials | Flat surfaces, 1 px hairlines, one soft shadow under a lifted object, one wide light on the stage; no gradients on type |

The opening stands on Day paper so the dark interface reads through the headline's letters; the plunge through them lands in the night interface, where the rest of the film stays.

## Motion

Between "professional" and "bold": the product is calm and exact, the film is a launch.

| Token | Value |
| --- | --- |
| Curves | The product's `--ease-out` (0.16, 1, 0.3, 1) and `--ease-in-out` (0.65, 0, 0.35, 1) |
| Durations | 6 / 12 / 20 / 36 frames |
| Overshoot | None on fades and slides; up to 1.04 where something lands with weight |
| Camera | No handheld shake. One whole-frame impact each at beats 8, 28, 80 |
| Holds | A short caption stays about 1.2 s after it has arrived and the picture keeps moving under it; only the end card rests, about 1.5 s |

## Music

"Cat Walk" by Arulo (Mixkit Stock Music Free License), cut on bar lines by
`audio/build-bgm.sh`: track bars 6–7, 12–28, then 56–63 (its own ending). 130.0 BPM, a beat
every 0.46155 s. `analysis/bed/grid_drift.json` holds the candidates and the acceptance:
98.9% of beats 8–100 within 25 ms of a drum transient, mean error 3.1 ms, drift 0.9 ms.

| Beats | Time | Music | Film |
| --- | --- | --- | --- |
| 0–8 | 0–3.7 s | Pads, no drums; a rise in the second bar | open |
| 8–24 | 3.7–11.1 s | Drums in; a build in the last bar | left |
| 24–76 | 11.1–35.1 s | Full mix; one thinner bar at 56–60 | adds, harness, apps |
| 76–80 | 35.1–36.9 s | Thinner bar | outro gathers |
| 80–94 | 36.9–43.4 s | Full mix, faded out by the film | the mark lands; the line and the address |

## Shot cards

Structure, timing, and curves come from each card's reference source; type, colour, and
materials are the product's.

| Shot | Card | Kept from the card | Changed for this film |
| --- | --- | --- | --- |
| open | `opening/text-as-mask` | Thick headline cut as a window onto the moving product, the breath before the plunge, the exponential zoom through a letter | Day paper stage, Inter, the real chooser inside the letters |
| left | `camera/terminal-3d` | Terminal windows at different places in one dark space, the camera flying window to window with a pull-out on the way, each window alive when the camera arrives | The windows are captures: the chooser, a Claude Code pane, an omp pane that asks its question as the camera rests on it. Nothing is typed by the film |
| adds | `transition/shot-transitions` (whip-pan) into `camera/crash-zoom-punch` | A pan that brakes hard on the new subject; a wide hold, a six-frame punch to the target, a long hold on the close-up | The target is the answer options in the native iPhone capture; the tap happens in the close-up |
| harness | `ui-entrance/deck-deal-flyin` | Stack close-up with an orbit, the light moving to the board, cards dealt faster and faster into their real slots, the camera rising to a full board, half a second of rest | The `promo` world's nine agent cards, run by six different harnesses, into the real overview's lanes |
| apps | `camera/depth-layer-moves` (multiplane) | A rail of layers at three depths sliding at three speeds, the hero lifting when the rail stops | Seven stops on the bar lines, each a capture that plays while it is lifted |
| outro | `outro/outro-group-photo-launch` | One element from each shown point flying in around the mark, crane, stage light, the hold | Neutral light and dust; the VT monogram, the wordmark, one line, the address |
