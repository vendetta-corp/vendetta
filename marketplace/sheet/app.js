// Sheet: a small grid of typed columns (text, number, money) the agent writes; the
// owner edits cells, adds and removes rows, sees sums and a product column, and
// sends the rows as lines. The page writes only `edits`.
const { $, esc } = Page;
let removing = false; // the remove column shows only while removing rows
const doc = () => Page.doc;
const edits = () => doc().edits;
const cols = () => doc().columns;
const isNum = (c) => c.type === 'number' || c.type === 'money' || !!c.product;
const parse = (v) => { if (typeof v === 'number') return v; const s = String(v ?? '').trim().replace(/\s/g, '').replace(',', '.'); return s === '' || !Number.isFinite(Number(s)) ? null : Number(s); };
const money = (c) => c.type === 'money' || (c.product && c.product.some((k) => cols().find((x) => x.key === k)?.type === 'money'));
function show(c, v) {
  if (v == null || v === '') return '';
  if (!isNum(c)) return String(v);
  const n = parse(v);
  if (n == null) return String(v);
  if (money(c)) { const cur = doc().currency || ''; const s = n.toFixed(2); return doc().currency_after ? `${s} ${cur}`.trim() : `${cur}${s}`; }
  return String(Math.round(n * 1000) / 1000);
}

// The rows as they are now: the agent's with the owner's edits, minus removed ones,
// then the owner's own.
function rows() {
  const e = edits(), out = [];
  doc().rows.forEach((r, i) => { const id = String(r.id ?? i); if (!e.removed[id]) out.push({ id, values: { ...r, ...(e.cells[id] || {}) }, mine: false }); });
  e.added.forEach((a) => out.push({ id: a.id, values: { ...a.values }, mine: true }));
  return out;
}
function value(c, row) {
  if (c.product) { const ns = c.product.map((k) => parse(row.values[k])); return ns.some((n) => n == null) ? null : ns.reduce((a, b) => a * b, 1); }
  return row.values[c.key];
}
function sums(list) {
  const out = {};
  cols().forEach((c) => { if (isNum(c) && c.sum !== false) out[c.key] = list.reduce((a, r) => a + (parse(value(c, r)) ?? 0), 0); });
  return out;
}

function render() {
  if (!doc()) return;
  const list = rows(), s = sums(list), focus = document.activeElement?.dataset?.cell, caret = document.activeElement?.selectionStart;
  const head = `<thead><tr>${cols().map((c) => `<th class="${isNum(c) ? 'num' : ''}">${esc(c.label)}</th>`).join('')}${removing ? '<th><span class="sr">Remove</span></th>' : ''}</tr></thead>`;
  const body = list.map((r) => `<tr class="${r.mine ? 'mine' : ''}" data-id="${esc(r.id)}">${cols().map((c) => {
    if (c.product) return `<td class="num calc">${esc(show(c, value(c, r)))}</td>`;
    const raw = r.values[c.key] ?? '', t = c.type === 'money' ? 'money' : c.type === 'number' ? 'number' : 'text';
    const v = t === 'money' && typeof raw === 'number' ? raw.toFixed(2) : raw;
    return `<td class="${isNum(c) ? 'num' : ''}"><input class="${t}" data-cell="${esc(r.id)}|${esc(c.key)}" value="${esc(v)}" ${t === 'text' ? 'autocomplete="off"' : 'inputmode="decimal"'} aria-label="${esc(c.label)}"${c.readonly ? ' readonly' : ''}></td>`;
  }).join('')}${removing ? `<td class="rm"><button data-remove aria-label="Remove row">✕</button></td>` : ''}</tr>`).join('');
  const foot = Object.keys(s).length ? `<tfoot><tr>${cols().map((c, i) => `<td class="${isNum(c) ? 'num' : ''}">${c.key in s ? esc(show(c, s[c.key])) : i === 0 ? 'Total' : ''}</td>`).join('')}${removing ? '<td></td>' : ''}</tr></tfoot>` : '';
  $('table').innerHTML = head + `<tbody>${body}</tbody>` + foot;
  $('add-row').hidden = $('edit-rows').hidden = doc().allow_rows === false;
  $('edit-rows').setAttribute('aria-pressed', String(removing));
  $('edit-rows').textContent = removing ? 'Done removing' : 'Remove rows';
  if (focus) { const el = document.querySelector(`[data-cell="${CSS.escape(focus)}"]`); if (el) { el.focus(); try { el.setSelectionRange(caret, caret); } catch {} } }
  status();
}

function updateComputed() {
  // Product cells and the totals, without redrawing the inputs being typed in.
  const list = rows(), s = sums(list);
  document.querySelectorAll('tbody tr').forEach((tr) => {
    const r = list.find((x) => x.id === tr.dataset.id); if (!r) return;
    cols().forEach((c, i) => { if (c.product) tr.children[i].textContent = show(c, value(c, r)); });
  });
  const tf = document.querySelector('tfoot tr');
  if (tf) cols().forEach((c, i) => { if (c.key in s) tf.children[i].textContent = show(c, s[c.key]); });
  status();
}

function snapshot() { return JSON.stringify(rows()); }
function status() {
  const n = rows().length, sent = edits().sent, now = snapshot();
  const changed = Object.keys(edits().cells).length || edits().added.length || Object.keys(edits().removed).length;
  $('status').textContent = sent === now ? 'Sent' : `${n} row${n === 1 ? '' : 's'}${changed ? (sent ? ' · changed since sent' : ' · edited') : ''}`;
  $('send').disabled = sent === now;
}

function message() {
  const list = rows(), s = sums(list), main = cols()[0];
  const lines = [`${doc().title || 'Sheet'}: ${list.length} row${list.length === 1 ? '' : 's'}`, `Columns: ${cols().map((c) => c.label).join(' · ')}`];
  list.forEach((r) => lines.push(`- [${r.id}] ${cols().map((c) => show(c, value(c, r)) || '—').join(' · ')}`));
  const tot = cols().filter((c) => c.key in s).map((c) => `${c.label} ${show(c, s[c.key])}`);
  if (tot.length) lines.push(`Totals: ${tot.join(' · ')}`);
  const removed = doc().rows.map((r, i) => [String(r.id ?? i), r]).filter(([id]) => edits().removed[id]);
  if (removed.length) lines.push(`Removed: ${removed.map(([id, r]) => `[${id}] ${r[main.key] ?? ''}`).join('; ')}`);
  return lines.join('\n');
}

document.addEventListener('input', (event) => {
  const cell = event.target.dataset?.cell;
  if (!cell || !doc()) return;
  const [id, key] = [cell.slice(0, cell.lastIndexOf('|')), cell.slice(cell.lastIndexOf('|') + 1)];
  const c = cols().find((x) => x.key === key), raw = event.target.value;
  const v = isNum(c) && parse(raw) != null && !/[.,]$/.test(raw.trim()) ? parse(raw) : raw;
  const own = edits().added.find((a) => a.id === id);
  if (own) own.values[key] = v; else (edits().cells[id] ??= {})[key] = v;
  Page.save(); updateComputed();
});
const armed = new Map();
document.addEventListener('click', (event) => {
  const btn = event.target.closest('[data-remove]');
  if (!btn || !doc()) return;
  const id = btn.closest('tr').dataset.id;
  if (!armed.has(id)) {
    btn.classList.add('armed'); btn.textContent = 'Remove';
    armed.set(id, setTimeout(() => { armed.delete(id); btn.classList.remove('armed'); btn.textContent = '✕'; }, 3000));
    return;
  }
  clearTimeout(armed.get(id)); armed.delete(id);
  const e = edits(), own = e.added.findIndex((a) => a.id === id);
  if (own >= 0) e.added.splice(own, 1); else { e.removed[id] = true; delete e.cells[id]; }
  Page.save(); render();
});
$('edit-rows').addEventListener('click', () => { removing = !removing && doc().allow_rows !== false; render(); });
$('add-row').addEventListener('click', () => {
  const id = `own-${Date.now().toString(36)}`;
  edits().added.push({ id, values: {} });
  Page.save(); render();
  const first = cols().find((c) => !c.product);
  document.querySelector(`[data-cell="${CSS.escape(`${id}|${first.key}`)}"]`)?.focus();
});
document.addEventListener('focusout', (event) => { if (event.target.dataset?.cell) setTimeout(() => { if (!document.activeElement?.dataset?.cell) render(); }, 0); });
$('send').addEventListener('click', () => Page.send(message(), () => { edits().sent = snapshot(); edits().sent_at = Date.now(); }));

Page.start({
  own: ['edits'],
  valid: (v) => Array.isArray(v.columns) && Array.isArray(v.rows) && v.columns.length > 0,
  prepare: (v) => {
    const e = v.edits && typeof v.edits === 'object' ? v.edits : {};
    e.cells = e.cells && typeof e.cells === 'object' ? e.cells : {};
    e.added = Array.isArray(e.added) ? e.added : [];
    e.removed = e.removed && typeof e.removed === 'object' ? e.removed : {};
    v.edits = e;
  },
  render,
});
