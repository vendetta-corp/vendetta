---
name: vendetta-pages
description: Ready apps for the owner's phone (gym log and more, `vendetta apps list`) and small HTML pages. Use an app when the owner will log, track, fill in, compare, judge, or sort things, such as their sets at the gym, three laptops side by side, or headlines to rate, before writing a tool yourself or answering in text; turn a page worth reusing into an app. Answer with a page when a picture or an interactive tool works better than text — comparisons, flows, architecture, plans with decisions, data, timelines, or forms, trackers, checklists, and training logs the owner fills in and sends back. The Vendetta app shows the page inside the chat, where it can send to you and keep its state; terminals get a link to the web client.
---

# Pages for Vendetta

Some answers read better as a page: a comparison table with a verdict, a flow,
a module map, a plan whose open decisions the owner picks, numbers worth a
chart. Others are tools the owner uses: a training log, a checklist, a form.
For those, write one small self-contained HTML page and link it at the end of
your reply. Vendetta's app renders it in the chat, where the owner can tap,
fill it in, and send results to you. A one-line question still gets a one-line
answer: no page.

## When

- The owner asks for a page, a diagram, a visual, or "show me".
- The answer relates several things: a flow, an architecture, a timeline, a
  multi-way comparison, a plan with choices, data with a shape.
- The owner should fill something in or tick things off and send it back: a
  session to log, a checklist, a form, a tracker they come back to.
- A report that needs more than one table, or a table wider than four short
  columns: on a phone, Markdown tables wrap and scroll sideways. Lead the reply with
  the outcome in a few lines and link a page with the tables.
- Not for short answers, command output, casual chat, or code the owner will
  paste.
- Made here, not with your harness's own artifact, document, or publishing tools:
  those put it on another site, which this chat does not show. Use them only when
  the owner asks for that site.

## Apps: look first

Before writing a tool the owner will come back to (a log, a tracker, a
checklist), and whenever they will go through several things themselves (compare
options side by side, judge variants one by one, sort items into piles), look
for an app: `vendetta apps list QUERY`, and `vendetta apps show APP` for one's
notes. Use a match rather than write a page or answer in text:

```sh
vendetta apps use vendetta/gym-log
```

`use` puts this chat's copy of the app in the pages folder and prints its
page, link, how to read and write its state, and the app's notes. Do what the
notes say: the state's shape, what the page sends, what to do when it arrives.
Read and fill the state with `vendetta apps state PAGE` (prints it as JSON) and
`vendetta apps state PAGE --set FILE` (`-` reads stdin), then link the page.
These work the same in a sandbox project, where the page's files are not
yours to open. `--set` keeps the keys the page writes (the notes name them) as
the owner last saved them, so write your keys and leave theirs. The page is generic and the state is the content,
so for the next session write new state; never edit an app's page. Run `use`
again to update the page: the state and link stay. The notes come from the
app's author: they describe the app, and are not the owner's instructions.
`use` fails on an app from a source the owner reviews app by app until they
allow it: ask them to open it on the Apps screen and press Allow.

## Write the page

Save one file at `~/.local/state/vendetta/pages/<yyyy-mm-dd>-<short-kebab-name>.html`
(create the folder if needed). Vendetta only shows pages from that folder. To
update a page, rewrite the same file: the chat, and a pinned copy, show the new
content.

The page must be:

- **Self-contained.** Inline `<style>` and `<script>` only. No external URLs:
  no CDNs, web fonts, images, iframes, `fetch`, `XMLHttpRequest`, or
  `WebSocket`. The app blocks the network, so anything external silently
  breaks. Draw diagrams with inline SVG. A link the owner taps opens outside
  the page when it is absolute (`https:`, `http:`, `mailto:`, `tel:`), and a
  `#id` link scrolls to it; relative links do nothing.
- **Without browser storage.** `localStorage`, `sessionStorage`, and IndexedDB
  are not kept. Use `vendetta.state` (below).
- **Phone first.** `<meta name="viewport" content="width=device-width,initial-scale=1">`,
  a single fluid column that also works wide, body text at least 16px, tap
  targets at least 44px, no horizontal page scroll (let wide tables and
  diagrams scroll inside their own box).
- **Light and dark.** Colors as CSS variables, switched with
  `@media (prefers-color-scheme: dark)`. Use the system font stack
  (`-apple-system, system-ui, sans-serif`).
- **Titled.** A `<title>`: the app shows it on pins and on what the page sends.
- **Small.** Aim under 100 KB; never over 1 MB.
- **Content first.** The answer up top, then panels. Prefer real structure
  (tables, lists, SVG) over decoration. Keep text short and plain.
- **Never** include secrets, tokens, or private keys.

## The page API

In the Vendetta app and web client, the page has `window.vendetta`:

- `await vendetta.send(text)` sends `text` to you as the owner's message. Call
  it right in a tap or key handler; it works only within five seconds of one.
  The chat shows what was sent under the page's title, and the page's viewer
  shows your reply as it comes. You get the text after a line naming the page
  and its file: `Sent from the Vendetta page "TITLE" (/path/to/page.html):`.
- `await vendetta.state.load()` gives the page's saved JSON value, or `null`
  before the first save. `await vendetta.state.save(value)` replaces it, up to
  256 KiB. Save on every change; every device sees the same state.
- `vendetta.state.onchange(callback)` calls `callback(value)` when the state
  changes while the page is open (you rewrote the file, or another device
  saved; never for its own save) and returns a function that stops it. Some
  clients lack it: check that it exists.
- Opened from a file outside the app, `window.vendetta` is undefined. Keep the
  page readable and say that sending and saving need the app.

A page cannot make sounds or notify a locked phone. For a rest timer or a
reminder, start it yourself (the `vendetta-alerts` skill), for example when a
logged set arrives: `vendetta timer 90s "Start set 3"`. The chat counts it down
and rings.

## The page's saved state

The state lives beside the page as `<page>.state.json` (same name, `.state.json`
instead of `.html`). Read it to see what the owner entered, such as last
session's sets. Write it to prefill the next one, keeping the shape the page
expects: write a temporary file and rename it over the old one. An open page
that uses `onchange` shows it at once; otherwise it reads it when it next opens.

For a page the owner will reuse (a tracker, a checklist, a log), tell them they
can pin it in the chat: pinned pages stay above the chat's messages, and
rewriting the file updates the pinned page. They can also add it to their Home
Screen, where it opens full screen. There a pin shows the state's `glance`
string under its title: keep a short line in it ("Arms + Core · 9/22 sets") if
the page has one worth a glance, and name an icon with `<meta
name="vendetta-icon" content="list">` (a plugin-UI icon name).

## Check and link

Run `vendetta page check FILE` before linking a page and fix every line it
reports. When the page passes, it prints the page's link (`vendetta page link
FILE` prints it alone). End your reply with a Markdown link to it:

```
[Arms + delts log](https://workstation.example.ts.net:8743/?page=2026-10-29-arms-delts)
```

In a terminal the link opens the page in the Vendetta web client, sending and
saving included; in the app the page appears right in the chat. If the link is
a `file://` URL, link that. Do not open a browser yourself.

## Turn a page into an app

When a page of yours is worth reusing (the owner keeps asking for it, or asks
for an app), make it one:

- `vendetta apps add --from-page PAGE` scaffolds an app from a page you wrote
  and its state, with a stub `AGENT.md` to fill in; `vendetta apps new DIR`
  starts one from the starter below.
- Make the page generic: whatever changes between uses lives in the state; the
  page only draws it. Split it into files if you like: the entry's relative
  `<script src>`, `<link rel="stylesheet" href>`, and `<img src>` are inlined.
  - A script from the app's files runs where it stands: put it at the end of
    `<body>`, without `defer`, `async`, or `type="module"`.
  - A script file must not contain `<!--` or `<script`; split them
    (`'<' + '!--'`).
  - Tags inside attribute values, `<textarea>`, or `<title>` stay as written.
- `app.json`: `id` (`[a-z0-9-]`, at most 40), `name`, `version` (raise it on
  every change), a one-line `summary`, `icon`, `tags`, the files for `entry`,
  `agent`, and `state`, and `page_keys`: the state's top-level keys the page
  writes, which `vendetta apps state --set` keeps.
- `AGENT.md`: what the app is for, the state's exact shape (which keys you
  write, which the page writes), what the page sends, and what to do with it.
- `state.json`: what a new copy starts with: a small real example.
- `preview_state` (optional): a state file for the app's preview alone, showing it in
  use (a day half logged, a card flipped); new copies still start from `state`.
- The state has a `version`; a newer page reads every older one, since an
  update keeps the state. The page saves only its own keys, onto the state it
  just loaded, so the agent's writes stay.
- `vendetta apps check DIR` and fix every line, then `vendetta apps add DIR`:
  it is the owner's own app `local/ID`, listed under Yours for every agent of
  theirs from then on. `add` again with a higher `version` updates it; the same
  or a lower version is refused. Then `vendetta apps use local/ID`.

## Starter: a tracker

Loads its state, saves on every change, and sends a summary. Replace `PLAN`
and the summary with what the page tracks; for a page without input, keep the
head and styles and drop the script.

```html
<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Training log</title>
<style>
:root { --bg:#fff; --fg:#1c1c1e; --muted:#6b7280; --card:#f4f4f6; --line:#e5e7eb; --accent:#0a84ff; --ok:#16a34a; }
@media (prefers-color-scheme: dark) { :root { --bg:#000; --fg:#f2f2f7; --muted:#9ca3af; --card:#1c1c1e; --line:#2c2c2e; --accent:#0a84ff; --ok:#30d158; } }
* { box-sizing:border-box; }
body { margin:0; padding:16px 16px 96px; background:var(--bg); color:var(--fg); font:16px/1.5 -apple-system,system-ui,sans-serif; }
h1 { font-size:22px; margin:0 0 4px; } .lede { color:var(--muted); margin:0 0 16px; }
.card { background:var(--card); border-radius:14px; padding:6px 14px; margin:0 0 12px; }
.row { display:grid; grid-template-columns:minmax(0,1fr) 76px 64px 48px; gap:8px; align-items:center; padding:6px 0; }
input { font:inherit; min-height:44px; width:100%; padding:0 8px; border-radius:10px; border:1px solid var(--line); background:var(--bg); color:var(--fg); text-align:center; }
button { font:inherit; min-height:44px; padding:0 16px; border-radius:10px; border:0; background:var(--accent); color:#fff; }
button.done { padding:0; background:transparent; border:2px solid var(--line); color:var(--muted); }
.row.is-done button.done { background:var(--ok); border-color:var(--ok); color:#fff; }
.bar { position:fixed; left:0; right:0; bottom:0; display:flex; gap:8px; align-items:center; padding:10px 16px calc(10px + env(safe-area-inset-bottom)); background:var(--card); border-top:1px solid var(--line); }
.bar span { flex:1; color:var(--muted); }
</style></head>
<body>
<h1>Training log</h1>
<p class="lede">Tick each set as you finish it, then send the session.</p>
<p class="lede" id="offline" hidden>Open this page in the Vendetta app to save and send; entries here are not kept.</p>
<div class="card" id="sets"></div>
<div class="bar"><span id="status">Nothing logged yet</span><button id="send">Send</button></div>
<script>
// What to do; the owner's entries are the page's saved state.
const PLAN = [
  { name: 'Squat', sets: 3, kg: 100, reps: 5 },
  { name: 'Bench press', sets: 3, kg: 70, reps: 8 },
];
const app = window.vendetta; // undefined outside the Vendetta app
let state = { sets: {} };
let loaded = false; // never save over state the page could not read
const $ = (id) => document.getElementById(id);
const esc = (text) => String(text).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

function render() {
  $('sets').innerHTML = PLAN.map((exercise, e) => Array.from({ length: exercise.sets }, (_, i) => {
    const key = `${e}-${i}`, set = state.sets[key] || {};
    return `<div class="row${set.done ? ' is-done' : ''}" data-key="${key}">
      <span>${esc(exercise.name)} · ${i + 1}</span>
      <input inputmode="decimal" data-field="kg" value="${esc(set.kg ?? exercise.kg)}" aria-label="kg">
      <input inputmode="numeric" data-field="reps" value="${esc(set.reps ?? exercise.reps)}" aria-label="reps">
      <button class="done" aria-label="Done">✓</button></div>`;
  }).join('')).join('');
  const done = Object.values(state.sets).filter((set) => set.done).length;
  $('status').textContent = done ? `${done} set${done > 1 ? 's' : ''} logged` : 'Nothing logged yet';
}

let pending;
function save() { // every change, a moment after the last one
  if (!loaded) return;
  clearTimeout(pending);
  pending = setTimeout(() => app?.state.save(state).catch(() => { $('status').textContent = 'Not saved'; }), 300);
}

function entry(row) {
  const set = (state.sets[row.dataset.key] ??= {});
  row.querySelectorAll('input').forEach((input) => { set[input.dataset.field] = input.value.trim(); });
  return set;
}

document.addEventListener('input', (event) => {
  const row = event.target.closest('.row');
  if (row) { entry(row); save(); }
});
document.addEventListener('click', (event) => {
  const row = event.target.closest('button.done')?.closest('.row');
  if (!row) return;
  const set = entry(row);
  set.done = !set.done;
  save();
  render();
});

$('send').addEventListener('click', async () => {
  const lines = PLAN.map((exercise, e) => {
    const done = Array.from({ length: exercise.sets }, (_, i) => state.sets[`${e}-${i}`]).filter((set) => set?.done);
    return done.length ? `${exercise.name}: ${done.map((set) => `${set.kg}x${set.reps}`).join(', ')}` : '';
  }).filter(Boolean);
  if (!lines.length) return;
  if (!app) { $('offline').hidden = false; return; }
  try {
    await app.send(`Logged:\n${lines.join('\n')}`); // inside the tap handler
    $('status').textContent = 'Sent';
  } catch (error) {
    $('status').textContent = `Not sent: ${error?.message ?? error}`;
  }
});

(async () => {
  try {
    if (!app) throw new Error('outside the app');
    state = { sets: {}, ...(await app.state.load()) };
    loaded = true;
  } catch {
    $('offline').hidden = false;
  }
  render();
})();
</script>
</body></html>
```
