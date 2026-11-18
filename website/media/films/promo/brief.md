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
| Length, frame | 63.7 s, 1920×1080, 30 fps |
| Language | English, in the landing page's words |
| Sound | Music bed with cuts on its beats, a few CC0 sounds; a second master without the music |
| Data | Demo worlds only (`dev`: Mara, atlas-api, atlas-web, infra; `company`: northwind). The capture's leak check runs on every texture |

## Must show

| Feature | Shot |
| --- | --- |
| What it is, inside five seconds | open |
| Every agent, by what it needs | hero |
| A question arrives on the phone as buttons, answered there | phone |
| One conversation on terminal, browser, phone | screens |
| Voice note, marks on a video frame, the working line | trio |
| Agents that lead agents | deal |
| Open source, runs on your machine | outro |

## Requirements into decisions

| Requirement | Decision |
| --- | --- |
| "Not a slideshow": moving camera, single-hero shots with a full arc | Every shot is built on one shot card's motion grammar, adapted from the card's own reference source; no shot is a still with a caption |
| Real interface only | Web: 3x window textures, per-card cutouts, backplates, and `layout.json` from the mock (`capture.ts`). iPhone: the native captures in `site/public/media` on a phone slab. Terminal: the cell-grid capture in a window slab. Nothing is drawn to look like the product |
| The look comes from the product | Type, colour, radius, and curves from `shared/product-tokens.css`; see spec.md |
| Cuts on the beat | Grid measured before the storyboard (`analysis/`); every shot boundary is `beatF(n)` |
| Never number steps; plain captions | One short caption per beat of the story, 60 px, no numerals for order |
| At most three whole-frame impacts | The plunge through the headline (beat 16), the crash zoom to the answer (beat 40), the wordmark landing (beat 116) |
