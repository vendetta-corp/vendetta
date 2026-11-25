// Checklist: groups of items the agent writes; the owner ticks them, adds their
// own, and sends what is done and what is missing. The page writes only `marks`.
const { $, esc } = Page;
const doc = () => Page.doc;
const itemId = (item, g, i) => String(item.id ?? `${g}-${i}`);

// Every item with its group, the agent's first, then the owner's.
function items() {
  const d = doc(), out = [];
  d.groups.forEach((group, g) => {
    const gid = String(group.id ?? g);
    (group.items || []).forEach((item, i) => out.push({ id: itemId(item, gid, i), gid, group, text: item.text, detail: item.detail }));
    d.marks.added.filter((a) => a.group === gid).forEach((a) => out.push({ id: a.id, gid, group, text: a.text, mine: true }));
  });
  return out;
}
const isDone = (id) => !!doc().marks.done[id];

function render() {
  if (!doc()) return;
  const d = doc(), all = items(), done = all.filter((it) => isDone(it.id)).length, hide = d.marks.hide_done;
  $('prog').style.width = all.length ? `${(done / all.length) * 100}%` : '0';
  $('count').textContent = `${done} of ${all.length} done`;
  $('hide').textContent = hide ? 'Show done' : 'Hide done';
  $('hide').setAttribute('aria-pressed', String(!!hide));
  const canAdd = d.allow_add !== false;
  $('groups').innerHTML = d.groups.map((group, g) => {
    const gid = String(group.id ?? g), mine = all.filter((it) => it.gid === gid);
    const gdone = mine.filter((it) => isDone(it.id)).length;
    const shown = hide ? mine.filter((it) => !isDone(it.id)) : mine;
    const rows = shown.map((it) => `<div class="item${isDone(it.id) ? ' done' : ''}" data-id="${esc(it.id)}">
      <button class="tick" aria-label="${esc(it.text)}" aria-pressed="${isDone(it.id)}">✓</button>
      <span class="text">${esc(it.text)}${it.mine ? '<span class="mine">added</span>' : ''}${it.detail ? `<span class="detail">${esc(it.detail)}</span>` : ''}</span>
      ${it.mine ? `<button class="remove" aria-label="Remove ${esc(it.text)}">×</button>` : ''}</div>`).join('');
    const hidden = hide && gdone ? `<div class="hidden-note">${gdone} done, hidden</div>` : '';
    const add = canAdd ? `<form class="add" data-group="${esc(gid)}"><input name="text" placeholder="Add to ${esc(group.name || 'the list')}" aria-label="Add to ${esc(group.name || 'the list')}" autocomplete="off"><button class="s">Add</button></form>` : '';
    return `<section class="card${mine.length && gdone === mine.length ? ' complete' : ''}">
      ${group.name ? `<div class="group-head"><h2>${esc(group.name)}</h2><span class="muted">${gdone}/${mine.length}</span></div>` : ''}
      ${rows}${hidden}${add}</section>`;
  }).join('');
  $('status').textContent = `${done} of ${all.length} done`;
  $('send').disabled = !all.length;
  $('send').textContent = 'Send';
}

function message() {
  const all = items(), done = all.filter((it) => isDone(it.id));
  const lines = [`${doc().title || 'Checklist'}: ${done.length} of ${all.length} done`];
  const section = (head, list, show) => {
    if (!list.length) return;
    lines.push(head);
    const byGroup = new Map();
    list.forEach((it) => byGroup.set(it.group, [...(byGroup.get(it.group) || []), it]));
    byGroup.forEach((its, group) => lines.push(`- ${group.name ? `${group.name}: ` : ''}${its.map(show).join('; ')}`));
  };
  const label = (it) => it.detail ? `${it.text} (${it.detail})` : it.text;
  section('Done:', done.filter((it) => !it.mine), label);
  section('Missing:', all.filter((it) => !isDone(it.id) && !it.mine), label);
  section('Added by me:', all.filter((it) => it.mine), (it) => `${it.text}${isDone(it.id) ? ' (done)' : ''}`);
  return lines.join('\n');
}

document.addEventListener('click', (event) => {
  if (!doc()) return;
  const marks = doc().marks, row = event.target.closest('.item');
  if (event.target.closest('.tick') && row) {
    const id = row.dataset.id;
    if (marks.done[id]) delete marks.done[id]; else marks.done[id] = true;
    Page.save(); render();
  } else if (event.target.closest('.remove') && row) {
    marks.added = marks.added.filter((a) => a.id !== row.dataset.id);
    delete marks.done[row.dataset.id];
    Page.save(); render();
  }
});
document.addEventListener('submit', (event) => {
  const form = event.target.closest('form.add');
  if (!form || !doc()) return;
  event.preventDefault();
  const text = form.elements.text.value.trim();
  if (!text) return;
  const group = form.dataset.group;
  doc().marks.added.push({ id: `own-${Date.now().toString(36)}`, group, text });
  Page.save(); render();
  document.querySelector(`form.add[data-group="${CSS.escape(group)}"] input`)?.focus();
});
$('hide').addEventListener('click', () => { const m = doc().marks; m.hide_done = !m.hide_done; Page.save(); render(); });
$('send').addEventListener('click', () => Page.send(message(), () => { doc().marks.sent_at = Date.now(); }));

Page.start({
  own: ['marks'],
  valid: (v) => Array.isArray(v.groups),
  prepare: (v) => {
    const m = v.marks && typeof v.marks === 'object' ? v.marks : {};
    m.done = m.done && typeof m.done === 'object' ? m.done : {};
    m.added = Array.isArray(m.added) ? m.added : [];
    v.marks = m;
  },
  render,
});
