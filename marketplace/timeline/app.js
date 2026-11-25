// Timeline: dated milestones in groups, today marked; the owner marks each done
// or slipped with a new date, and sends the changes. The page writes only `marks`.
const { $, esc } = Page;
const doc = () => Page.doc;
const marks = () => doc().marks.status;
const pad = (n) => String(n).padStart(2, '0');
const today = () => { const d = new Date(); return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`; };
const days = (a, b) => Math.round((new Date(`${b}T12:00:00`) - new Date(`${a}T12:00:00`)) / 86400000);
const short = (date) => (date ? new Date(`${date}T12:00:00`).toLocaleDateString(undefined, { day: 'numeric', month: 'short', ...(date.slice(0, 4) !== today().slice(0, 4) ? { year: 'numeric' } : {}) }) : '');
const msId = (m, g, i) => String(m.id ?? `${g}-${i}`);
let open = null; // the milestone whose actions show

function all() {
  const out = [];
  doc().groups.forEach((g, gi) => (g.milestones || []).forEach((m, i) => {
    const id = msId(m, String(g.id ?? gi), i), mark = marks()[id] || {};
    const state = mark.state || (m.done ? 'done' : '');
    const when = state === 'slipped' && mark.date ? mark.date : m.date;
    out.push({ ...m, id, group: g, gi, mark, state, when });
  }));
  return out;
}

function rel(m) {
  if (m.state === 'done') return 'done';
  if (!m.when) return '';
  const d = days(today(), m.when);
  if (d === 0) return 'today';
  if (d < 0) return `${-d} day${d === -1 ? '' : 's'} late`;
  return d < 60 ? `in ${d} day${d === 1 ? '' : 's'}` : `in ${Math.round(d / 30)} months`;
}

function render() {
  if (!doc()) return;
  const list = all(), t = today();
  $('groups').innerHTML = doc().groups.map((g, gi) => {
    const ms = list.filter((m) => m.gi === gi).sort((a, b) => (a.when || '9').localeCompare(b.when || '9'));
    let placed = false, rows = '';
    for (const m of ms) {
      if (!placed && m.when && m.when > t) { rows += '<li class="today"><span>Today</span></li>'; placed = true; }
      const late = m.state !== 'done' && m.when && m.when < t;
      const cls = [m.state, late ? 'late' : ''].filter(Boolean).join(' ');
      const moved = m.state === 'slipped' && m.mark.date && m.mark.date !== m.date;
      rows += `<li class="ms ${cls}" data-id="${esc(m.id)}"><span class="dot" aria-hidden="true">${m.state === 'done' ? '✓' : ''}</span>
        <button class="row" aria-expanded="${open === m.id}"><span class="when">${moved ? `<s>${esc(short(m.date))}</s>` : ''}${esc(short(m.when))} · <span class="rel">${esc(m.state === 'slipped' && !late ? `slipped, ${rel(m)}` : rel(m))}</span></span>
        <span class="title">${esc(m.title)}</span>${m.note ? `<span class="mnote">${esc(m.note)}</span>` : ''}${m.mark.note ? `<span class="mnote">Note: ${esc(m.mark.note)}</span>` : ''}</button>
        ${open === m.id ? actions(m) : ''}</li>`;
    }
    if (!placed) rows += '<li class="today"><span>Today</span></li>';
    return `<section class="card group">${g.name ? `<h2>${esc(g.name)}</h2>` : ''}<ol class="line">${rows}</ol></section>`;
  }).join('');
  status();
}

function actions(m) {
  const st = m.mark.state;
  return `<div class="acts">
    <div class="btns"><button class="s ok" data-set="done" aria-pressed="${st === 'done'}">Done</button>
    <button class="s slip" data-set="slipped" aria-pressed="${st === 'slipped'}">Slipped</button>
    <button class="s" data-set="clear" ${st ? '' : 'disabled'}>Clear</button></div>
    ${st === 'slipped' ? `<label>New date<input type="date" data-field="date" value="${esc(m.mark.date || '')}" min="${esc(m.date || '')}"></label>` : ''}
    ${st ? `<label>Note<input data-field="note" value="${esc(m.mark.note || '')}" placeholder="${st === 'slipped' ? 'Why it slipped' : 'Anything to add'}" autocomplete="off"></label>` : ''}
  </div>`;
}

function changes() { return all().filter((m) => m.mark.state); }
function status() {
  const c = changes().length, late = all().filter((m) => m.state !== 'done' && m.when && m.when < today()).length;
  const snap = JSON.stringify(marks()), sent = doc().marks.sent;
  $('status').textContent = sent === snap ? 'Sent' : `${c} change${c === 1 ? '' : 's'}${late ? ` · ${late} late` : ''}`;
  $('send').disabled = !c || sent === snap;
}

function message() {
  const list = all(), c = changes(), t = today();
  const lines = [`${doc().title || 'Timeline'}: ${c.length} change${c.length === 1 ? '' : 's'}`];
  const name = (m) => `[${m.id}] ${m.title}${doc().groups.length > 1 && m.group.name ? ` (${m.group.name})` : ''}`;
  const done = c.filter((m) => m.mark.state === 'done'), slipped = c.filter((m) => m.mark.state === 'slipped');
  if (done.length) lines.push('Done:', ...done.map((m) => `- ${name(m)}, planned ${m.date || '—'}${m.mark.note ? ` — ${m.mark.note}` : ''}`));
  if (slipped.length) lines.push('Slipped:', ...slipped.map((m) => `- ${name(m)}: ${m.date || '—'} → ${m.mark.date || 'no new date'}${m.mark.note ? ` — ${m.mark.note}` : ''}`));
  const late = list.filter((m) => !m.mark.state && m.state !== 'done' && m.when && m.when < t);
  if (late.length) lines.push('Late, not marked:', ...late.map((m) => `- ${name(m)}, planned ${m.when}`));
  return lines.join('\n');
}

document.addEventListener('click', (event) => {
  if (!doc()) return;
  const li = event.target.closest('.ms');
  if (!li) return;
  const id = li.dataset.id, set = event.target.closest('[data-set]');
  if (event.target.closest('button.row')) { open = open === id ? null : id; render(); return; }
  if (!set) return;
  const m = all().find((x) => x.id === id), cur = marks()[id] || {};
  if (set.dataset.set === 'clear') delete marks()[id];
  else if (set.dataset.set === 'slipped') marks()[id] = { ...cur, state: 'slipped', date: cur.date || '' };
  else { const { date, ...rest } = cur; marks()[id] = { ...rest, state: 'done' }; }
  Page.save(); render();
  if (set.dataset.set === 'slipped') document.querySelector(`.ms[data-id="${CSS.escape(id)}"] [data-field="date"]`)?.focus();
  void m;
});
document.addEventListener('input', (event) => {
  const field = event.target.closest('[data-field]');
  if (!field || !doc()) return;
  const id = field.closest('.ms').dataset.id;
  marks()[id][field.dataset.field] = field.value;
  Page.save(); status();
});
document.addEventListener('change', (event) => { if (event.target.dataset?.field === 'date') render(); });
$('send').addEventListener('click', () => Page.send(message(), () => { doc().marks.sent = JSON.stringify(marks()); doc().marks.sent_at = Date.now(); }));

Page.start({
  own: ['marks'],
  valid: (v) => Array.isArray(v.groups),
  prepare: (v) => {
    const m = v.marks && typeof v.marks === 'object' ? v.marks : {};
    m.status = m.status && typeof m.status === 'object' ? m.status : {};
    v.marks = m;
  },
  render,
});
