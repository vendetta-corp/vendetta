# Visual design

The look of the landing page, the other marketing pages, and the docs. One system for
all three, taken from the product: `web/src/styles/tokens.css` and `quiet.css` in the
product repo are the source, and the site imports their values instead of redefining
them.

## What the visitor should see

A page that looks like the product's own console, set larger and with more air. Ink on
carbon or on white. The only colour on any page is the product's state colours inside
product footage and on state glyphs, and the red cursor of the logo, once.

| | |
| --- | --- |
| Character | Quiet, exact, a little dry |
| Rich moments | The hero film and the live board. Everything around them is neutral. |
| Signature | The four state glyphs: dot (running), ring (ready), diamond (question), triangle (approval) |
| Brand mark | The existing VT logo with its red cursor, unchanged |

## Colour

Dark is the default, light follows the system; both use the web client's ramps.

| Role | Token | Use on the site |
| --- | --- | --- |
| Page | `--color-paper` | Background |
| Raised | `--color-paper-2` | Cards, code blocks, the docs sidebar's active row |
| Raised 2 | `--color-paper-3` | Hover, keycaps |
| Text | `--color-ink` | Headlines, body |
| Text 2 | `--color-ink-2` | Subheads, lead paragraphs |
| Muted | `--color-muted` | Captions, meta, table labels |
| Hairline | `--color-rule` | Every border and divider, 1px |
| Terminal | `--color-terminal` | Terminal and code film frames |
| State | `--tone-live`, `--tone-ready`, `--tone-ask`, `--tone-alarm` | State glyphs only |
| Cursor | the logo's red | The logo |

- The primary button is ink on paper inverted (`--color-accent` is ink), as in the app.
  It is never red: red means "needs approval" in the product.
- No other hue. No gradients between hues, glows, coloured shadows, or washes.
- Depth on dark comes from the three paper steps and hairlines. One soft neutral shadow
  (`--shadow-card`) is allowed under a film frame that overlaps a section edge.
- Contrast: body text 7:1 or better, muted text 4.5:1 or better, checked in both themes.

## Type

IBM Plex Sans for words, JetBrains Mono for commands, paths, keys, times, and counts.
Both self-hosted, weights 400 and 500, `font-display: swap`, subset to Latin and
Cyrillic.

| Role | Size desktop / phone | Weight | Line | Tracking |
| --- | --- | --- | --- | --- |
| Page headline | 44 / 32 px | 500 | 1.08 | -0.02em |
| Section headline | 26 / 22 px | 500 | 1.15 | -0.015em |
| Docs h2 | 24 / 22 px | 500 | 1.25 | -0.01em |
| Docs h3 | 18 px | 500 | 1.35 | 0 |
| Lead | 18 / 17 px | 400 | 1.55 | 0 |
| Body | 17 / 16 px (docs 16) | 400 | 1.6 | 0 |
| Small, captions | 14 px | 400 | 1.5 | 0 |
| Mono inline and blocks | 14 px | 400 | 1.6 | 0 |

- Sentence case everywhere. No uppercase labels, no italics for emphasis, no weight
  above 500. Hierarchy comes from size and from ink against muted.
- Headlines align left.
- Measure: the 640 column on the site, 72 characters in the docs.
- Numbers are tabular.

## Space and grid

- 4px base. Section rhythm on desktop: 64 between sections, 24 between a section's
  sentence and its capture. On a phone: 56 and 20.
- One column 640 wide inside a page width of 1200, with 32 gutters (16 on a phone).
- Radii from the product: tags 4, controls 6, cards and film frames 8. Nothing rounder.
  No pills.
- No alternating section colours.

## Components

| Component | Spec |
| --- | --- |
| Nav | 64 tall, page background, hairline below once scrolled. Logo left; Use cases, Features, Docs, GitHub with star count in mono; one primary button. Not floating. On a phone: logo, Install, a menu button. |
| Button, primary | 40 tall, 16 side padding, radius 6, ink fill, paper text, 15 px 500. Hover: 90% ink. |
| Button, secondary | Same size, hairline border, ink text. Hover: `--color-hover`. |
| Text link | Ink with a 1px underline in the hairline colour; underline turns ink on hover. A section's one link is 500 weight with an arrow after it. |
| Film frame | Radius 8, hairline, the product's own window chrome drawn in neutrals (browser bar, terminal title, phone bezel). No brand marks, no reflections, no tilt. Poster first, plays when in view, pauses out of view, a small Play control when motion is reduced. |
| Phone frame | Flat front view, 2px hairline bezel, radius matching the device. Never floating at an angle. |
| Code block | `--color-code`, radius 8, hairline, 16 padding, mono 14, a Copy button top right that reads "Copied" for two seconds. Shell prompts aren't selectable. |
| Keycap | Mono 13 in a paper-3 box, radius 4, hairline: `Alt` `s`. |
| Path (sequences) | A vertical 1px line with 8 px dots; each dot has a verb-led label and one sentence, and a clip under it. No numerals. |
| Table | No outer border, hairline between rows, muted 14 px header, 12 vertical padding. On a phone each row is a block. |
| Tabs (the tour's filter) | Text tabs on a hairline; the active one has ink text and a 2px ink underline. They wrap. |
| Form field | 40 tall, hairline, radius 6; focus ring 2px ink with 2px offset. |
| Footer | Four link columns in muted 14 px, the logo, the licence line. |

Focus is visible on everything: a 2px ink ring. Hover never moves anything.

## Motion

- One entrance on load: the hero text and film fade and rise 8px over 360ms, 60ms apart.
- Nothing animates on scroll. Films are the motion.
- Hover and press: colour or surface change in 150ms.

## Page layout

Every marketing page is one column on the page's canvas, with hairline-bordered boxes.

- **Column:** 640 wide, text left-aligned inside it. The nav and footer keep the page
  width, 1200. Only a film or a grid of tiles takes the page width.
- **Section:** one heading sentence, one grey sentence under it, one bordered capture at
  the column's width, and at most one link with an arrow. 64 between sections on a
  desktop, 56 on a phone. Sections don't alternate sides, and carry no label above the
  heading and no hairline between them.
- **Ruled row:** short names or links side by side in one hairline box. It wraps to more
  rows when narrow.
- **Tiles:** a ruled grid at page width, each tile a part of a capture with a short label;
  with text, a sentence and a link. Four or three columns, two on a tablet, and one on
  a phone when the tiles carry text.
- **Closing band:** a bordered box in the column: one statement, the command to copy,
  one button.

## Landing page

In order: the logo mark, the headline, one button and one text link, the proof line, and
the hero film in one frame at page width, running past the first screen. Then the six
agents as a ruled row; the four selling points, one section each; what goes with a
shared project; one conversation on every screen, its three-screen capture at page
width; the use cases as a ruled row of links; three changelog cards once there are
releases; the closing band with the install commands.

It stays under 6500 px tall at 1440 wide, with the first capture in the first screen.

## On a phone

- Nothing scrolls sideways, in the page or in any box, at 360 to 430 wide.
- Under 760 every capture is one made at phone size: the iPhone app, the web client at 390
  wide, or the chooser's compact layout, named by the desktop capture's manifest (`phone`).
  A desktop capture is never scaled down to fit. Text inside a capture reads at 11 px or more.
- Under each such capture, "Desktop view" opens the desktop take in a dialog the size of the
  screen: fitted first, then pinch, double tap, or the wheel to zoom and a drag to pan.
  Close, Esc, and Back close it. A phone fetches no desktop media before that.
- The hero leads with the phone's own screen. The three-screen capture becomes its three
  screens, one above the other, each with a label.
- A phone capture stands whole, up to 340 wide. Tiles are one column.
- Tables become one block per row, commands wrap inside their box, tabs wrap.

## Other marketing pages

| Page | Layout |
| --- | --- |
| Use case | Headline, subhead, and buttons in the column; the film under them at page width. Then the path in the column, a capture under each dot; "What it needs" as a table; the closing band with the page's command or file. Friends and Families add the section on what goes with a shared project. |
| Use cases | The five as a ruled list in the column, then the smaller jobs as tiles. |
| Features | The groups as a ruled row of links, then each group as a section with its features as tiles. Features with no capture follow as a ruled list. |
| Tour | The film at page width, then every clip as tiles that filter by group. |
| Install | In the column: prerequisites table, the path from clone to first agent with its code blocks, where to go next. |
| Pricing | The three plans as ruled rows in the column, each with its action. No "popular" badge. |
| Security | A text page in the column, with the outbound-connections table. |
| Invited | 560 wide, large type, three short paragraphs and two screenshots. No nav links other than the logo. |

## Docs layout

```
┌──────────────────────────────────────────────────────────────────────────────┐
│ VT▁  Docs                      [ Search          / ]      GitHub   Install   │
├───────────────┬───────────────────────────────────────────────┬──────────────┤
│ Start         │ Running it  ›  People                         │ On this page │
│   What it is  │                                               │  Before the  │
│   Install     │ People                                        │  first person│
│   First agent │ A person is a Vendetta of their own …         │  What add    │
│ Guides        │                                               │  makes       │
│ Using it      │ ┌──────────────────────────────────────────┐  │  …           │
│ Running it    │ │ vendetta instance add ana          Copy  │  │              │
│ ▸ People      │ └──────────────────────────────────────────┘  │              │
│   Machines    │                                               │              │
│ Building on it│ ← Project file              Machines →        │ Edit this    │
│ Reference     │                                               │ page         │
└───────────────┴───────────────────────────────────────────────┴──────────────┘
```

- Three columns: sidebar 264, content up to 720, "On this page" 200. Under 1100 the
  right column goes; under 800 the sidebar becomes a menu sheet.
- The same nav bar as the site, slimmer (56), with search in the middle. `/` focuses it.
- Sidebar: group labels in 14 px muted, pages in 15 px, rows 32 tall, the current page
  marked with a paper-2 row and ink text. No icons.
- Search opens a centred panel 640 wide with results grouped by section, keyboard
  navigable.

### Docs components

| Component | Spec |
| --- | --- |
| Page head | Breadcrumb in muted 14, h1 at 32, a one-sentence lead at 18 in ink-2. Guides and tutorials add one line: who it's for and what you'll have at the end. |
| Clip | A capability clip at the top of a Using it page, 720 wide, same film frame as the site. |
| Screenshot | Radius 8, hairline, swaps with the theme. Caption in muted 14 below. |
| Code block | As on the site. A file name tab in muted mono when the block is a file. TOML, shell, JSON, and Swift highlighted with the product's `--tok-*` colours. |
| Command and output | The command in ink, output in muted, in one block. |
| Note | A 2px ink rule on the left, no fill, no icon, a 500-weight first word: "Note", "Careful". Two kinds only. "Careful" uses the approval triangle glyph in `--tone-alarm` beside the word. |
| Tabs | Text tabs on a hairline for per-platform or per-provider variants, remembered across pages. |
| Table | As on the site; the first column in ink, the rest in ink-2. |
| Path | The same line-and-dots component for tutorials. Headings carry the order; nothing is numbered. |
| Definition | A glossary term anywhere in the docs gets a dotted underline and a small hover card with its one-line definition. |
| Page foot | Previous and next as two bordered boxes, "Edit this page", "Wrong or unclear? Open an issue", the date of the last change in mono. |
| Version | A mono version label beside the Docs title, a menu once there is more than one. |

## Stills and link previews

- Open Graph images: 1200×630, paper background, the logo top left, the page headline at
  56 px, and the page's main visual cropped on the right. One template in the Remotion
  project, one image per page.
- Favicon: the logo's V with the red cursor, light and dark.
- Diagrams are drawn with hairlines, ink labels, and state glyphs. No boxes with fills,
  no arrows in colour.

## How the design gets made and checked

- The owner picks a page whose structure he likes; the site takes its structure and
  density, never its type, colour, copy, or name. The landing page is built first, and
  every other page is set in its column with the shared `Section`, `Tiles`, and `Close`.
- A capture comes from a manifest. A desktop capture names its phone take there, and a
  slug with no manifest shows nothing, never a drawing in its place.
- Each change is built, then looked at: full-page screenshots of the landing page at 390,
  1024, 1440, 1920, and 2560 wide, light and dark, and the page it touched at 390.
- Checked by script before a deploy:
  - `bun run check:overflow`: nothing scrolls sideways on any page at 360, 390, and 430.
  - The enlarged view at 390 and 1440: opens a still and a clip, pinch, pan, double tap,
    Close, Esc, Back, focus back on its control, the page locked behind it, reduced motion.
  - The same in Chromium, Firefox, and WebKit with an iPhone profile.
  - A phone fetches no desktop media before the enlarged view opens.
  - Lighthouse mobile on the landing page, performance 95 or more.
  - `bun run check:media`: what is still missing, with the pages that ask for it.
- CI (`.forgejo/workflows/site.yml`) builds the site and the docs on every push and runs
  the overflow, media, and link checks. It deploys nothing.
- The last check on each page is the swap test: with another product's name and
  screenshots, would this page still fit? If it would, the direction is pushed harder
  through the footage, the glyphs, and the copy.
- An accessibility pass: keyboard through every page, contrast in both themes, captions
  on films, alt text on stills, reduced motion.
