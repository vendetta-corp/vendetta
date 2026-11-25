// Triage: one item at a time to keep, drop, or put off, with an optional note;
// undo the last; sends the three lists. The page writes only `sorted`.
const { $, esc } = Page;
const doc = () => Page.doc;
const items = () => doc().items;
const sorted = () => doc().sorted;
const idOf = (item, i) => String(item.id ?? i);
const TO = ['keep', 'later', 'drop'];
const label = (to) => doc().labels?.[to] || { keep: 'Keep', drop: 'Drop', later: 'Later' }[to];
let current = null; // index shown; null: the first not sorted
let noteOpen = false;

const decision = (i) => sorted().to[idOf(items()[i], i)];
const firstOpen = () => { const i = items().findIndex((item, k) => !decision(k)); return i < 0 ? null : i; };
const shownIndex = () => (current != null && current < items().length ? current : firstOpen());

function render() {
  if (!doc()) return;
  const list = items(), done = list.filter((_, i) => decision(i)).length, at = shownIndex();
  TO.forEach((to) => { $(`l-${to}`).textContent = label(to); });
  $('prog').style.width = list.length ? `${(done / list.length) * 100}%` : '0';
  if (at == null) {
    $('item').className = 'card done-card';
    $('item').innerHTML = `<h2>All ${list.length} sorted</h2><p class="muted">Tap one below to change it, or send.</p>`;
  } else {
    const item = list[at], d = decision(at), note = sorted().notes[idOf(item, at)] || '';
    $('item').className = 'card item';
    $('item').innerHTML = `<span class="count">${done + (d ? 0 : 1)} of ${list.length}</span>
      ${item.meta ? `<p class="meta">${esc(item.meta)}</p>` : ''}<h2>${esc(item.title || item.text || `Item ${at + 1}`)}</h2>
      ${item.text && item.title ? `<p class="text">${esc(item.text)}</p>` : ''}
      ${/^https?:\/\//.test(item.link || '') ? `<a class="link" href="${esc(item.link)}" target="_blank" rel="noopener">Open ↗</a>` : ''}
      ${d ? `<p class="was">Now: ${esc(label(d.to))}</p>` : ''}`;
    if (document.activeElement !== $('note')) $('note').value = note;
    $('note-box').hidden = !(noteOpen || note);
  }
  document.querySelectorAll('.act').forEach((b) => { b.disabled = at == null; });
  $('add-note').disabled = at == null;
  $('undo').disabled = !sorted().history.length;
  renderLists();
  status();
}

function groups() {
  const out = { keep: [], later: [], drop: [], open: [] };
  items().forEach((item, i) => { const d = decision(i); out[d ? d.to : 'open'].push({ item, i, d }); });
  return out;
}

function renderLists() {
  const g = groups();
  $('lists').innerHTML = TO.filter((to) => g[to].length).map((to) => `<section class="card group ${to}"><h2>${esc(label(to))} <span class="muted">${g[to].length}</span></h2><ul>${g[to].map(({ item, i, d }) =>
    `<li><button data-open="${i}">${esc(item.title || item.text || `Item ${i + 1}`)}${d.note ? `<span class="n">${esc(d.note)}</span>` : ''}</button></li>`).join('')}</ul></section>`).join('');
}

function status() {
  const g = groups(), n = items().length - g.open.length;
  $('status').textContent = `${g.keep.length} ${label('keep').toLowerCase()} · ${g.later.length} ${label('later').toLowerCase()} · ${g.drop.length} ${label('drop').toLowerCase()}`;
  $('send').disabled = !n;
  $('send').textContent = 'Send';
}

function decide(to) {
  const at = shownIndex();
  if (at == null) return;
  const id = idOf(items()[at], at), note = (sorted().notes[id] || '').trim();
  sorted().to[id] = note ? { to, note } : { to };
  sorted().history = [...sorted().history.filter((x) => x !== id), id].slice(-200);
  current = null; noteOpen = false;
  Page.save(); render();
  try { navigator.vibrate?.(10); } catch {}
}

function undo() {
  const id = sorted().history.pop();
  if (id == null) return;
  delete sorted().to[id];
  const i = items().findIndex((item, k) => idOf(item, k) === id);
  current = i >= 0 ? i : null;
  Page.save(); render();
  Page.toast('Undone');
}

function message() {
  const g = groups(), lines = [`${doc().title || 'Triage'}: ${items().length - g.open.length} of ${items().length} sorted`];
  const line = ({ item, i, d }) => `- [${idOf(item, i)}] ${item.title || item.text || ''}${d?.note ? ` — ${d.note}` : ''}`;
  TO.forEach((to) => { if (g[to].length) lines.push(`${label(to)} (${g[to].length}):`, ...g[to].map(line)); });
  if (g.open.length) lines.push(`Not sorted (${g.open.length}):`, ...g.open.map(line));
  return lines.join('\n');
}

document.addEventListener('click', (event) => {
  if (!doc()) return;
  const act = event.target.closest('[data-to]');
  if (act) { decide(act.dataset.to); return; }
  const open = event.target.closest('[data-open]');
  if (open) { current = +open.dataset.open; render(); window.scrollTo({ top: 0, behavior: 'smooth' }); }
});
$('undo').addEventListener('click', undo);
$('add-note').addEventListener('click', () => { noteOpen = true; $('note-box').hidden = false; $('note').focus(); });
$('note').addEventListener('input', () => {
  const at = shownIndex(); if (at == null) return;
  const id = idOf(items()[at], at);
  sorted().notes[id] = $('note').value;
  if (sorted().to[id]) sorted().to[id].note = $('note').value.trim() || undefined;
  Page.save();
});
document.addEventListener('keydown', (event) => {
  if (!doc() || event.target.closest?.('textarea, input') || event.metaKey || event.ctrlKey || event.altKey) return;
  const key = event.key.toLowerCase();
  const to = { k: 'keep', d: 'drop', l: 'later', arrowright: 'keep', arrowleft: 'drop', arrowdown: 'later' }[key];
  if (to) { event.preventDefault(); decide(to); }
  else if (key === 'u' || key === 'backspace') { event.preventDefault(); undo(); }
  else if (key === 'n') { event.preventDefault(); $('add-note').click(); }
});
$('send').addEventListener('click', () => Page.send(message(), () => { sorted().sent_at = Date.now(); }));

Page.start({
  own: ['sorted'],
  valid: (v) => Array.isArray(v.items),
  prepare: (v) => {
    const s = v.sorted && typeof v.sorted === 'object' ? v.sorted : {};
    s.to = s.to && typeof s.to === 'object' ? s.to : {};
    s.notes = s.notes && typeof s.notes === 'object' ? s.notes : {};
    s.history = Array.isArray(s.history) ? s.history : [];
    v.sorted = s;
  },
  render,
});
