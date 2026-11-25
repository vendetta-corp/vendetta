// Decisions: a plan's open decisions with options; the owner chooses one per
// decision or writes their own, adds a note, and sends every choice at once.
// The page writes only `answers`.
const { $, esc } = Page;
const doc = () => Page.doc;
const decId = (d, i) => String(d.id ?? i);
const optId = (o, i) => String(o.id ?? i);
const answer = (id) => (doc().answers.choices[id] ??= {});
const decided = (a) => !!(a && (a.option === 'own' ? (a.own || '').trim() : a.option));

function render() {
  if (!doc()) return;
  const list = doc().decisions, choices = doc().answers.choices;
  status();
  $('accept').hidden = !list.some((d, i) => d.pick != null && !decided(choices[decId(d, i)]));
  const focused = document.activeElement?.closest?.('[data-field]');
  const keep = focused && { dec: focused.closest('.card').dataset.id, field: focused.dataset.field, at: focused.selectionStart };
  $('list').innerHTML = list.map((d, i) => {
    const id = decId(d, i), a = choices[id] || {};
    const opts = (d.options || []).map((o, j) => {
      const oid = optId(o, j), on = a.option === oid;
      return `<button class="opt" role="radio" aria-checked="${on}" data-option="${esc(oid)}">
        <span class="top"><span class="dot"></span><span class="label">${esc(o.label)}</span>${String(d.pick) === oid ? '<span class="pick">Agent\'s pick</span>' : ''}</span>
        ${o.summary ? `<span class="summary">${esc(o.summary)}</span>` : ''}
        ${(o.pros || []).length || (o.cons || []).length ? `<ul>${(o.pros || []).map((p) => `<li class="pro">${esc(p)}</li>`).join('')}${(o.cons || []).map((c) => `<li class="con">${esc(c)}</li>`).join('')}</ul>` : ''}
      </button>`;
    }).join('');
    const own = a.option === 'own';
    return `<section class="card${decided(a) ? ' decided' : ''}" data-id="${esc(id)}">
      <div class="q"><span class="num">${i + 1}</span><h2>${esc(d.question)}</h2></div>
      ${d.context ? `<p class="context">${esc(d.context)}</p>` : ''}
      ${d.why ? `<p class="why"><b>Why the pick:</b> ${esc(d.why)}</p>` : ''}
      <div class="options" role="radiogroup" aria-label="${esc(d.question)}">${opts}
        <button class="opt" role="radio" aria-checked="${own}" data-option="own"><span class="top"><span class="dot"></span><span class="label">Something else</span></span></button>
      </div>
      ${own ? `<label class="own">What instead<textarea data-field="own" rows="2">${esc(a.own || '')}</textarea></label>` : ''}
      <label class="note">Note (optional)<textarea data-field="note" rows="2" placeholder="Why, or what to watch for">${esc(a.note || '')}</textarea></label>
    </section>`;
  }).join('');
  if (keep) {
    const el = document.querySelector(`.card[data-id="${CSS.escape(keep.dec)}"] [data-field="${keep.field}"]`);
    if (el) { el.focus(); el.setSelectionRange?.(keep.at, keep.at); }
  }
}

// The counts, progress, and Send label.
function status() {
  const list = doc().decisions, done = list.filter((d, i) => decided(doc().answers.choices[decId(d, i)])).length;
  $('prog').style.width = list.length ? `${(done / list.length) * 100}%` : '0';
  $('count').textContent = $('status').textContent = `${done} of ${list.length} decided`;
  $('send').disabled = !done;
  $('send').textContent = !done || done === list.length ? 'Send choices' : `Send ${done} of ${list.length}`;
}

function message() {
  const list = doc().decisions, choices = doc().answers.choices;
  const done = list.filter((d, i) => decided(choices[decId(d, i)])).length;
  const blocks = list.map((d, i) => {
    const id = decId(d, i), a = choices[id] || {};
    let line;
    if (!decided(a)) line = '→ not decided';
    else if (a.option === 'own') line = `→ something else: ${a.own.trim()}`;
    else {
      const o = (d.options || []).find((o, j) => optId(o, j) === a.option);
      const mark = d.pick == null ? '' : String(d.pick) === a.option ? ' (your pick)' : ` (not your pick: ${(d.options || []).find((p, j) => optId(p, j) === String(d.pick))?.label ?? d.pick})`;
      line = `→ ${o?.label ?? a.option} [${a.option}]${mark}`;
    }
    const note = (a.note || '').trim();
    return [`[${id}] ${d.question}`, line, note ? `Note: ${note}` : ''].filter(Boolean).join('\n');
  });
  return `${doc().title || 'Decisions'}: ${done} of ${list.length} decided\n\n${blocks.join('\n\n')}`;
}

document.addEventListener('click', (event) => {
  const opt = event.target.closest('.opt');
  if (!opt || !doc()) return;
  const id = opt.closest('.card').dataset.id, a = answer(id);
  a.option = opt.dataset.option;
  Page.save(); render();
  if (a.option === 'own') document.querySelector(`.card[data-id="${CSS.escape(id)}"] [data-field="own"]`)?.focus();
});
document.addEventListener('input', (event) => {
  const field = event.target.closest('[data-field]');
  if (!field || !doc()) return;
  answer(field.closest('.card').dataset.id)[field.dataset.field] = field.value;
  Page.save();
  const card = field.closest('.card'), a = answer(card.dataset.id);
  card.classList.toggle('decided', decided(a));
  status();
});
$('accept').addEventListener('click', () => {
  doc().decisions.forEach((d, i) => { const a = answer(decId(d, i)); if (d.pick != null && !decided(a)) a.option = String(d.pick); });
  Page.save(); render();
});
$('send').addEventListener('click', () => Page.send(message(), () => { doc().answers.sent_at = Date.now(); }));

Page.start({
  own: ['answers'],
  valid: (v) => Array.isArray(v.decisions),
  prepare: (v) => {
    const a = v.answers && typeof v.answers === 'object' ? v.answers : {};
    a.choices = a.choices && typeof a.choices === 'object' ? a.choices : {};
    v.answers = a;
  },
  render,
});
