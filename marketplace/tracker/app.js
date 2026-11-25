// Tracker: numbers or yes/no a day for measures the agent defines, with targets;
// quick entry for today, past days editable, a chart per measure. Sends the new
// entries. The page writes only `entries`.
const { $, esc } = Page;
const doc = () => Page.doc;
const measures = () => doc().measures;
const entries = () => doc().entries;
const pad = (n) => String(n).padStart(2, '0');
const iso = (d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
const today = () => iso(new Date());
const shift = (date, days) => { const d = new Date(`${date}T12:00:00`); d.setDate(d.getDate() + days); return iso(d); };
let day = today(); // the day being entered

// A day's value: the owner's entry, else what the agent recorded in `history`.
function value(date, m) {
  const own = entries().days[date]?.[m.id];
  if (own !== undefined && own !== '') return own;
  return doc().history?.[date]?.[m.id];
}
const num = (v) => (v === '' || v == null ? null : Number(v));
const fmt = (m, v) => {
  if (v == null || v === '') return '—';
  if (m.type === 'check') return v === true ? 'yes' : 'no';
  const n = Number(v), d = m.decimals ?? (Number.isInteger(n) ? 0 : 1);
  return `${n.toFixed(d)}${m.unit ? ` ${m.unit}` : ''}`;
};
function dayLabel(date) {
  if (date === today()) return 'Today';
  if (date === shift(today(), -1)) return 'Yesterday';
  return new Date(`${date}T12:00:00`).toLocaleDateString(undefined, { weekday: 'short', day: 'numeric', month: 'short' });
}

function renderInputs() {
  $('day').textContent = dayLabel(day);
  $('next').disabled = day >= today();
  $('inputs').innerHTML = measures().map((m) => {
    const v = value(day, m);
    const hint = m.target != null ? `Target ${m.goal === 'up' ? 'at least' : m.goal === 'down' ? 'at most' : ''} ${fmt(m, m.type === 'check' ? true : m.target)}`.replace('  ', ' ') : '';
    if (m.type === 'check') {
      return `<div class="measure"><span class="name">${esc(m.name)}</span>
        <button class="check" aria-pressed="${v === true}" data-check="${esc(m.id)}">${v === true ? '✓ Done' : 'Not yet'}</button>
        ${m.help ? `<span class="hint">${esc(m.help)}</span>` : ''}</div>`;
    }
    const shown = v == null ? '' : String(v);
    return `<div class="measure"><label class="name" for="m-${esc(m.id)}">${esc(m.name)}</label>
      <span class="stepper"><button class="s" data-step="-1" data-for="${esc(m.id)}" aria-label="Less">−</button>
      <input id="m-${esc(m.id)}" data-id="${esc(m.id)}" inputmode="decimal" value="${esc(shown)}" placeholder="${esc(lastKnown(m) ?? '')}">
      <button class="s" data-step="1" data-for="${esc(m.id)}" aria-label="More">+</button><span class="unit">${esc(m.unit || '')}</span></span>
      ${hint || m.help ? `<span class="hint">${esc([m.help, hint].filter(Boolean).join(' · '))}</span>` : ''}</div>`;
  }).join('');
}

// The newest value before the day shown: the starting point for + and −.
function lastKnown(m) {
  const dates = [...new Set([...Object.keys(doc().history || {}), ...Object.keys(entries().days)])].filter((d) => d < day).sort().reverse();
  for (const date of dates) { const v = value(date, m); if (v != null && v !== '') return v; }
  return m.start ?? null;
}

// The charts end today, or on the latest recorded day when nothing is recent.
function windowEnd() {
  const n = doc().days || 14, dates = [...Object.keys(doc().history || {}), ...Object.keys(entries().days)].filter((d) => d <= today()).sort();
  const latest = dates[dates.length - 1];
  return !latest || latest > shift(today(), -n) ? today() : latest;
}

function chart(m) {
  const n = doc().days || 14, W = 340, H = 120, L = 34, R = 8, T = 10, B = 18, end = windowEnd();
  const dates = Array.from({ length: n }, (_, i) => shift(end, i - n + 1));
  const x = (i) => L + (i * (W - L - R)) / Math.max(1, n - 1);
  const label = (date) => { const d = new Date(`${date}T12:00:00`); return `${d.getDate()}/${d.getMonth() + 1}`; };
  const axis = `<text x="${L}" y="${H - 2}">${label(dates[0])}</text><text x="${W - R}" y="${H - 2}" text-anchor="end">${label(dates[n - 1])}</text>`;
  if (m.type === 'check') {
    const w = (W - L - R) / n;
    return `<svg class="chart" viewBox="0 0 ${W} ${H - 50}" role="img" aria-label="${esc(m.name)}, last ${n} days">${dates.map((date, i) =>
      `<rect class="cell${value(date, m) === true ? ' on' : ''}${date === day ? ' sel' : ''}" x="${L + i * w + 1}" y="16" width="${Math.max(2, w - 3)}" height="34" rx="4" data-date="${date}"/>`).join('')}
      <text x="${L}" y="66">${label(dates[0])}</text><text x="${W - R}" y="66" text-anchor="end">${label(dates[n - 1])}</text></svg>`;
  }
  const vals = dates.map((date) => num(value(date, m)));
  const known = vals.filter((v) => v != null && Number.isFinite(v));
  const all = m.target != null ? [...known, Number(m.target)] : known;
  if (!all.length) return '<p class="muted">No entries yet.</p>';
  let lo = Math.min(...all), hi = Math.max(...all);
  if (lo === hi) { lo -= 1; hi += 1; }
  const padv = (hi - lo) * 0.12; lo -= padv; hi += padv;
  const y = (v) => T + ((hi - v) * (H - T - B)) / (hi - lo);
  let path = '', pen = false;
  vals.forEach((v, i) => { if (v == null || !Number.isFinite(v)) { pen = false; return; } path += `${pen ? 'L' : 'M'}${x(i).toFixed(1)},${y(v).toFixed(1)}`; pen = true; });
  const d = m.decimals ?? 0;
  const target = m.target != null ? `<line class="target" x1="${L}" x2="${W - R}" y1="${y(m.target)}" y2="${y(m.target)}"/>` : '';
  const tlabel = m.target != null ? `<text class="tlabel" x="${W - R}" y="${y(m.target) - 4}" text-anchor="end">target ${Number(m.target).toFixed(d)}</text>` : '';
  const dots = vals.map((v, i) => (v == null || !Number.isFinite(v) ? '' : `<circle class="dot${dates[i] === day ? ' sel' : ''}" cx="${x(i)}" cy="${y(v)}" r="${dates[i] === day ? 5 : 3.5}"/>`)).join('');
  const hits = dates.map((date, i) => `<rect class="hit" x="${x(i) - (W - L - R) / n / 2}" y="0" width="${(W - L - R) / n}" height="${H}" data-date="${date}"/>`).join('');
  return `<svg class="chart" viewBox="0 0 ${W} ${H}" role="img" aria-label="${esc(m.name)}, last ${n} days">
    <line class="grid" x1="${L}" x2="${W - R}" y1="${T}" y2="${T}"/><line class="grid" x1="${L}" x2="${W - R}" y1="${H - B}" y2="${H - B}"/>
    <text x="${L - 4}" y="${T + 4}" text-anchor="end">${(hi - padv).toFixed(d)}</text><text x="${L - 4}" y="${H - B}" text-anchor="end">${(lo + padv).toFixed(d)}</text>
    ${target}<path class="line" d="${path}"/>${dots}${tlabel}${axis}${hits}</svg>`;
}

function renderCharts() {
  $('charts').innerHTML = measures().map((m) => {
    let latest = null, latestDate = null;
    const recorded = [...new Set([...Object.keys(doc().history || {}), ...Object.keys(entries().days)])].filter((d) => d <= today()).sort().reverse();
    for (const date of recorded) { const v = value(date, m); if (v != null && v !== '') { latest = v; latestDate = date; break; } }
    let delta = '';
    if (m.type === 'check') {
      const end = windowEnd();
      let streak = 0; for (let i = value(end, m) === true ? 0 : 1; value(shift(end, -i), m) === true; i++) streak++;
      const n = doc().days || 14, done = Array.from({ length: n }, (_, i) => value(shift(end, -i), m) === true).filter(Boolean).length;
      delta = `<p class="streak">${done} of the last ${n} days${streak > 1 ? ` · ${streak} in a row` : ''}</p>`;
      return `<section class="card chart-card"><div class="chart-head"><h2>${esc(m.name)}</h2></div>${chart(m)}${delta}</section>`;
    }
    if (latestDate) {
      for (let i = 7; i <= 10; i++) {
        const before = num(value(shift(latestDate, -i), m));
        if (before != null) {
          const ch = Number(latest) - before, good = m.goal === 'down' ? ch < 0 : m.goal === 'up' ? ch > 0 : null;
          delta = `<span class="delta${good == null || ch === 0 ? '' : good ? ' good' : ' bad'}">${ch > 0 ? '+' : ''}${ch.toFixed(m.decimals ?? 1)}${m.unit ? ` ${esc(m.unit)}` : ''} in ${i} days</span>`;
          break;
        }
      }
    }
    return `<section class="card chart-card"><div class="chart-head"><h2>${esc(m.name)}</h2><span class="latest">${esc(fmt(m, latest))}</span>${delta}</div>${chart(m)}</section>`;
  }).join('');
}

// Entries not sent yet, or changed since: {date: [measure ids]}.
function unsent() {
  const out = {}, sent = entries().sent;
  for (const [date, vals] of Object.entries(entries().days)) {
    for (const [id, v] of Object.entries(vals)) {
      if (v === '' && sent[date]?.[id] === undefined) continue;
      if (sent[date]?.[id] !== v) (out[date] ??= []).push(id);
    }
  }
  return out;
}

function status() {
  const n = Object.values(unsent()).reduce((a, ids) => a + ids.length, 0);
  $('status').textContent = n ? `${n} new entr${n > 1 ? 'ies' : 'y'} to send` : Object.keys(entries().sent).length ? 'All sent' : 'Nothing entered yet';
  $('send').disabled = !n;
  $('send').textContent = n ? `Send ${n}` : 'Send';
}

function render() {
  if (!doc()) return;
  const focus = document.activeElement?.dataset?.id;
  if (!focus) renderInputs();
  renderCharts();
  status();
}

function message() {
  const changes = unsent(), sent = entries().sent;
  const lines = Object.keys(changes).sort().reverse().map((date) => {
    const parts = changes[date].map((id) => {
      const m = measures().find((x) => x.id === id);
      if (!m) return null;
      const v = entries().days[date][id], was = sent[date]?.[id];
      return `${m.name} ${fmt(m, v)}${was !== undefined ? ` (was ${fmt(m, was)})` : ''}`;
    }).filter(Boolean);
    return `${date}: ${parts.join('; ')}`;
  });
  return `${doc().title || 'Tracker'}: ${lines.length} day${lines.length > 1 ? 's' : ''}\n${lines.join('\n')}`;
}

function set(id, v) {
  ((entries().days[day] ??= {}))[id] = v;
  Page.save(); renderCharts(); status();
}

document.addEventListener('input', (event) => {
  const id = event.target.dataset?.id;
  if (!id || !doc()) return;
  const v = event.target.value.trim().replace(',', '.');
  set(id, v === '' ? '' : Number.isFinite(Number(v)) ? Number(v) : v);
});
document.addEventListener('focusout', (event) => { if (event.target.dataset?.id) setTimeout(() => { if (!document.activeElement?.dataset?.id) renderInputs(); }, 0); });
document.addEventListener('click', (event) => {
  if (!doc()) return;
  const check = event.target.closest('[data-check]');
  if (check) { const m = measures().find((x) => x.id === check.dataset.check); set(m.id, value(day, m) !== true); renderInputs(); return; }
  const step = event.target.closest('[data-step]');
  if (step) {
    const m = measures().find((x) => x.id === step.dataset.for);
    const base = num(value(day, m)) ?? num(lastKnown(m)) ?? 0, s = Number(m.step ?? 1) * Number(step.dataset.step);
    set(m.id, Number((base + s).toFixed(m.decimals ?? 2)));
    renderInputs();
    return;
  }
  const at = event.target.closest('[data-date]');
  if (at) { day = at.dataset.date; renderInputs(); renderCharts(); window.scrollTo({ top: 0, behavior: 'smooth' }); }
});
$('prev').addEventListener('click', () => { day = shift(day, -1); renderInputs(); renderCharts(); });
$('next').addEventListener('click', () => { if (day < today()) { day = shift(day, 1); renderInputs(); renderCharts(); } });
$('send').addEventListener('click', () => {
  const changes = unsent();
  Page.send(message(), () => {
    const e = entries();
    for (const [date, ids] of Object.entries(changes)) for (const id of ids) (e.sent[date] ??= {})[id] = e.days[date][id];
    e.sent_at = Date.now();
  });
});

Page.start({
  own: ['entries'],
  valid: (v) => Array.isArray(v.measures),
  prepare: (v) => {
    const e = v.entries && typeof v.entries === 'object' ? v.entries : {};
    e.days = e.days && typeof e.days === 'object' ? e.days : {};
    e.sent = e.sent && typeof e.sent === 'object' ? e.sent : {};
    v.entries = e;
  },
  render,
});
