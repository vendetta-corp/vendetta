# Visual design

The look of vendetta.sh and docs.vendetta.sh. One system for both, taken from the apps:
`web/src/styles/tokens.css` holds the colours and what they mean, `shared/look.css` puts the
sites' grounds, corners, and light over them, and each site's own styles
(`site/src/styles/global.css`, `docs/src/styles/`) hold its type scale and components. The
values are there; this page says what they are for.

## What the visitor should see

A bright page (or a deep one, at night) with large round cards, each lit from a corner in
its own colour. The colours are the ones the apps use, so a visitor meets amber as "a
question waits" and green as "running" before the first install.

| | |
| --- | --- |
| Character | Calm, exact, friendly |
| Rich moments | The map of the desk on the home page, the clips, the films |
| Signature | Light: every part stands in a wash of its colour, and its sign glows in it |
| Brand mark | The VT logo with its red cursor, unchanged |

## Colour

Light and dark follow the system until the visitor presses the button in the bar.

| Role | Token | Use |
| --- | --- | --- |
| Ground | `--page` | The page behind everything |
| Card | `--card` | What is read lies on one |
| Well | `--well` | What is set into a card: a file's bar, a switch, previous and next |
| Edge, lift | `--edge`, `--lift` | A card's faint edge and its shadow |
| Ink | `--ink`, `--ink-2`, `--ink-3` | Headings, words, and what is beside them; `--read` for long text in the docs |
| A part's colour | `--tone`, `--tone-ink` | Taken from `data-tone`: signs, marks, links in that part |
| Mixed from it | `--tint`, `--lit`, `--sign-ground` | A chosen row; the ground a capture stands on; the ground of a sign |

What each colour stands for, on every page and in every film:

| Tone | In the apps | On the sites |
| --- | --- | --- |
| `live`, green | Running | Your agents where you started them, developers, installing; the docs' Start pages |
| `ready`, blue | Ready to read | Reviewing work, friends, links; the docs' Guides |
| `ask`, amber | A question waits | Answering from anywhere, families; the docs' Using it |
| `agent`, pink | Other agents and people | Teams, sharing, founders, the invited |
| `think`, violet | Thinking | Plugins and workflows, video; the docs' Building on it |
| `web`, teal | The web | Security, privacy; the docs' Running it |
| `limit`, orange | A limit comes near | Plugins that connect other services |
| `slate` | Quiet | The docs' Reference |

- The main button is ink. It is never red: red means "needs approval" in the apps.
- Links are blue in both themes. Nothing else is coloured for decoration.
- Words are 4.5:1 or better on their ground, the docs' long text 7:1, in both themes; a sign
  on its colour is 3:1 or better.

## Light

- The home page opens in green, blue, and amber light, up behind the bar. Each part under it
  stands in a wash of its own colour, from one side and then the other. The closing card has
  the light of the opening.
- Any other page opens in a wash of its own colour, or in the home page's green and blue; a
  docs page in its group's.
- A card that names a group is lit from the corner its sign stands in. A capture stands on
  its part's `--lit` ground, which takes more of the colour in the dark.
- A phone shows fewer and wider washes; the desktop's would read as stripes.
- Light never lies over words that are read, and never carries meaning alone.

## Type

Inter for words, JetBrains Mono for commands, paths, keys, and code, and for nothing else.
Both self-hosted from `shared/fonts` in Latin and Cyrillic.

| Role | Desktop to phone | Weight |
| --- | --- | --- |
| Home page headline | 84 to 42 px | 640 |
| Page headline | 60 to 38 px (docs 50 to 36) | 640 |
| A part's heading | 44 to 28 px | 600 |
| A heading inside a page | 26 to 22 px | 600 |
| A card's name | 24 to 19 px | 600 |
| Lead | 20 to 17 px | 400 |
| Words | 17 px, 16 on a phone and in the docs | 400 |
| Small | 14 px; 13 for what stands beside | 400 |

- A large heading has two parts, set as two `<span>`s: the first in the part's colour, the
  second in ink.
- Large type is set tighter the larger it is; small type is not tracked. Sentence case
  everywhere, no uppercase labels, no italics.
- Lines of words end at 40 em. Numbers in columns are tabular.

## Space and corners

- The page is 1200 wide with 32 at its sides, 16 on a phone; the docs 1480 with their
  sidebar. From 2200 px on the whole page is set larger.
- 80 to 144 px between the parts of the home page, 16 between cards.
- Corners: cards 28 (22 on a phone), what is inside a card 16, code 18, buttons, switches,
  and chips round. A corner inside another is the smaller one.

## Components

| Component | Spec |
| --- | --- |
| Bar | 64 tall (docs 68, phones 56 and 64), with no ground of its own at the top; later it is frosted glass (`--glass`): what scrolls under it blurs, leaves its colour, and fades out at the edge. The links stand in a round tray in the middle. On a phone: logo, theme, Install, Menu. |
| Button | 48 tall, round, ink. Beside it a text link with an arrow. |
| Sign | A Lucide line icon on its tone's gradient, 36 to 56 px, with a shadow in that colour. One per card or page head. |
| Map | The home page's desk: every app around the computer the agents run on. It keeps its own light and dark pictures (`site/hero`). |
| Group card | A sign, the group's name and sentence, and what it does as a list. The stage beside the cards follows the group being read and stands in its colour: a phone whole, a window at four fifths of its size, running out of the stage on the right rather than getting smaller. |
| Capture | In the frame of what it was taken on: browser bar, terminal title, or a phone's bezel following the screen's own corners. A clip plays in view and pauses out of it; with reduced motion it waits behind Play. Clips are dark in both themes, so the stills beside one in a path are dark too. |
| Code | A command is a dark terminal in both themes, a file is a light page with its path in a bar. Copy at the top right; on a phone a long line wraps and the first runs beside it. |
| Path | A line with a ring at every stage, in the part's colour. No numerals. |
| Table | Hairlines between rows. In a narrow box a row is a block: the first cell names it, the others carry their column's name. A table of settings puts the sentence under the key. |
| Note | On its kind's colour, with its sign: tip, note, careful, danger. No edge. |
| Switch | A round tray, the chosen half raised. |
| Search | A panel over the page; `/` opens it. |
| On this page | A column on the right; under 1160 px a bar that opens a card. |

Focus is visible on everything, the same 2 px blue ring everywhere, round at its corners.
Hover changes a colour; only a link's arrow moves, by 2 px. On a phone every control is
44 px or has that much around it to press.

## Motion

- One entrance on load: the headline, the buttons, and the map rise 8 px over 360 ms, 60 ms
  apart.
- The dot of a capability with a picture breathes until it is chosen. Clips and films carry
  the rest.
- Hover and press take 150 ms. `prefers-reduced-motion` stops all of it, and holds the map on
  one scene, which its buttons change.

## On a phone

- Nothing scrolls sideways, in the page or in any box, at 360 to 430 wide.
- Under 760 every capture is one made at phone size: the iPhone app, the web client at 390
  wide, or the chooser's compact layout, named by the desktop capture's manifest (`phone`).
  A desktop capture is never scaled down to fit; where a capability has only that one, its
  left side shows at a readable size. Text inside a capture reads at 11 px or more.
- Under each such capture, "Desktop view" opens the desktop take in a dialog the size of the
  screen: fitted first, then pinch, double tap, or the wheel to zoom and a drag to pan.
  Close, Esc, and Back close it. A phone fetches no desktop media before that.
- A phone capture stands whole, up to 340 wide. The home page's groups fold to their names,
  and a capability's picture opens under it.

## Link previews and films

- A page's link preview is 1200×630: the logo, the page's headline in two tones, on a wash of
  its colour. `cd site && bun run og` draws them all into `site/public/og`.
- A film stands on a dark ground lit in its page's colour, in the sites' type
  (`media/films/promo/spec.md`).

## How the design gets made and checked

- The owner picks the direction from built pages, light and dark, desktop and phone. A
  reference gives structure, never its type, colour, copy, or name.
- A capture comes from a manifest. A desktop capture names its phone take there, and a slug
  with no manifest shows nothing, never a drawing in its place.
- Each change is built, then looked at: the home page at 390, 1024, 1440, and 2200 wide,
  light and dark, and the pages it touched at 390 and 1440.
- Checked by script: the table in `AGENTS.md`. By hand after a change to the enlarged view:
  a still and a clip at 390 and 1440, pinch, pan, double tap, Close, Esc, Back, focus back on
  its control, reduced motion, in Chromium, Firefox, and WebKit.
- The last check on a page is the swap test: with another product's name and captures, would
  it still fit? If it would, the direction is pushed harder through the captures, the
  colours' meaning, and the copy.
