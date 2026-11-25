// Gym log: draws whatever session its state holds. The trainer agent writes
// everything but `log`; this page writes only `log` (AGENT.md has the shape).
const VERSION = 1;
const app = window.vendetta; // undefined outside the Vendetta app
let doc = null; // the whole state
let loaded = false; // never save over state the page could not read
const $ = (id) => document.getElementById(id);
const esc = (text) => String(text ?? '').replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
const exercises = () => doc.exercises;
const keyOf = (ex, e) => String(ex.id ?? e);
const total = () => exercises().reduce((sum, ex) => sum + (ex.sets || 0), 0);
const doneSets = () => Object.values(doc.log.sets).filter((s) => s.done).length;
const trainer = () => doc.trainer || 'trainer';

// A loaded value, made safe to draw, or null when it holds no session.
function normalize(value) {
  if (!value || typeof value !== 'object' || !Array.isArray(value.exercises)) return null;
  const log = value.log && typeof value.log === 'object' ? value.log : {};
  log.sets = log.sets && typeof log.sets === 'object' ? log.sets : {};
  log.warm = log.warm && typeof log.warm === 'object' ? log.warm : {};
  value.log = log;
  return value;
}

function fmt(sec) { sec = Math.max(0, Math.round(sec)); return Math.floor(sec / 60) + ':' + String(sec % 60).padStart(2, '0'); }
let toastTimer;
function toast(text) { const t = $('toast'); t.textContent = text; t.classList.add('show'); clearTimeout(toastTimer); toastTimer = setTimeout(() => t.classList.remove('show'), 2600); }

function render() {
  const has = !!doc;
  $('empty').hidden = !(loaded && !has);
  for (const id of ['bar', 'foot', 'note-box']) $(id).hidden = !has;
  if (!has) { $('list').innerHTML = ''; $('warmup').innerHTML = ''; return; }
  const log = doc.log;
  $('newer').hidden = !(doc.version > VERSION);
  $('title').textContent = doc.title || 'Gym log';
  document.title = doc.title || 'Gym log';
  $('lede').textContent = [doc.date, doc.note].filter(Boolean).join(' · ');
  $('planned').textContent = doc.minutes ? `/ ${doc.minutes}:00` : '';
  $('warmup').innerHTML = (doc.warmup || []).map((w, i) =>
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

function unsent() { return Object.values(doc.log.sets).filter((s) => s.done && !s.sent).length; }
function noteUnsent() { const note = (doc.log.note || '').trim(); return note && note !== doc.log.note_sent ? note : ''; }

function update() {
  const done = doneSets(), all = total();
  $('prog').style.width = all ? `${(done / all) * 100}%` : '0';
  $('count').textContent = `${done}/${all} sets`;
  const n = unsent(), note = noteUnsent();
  $('send').disabled = !n && !note;
  $('send').textContent = n ? `Send ${n} set${n > 1 ? 's' : ''} to ${trainer()}` : note ? `Send note to ${trainer()}` : 'Nothing new to send';
  exercises().forEach((ex, e) => {
    const id = keyOf(ex, e);
    const complete = ex.sets > 0 && Array.from({ length: ex.sets }, (_, i) => doc.log.sets[`${id}-${i}`]?.done).every(Boolean);
    $('c-' + e)?.classList.toggle('complete', complete);
  });
}

// Saves only `log`, onto the latest stored state, so the trainer's edits to the
// plan stay; a different `session` means the trainer wrote a new one: show it.
let pending;
function save() { if (!loaded || !app) return; clearTimeout(pending); pending = setTimeout(flush, 300); }
async function flush() {
  clearTimeout(pending);
  if (!loaded || !app || !doc) return;
  try {
    const stored = normalize(await app.state.load());
    if (stored && stored.session !== doc.session) { doc = stored; render(); tick(); toast(`New session from your ${trainer()}`); return; }
    const plan = (value) => JSON.stringify({ ...value, log: null });
    const next = { ...(stored ?? doc), log: doc.log };
    await app.state.save(next);
    const changed = stored && plan(stored) !== plan(doc);
    doc = next;
    if (changed) render();
  } catch {
    toast('Not saved');
  }
}

async function reload() {
  if (!app) return;
  try {
    doc = normalize(await app.state.load());
    loaded = true;
  } catch {
    $('offline').hidden = false;
  }
  render(); tick();
}

function message() {
  const lines = [], keys = [];
  exercises().forEach((ex, e) => {
    const id = keyOf(ex, e), parts = [];
    for (let i = 0; i < (ex.sets || 0); i++) {
      const k = `${id}-${i}`, s = doc.log.sets[k];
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
  const minutes = doc.log.start ? Math.round((Date.now() - doc.log.start) / 60000) : 0;
  const head = [doc.title, doc.date, `${done}/${all} sets`, minutes ? `${minutes} min` : ''].filter(Boolean).join(' · ');
  if (all && done === all) lines.push('Session complete.');
  return { text: `${head}\n${lines.join('\n')}`, keys, note };
}

async function send() { // only from a tap handler: vendetta.send needs one
  const out = message();
  if (!out) return;
  if (!app) { $('offline').hidden = false; toast('Sending needs the Vendetta app'); return; }
  try {
    await app.send(out.text);
    out.keys.forEach((k) => { doc.log.sets[k].sent = true; });
    if (out.note) doc.log.note_sent = out.note;
    save(); render();
    toast(`Sent to your ${trainer()}`);
  } catch (error) {
    toast(`Not sent: ${error?.message ?? error}`);
  }
}

document.addEventListener('click', (event) => {
  if (!doc) return;
  const log = doc.log;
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
  if (doc.send_each_set) send();
});

document.addEventListener('input', (event) => {
  if (!doc) return;
  if (event.target.id === 'note') { doc.log.note = event.target.value; save(); update(); return; }
  const input = event.target.closest('.set input');
  if (!input) return;
  const k = input.closest('.set').dataset.k;
  doc.log.sets[k] = { ...(doc.log.sets[k] || {}), [input.dataset.f]: input.value.trim() };
  save();
});

$('send').addEventListener('click', send);
$('skip').addEventListener('click', () => { doc.log.rest_end = null; save(); tick(); });
$('plus').addEventListener('click', () => { if (doc.log.rest_end) { doc.log.rest_end += 30000; save(); tick(); } });
let clearArmed;
$('clear').addEventListener('click', () => {
  if (!clearArmed) {
    $('clear').textContent = 'Tap again to clear every set';
    clearArmed = setTimeout(() => { clearArmed = null; $('clear').textContent = 'Clear entries'; }, 4000);
    return;
  }
  clearTimeout(clearArmed); clearArmed = null;
  $('clear').textContent = 'Clear entries';
  doc.log = { sets: {}, warm: {} };
  save(); render(); tick();
});

let buzzed = false;
function tick() {
  if (!doc) return;
  const log = doc.log;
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

document.addEventListener('visibilitychange', () => {
  if (!loaded) return;
  if (document.hidden) flush(); else reload();
});

// The trainer rewrote the state, or another device saved: a new session shows at once,
// with a word; the same session takes the newer state. Older apps have no onchange.
function changed(value) {
  const next = normalize(value);
  if (!next) return;
  const fresh = !doc || next.session !== doc.session;
  doc = next; loaded = true;
  render(); tick();
  if (fresh) toast(`New session from your ${trainer()}`);
}

(async () => {
  if (!app) { $('offline').hidden = false; render(); return; }
  await reload();
  app.state.onchange?.(changed);
  setInterval(tick, 1000);
})();
