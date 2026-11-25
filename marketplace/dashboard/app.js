// Dashboard: tiles with change against the previous period, small charts, and
// short lists, all from the state the agent writes; the owner asks a question
// about what is shown. The page writes only `ask`.
const { $, esc } = Page;
const doc = () => Page.doc;
const ask = () => doc().ask;
const num = (v) => (typeof v === 'number' ? v : v != null && v !== '' && Number.isFinite(Number(v)) ? Number(v) : null);

function fmt(v, o = {}) {
  const x = num(v);
  if (x == null) return v == null ? '—' : String(v);
  const s = new Intl.NumberFormat(undefined, { maximumFractionDigits: o.decimals ?? (Math.abs(x) < 10 ? 1 : 0), minimumFractionDigits: o.decimals ?? 0 }).format(x);
  return `${o.prefix || ''}${s}${o.unit ? (/^[%°]/.test(o.unit) ? o.unit : ` ${o.unit}`) : ''}`;
}

// A tile's change against `previous`: percent, or the difference for rates.
function change(t) {
  const v = num(t.value), p = num(t.previous);
  if (v == null || p == null) return null;
  const d = v - p, good = d === 0 || !t.better ? null : (t.better === 'down' ? d < 0 : d > 0);
  let text;
  if (t.change === 'diff') text = `${d > 0 ? '+' : d < 0 ? '−' : ''}${fmt(Math.abs(d), { decimals: t.decimals, unit: t.unit })}`;
  else if (p === 0) text = d ? 'new' : '0%';
  else { const pct = (d / Math.abs(p)) * 100; text = `${pct > 0 ? '+' : pct < 0 ? '−' : ''}${fmt(Math.abs(pct), { decimals: Math.abs(pct) < 10 ? 1 : 0 })}%`; }
  return { text, good };
}

const picked = (key) => !!ask().about[key];
const pickAttr = (key) => `data-pick="${esc(key)}" aria-pressed="${picked(key)}"`;

function lineChart(c) {
  const W = 340, H = 140, L = 40, R = 8, T = 10, B = 20, labels = c.labels || [], n = Math.max(labels.length, ...c.series.map((s) => (s.values || []).length));
  const all = c.series.flatMap((s) => (s.values || []).map(num).filter((v) => v != null));
  if (!all.length) return '<p class="muted">No data.</p>';
  let lo = c.zero ? 0 : Math.min(...all), hi = Math.max(...all);
  if (lo === hi) { lo -= 1; hi += 1; }
  const pad = (hi - lo) * 0.1; if (!c.zero) lo -= pad; hi += pad;
  const x = (i) => L + (i * (W - L - R)) / Math.max(1, n - 1), y = (v) => T + ((hi - v) * (H - T - B)) / (hi - lo);
  const paths = c.series.slice(0, 3).map((s, k) => {
    let d = '', pen = false;
    (s.values || []).forEach((v, i) => { v = num(v); if (v == null) { pen = false; return; } d += `${pen ? 'L' : 'M'}${x(i).toFixed(1)},${y(v).toFixed(1)}`; pen = true; });
    return `<path class="s${k}" d="${d}"/>`;
  }).join('');
  return `<svg class="chart" viewBox="0 0 ${W} ${H}" role="img" aria-label="${esc(c.title)}">
    <line class="grid" x1="${L}" x2="${W - R}" y1="${y(hi - (c.zero ? 0 : pad))}" y2="${y(hi - (c.zero ? 0 : pad))}"/><line class="grid" x1="${L}" x2="${W - R}" y1="${H - B}" y2="${H - B}"/>
    <text x="${L - 4}" y="${y(hi - (c.zero ? 0 : pad)) + 4}" text-anchor="end">${esc(fmt(hi - (c.zero ? 0 : pad), { decimals: c.decimals }))}</text>
    <text x="${L - 4}" y="${H - B}" text-anchor="end">${esc(fmt(c.zero ? 0 : lo + pad, { decimals: c.decimals }))}</text>
    ${paths}${axisLabels(labels, x, H)}</svg>`;
}

function axisLabels(labels, x, H) {
  if (!labels.length) return '';
  const idx = [...new Set([0, Math.floor((labels.length - 1) / 2), labels.length - 1])];
  return idx.map((i, k) => `<text x="${x(i)}" y="${H - 4}" text-anchor="${k === 0 ? 'start' : k === idx.length - 1 ? 'end' : 'middle'}">${esc(labels[i])}</text>`).join('');
}

function barChart(c) {
  const s = c.series[0] || { values: [] }, vals = (s.values || []).map((v) => num(v) ?? 0), labels = c.labels || [];
  const W = 340, rowH = 30, L = 110, R = 52, H = vals.length * rowH + 4, hi = Math.max(...vals, 0) || 1;
  return `<svg class="chart" viewBox="0 0 ${W} ${H}" role="img" aria-label="${esc(c.title)}">${vals.map((v, i) => {
    const w = ((W - L - R) * v) / hi, y = i * rowH + 4;
    return `<text x="${L - 8}" y="${y + 17}" text-anchor="end">${esc(String(labels[i] ?? '').slice(0, 18))}</text>
      <rect class="bar s0" x="${L}" y="${y + 4}" width="${Math.max(1, w)}" height="${rowH - 10}" rx="4"/>
      <text class="vlabel" x="${L + w + 6}" y="${y + 17}">${esc(fmt(v, { decimals: c.decimals, unit: c.unit, prefix: c.prefix }))}</text>`;
  }).join('')}</svg>`;
}

function render() {
  if (!doc()) return;
  const d = doc();
  $('asof').textContent = [d.as_of && `As of ${d.as_of}`, d.period].filter(Boolean).join(' · ');
  $('asof').hidden = !$('asof').textContent;
  $('tiles').innerHTML = (d.tiles || []).map((t, i) => {
    const ch = change(t), key = `tile:${t.id ?? i}`;
    return `<button class="tile pickable" ${pickAttr(key)}><span class="label">${esc(t.label)}</span>
      <span class="value">${esc(fmt(t.value, t))}</span>
      ${ch ? `<span class="change${ch.good == null ? '' : ch.good ? ' good' : ' bad'}">${esc(ch.text)}</span>` : ''}
      ${t.hint ? `<span class="hint">${esc(t.hint)}</span>` : ''}</button>`;
  }).join('');
  $('charts').innerHTML = (d.charts || []).map((c, i) => {
    const key = `chart:${c.id ?? i}`, legend = c.kind !== 'bar' && c.series.length > 1
      ? `<div class="legend">${c.series.slice(0, 3).map((s, k) => `<span><i class="s${k}"></i>${esc(s.name)}</span>`).join('')}</div>` : '';
    return `<section class="card pickable" ${pickAttr(key)} tabindex="0" role="button"><div class="card-head"><h2>${esc(c.title)}</h2>${c.unit && c.kind !== 'bar' ? `<span class="muted">${esc(c.unit)}</span>` : ''}</div>
      ${c.kind === 'bar' ? barChart(c) : lineChart(c)}${legend}</section>`;
  }).join('');
  $('lists').innerHTML = (d.lists || []).map((l, i) => {
    const key = `list:${l.id ?? i}`;
    return `<section class="card pickable" ${pickAttr(key)} tabindex="0" role="button"><div class="card-head"><h2>${esc(l.title)}</h2></div>
      <ul class="list">${(l.items || []).map((it) => {
        const ch = it.change != null ? `<span class="change${it.better && num(it.change) ? ((it.better === 'down') === (num(it.change) < 0) ? ' good' : ' bad') : ''}"> ${num(it.change) > 0 && !/^\+/.test(String(it.change)) ? '+' : ''}${esc(it.change)}</span>` : '';
        return `<li><span class="text">${esc(it.text)}</span><span class="val">${esc(it.value ?? '')}${ch}</span>${it.note ? `<span class="note">${esc(it.note)}</span>` : ''}</li>`;
      }).join('')}</ul></section>`;
  }).join('');
  renderAsk();
}

function names() {
  const d = doc(), out = [];
  for (const key of Object.keys(ask().about)) {
    const [kind, id] = [key.slice(0, key.indexOf(':')), key.slice(key.indexOf(':') + 1)];
    const find = (arr) => (arr || []).find((x, i) => String(x.id ?? i) === id);
    if (kind === 'tile') { const t = find(d.tiles); if (t) { const ch = change(t); out.push({ key, short: t.label, long: `${t.label}: ${fmt(t.value, t)}${ch ? ` (${ch.text}${t.previous != null ? ` from ${fmt(t.previous, t)}` : ''})` : ''}` }); } }
    if (kind === 'chart') { const c = find(d.charts); if (c) out.push({ key, short: c.title, long: `the chart "${c.title}"` }); }
    if (kind === 'list') { const l = find(d.lists); if (l) out.push({ key, short: l.title, long: `the list "${l.title}"` }); }
  }
  return out;
}

function renderAsk() {
  $('about').innerHTML = names().map((n) => `<button data-unpick="${esc(n.key)}" aria-label="Remove ${esc(n.short)}">${esc(n.short)} ×</button>`).join('');
  if (document.activeElement !== $('question')) $('question').value = ask().note || '';
  $('asked').innerHTML = (ask().asked || []).slice(-2).reverse().map((a) => `<p class="asked">${esc(new Date(a.at).toLocaleString(undefined, { hour: '2-digit', minute: '2-digit', day: 'numeric', month: 'short' }))}: ${esc(a.q)}</p>`).join('');
  const q = (ask().note || '').trim();
  $('status').textContent = names().length ? `About ${names().length} thing${names().length > 1 ? 's' : ''}` : (doc().as_of ? `As of ${doc().as_of}` : '');
  $('send').disabled = !q;
  $('send').textContent = 'Ask';
}

function message() {
  const d = doc(), about = names();
  const lines = [`Question about "${d.title || 'Dashboard'}"${d.as_of ? ` (as of ${d.as_of})` : ''}:`, ask().note.trim()];
  if (about.length) lines.push('About:', ...about.map((n) => `- ${n.long}`));
  return lines.join('\n');
}

document.addEventListener('click', (event) => {
  if (!doc()) return;
  const un = event.target.closest('[data-unpick]');
  if (un) { delete ask().about[un.dataset.unpick]; Page.save(); render(); return; }
  const pick = event.target.closest('[data-pick]');
  if (pick) {
    const key = pick.dataset.pick;
    if (ask().about[key]) delete ask().about[key]; else ask().about[key] = true;
    pick.setAttribute('aria-pressed', String(!!ask().about[key]));
    Page.save(); renderAsk();
  }
});
document.addEventListener('keydown', (event) => {
  if ((event.key === 'Enter' || event.key === ' ') && event.target.matches?.('section[data-pick]')) { event.preventDefault(); event.target.click(); }
});
$('question').addEventListener('input', () => { ask().note = $('question').value; Page.save(); renderAsk(); });
$('send').addEventListener('click', () => {
  const q = (ask().note || '').trim();
  Page.send(message(), () => {
    ask().asked = [...(ask().asked || []), { q, at: Date.now() }].slice(-5);
    ask().note = ''; ask().about = {}; $('question').value = '';
  });
});

Page.start({
  own: ['ask'],
  valid: (v) => Array.isArray(v.tiles) || Array.isArray(v.charts) || Array.isArray(v.lists),
  prepare: (v) => {
    const a = v.ask && typeof v.ask === 'object' ? v.ask : {};
    a.about = a.about && typeof a.about === 'object' ? a.about : {};
    v.ask = a;
    (v.charts || []).forEach((c) => { c.series = Array.isArray(c.series) ? c.series : []; });
  },
  render,
});
