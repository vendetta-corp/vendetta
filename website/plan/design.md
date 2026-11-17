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
| Cursor | the logo's red | The logo, and one cursor block after the hero headline |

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
| Hero headline | 64 / 38 px | 500 | 1.05 | -0.02em |
| Section headline | 40 / 28 px | 500 | 1.15 | -0.015em |
| Card or docs h2 | 24 / 22 px | 500 | 1.25 | -0.01em |
| Docs h3 | 18 px | 500 | 1.35 | 0 |
| Lead | 20 / 18 px | 400 | 1.5 | 0 |
| Body | 17 / 16 px (docs 16) | 400 | 1.6 | 0 |
| Small, captions | 14 px | 400 | 1.5 | 0 |
| Mono inline and blocks | 14 px | 400 | 1.6 | 0 |
| Section label | 14 px | 500 | 1 | 0 |

- Sentence case everywhere. No uppercase labels, no italics for emphasis, no weight
  above 500. Hierarchy comes from size and from ink against muted.
- Headlines align left and break by hand at desktop width so no line ends on one word.
- Measure: body 64 characters, docs 72.
- Numbers are tabular.

## Space and grid

- 4px base. Section rhythm on desktop: 128 between sections, 48 between a headline and
  its content, 24 inside groups. On a phone: 72, 32, 16.
- Page width 1200 with 32 gutters (16 on a phone), 12 columns, 24 gaps. Films may break
  out to 1360.
- Radii from the product: tags 4, controls 6, cards and film frames 8. Nothing rounder.
  No pills.
- Hairlines separate sections that share a background. No alternating section colours.

## Components

| Component | Spec |
| --- | --- |
| Nav | 64 tall, page background, hairline below once scrolled. Logo left; Use cases, Features, Docs, GitHub with star count in mono; one primary button. Not floating. On a phone: logo, Install, a menu button. |
| Button, primary | 40 tall, 16 side padding, radius 6, ink fill, paper text, 15 px 500. Hover: 90% ink. |
| Button, secondary | Same size, hairline border, ink text. Hover: `--color-hover`. |
| Text link | Ink with a 1px underline in the hairline colour; underline turns ink on hover. |
| Section label | State glyph 10 px + 14 px label in muted, 16 above the headline. Each section uses the glyph that fits what it shows; sections about no state use none. |
| Film frame | Radius 8, hairline, the product's own window chrome drawn in neutrals (browser bar, terminal title, phone bezel). No brand marks, no reflections, no tilt. Poster first, plays when in view, pauses out of view, a small Play control when motion is reduced. |
| Phone frame | Flat front view, 2px hairline bezel, radius matching the device. Never floating at an angle. |
| Code block | `--color-code`, radius 8, hairline, 16 padding, mono 14, a Copy button top right that reads "Copied" for two seconds. Shell prompts aren't selectable. |
| Keycap | Mono 13 in a paper-3 box, radius 4, hairline: `Alt` `s`. |
| Path (sequences) | A vertical 1px line with 8 px dots; each dot has a verb-led label and one sentence, and a clip beside it. No numerals. |
| Table | No outer border, hairline between rows, muted 14 px header, 12 vertical padding. Scrolls sideways inside its own box on a phone. |
| Card | Paper-2, hairline, radius 8, 24 padding. Used only in the capability grid and pricing. |
| Tabs (audience switch) | Text tabs on a hairline; the active one has ink text and a 2px ink underline. |
| Form field | 40 tall, hairline, radius 6; focus ring 2px ink with 2px offset. |
| Footer | Four link columns in muted 14 px, the logo, the licence line. |

Focus is visible on everything: a 2px ink ring. Hover never moves anything.

## Motion

- One entrance on load: the hero text and film fade and rise 8px over 360ms, 60ms apart.
- Nothing animates on scroll. Films are the motion.
- Hover and press: colour or surface change in 150ms.
- The cursor block after the hero headline blinks at the terminal's rate and stops
  after five seconds. With reduced motion it doesn't blink.

## Landing page layout

Desktop, 1440 wide. Each block is one section.

```
┌──────────────────────────────────────────────────────────────────────────────┐
│ VT▁   Use cases  Features  Docs  GitHub 1.2k                  [Install]      │
├──────────────────────────────────────────────────────────────────────────────┤
│                                                                              │
│  Remote control for        ┌───────────────────────────────────────────────┐ │
│  the agents on your        │ terminal: chooser, one agent turns ◆          │ │
│  computer▁                 │                                   ┌─────────┐ │ │
│                            │                                   │ phone:  │ │ │
│  Vendetta finds every …    │                                   │ question│ │ │
│                            │                                   │ card    │ │ │
│  [Install Vendetta]  Watch │                                   │ [ ][ ]  │ │ │
│  the tour, 90 seconds      │                                   └─────────┘ │ │
│  Free and open source …    └───────────────────────────────────────────────┘ │
│  ───────────────────────────────────────────────────────────────────────     │
│  Developers   Founders   Friends   Families        Eight agents across …  →  │
└──────────────────────────────────────────────────────────────────────────────┘
```

- Hero: text in columns 1–5, film in 6–12, the film taller than the text and running
  48px past the section's bottom edge. The phone sits inside the film frame, flat, on
  the right. The first screen fills the viewport height with no empty band.
- The audience tabs sit on the hero's bottom hairline. Choosing one swaps the film and
  the line beside the tabs.

```
◆ Needs you
The agent that needs you is in         ┌────────────────────────────────────┐
a pane you aren't looking at           │ overview board, four lanes,        │
                                       │ one card in "needs you"            │
You start five agents …                └────────────────────────────────────┘

┌─────────────────────┐   ◆ Question
│ phone clip:         │   Its question arrives as buttons
│ card, tap, continue │   When Claude Code, omp, or OpenCode asks …
└─────────────────────┘

● Running
Your agents stay where they are
┌──────────────────────────────┐ ┌──────────────────────────────┐
│ the agent's own terminal     │ │ the same turn as a chat      │
└──────────────────────────────┘ └──────────────────────────────┘
```

- Sections alternate which side the visual is on, and the visual always takes seven
  columns or more.
- "One conversation" is the one full-width row: terminal, phone, and browser side by
  side showing the same turn, joined by a hairline. "Your agents stay where they are"
  follows as a split with the agent's terminal alone.
- "Plugins" is a split: a code block with a short plugin on the left, the page it adds
  in the app on the right, the same height.

```
On every screen you own
┌────────┬────────┬────────┬────────┬────────┬────────┐
│terminal│browser │iPhone  │lock    │Telegram│desktop │   six stills in one row, equal
└────────┴────────┴────────┴────────┴────────┴────────┘   height, unequal width; play on hover

What else it does
┌──────────────────────────┬─────────────┬─────────────┐
│ Point at the problem     │ Talk to it  │ Pages       │   uneven grid: one wide card,
│ (wide, the marks clip)   │             │             │   then smaller ones; widths
├─────────────┬────────────┴──┬──────────┴─────────────┤   differ per row
│ Read the    │ Schedules     │ Restore                │
│ diff        │               │                        │
├─────────────┴───────┬───────┴────────────────────────┤
│ Dictate             │ Containers                     │
└─────────────────────┴────────────────────────────────┘
```

- Then, in order: the team tree (full width, the overview's own drawing), People (two
  phones flat, side by side, one shared chat), Yours (the architecture diagram redrawn
  with hairlines and the site's type, text left), the provider table, the waitlist (one
  line of text, one field, on a hairline-bordered band), the install block (code block
  seven columns wide, text beside it), the FAQ (two columns of questions that open in
  place), the footer.

Phone, 390 wide: one column in reading order. The hero is headline, subhead, buttons,
then the film cropped to the phone's question card with the terminal as a strip above
it. Audience tabs scroll sideways. The screens row becomes a sideways scroller. The
capability grid is one column of cards with a clip each. Nothing in a film frame is
scaled below 11 px text; dense frames are re-shot at phone size instead.

## Other marketing pages

| Page | Layout |
| --- | --- |
| Use case | Headline and subhead left, the use case film right. Below, the path: line and dots down column 1, label and sentence in 2–5, a clip in 6–12 beside each dot. Then the config or command block, "What it needs" as a three-row table, the guide link, the install block. |
| Features | A sticky left list of groups (At your desk, Away from it, With other people, On a schedule). Right: each feature is a clip, a title, two sentences, and a docs link, in rows of two. |
| Tour | The launch film at full width, then the clips as a grid that filters by group. |
| Install | A narrow page, 720 wide: prerequisites table, the path of install, pair, first agent, each with its code block. |
| Pricing | Three columns of unequal width, the first twice as wide, hairlines between, no cards and no "popular" badge. |
| Security | A text page, 720 wide, with the outbound-connections table. |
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

- Tokens first: a page that shows every colour, size, and component in both themes. The
  owner approves it before any page is laid out.
- Then three hero options built in code against the real hero film or its storyboard
  stills: the split above; the film full width with the headline over a calm area of
  it; and the terminal alone filling the hero with the phone rising from the bottom
  edge. The owner picks from the running pages.
- Then the landing page section by section, one use case page, and the docs shell with
  one real page of each kind (tutorial, guide, reference).
- Every section is reviewed by a separate agent with the unslop skill's audit list and
  checklist, at 390, 1280, 1920, and 5120 wide, in both themes. It reports what it
  finds with the place; the builder fixes; at most three renders per section.
- The last check on each page is the swap test: with another product's name and
  screenshots, would this page still fit? If it would, the direction is pushed harder
  through the footage, the glyphs, and the copy.
- An accessibility pass: keyboard through every page, contrast in both themes, captions
  on films, alt text on stills, reduced motion.
