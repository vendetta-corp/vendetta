---
name: muxscope-pages
description: Answer with a small interactive HTML page when a picture explains better than text — comparisons, flows, architecture, plans with decisions, data, timelines, or whenever the owner asks for a page. The Muxscope app shows the page inside the chat; terminals get a link.
---

# Pages for Muxscope

Some answers read better as a page: a comparison table with a verdict, a
sequence or flow, a module map, a plan whose open decisions the owner picks,
numbers worth a chart, a step-by-step walkthrough. For those, write one small
self-contained HTML page and link it at the end of your reply. Muxscope's app
renders it in the chat, where the owner can tap, scroll, and interact with it.
A one-line question still gets a one-line answer: no page.

## When

- The owner asks for a page, a diagram, a visual, or "show me".
- The answer relates several things: a flow, an architecture, a timeline, a
  multi-way comparison, a plan with choices, data with a shape.
- Not for short answers, command output, casual chat, or code the owner will
  paste.

## Write the page

Save exactly one file at `~/.local/state/muxscope/pages/<yyyy-mm-dd>-<short-kebab-name>.html`
(create the folder if needed). Muxscope only attaches pages from that folder.

The page must be:

- **Self-contained.** Inline `<style>` and `<script>` only. No external URLs:
  no CDNs, web fonts, images, iframes, or network requests. The app blocks the
  network, so anything external silently breaks. Draw diagrams with inline SVG.
- **Phone first.** `<meta name="viewport" content="width=device-width,initial-scale=1">`,
  a single fluid column that also works wide, body text at least 16px, tap
  targets at least 44px, and no horizontal page scroll (let wide tables and
  diagrams scroll inside their own box).
- **Light and dark.** Colors as CSS variables, switched with
  `@media (prefers-color-scheme: dark)`. Use the system font stack
  (`-apple-system, system-ui, sans-serif`).
- **Small.** Aim under 100 KB; never over 1 MB.
- **Content first.** A clear title, the answer up top, then panels. Prefer
  real structure (tables, lists, SVG) over decoration. Keep text short and
  plain.
- **Interactive when it helps.** Tabs, toggles, a step-through, a slider, or
  sortable columns are welcome. Keep scripts small and dependency-free.
- **Never** include secrets, tokens, or private keys.

### Letting the owner answer on the page

When the page asks the owner to decide something, offer choices and a reply
button. In the Muxscope app the button can put the answer into the message
box; elsewhere it copies it:

```js
function reply(text) {
  const bridge = window.webkit?.messageHandlers?.muxscope;
  if (bridge) bridge.postMessage({ reply: text });
  else navigator.clipboard?.writeText(text);
}
```

### Starting point

```html
<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>TITLE</title>
<style>
:root { --bg:#fff; --fg:#1c1c1e; --muted:#6b7280; --card:#f4f4f6; --line:#e5e7eb; --accent:#0a84ff; }
@media (prefers-color-scheme: dark) { :root { --bg:#000; --fg:#f2f2f7; --muted:#9ca3af; --card:#1c1c1e; --line:#2c2c2e; --accent:#0a84ff; } }
* { box-sizing: border-box; }
body { margin:0; padding:16px; background:var(--bg); color:var(--fg); font:16px/1.5 -apple-system,system-ui,sans-serif; }
h1 { font-size:22px; margin:0 0 4px; } .lede { color:var(--muted); margin:0 0 16px; }
.card { background:var(--card); border-radius:14px; padding:14px; margin:0 0 12px; }
.scroll { overflow-x:auto; } table { border-collapse:collapse; width:100%; }
th, td { text-align:left; padding:8px; border-bottom:1px solid var(--line); }
button { font:inherit; min-height:44px; padding:0 16px; border-radius:10px; border:0; background:var(--accent); color:#fff; }
</style></head>
<body>
<h1>TITLE</h1><p class="lede">ONE-LINE ANSWER</p>
<div class="card">…</div>
<script>/* optional, small */</script>
</body></html>
```

## Reply

Give the answer in your reply as usual, kept concise, then end with a link to
the page using its absolute path:

```
[TCP handshake, step by step](file:///home/you/.local/state/muxscope/pages/2026-10-25-tcp-handshake.html)
```

In a terminal the owner opens the link; in the Muxscope app the page appears
right in the chat. Do not open a browser yourself.
