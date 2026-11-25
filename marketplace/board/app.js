// Board: columns of cards the agent writes; the owner moves cards between columns
// and reorders them with buttons, a menu, or the keyboard, and sends the moves and
// the new order. The page writes only `board`.
const { $, esc } = Page;
const doc = () => Page.doc;
const cols = () => doc().columns;
const colId = (c, i) => String(c.id ?? i);
const cardsById = () => new Map(doc().cards.map((c, i) => [String(c.id ?? i), { ...c, id: String(c.id ?? i) }]));
let selected = null; // the card whose tools show

// Where every card is now: the owner's order, with cards the agent added since in
// their own column, and cards the agent removed left out.
function placement(order = doc().board.order) {
  const byId = cardsById(), ids = cols().map(colId), out = Object.fromEntries(ids.map((id) => [id, []])), seen = new Set();
  for (const [col, list] of Object.entries(order)) {
    if (!out[col]) continue;
    for (const id of list) if (byId.has(id) && !seen.has(id)) { out[col].push(id); seen.add(id); }
  }
  for (const [id, card] of byId) if (!seen.has(id)) out[out[String(card.column)] ? String(card.column) : ids[0]].push(id);
  return out;
}
const columnOf = (place, id) => Object.keys(place).find((c) => place[c].includes(id));
const colName = (id) => cols().find((c, i) => colId(c, i) === id)?.name ?? id;

function moved() {
  const place = placement(), byId = cardsById(), ids = cols().map(colId);
  return [...byId.values()].filter((c) => columnOf(place, c.id) !== (ids.includes(String(c.column)) ? String(c.column) : ids[0]))
    .map((c) => ({ card: c, from: ids.includes(String(c.column)) ? String(c.column) : ids[0], to: columnOf(place, c.id) }));
}

function render() {
  if (!doc()) return;
  const place = placement(), byId = cardsById(), ids = cols().map(colId), movedIds = new Set(moved().map((m) => m.card.id));
  const focusId = document.activeElement?.closest?.('.bcard')?.dataset.id;
  $('board').innerHTML = cols().map((c, ci) => {
    const id = ids[ci], list = place[id];
    return `<section class="col" data-col="${esc(id)}" aria-label="${esc(c.name)}"><div class="col-head"><h2>${esc(c.name)}</h2>
      <span class="n${c.limit && list.length > c.limit ? ' over' : ''}">${list.length}${c.limit ? ` / ${c.limit}` : ''}</span></div>
      <div class="cards">${list.map((cid, k) => card(byId.get(cid), id, ci, k, list.length, movedIds.has(cid))).join('') || '<div class="empty">No cards</div>'}</div></section>`;
  }).join('');
  if (focusId) document.querySelector(`.bcard[data-id="${CSS.escape(focusId)}"]`)?.focus({ preventScroll: true });
  status();
}

function card(c, col, ci, k, n, isMoved) {
  const sel = selected === c.id, last = cols().length - 1;
  const tools = sel ? `<div class="tools">
    <button class="s" data-move="left" ${ci ? '' : 'disabled'} aria-label="Move to ${esc(ci ? cols()[ci - 1].name : '')}">◀</button>
    <button class="s" data-move="up" ${k ? '' : 'disabled'} aria-label="Move up">▲</button>
    <button class="s" data-move="down" ${k < n - 1 ? '' : 'disabled'} aria-label="Move down">▼</button>
    <button class="s" data-move="right" ${ci < last ? '' : 'disabled'} aria-label="Move to ${esc(ci < last ? cols()[ci + 1].name : '')}">▶</button>
    <select data-moveto aria-label="Move to column">${cols().map((x, i) => `<option value="${esc(colId(x, i))}"${colId(x, i) === col ? ' selected' : ''}>${colId(x, i) === col ? `In ${esc(x.name)}` : `Move to ${esc(x.name)}`}</option>`).join('')}</select>
  </div>` : '';
  return `<article class="bcard${sel ? ' sel' : ''}${isMoved ? ' moved' : ''}" tabindex="0" data-id="${esc(c.id)}" aria-label="${esc(c.title)}, ${esc(colName(col))}, ${k + 1} of ${n}">
    <div class="title">${esc(c.title)}</div>${c.text ? `<div class="text">${esc(c.text)}</div>` : ''}
    ${(c.tags || []).length ? `<div class="tags">${c.tags.map((t) => `<span class="tag">${esc(t)}</span>`).join('')}</div>` : ''}${tools}</article>`;
}

function move(id, how, target) {
  const place = placement(), col = columnOf(place, id), ids = cols().map(colId), list = place[col], k = list.indexOf(id);
  if (how === 'up' && k > 0) [list[k - 1], list[k]] = [list[k], list[k - 1]];
  else if (how === 'down' && k < list.length - 1) [list[k + 1], list[k]] = [list[k], list[k + 1]];
  else if (how === 'left' || how === 'right' || how === 'to') {
    const to = how === 'to' ? target : ids[ids.indexOf(col) + (how === 'left' ? -1 : 1)];
    if (!to || to === col) return;
    list.splice(k, 1); place[to].push(id);
  } else return;
  doc().board.order = place;
  Page.save(); render();
  const el = document.querySelector(`.bcard[data-id="${CSS.escape(id)}"]`);
  el?.focus({ preventScroll: true });
  el?.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'smooth' });
  if (how !== 'up' && how !== 'down') Page.toast(`Moved to ${colName(columnOf(placement(), id))}`);
}

function snapshot() { return JSON.stringify(placement()); }
function status() {
  const m = moved().length, sent = doc().board.sent, now = snapshot(), untouched = now === JSON.stringify(placement({}));
  $('status').textContent = sent === now ? 'Sent' : untouched && !sent ? 'Nothing moved yet' : `${m ? `${m} moved` : 'Order changed'}${sent ? ' since sent' : ''}`;
  $('send').disabled = sent === now || (untouched && !sent);
}

function message() {
  const place = placement(), byId = cardsById(), m = moved();
  const lines = [`${doc().title || 'Board'}: ${m.length} card${m.length === 1 ? '' : 's'} moved`];
  if (m.length) lines.push('Moved:', ...m.map(({ card, from, to }) => `- [${card.id}] ${card.title}: ${colName(from)} → ${colName(to)}`));
  lines.push('Order now:', ...cols().map((c, i) => { const id = colId(c, i); return `- ${c.name}: ${place[id].map((cid) => `[${cid}] ${byId.get(cid).title}`).join('; ') || '—'}`; }));
  return lines.join('\n');
}

document.addEventListener('click', (event) => {
  if (!doc()) return;
  const btn = event.target.closest('[data-move]');
  if (btn) { move(btn.closest('.bcard').dataset.id, btn.dataset.move); return; }
  if (event.target.closest('select')) return;
  const c = event.target.closest('.bcard');
  if (c) { selected = selected === c.dataset.id ? null : c.dataset.id; render(); document.querySelector(`.bcard[data-id="${CSS.escape(c.dataset.id)}"]`)?.focus({ preventScroll: true }); }
});
document.addEventListener('change', (event) => {
  const sel = event.target.closest('[data-moveto]');
  if (sel) move(sel.closest('.bcard').dataset.id, 'to', sel.value);
});
document.addEventListener('keydown', (event) => {
  const c = event.target.closest?.('.bcard');
  if (!c || event.target.tagName === 'SELECT' || event.metaKey || event.ctrlKey) return;
  const how = { ArrowLeft: 'left', ArrowRight: 'right', ArrowUp: 'up', ArrowDown: 'down' }[event.key];
  if (how) { event.preventDefault(); move(c.dataset.id, how); }
  else if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); c.click(); }
  else if (event.key === 'Escape') { selected = null; render(); }
});
$('send').addEventListener('click', () => Page.send(message(), () => { doc().board.sent = snapshot(); doc().board.sent_at = Date.now(); }));

Page.start({
  own: ['board'],
  valid: (v) => Array.isArray(v.columns) && Array.isArray(v.cards),
  prepare: (v) => {
    const b = v.board && typeof v.board === 'object' ? v.board : {};
    b.order = b.order && typeof b.order === 'object' ? b.order : {};
    v.board = b;
  },
  render,
});
