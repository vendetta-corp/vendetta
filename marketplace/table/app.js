// Table: columns and rows the agent writes; the owner sorts, filters, searches,
// ticks rows, and sends the picks. The page writes only `picks`.
const { $, esc } = Page;
const doc = () => Page.doc;
const picks = () => doc().picks;
const view = () => picks().view;
const cols = () => doc().columns;
const rowId = (row, i) => String(row.id ?? i);
const isNum = (c) => c.type === 'number';
const shown = (c, v) => (v == null || v === '' ? '' : `${c.prefix || ''}${v}${c.suffix || ''}`);

function compare(c, a, b) {
  const x = a?.[c.key], y = b?.[c.key];
  if (x == null || x === '') return y == null || y === '' ? 0 : 1; // blanks last
  if (y == null || y === '') return -1;
  if (isNum(c)) return Number(x) - Number(y);
  return String(x).localeCompare(String(y), undefined, { numeric: true, sensitivity: 'base' });
}

// The rows to show: filtered, searched, sorted; each with its index for its id.
function visible() {
  const v = view(), q = (v.q || '').trim().toLowerCase();
  let rows = doc().rows.map((row, i) => ({ row, id: rowId(row, i) }));
  for (const [key, value] of Object.entries(v.filters || {})) {
    if (value !== '') rows = rows.filter(({ row }) => String(row[key] ?? '') === value);
  }
  if (q) rows = rows.filter(({ row }) => cols().some((c) => String(row[c.key] ?? '').toLowerCase().includes(q)));
  if (v.only) rows = rows.filter(({ id }) => picks().rows[id]);
  const c = cols().find((c) => c.key === v.sort);
  if (c) {
    const dir = v.dir === 'desc' ? -1 : 1;
    rows.sort((a, b) => {
      const r = compare(c, a.row, b.row);
      const blank = (x) => x.row[c.key] == null || x.row[c.key] === '';
      return blank(a) || blank(b) ? r : r * dir;
    });
  }
  return rows;
}

function renderFilters() {
  const v = view();
  $('filters').innerHTML = cols().filter((c) => c.filter).map((c) => {
    const values = [...new Set(doc().rows.map((r) => r[c.key]).filter((x) => x != null && x !== '').map(String))]
      .sort((a, b) => a.localeCompare(b, undefined, { numeric: true }));
    const current = v.filters?.[c.key] ?? '';
    return `<label>${esc(c.label)}<select data-filter="${esc(c.key)}"><option value="">All</option>${values.map((x) => `<option${x === current ? ' selected' : ''}>${esc(x)}</option>`).join('')}</select></label>`;
  }).join('');
  $('filters').hidden = !$('filters').innerHTML;
}

function renderTable() {
  const v = view(), rows = visible();
  const head = `<thead><tr><th class="pickcol"><span class="sr">Tick</span></th>${cols().map((c) => {
    const sort = v.sort === c.key ? (v.dir === 'desc' ? 'descending' : 'ascending') : null;
    return `<th class="${isNum(c) ? 'num' : ''}"${sort ? ` aria-sort="${sort}"` : ''}><button data-sort="${esc(c.key)}">${esc(c.label)}</button></th>`;
  }).join('')}</tr></thead>`;
  const body = rows.map(({ row, id }) => {
    const on = !!picks().rows[id];
    return `<tr class="${on ? 'picked' : ''}" data-id="${esc(id)}"><td class="pickcol"><button class="tick" aria-pressed="${on}" aria-label="Tick ${esc(row[cols()[0]?.key] ?? id)}">✓</button></td>${cols().map((c) =>
      `<td class="${isNum(c) ? 'num' : ''}${c.wrap ? ' wrap' : ''}">${esc(shown(c, row[c.key]))}</td>`).join('')}</tr>`;
  }).join('') || `<tr><td class="empty-row" colspan="${cols().length + 1}">No rows match.</td></tr>`;
  $('table').innerHTML = head + `<tbody>${body}</tbody>`;
  const all = doc().rows.length, n = Object.keys(picks().rows).length;
  $('count').textContent = rows.length === all ? `${all} rows` : `${rows.length} of ${all} rows`;
  $('status').textContent = `${n} ticked of ${all}`;
  $('send').disabled = !n;
  $('send').textContent = n ? `Send ${n} pick${n > 1 ? 's' : ''}` : 'Send';
}

function render() {
  if (!doc()) return;
  const v = view();
  if (document.activeElement !== $('q')) $('q').value = v.q || '';
  if (document.activeElement !== $('note')) $('note').value = picks().note || '';
  $('only').setAttribute('aria-pressed', String(!!v.only));
  renderFilters();
  renderTable();
}

function message() {
  const picked = doc().rows.map((row, i) => ({ row, id: rowId(row, i) })).filter(({ id }) => picks().rows[id]);
  const lines = [`${doc().title || 'Table'}: ${picked.length} picked of ${doc().rows.length}`, `Columns: ${cols().map((c) => c.label).join(' · ')}`];
  picked.forEach(({ row, id }) => lines.push(`[${id}] ${cols().map((c) => shown(c, row[c.key]) || '—').join(' · ')}`));
  const note = (picks().note || '').trim();
  if (note) lines.push(`Note: ${note}`);
  return lines.join('\n');
}

document.addEventListener('click', (event) => {
  if (!doc()) return;
  const sort = event.target.closest('[data-sort]');
  if (sort) {
    const v = view(), key = sort.dataset.sort;
    if (v.sort !== key) { v.sort = key; v.dir = 'asc'; } else if (v.dir === 'asc') v.dir = 'desc'; else { v.sort = null; v.dir = null; }
    Page.save(); renderTable();
    return;
  }
  const tick = event.target.closest('.tick');
  if (tick) {
    const id = tick.closest('tr').dataset.id, rows = picks().rows;
    if (rows[id]) delete rows[id]; else rows[id] = true;
    Page.save(); renderTable();
  }
});
document.addEventListener('change', (event) => {
  const select = event.target.closest('[data-filter]');
  if (!select || !doc()) return;
  (view().filters ??= {})[select.dataset.filter] = select.value;
  Page.save(); renderTable();
});
$('q').addEventListener('input', () => { view().q = $('q').value; Page.save(); renderTable(); });
$('note').addEventListener('input', () => { picks().note = $('note').value; Page.save(); });
$('only').addEventListener('click', () => { view().only = !view().only; Page.save(); render(); });
$('send').addEventListener('click', () => Page.send(message(), () => { picks().sent_at = Date.now(); }));

Page.start({
  own: ['picks'],
  valid: (v) => Array.isArray(v.columns) && Array.isArray(v.rows),
  prepare: (v) => {
    const p = v.picks && typeof v.picks === 'object' ? v.picks : {};
    p.rows = p.rows && typeof p.rows === 'object' ? p.rows : {};
    p.view = p.view && typeof p.view === 'object' ? p.view : {};
    if (p.view.sort === undefined && v.sort) { p.view.sort = v.sort.key; p.view.dir = v.sort.dir || 'asc'; }
    v.picks = p;
  },
  render,
});
