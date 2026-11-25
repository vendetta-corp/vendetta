// Review: pictures or text variants to judge one by one: approve or reject, a
// note on each; sends the verdicts. Pictures come as data: URLs in the state
// (the page has no network). The page writes only `verdicts`.
const { $, esc } = Page;
const doc = () => Page.doc;
const items = () => doc().items;
const idOf = (item, i) => String(item.id ?? i);
const marks = () => doc().verdicts.marks;
const mark = (id) => (marks()[id] ??= {});
let at = 0; // the item shown

const isPicture = (src) => typeof src === 'string' && /^data:image\/(png|jpe?g|webp|gif|svg\+xml|avif);/i.test(src);
const name = (item, i) => item.title || (item.text ? `“${item.text.slice(0, 40)}${item.text.length > 40 ? '…' : ''}”` : `Item ${i + 1}`);
const judged = () => items().filter((item, i) => marks()[idOf(item, i)]?.verdict).length;

function render() {
  if (!doc()) return;
  const list = items();
  at = Math.min(Math.max(0, at), Math.max(0, list.length - 1));
  status();
  $('strip').innerHTML = list.map((item, i) => {
    const v = marks()[idOf(item, i)]?.verdict;
    return `<button class="chip${v ? ' ' + v : ''}" role="tab" aria-selected="${i === at}" data-at="${i}" aria-label="${esc(name(item, i))}${v ? ': ' + v : ''}">${v === 'approve' ? '✓' : v === 'reject' ? '✕' : i + 1}</button>`;
  }).join('');
  $('strip').querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  const item = list[at];
  if (!item) { $('item').innerHTML = '<p class="muted">Nothing to review.</p>'; return; }
  const id = idOf(item, at), m = marks()[id] || {};
  let body = '';
  if (item.image != null) {
    body += isPicture(item.image)
      ? `<button class="pic" data-zoom aria-label="Show larger"><img src="${esc(item.image)}" alt="${esc(item.alt || item.title || '')}"></button>`
      : '<div class="missing">This picture cannot be shown: the page takes pictures only as data: URLs.</div>';
  }
  if (item.text != null) body += `<pre class="variant${item.mono ? ' mono' : ''}">${esc(item.text)}</pre>`;
  $('item').innerHTML = `
    <div class="head"><h2>${esc(item.title || `Item ${at + 1}`)}</h2><span class="muted">${at + 1} of ${list.length}</span></div>
    ${body}
    ${item.caption ? `<p class="caption">${esc(item.caption)}</p>` : ''}
    <label class="note">Note<textarea id="note" rows="2" placeholder="What to change, or why">${esc(m.note || '')}</textarea></label>
    <div class="verdict">
      <button class="reject" aria-pressed="${m.verdict === 'reject'}" data-verdict="reject">✕ Reject</button>
      <button class="approve" aria-pressed="${m.verdict === 'approve'}" data-verdict="approve">✓ Approve</button>
    </div>
    <div class="nav"><button class="s" data-step="-1" ${at ? '' : 'disabled'}>Previous</button><button class="s" data-step="1" ${at < list.length - 1 ? '' : 'disabled'}>Next</button></div>`;
}

function status() {
  const n = judged(), all = items().length;
  $('prog').style.width = all ? `${(n / all) * 100}%` : '0';
  $('status').textContent = `${n} of ${all} judged`;
  $('send').disabled = !n && !items().some((item, i) => (marks()[idOf(item, i)]?.note || '').trim());
  $('send').textContent = n === all ? 'Send verdicts' : 'Send';
}

function message() {
  const list = items(), n = judged();
  const lines = list.map((item, i) => {
    const m = marks()[idOf(item, i)] || {}, note = (m.note || '').trim();
    const v = m.verdict === 'approve' ? 'approved' : m.verdict === 'reject' ? 'rejected' : 'not judged';
    return `[${idOf(item, i)}] ${name(item, i)}: ${v}${note ? ` — ${note}` : ''}`;
  });
  return `${doc().title || 'Review'}: ${n} of ${list.length} judged\n${lines.join('\n')}`;
}

function nextUnjudged() {
  const list = items();
  for (let k = 1; k <= list.length; k++) {
    const i = (at + k) % list.length;
    if (!marks()[idOf(list[i], i)]?.verdict) return i;
  }
  return null;
}

document.addEventListener('click', (event) => {
  if (!doc()) return;
  const chip = event.target.closest('[data-at]');
  if (chip) { at = +chip.dataset.at; render(); return; }
  const step = event.target.closest('[data-step]');
  if (step) { at += +step.dataset.step; render(); window.scrollTo({ top: 0 }); return; }
  if (event.target.closest('[data-zoom]')) { $('zoom-img').src = items()[at].image; $('zoom').hidden = false; return; }
  const button = event.target.closest('[data-verdict]');
  if (!button) return;
  const m = mark(idOf(items()[at], at)), v = button.dataset.verdict;
  m.verdict = m.verdict === v ? undefined : v;
  if (!m.verdict) delete m.verdict;
  Page.save(); render();
  const next = m.verdict ? nextUnjudged() : null;
  if (next != null) setTimeout(() => { at = next; render(); window.scrollTo({ top: 0 }); }, 350);
});
$('zoom').addEventListener('click', () => { $('zoom').hidden = true; $('zoom-img').removeAttribute('src'); });
document.addEventListener('input', (event) => {
  if (event.target.id !== 'note' || !doc()) return;
  mark(idOf(items()[at], at)).note = event.target.value;
  Page.save(); status();
});
$('send').addEventListener('click', () => Page.send(message(), () => { doc().verdicts.sent_at = Date.now(); }));

Page.start({
  own: ['verdicts'],
  valid: (v) => Array.isArray(v.items),
  prepare: (v) => {
    const r = v.verdicts && typeof v.verdicts === 'object' ? v.verdicts : {};
    r.marks = r.marks && typeof r.marks === 'object' ? r.marks : {};
    v.verdicts = r;
  },
  render,
});
