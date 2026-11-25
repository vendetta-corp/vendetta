// Form: fields the agent defines; the owner fills them in, the draft saving as
// they type, and sends the answers. The page writes only `answers`.
const { $, esc } = Page;
const doc = () => Page.doc;
const values = () => doc().answers.values;
const fields = () => doc().fields.filter((f) => f.type !== 'section');
const opts = (f) => (f.options || []).map((o) => (typeof o === 'object' ? { id: String(o.id ?? o.label), label: o.label ?? o.id } : { id: String(o), label: String(o) }));
let tried = false; // after a Send with problems, show them as the owner fixes them
let session; // a new form starts without marks

const blank = (f, v) => v == null || v === '' || (Array.isArray(v) && !v.length) || (f.type === 'toggle' && v !== true);
function valueOf(f) { const v = values()[f.id]; return v === undefined ? f.default : v; }
function problem(f) {
  const v = valueOf(f);
  if (f.required && blank(f, v)) return f.type === 'toggle' ? 'Turn this on to send.' : 'Required.';
  if (f.type === 'number' && !blank(f, v)) {
    const n = Number(v);
    if (!Number.isFinite(n)) return 'A number.';
    if (f.min != null && n < f.min) return `At least ${f.min}.`;
    if (f.max != null && n > f.max) return `At most ${f.max}.`;
  }
  return '';
}

function control(f) {
  const v = valueOf(f), id = `f-${esc(f.id)}`, ph = f.placeholder ? ` placeholder="${esc(f.placeholder)}"` : '';
  switch (f.type) {
    case 'long': return `<textarea id="${id}" data-id="${esc(f.id)}" rows="${f.rows || 4}"${ph}>${esc(v ?? '')}</textarea>`;
    case 'number': return `<input id="${id}" data-id="${esc(f.id)}" inputmode="decimal" value="${esc(v ?? '')}"${ph}>`;
    case 'date': return `<input id="${id}" data-id="${esc(f.id)}" type="date" value="${esc(v ?? '')}"${f.min ? ` min="${esc(f.min)}"` : ''}${f.max ? ` max="${esc(f.max)}"` : ''}>`;
    case 'choice':
      if (opts(f).length > 6) return `<select id="${id}" data-id="${esc(f.id)}"><option value="">Choose…</option>${opts(f).map((o) => `<option value="${esc(o.id)}"${o.id === v ? ' selected' : ''}>${esc(o.label)}</option>`).join('')}</select>`;
      return `<div class="choices" role="radiogroup" aria-labelledby="l-${esc(f.id)}">${opts(f).map((o) => `<button type="button" class="choice" role="radio" aria-checked="${o.id === v}" data-choice="${esc(o.id)}" data-for="${esc(f.id)}">${esc(o.label)}</button>`).join('')}</div>`;
    case 'multi': {
      const on = Array.isArray(v) ? v : [];
      return `<div class="choices" role="group" aria-labelledby="l-${esc(f.id)}">${opts(f).map((o) => `<button type="button" class="choice" aria-pressed="${on.includes(o.id)}" data-multi="${esc(o.id)}" data-for="${esc(f.id)}">${esc(o.label)}</button>`).join('')}</div>`;
    }
    case 'toggle': return '';
    default: return `<input id="${id}" data-id="${esc(f.id)}" value="${esc(v ?? '')}"${ph} autocomplete="off">`;
  }
}

function render() {
  if (!doc()) return;
  if (doc().session !== session) { session = doc().session; tried = false; }
  const focus = document.activeElement?.dataset?.id;
  const caret = focus && document.activeElement.selectionStart;
  $('form').innerHTML = doc().fields.map((f) => {
    if (f.type === 'section') return `<div class="section"><h2>${esc(f.label)}</h2>${f.help ? `<p>${esc(f.help)}</p>` : ''}</div>`;
    const err = tried ? problem(f) : '', req = f.required ? '<span class="req" aria-label="required">*</span>' : '';
    const label = f.type === 'toggle'
      ? `<button type="button" class="switch" role="switch" aria-checked="${valueOf(f) === true}" data-toggle="${esc(f.id)}"><span class="text">${esc(f.label)}${req}</span><span class="track"></span></button>`
      : `<label class="label" id="l-${esc(f.id)}" for="f-${esc(f.id)}">${esc(f.label)}${req}</label>`;
    return `<div class="field${err ? ' invalid' : ''}" data-field="${esc(f.id)}">${label}
      ${f.help ? `<div class="help">${esc(f.help)}</div>` : ''}${control(f)}
      ${err ? `<div class="error">${esc(err)}</div>` : ''}</div>`;
  }).join('');
  if (focus) { const el = document.querySelector(`[data-id="${CSS.escape(focus)}"]`); if (el) { el.focus(); try { el.setSelectionRange(caret, caret); } catch {} } }
  status();
}

function status() {
  const a = doc().answers, filled = fields().filter((f) => !blank(f, valueOf(f))).length;
  const snapshot = JSON.stringify(values());
  $('status').textContent = a.sent && a.sent === snapshot ? 'Sent' : a.sent ? 'Changed since sent' : `${filled} of ${fields().length} filled · draft saved`;
  $('send').disabled = false;
  $('send').textContent = a.sent && a.sent !== snapshot ? 'Send again' : doc().send_label || 'Send';
}

function shown(f) {
  const v = valueOf(f);
  if (f.type === 'toggle') return v === true ? 'yes' : 'no';
  if (blank(f, v)) return '—';
  if (f.type === 'choice') return opts(f).find((o) => o.id === v)?.label ?? v;
  if (f.type === 'multi') return v.map((id) => opts(f).find((o) => o.id === id)?.label ?? id).join(', ');
  return String(v).trim().replace(/\n/g, '\n  ');
}

function message() {
  return [doc().title || 'Form', ...fields().map((f) => `[${f.id}] ${f.label}: ${shown(f)}`)].join('\n');
}

function set(id, value) { values()[id] = value; Page.save(); }

document.addEventListener('input', (event) => {
  const id = event.target.dataset?.id;
  if (!id || !doc()) return;
  set(id, event.target.value);
  if (tried) {
    const f = fields().find((f) => f.id === id), box = event.target.closest('.field');
    box.classList.toggle('invalid', !!problem(f));
    const err = box.querySelector('.error'); if (err && !problem(f)) err.remove();
  }
  status();
});
document.addEventListener('change', (event) => { if (event.target.tagName === 'SELECT' && event.target.dataset.id) { set(event.target.dataset.id, event.target.value); render(); } });
document.addEventListener('click', (event) => {
  if (!doc()) return;
  const choice = event.target.closest('[data-choice]');
  if (choice) { const f = choice.dataset.for; set(f, valueOf(fields().find((x) => x.id === f)) === choice.dataset.choice ? '' : choice.dataset.choice); render(); return; }
  const multi = event.target.closest('[data-multi]');
  if (multi) {
    const f = fields().find((x) => x.id === multi.dataset.for), on = new Set(Array.isArray(valueOf(f)) ? valueOf(f) : []);
    if (on.has(multi.dataset.multi)) on.delete(multi.dataset.multi); else on.add(multi.dataset.multi);
    set(f.id, opts(f).map((o) => o.id).filter((id) => on.has(id))); render(); return;
  }
  const toggle = event.target.closest('[data-toggle]');
  if (toggle) { const f = fields().find((x) => x.id === toggle.dataset.toggle); set(f.id, valueOf(f) !== true); render(); }
});
$('form').addEventListener('submit', (event) => event.preventDefault());
$('send').addEventListener('click', () => {
  const bad = fields().filter((f) => problem(f));
  if (bad.length) {
    tried = true; render();
    document.querySelector(`[data-field="${CSS.escape(bad[0].id)}"]`)?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    Page.toast(bad.length === 1 ? '1 field needs an answer' : `${bad.length} fields need an answer`);
    return;
  }
  const text = message();
  Page.send(text, () => { doc().answers.sent = JSON.stringify(values()); doc().answers.sent_at = Date.now(); });
});

Page.start({
  own: ['answers'],
  valid: (v) => Array.isArray(v.fields),
  prepare: (v) => {
    const a = v.answers && typeof v.answers === 'object' ? v.answers : {};
    a.values = a.values && typeof a.values === 'object' ? a.values : {};
    v.answers = a;
  },
  render,
});
