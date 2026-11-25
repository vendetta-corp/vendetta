#if DEBUG
// Generated from marketplace/gym-log (index.html with its stylesheets and scripts inlined, as
// `vendetta apps use` assembles it, and state.json) for the mock's apps. Regenerate when the
// app changes: tests/apps_device.py and the web's mock read the repository's copy directly.
enum MockAppPages {
    static let gymLog = #"""
<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
<title data-name="Gym log">Gym log</title>
<style>
:root { --bg:#fff; --fg:#1c1c1e; --muted:#6b7280; --card:#f4f4f6; --line:#e5e7eb; --accent:#0a84ff; --ok:#16a34a; --okbg:#dcfce7; --warn:#b45309; --input:#fff; }
@media (prefers-color-scheme: dark) { :root { --bg:#000; --fg:#f2f2f7; --muted:#9ca3af; --card:#1c1c1e; --line:#2c2c2e; --accent:#0a84ff; --ok:#30d158; --okbg:#0f2e1a; --warn:#ff9f0a; --input:#2c2c2e; } }
* { box-sizing:border-box; }
body { margin:0; padding:16px 16px 150px; background:var(--bg); color:var(--fg); font:16px/1.45 -apple-system,system-ui,sans-serif; }
h1 { font-size:22px; margin:0 0 2px; }
.lede { color:var(--muted); margin:0 0 12px; }
.progress { height:8px; background:var(--line); border-radius:4px; overflow:hidden; margin:0 0 16px; }
.progress > div { height:100%; width:0; background:var(--ok); transition:width .3s; }
.card { background:var(--card); border-radius:14px; padding:14px; margin:0 0 12px; }
.card.complete { outline:2px solid var(--ok); }
.group { font-size:13px; font-weight:600; color:var(--warn); text-transform:uppercase; letter-spacing:.04em; margin:0 0 4px; }
.head { display:flex; align-items:baseline; gap:8px; flex-wrap:wrap; }
.num { font-weight:700; color:var(--muted); min-width:24px; }
h2 { font-size:18px; margin:0; flex:1; }
.form { color:var(--accent); text-decoration:none; font-size:15px; padding:10px 0 10px 8px; }
.rx { color:var(--muted); font-size:14px; margin:2px 0 8px; }
.meta { display:grid; gap:2px; margin:0 0 8px; font-size:15px; }
.meta b { display:inline-block; min-width:52px; }
.muted { color:var(--muted); }
details { margin:0 0 8px; font-size:15px; }
summary { cursor:pointer; color:var(--muted); min-height:32px; display:flex; align-items:center; }
details ul { margin:4px 0 0; padding-left:20px; }
.warm { display:flex; flex-wrap:wrap; gap:8px; margin:0 0 12px; }
.chip { min-height:44px; padding:0 14px; border-radius:22px; border:1px solid var(--line); background:var(--input); color:var(--fg); font:inherit; font-size:15px; }
.chip.on { background:var(--okbg); border-color:var(--ok); color:var(--ok); text-decoration:line-through; }
.set { display:grid; grid-template-columns:52px minmax(0,1fr) 18px minmax(0,1fr) 52px; gap:8px; align-items:center; padding:6px 0; border-top:1px solid var(--line); }
.set.nokg { grid-template-columns:52px minmax(0,1fr) 52px; }
.set .lbl { font-weight:600; color:var(--muted); font-size:15px; }
.set input { width:100%; min-height:44px; border-radius:10px; border:1px solid var(--line); background:var(--input); color:var(--fg); font:inherit; font-size:18px; text-align:center; }
.set .x { text-align:center; color:var(--muted); }
.unit { font-size:12px; color:var(--muted); text-align:center; margin-top:-2px; }
.done { min-height:44px; width:52px; border-radius:10px; border:2px solid var(--line); background:transparent; color:var(--muted); font-size:20px; }
.set.isdone .done { background:var(--ok); border-color:var(--ok); color:#fff; }
.set.isdone input { border-color:var(--ok); }
.set.sent .lbl::after { content:" ✓"; color:var(--ok); }
.note { display:grid; gap:6px; margin:4px 0 12px; color:var(--muted); font-size:15px; }
.note textarea { font:inherit; font-size:16px; color:var(--fg); background:var(--input); border:1px solid var(--line); border-radius:10px; padding:10px; resize:vertical; }
.bar { position:fixed; left:0; right:0; bottom:0; background:var(--card); border-top:1px solid var(--line); padding:10px 16px calc(10px + env(safe-area-inset-bottom)); display:grid; gap:8px; }
.row { display:flex; gap:8px; align-items:center; }
.clock { flex:1; min-width:0; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; font-variant-numeric:tabular-nums; }
.clock b { font-size:20px; }
.rest { font-variant-numeric:tabular-nums; font-weight:700; font-size:20px; }
.rest.go { color:var(--ok); }
button.p { font:inherit; min-height:44px; padding:0 16px; border-radius:10px; border:0; background:var(--accent); color:#fff; font-weight:600; }
button.s { font:inherit; min-height:44px; padding:0 12px; border-radius:10px; border:1px solid var(--line); background:transparent; color:var(--fg); }
button:disabled { opacity:.45; }
#send { flex:1; }
#clear { margin-top:8px; }
.toast { position:fixed; left:16px; right:16px; top:12px; background:var(--fg); color:var(--bg); padding:12px 14px; border-radius:12px; font-weight:600; opacity:0; transform:translateY(-10px); transition:all .25s; pointer-events:none; z-index:9; }
.toast.show { opacity:1; transform:none; }
.foot { color:var(--muted); font-size:14px; margin:16px 0 0; }
</style>
</head>
<body>
<h1 id="title">Gym log</h1>
<p class="lede" id="lede"></p>
<p class="lede" id="offline" hidden>Open this page in the Vendetta app to see today's session, save, and send.</p>
<p class="lede" id="empty" hidden>No session yet: ask your trainer for today's plan.</p>
<p class="lede" id="newer" hidden>This session was written for a newer gym log; ask your trainer to update the app.</p>
<div class="progress"><div id="prog"></div></div>
<div class="warm" id="warmup"></div>
<div id="list"></div>
<label class="note" id="note-box" hidden><span>Note for your trainer</span>
<textarea id="note" rows="2" placeholder="How it felt, pain, what to change"></textarea></label>
<p class="foot" id="foot" hidden>Tick ✓ after each set: it starts the rest countdown and carries the weight to the next set. Send puts the new sets in a message to your trainer.
<br><button class="s" id="clear">Clear entries</button></p>

<div class="bar" id="bar" hidden>
  <div class="row">
    <div class="clock"><span class="muted">Session</span> <b id="elapsed">0:00</b> <span class="muted" id="planned"></span></div>
    <span class="rest" id="rest"></span>
    <button class="s" id="plus" hidden>+30s</button>
    <button class="s" id="skip" hidden>Skip</button>
  </div>
  <div class="row">
    <span class="muted" id="count"></span>
    <button class="p" id="send" disabled>Send</button>
  </div>
</div>
<div class="toast" id="toast" role="status"></div>
<script>
// State for this page: loads it, saves only the page's own keys onto the latest
// stored state (the agent's writes stay), follows the state file live where the
// client can (vendetta.state.onchange) and on coming back to the screen, and
// switches to a new `session`.
const Page = (() => {
  const app = window.vendetta; // undefined outside the Vendetta app
  const P = {
    app, doc: null, loaded: false, VERSION: 1,
    own: [], // the keys this page writes
    valid: (value) => !!value, // whether a loaded value holds something to draw
    prepare: () => {}, // fills in the page's own keys on a loaded value
    render: () => {},
  };
  const $ = (id) => document.getElementById(id);
  P.$ = $;
  P.esc = (text) => String(text ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);

  let toastTimer;
  P.toast = (text) => {
    const t = $('toast'); t.textContent = text; t.classList.add('show');
    clearTimeout(toastTimer); toastTimer = setTimeout(() => t.classList.remove('show'), 2600);
  };

  function normalize(value) {
    if (!value || typeof value !== 'object' || !P.valid(value)) return null;
    P.prepare(value);
    return value;
  }

  // Draws the notices and hands the session to the app's render.
  P.draw = () => {
    const doc = P.doc;
    $('empty').hidden = !(P.loaded && !doc);
    $('newer').hidden = !(doc && doc.version > P.VERSION);
    document.querySelectorAll('[data-needs-doc]').forEach((el) => { el.hidden = !doc; });
    if (doc) {
      $('title').textContent = doc.title || document.querySelector('title').dataset.name;
      document.title = $('title').textContent;
      $('lede').textContent = doc.note || '';
      $('lede').hidden = !doc.note;
    }
    P.render();
  };

  const plan = (value) => JSON.stringify({ ...value, ...Object.fromEntries(P.own.map((k) => [k, null])) });
  let pending, dirty = false; // dirty: the page's own keys have changes not saved yet
  P.save = () => {
    if (!P.loaded || !app) return;
    dirty = true;
    clearTimeout(pending);
    pending = setTimeout(flush, 300);
  };
  async function flush() {
    clearTimeout(pending);
    if (!P.loaded || !app || !P.doc) return;
    dirty = false;
    try {
      const stored = normalize(await app.state.load());
      if (stored && stored.session !== P.doc.session) {
        P.doc = stored; P.draw(); P.toast('A new one arrived from your agent');
        return;
      }
      const next = { ...(stored ?? P.doc) };
      for (const key of P.own) next[key] = P.doc[key];
      await app.state.save(next);
      const changed = stored && plan(stored) !== plan(P.doc);
      P.doc = next;
      if (changed) P.draw();
    } catch {
      P.toast('Not saved');
    }
  }
  P.flush = flush;

  // Redraws now, or once the owner leaves the field they are typing in.
  let deferred = false;
  const typing = () => document.activeElement?.matches?.('input:not([readonly]), textarea, select');
  function redraw() { if (typing()) deferred = true; else P.draw(); }
  document.addEventListener('focusout', () => setTimeout(() => { if (deferred && !typing()) { deferred = false; P.draw(); } }, 0));

  // A new value from the state file (the agent) or another device's save.
  function adopt(value) {
    const next = normalize(value);
    if (!next || !P.loaded) return;
    if (!P.doc || next.session !== P.doc.session) {
      const had = !!P.doc;
      P.doc = next; deferred = false; P.draw();
      if (had) P.toast('A new one arrived from your agent');
      return;
    }
    if (dirty) for (const key of P.own) next[key] = P.doc[key]; // unsaved edits here win
    P.doc = next;
    redraw();
  }

  async function reload() {
    try {
      P.doc = normalize(await app.state.load());
      P.loaded = true;
    } catch {
      $('offline').hidden = false;
    }
    P.draw();
  }

  // Sends from a tap handler (vendetta.send needs one); `after` runs once sent.
  P.send = async (text, after) => {
    if (!text) return;
    if (!app) { $('offline').hidden = false; P.toast('Sending needs the Vendetta app'); return; }
    try {
      await app.send(text);
      after?.();
      P.save(); P.draw();
      P.toast('Sent');
    } catch (error) {
      P.toast(`Not sent: ${error?.message ?? error}`);
    }
  };

  P.start = async (options) => {
    Object.assign(P, options);
    document.addEventListener('visibilitychange', () => {
      if (!P.loaded) return;
      if (document.hidden) flush(); else reload();
    });
    if (!app) { $('offline').hidden = false; P.draw(); return; }
    await reload();
    try { if (typeof app.state.onchange === 'function') P.unwatch = app.state.onchange(adopt); } catch {}
  };
  return P;
})();
</script>
<script>
// Gym log: draws whatever session its state holds. The trainer agent writes
// everything but `log`; this page writes only `log` (AGENT.md has the shape).
// Loading, saving, and following the state file are core.js's (Page).
const { $, esc } = Page;
const app = Page.app; // undefined outside the Vendetta app
const toast = Page.toast;
const save = () => Page.save();
const exercises = () => Page.doc.exercises;
const keyOf = (ex, e) => String(ex.id ?? e);
const total = () => exercises().reduce((sum, ex) => sum + (ex.sets || 0), 0);
const doneSets = () => Object.values(Page.doc.log.sets).filter((s) => s.done).length;
const trainer = () => Page.doc.trainer || 'trainer';

// A loaded value, made safe to draw.
function prepare(value) {
  const log = value.log && typeof value.log === 'object' ? value.log : {};
  log.sets = log.sets && typeof log.sets === 'object' ? log.sets : {};
  log.warm = log.warm && typeof log.warm === 'object' ? log.warm : {};
  value.log = log;
}

function fmt(sec) { sec = Math.max(0, Math.round(sec)); return Math.floor(sec / 60) + ':' + String(sec % 60).padStart(2, '0'); }

function render() {
  const has = !!Page.doc;
  for (const id of ['bar', 'foot', 'note-box']) $(id).hidden = !has;
  if (!has) { $('list').innerHTML = ''; $('warmup').innerHTML = ''; return; }
  const log = Page.doc.log;
  $('lede').textContent = [Page.doc.date, Page.doc.note].filter(Boolean).join(' · ');
  $('lede').hidden = !$('lede').textContent;
  $('planned').textContent = Page.doc.minutes ? `/ ${Page.doc.minutes}:00` : '';
  $('warmup').innerHTML = (Page.doc.warmup || []).map((w, i) =>
    `<button class="chip${log.warm['w' + i] ? ' on' : ''}" data-warm="w${i}">${esc(w)}</button>`).join('');
  $('list').innerHTML = exercises().map((ex, e) => {
    const id = keyOf(ex, e), noKg = ex.kg === null, unit = ex.unit || 'reps';
    const rows = Array.from({ length: ex.sets || 0 }, (_, i) => {
      const k = `${id}-${i}`, s = log.sets[k] || {};
      const kg = noKg ? '' : `<div><input data-f="kg" inputmode="decimal" value="${esc(s.kg ?? ex.kg ?? '')}" placeholder="kg" aria-label="kg"><div class="unit">kg</div></div><span class="x">×</span>`;
      return `<div class="set${noKg ? ' nokg' : ''}${s.done ? ' isdone' : ''}${s.sent ? ' sent' : ''}" data-k="${esc(k)}" data-e="${e}" data-i="${i}">
        <span class="lbl">Set ${i + 1}</span>${kg}
        <div><input data-f="reps" inputmode="numeric" value="${esc(s.reps ?? '')}" placeholder="${esc(ex.target ?? '')}" aria-label="${esc(unit)}"><div class="unit">${esc(unit)}</div></div>
        <button class="done" aria-label="Set ${i + 1} done">✓</button></div>`;
    }).join('');
    const link = /^https?:\/\//.test(ex.link || '') ? `<a class="form" href="${esc(ex.link)}" target="_blank" rel="noopener">Form ↗</a>` : '';
    const meta = [ex.last && `<div><b>Last</b> <span class="muted">${esc(ex.last)}</span></div>`, ex.today && `<div><b>Today</b> ${esc(ex.today)}</div>`].filter(Boolean).join('');
    const cues = (ex.cues || []).length ? `<details><summary>Form cues</summary><ul>${ex.cues.map((c) => `<li>${esc(c)}</li>`).join('')}</ul></details>` : '';
    const rx = [ex.sets && ex.reps ? `${ex.sets} × ${ex.reps}` : '', ex.rest ? `rest ${fmt(ex.rest)}` : ''].filter(Boolean).join(' · ');
    return `<section class="card" id="c-${e}">
      ${ex.group ? `<div class="group">${esc(ex.group)}</div>` : ''}
      <div class="head">${ex.label ? `<span class="num">${esc(ex.label)}</span>` : ''}<h2>${esc(ex.name)}</h2>${link}</div>
      ${rx ? `<div class="rx">${esc(rx)}</div>` : ''}
      ${meta ? `<div class="meta">${meta}</div>` : ''}${cues}${rows}
    </section>`;
  }).join('');
  if (document.activeElement !== $('note')) $('note').value = log.note || '';
  update();
}

function unsent() { return Object.values(Page.doc.log.sets).filter((s) => s.done && !s.sent).length; }
function noteUnsent() { const note = (Page.doc.log.note || '').trim(); return note && note !== Page.doc.log.note_sent ? note : ''; }

function update() {
  const done = doneSets(), all = total();
  $('prog').style.width = all ? `${(done / all) * 100}%` : '0';
  $('count').textContent = `${done}/${all} sets`;
  const n = unsent(), note = noteUnsent();
  $('send').disabled = !n && !note;
  $('send').textContent = n ? `Send ${n} set${n > 1 ? 's' : ''} to ${trainer()}` : note ? `Send note to ${trainer()}` : 'Nothing new to send';
  exercises().forEach((ex, e) => {
    const id = keyOf(ex, e);
    const complete = ex.sets > 0 && Array.from({ length: ex.sets }, (_, i) => Page.doc.log.sets[`${id}-${i}`]?.done).every(Boolean);
    $('c-' + e)?.classList.toggle('complete', complete);
  });
}

function message() {
  const lines = [], keys = [];
  exercises().forEach((ex, e) => {
    const id = keyOf(ex, e), parts = [];
    for (let i = 0; i < (ex.sets || 0); i++) {
      const k = `${id}-${i}`, s = Page.doc.log.sets[k];
      if (!s?.done || s.sent) continue;
      const reps = `${s.reps}${ex.unit === 's' ? ' s' : ''}`;
      parts.push(s.kg ? `${s.kg}x${reps}` : reps);
      keys.push(k);
    }
    if (parts.length) lines.push(`${ex.short || ex.name}: ${parts.join(', ')}`);
  });
  const note = noteUnsent();
  if (note) lines.push(`Note: ${note}`);
  if (!lines.length) return null;
  const done = doneSets(), all = total();
  const minutes = Page.doc.log.start ? Math.round((Date.now() - Page.doc.log.start) / 60000) : 0;
  const head = [Page.doc.title, Page.doc.date, `${done}/${all} sets`, minutes ? `${minutes} min` : ''].filter(Boolean).join(' · ');
  if (all && done === all) lines.push('Session complete.');
  return { text: `${head}\n${lines.join('\n')}`, keys, note };
}

function send() { // only from a tap handler: vendetta.send needs one
  const out = message();
  if (!out) return;
  Page.send(out.text, () => {
    out.keys.forEach((k) => { Page.doc.log.sets[k].sent = true; });
    if (out.note) Page.doc.log.note_sent = out.note;
  });
}

document.addEventListener('click', (event) => {
  if (!Page.doc) return;
  const log = Page.doc.log;
  const chip = event.target.closest('[data-warm]');
  if (chip) {
    const k = chip.dataset.warm;
    log.warm[k] = !log.warm[k];
    chip.classList.toggle('on', log.warm[k]);
    log.start ??= Date.now();
    save(); tick();
    return;
  }
  const row = event.target.closest('button.done')?.closest('.set');
  if (!row) return;
  const ex = exercises()[+row.dataset.e], i = +row.dataset.i, k = row.dataset.k;
  const kgInput = row.querySelector('[data-f=kg]'), repsInput = row.querySelector('[data-f=reps]');
  const kg = kgInput ? kgInput.value.trim() : '';
  const reps = repsInput.value.trim() || String(ex.target ?? '');
  if (log.sets[k]?.done) {
    log.sets[k] = { kg, reps, done: false };
    row.classList.remove('isdone', 'sent');
    save(); update();
    return;
  }
  log.sets[k] = { kg, reps, done: true, at: Date.now() };
  repsInput.value = reps;
  row.classList.add('isdone'); row.classList.remove('sent');
  log.start ??= Date.now();
  const nextKey = `${keyOf(ex, +row.dataset.e)}-${i + 1}`;
  if (i + 1 < ex.sets && !log.sets[nextKey]?.done && kgInput) {
    log.sets[nextKey] = { ...(log.sets[nextKey] || {}), kg };
    const next = document.querySelector(`[data-k="${CSS.escape(nextKey)}"] [data-f=kg]`);
    if (next) next.value = kg;
  }
  if (ex.rest) log.rest_end = Date.now() + ex.rest * 1000;
  else { log.rest_end = null; if (ex.next) toast(`Now: ${ex.next}`); }
  save(); update(); tick();
  if (Page.doc.send_each_set) send();
});

document.addEventListener('input', (event) => {
  if (!Page.doc) return;
  if (event.target.id === 'note') { Page.doc.log.note = event.target.value; save(); update(); return; }
  const input = event.target.closest('.set input');
  if (!input) return;
  const k = input.closest('.set').dataset.k;
  Page.doc.log.sets[k] = { ...(Page.doc.log.sets[k] || {}), [input.dataset.f]: input.value.trim() };
  save();
});

$('send').addEventListener('click', send);
$('skip').addEventListener('click', () => { Page.doc.log.rest_end = null; save(); tick(); });
$('plus').addEventListener('click', () => { if (Page.doc.log.rest_end) { Page.doc.log.rest_end += 30000; save(); tick(); } });
let clearArmed;
$('clear').addEventListener('click', () => {
  if (!clearArmed) {
    $('clear').textContent = 'Tap again to clear every set';
    clearArmed = setTimeout(() => { clearArmed = null; $('clear').textContent = 'Clear entries'; }, 4000);
    return;
  }
  clearTimeout(clearArmed); clearArmed = null;
  $('clear').textContent = 'Clear entries';
  Page.doc.log = { sets: {}, warm: {} };
  save(); render(); tick();
});

let buzzed = false;
function tick() {
  if (!Page.doc) return;
  const log = Page.doc.log;
  $('elapsed').textContent = log.start ? fmt((Date.now() - log.start) / 1000) : '0:00';
  const rest = $('rest');
  if (log.rest_end) {
    const left = (log.rest_end - Date.now()) / 1000;
    $('skip').hidden = false;
    if (left > 0) {
      rest.textContent = `Rest ${fmt(left)}`; rest.classList.remove('go'); buzzed = false; $('plus').hidden = false;
    } else {
      rest.textContent = 'Go'; rest.classList.add('go'); $('plus').hidden = true;
      if (!buzzed) { buzzed = true; try { navigator.vibrate?.([200, 100, 200]); } catch {} }
      if (left < -20) { log.rest_end = null; save(); }
    }
  } else {
    rest.textContent = ''; $('skip').hidden = true; $('plus').hidden = true;
  }
}

Page.start({
  own: ['log'],
  valid: (v) => Array.isArray(v.exercises),
  prepare,
  render: () => { render(); tick(); },
}).then(() => setInterval(tick, 1000));
</script>
</body></html>

"""#

    static let gymLogState = #"""
{
 "version": 1,
 "session": "2026-01-05-full-body",
 "title": "Full body",
 "date": "2026-01-05",
 "note": "~45 min · last set of each exercise to 1 rep short",
 "minutes": 45,
 "trainer": "trainer",
 "send_each_set": false,
 "warmup": [
  "Arm circles",
  "Hip openers",
  "Empty bar × 10"
 ],
 "exercises": [
  {
   "id": "squat",
   "label": "1",
   "name": "Back squat",
   "short": "Squat",
   "sets": 3,
   "reps": "5–8",
   "kg": 60,
   "target": 8,
   "rest": 150,
   "last": "57.5 × 8, all 3 sets",
   "today": "60 kg × 8",
   "cues": [
    "Brace before each rep",
    "Knees track over the toes"
   ]
  },
  {
   "id": "press",
   "label": "2a",
   "name": "Dumbbell bench press",
   "short": "DB bench",
   "group": "Superset 2 · go straight to 2b",
   "next": "Cable row",
   "sets": 3,
   "reps": "8–10",
   "kg": 24,
   "target": 10,
   "rest": 0,
   "cues": [
    "Shoulder blades back and down"
   ]
  },
  {
   "id": "row",
   "label": "2b",
   "name": "Seated cable row",
   "short": "Cable row",
   "group": "Superset 2 · rest 90 s, then back to 2a",
   "sets": 3,
   "reps": "10–12",
   "kg": 45,
   "target": 12,
   "rest": 90,
   "cues": [
    "Chest up, pull to the belly",
    "Pause one second at the back"
   ]
  },
  {
   "id": "plank",
   "label": "3",
   "name": "Plank",
   "short": "Plank",
   "sets": 2,
   "reps": "30–45 s",
   "kg": null,
   "target": 40,
   "unit": "s",
   "rest": 45
  }
 ],
 "log": {}
}
"""#
}
#endif
