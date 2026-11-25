# Review

Pictures or text variants for the owner to judge one by one: designs, photos, logo
options, headlines, emails, replies to send. They approve or reject each, add a note,
and send you the verdicts. A new round is new state, never a new page.

## The state

`vendetta apps use` prints the state file. You write every key but `verdicts`; the page
writes only `verdicts`, onto the state it just loaded. Write a temporary file and rename
it over the state file. The open page follows the state file: what you write shows
without reopening.

```json
{
  "version": 1,
  "session": "2026-11-20-logo-round-2",
  "title": "Logo, round 2",
  "note": "Approve the ones worth taking further.",
  "items": [
    {"id": "a", "title": "Rounded", "image": "data:image/webp;base64,UklGR…", "caption": "Softer corners"},
    {"id": "h1", "title": "Headline A", "text": "Fresh bread by seven, every day."},
    {"id": "cfg", "title": "Config B", "text": "retries = 3\ntimeout = \"5s\"", "mono": true}
  ],
  "verdicts": {}
}
```

- `version`: 1. `session`: a new id for each round; a page open on the old one switches
  to the new one when it next saves or comes back to the screen.
- An item: `id`; `image`, `text`, or both; optional `title`, `caption`, `alt` (what a
  picture shows), `mono` (text in a fixed-width font, kept as written).
- `verdicts`, the owner's: `marks` (`{ITEM_ID: {verdict, note}}`, `verdict` `"approve"`
  or `"reject"`, absent when not judged), `sent_at` (epoch ms). Start a round with
  `"verdicts": {}`.

## Pictures

The page has no network: a picture must be a `data:image/…;base64,` URL inside the
state, and anything else shows as "cannot be shown". The whole state, verdicts included,
is at most 256 KiB, and base64 adds a third, so keep the pictures under about 180 KiB
together:

- Shrink and compress each one: `magick in.png -resize '800x800>' -quality 65 out.webp`,
  then `base64 -w0 out.webp`. About 20–40 KB a picture; ten fit in one round.
- More pictures, or ones where detail matters: split them into rounds, and send the
  full-size file as an attachment when the owner should see it closely.
- Check before linking: `wc -c` on the state file stays under 250000.

Text variants have no such cost; up to a few thousand characters each read well.

## What the page sends

```
Logo, round 2: 3 of 4 judged
[a] Rounded: approved — try it in navy
[b] Square: rejected
[h1] Headline A: approved
[h2] Headline B: not judged
```

One line each: `[ID] TITLE: approved | rejected | not judged`, then `— NOTE` when the
owner wrote one. An item without a title is named by its first 40 characters in quotes.

## When it arrives

Act on the notes first: they say what to change. Take approved items forward, drop the
rejected ones, and for the next round write a new `session` with only what is still
open plus the new variants.
