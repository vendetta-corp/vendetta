# Promo: brief

Made with the shot-recipe method the owner linked, in its autonomous mode: no stage
confirmations; the judgements are recorded here, in [spec.md](spec.md), and in
[storyboard.md](storyboard.md).

## Product

Vendetta shows every coding agent running on your computer and gives each one a chat on
your phone, your browser, and your terminal. Headline: "Remote control for the agents on
your computer".

| | |
| --- | --- |
| Use | Launch promo for the landing page and launch posts |
| Viewer | A developer who runs several coding agents at once |
| The moment they know | An agent stopped to ask a question in a pane nobody was looking at |
| Length, frame | 43.4 s, 1920×1080, 30 fps, and a 1080×1920 cut that each shot frames for itself |
| Language | English, in the landing page's words |
| Sound | Music bed with cuts on its beats, a few CC0 sounds; a second master without the music |
| Data | Demo worlds only (`promo`, the `dev` world with its agents spread over six harnesses: Mara, atlas-api, atlas-web, infra; `family` for the page). The capture's leak check runs on every texture |

## Must show

The four selling points of `plan/positioning.md`, in their order, between the headline and the mark.

| Point | Shot |
| --- | --- |
| What it is, inside five seconds | open |
| Your agents are where you left them: on your computer, in the terminal you started them in | left |
| It adds to your workflow; nothing is wrapped or replaced. A question reaches the phone and is answered there | adds |
| It doesn't depend on one harness: Claude Code, Codex, omp, OpenCode, Gemini CLI, Aider side by side | harness |
| The apps go far beyond chatting and approving: voice notes, Listen, marks on a video frame, diffs, pages, schedules, timers | apps |
| Open source, runs on your computer | outro |

The share sheet has no capture yet, so it is not shown.

## Requirements into decisions

| Requirement | Decision |
| --- | --- |
| "Not a slideshow": moving camera, single-hero shots with a full arc | Every shot is built on one shot card's motion grammar, adapted from the card's own reference source; no shot is a still with a caption |
| Real interface only | Web: a 3x window texture, per-card cutouts, a backplate, and `layout.json` from the mock (`capture.ts`), and the published web clips. iPhone: the native captures in `site/public/media` on a phone slab. Terminal: the cell-grid captures in window slabs. Nothing is drawn to look like the product |
| The look comes from the product | Type, colour, radius, and curves from `shared/product-tokens.css`; see spec.md |
| Cuts on the beat | Grid measured before the storyboard (`analysis/`); every shot boundary is `beatF(n)` |
| No hangs (the owner on the first cut: "there's some hangs, especially at the start") | Motion from the first frame of every shot; no run over 0.6 s where the picture is nearly still except the end card, measured on the render with `analysis/hangs.py` |
| Never number steps; plain captions | One short caption per point, 60 px, no numerals for order |
| At most three whole-frame impacts | The plunge through the headline (beat 8), the crash zoom to the answer (beat 28), the mark landing (beat 80) |
