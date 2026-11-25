// Flashcards: front and back; flip, say whether you knew it; a round ends with the
// count, and Send gives the agent the cards missed so it can bring them back.
// The page writes only `study`.
const { $, esc } = Page;
const doc = () => Page.doc;
const study = () => doc().study;
const cardId = (c, i) => String(c.id ?? i);
const cards = () => new Map(doc().cards.map((c, i) => [cardId(c, i), c]));
const langAttr = (side) => (doc()[`${side}_lang`] ? ` lang="${esc(doc()[`${side}_lang`])}"` : '');

function shuffle(list) { const a = [...list]; for (let i = a.length - 1; i > 0; i--) { const j = Math.floor(Math.random() * (i + 1)); [a[i], a[j]] = [a[j], a[i]]; } return a; }
function newRound(ids) {
  const r = study().round;
  if (r && r.order?.length && r.at >= r.order.length) study().rounds = [...study().rounds, { at: Date.now(), knew: r.knew.length, total: r.order.length, missed: r.missed }].slice(-20);
  const list = ids ?? doc().cards.map(cardId);
  study().round = { order: doc().shuffle === false ? list : shuffle(list), at: 0, knew: [], missed: [], flipped: false, sent: false };
}
// The round's cards that still exist (the agent may have changed the deck).
function round() {
  const r = study().round, have = cards();
  if (!r || !Array.isArray(r.order)) { newRound(); return study().round; }
  r.order = r.order.filter((id) => have.has(id));
  r.at = Math.min(r.at, r.order.length);
  return r;
}

function render() {
  if (!doc()) return;
  const r = round(), have = cards(), n = r.order.length;
  $('prog').style.width = n ? `${(r.at / n) * 100}%` : '0';
  $('count').textContent = `${Math.min(r.at + 1, n)} of ${n} · ${r.knew.length} known${r.missed.length ? ` · ${r.missed.length} missed` : ''}`;
  if (!n) { $('stage').innerHTML = '<p class="muted">No cards.</p>'; status(); return; }
  if (r.at >= n) {
    const missed = r.missed.map((id) => have.get(id)).filter(Boolean);
    const hist = study().rounds.slice(-4).map((x) => `${x.knew}/${x.total}`);
    $('stage').innerHTML = `<section class="card done"><h2>${r.knew.length} of ${n} known</h2>
      <p class="muted">${missed.length ? 'Missed this round:' : 'Every card this round.'}</p>
      ${missed.length ? `<ul>${missed.map((c) => `<li><span${langAttr('front')}>${esc(c.front)}</span> — <span${langAttr('back')}>${esc(c.back)}</span></li>`).join('')}</ul>` : ''}
      <div class="again">${missed.length ? `<button class="p" id="again-missed">Practise the ${missed.length} missed</button>` : ''}<button class="s" id="again-all">New round with all ${have.size}</button></div>
      ${hist.length ? `<p class="history">Earlier rounds: ${esc(hist.join(', '))}</p>` : ''}</section>`;
    $('count').textContent = 'Round done';
    status();
    return;
  }
  const c = have.get(r.order[r.at]);
  $('stage').innerHTML = `<button class="flash" id="flash" aria-label="${r.flipped ? 'Card' : 'Show the answer'}">
      <span class="front"${langAttr('front')}>${esc(c.front)}</span>
      ${r.flipped ? `<span class="back"${langAttr('back')}>${esc(c.back)}</span>` : (c.hint ? `<span class="hint">${esc(c.hint)}</span>` : '')}
      ${r.flipped ? '' : '<span class="tap">Tap to flip</span>'}
    </button>
    ${r.flipped ? '<div class="judge"><button class="missed" data-judge="missed">✕ Missed it</button><button class="knew" data-judge="knew">✓ Knew it</button></div>'
    : '<button class="s show" id="show">Show answer</button>'}`;
  status();
}

function status() {
  const r = study().round, judged = r ? r.knew.length + r.missed.length : 0;
  $('status').textContent = r && r.sent ? 'Sent' : judged ? `${judged} judged this round` : 'Nothing judged yet';
  $('send').disabled = !judged || r.sent;
}

function flip() { const r = round(); if (r.at < r.order.length) { r.flipped = !r.flipped; Page.save(); render(); } }
function judge(how) {
  const r = round();
  if (r.at >= r.order.length || !r.flipped) return;
  const id = r.order[r.at];
  r[how].push(id); r.at += 1; r.flipped = false; r.sent = false;
  Page.save(); render();
}

function message() {
  const r = study().round, have = cards(), n = r.order.length, done = r.at >= n;
  const head = done ? `round done, ${r.knew.length} of ${n} known` : `${r.knew.length + r.missed.length} of ${n} so far, ${r.knew.length} known`;
  const lines = [`${doc().title || 'Flashcards'}: ${head}`];
  const missed = r.missed.map((id) => [id, have.get(id)]).filter(([, c]) => c);
  if (missed.length) lines.push('Missed:', ...missed.map(([id, c]) => `- [${id}] ${c.front} — ${c.back}`));
  const hist = study().rounds.slice(-5).map((x) => `${x.knew}/${x.total}`);
  if (hist.length) lines.push(`Earlier rounds: ${hist.join(', ')}`);
  return lines.join('\n');
}

document.addEventListener('click', (event) => {
  if (!doc()) return;
  if (event.target.closest('#flash, #show')) { flip(); return; }
  const j = event.target.closest('[data-judge]');
  if (j) { judge(j.dataset.judge); return; }
  if (event.target.closest('#again-missed')) { newRound([...study().round.missed]); Page.save(); render(); return; }
  if (event.target.closest('#again-all')) { newRound(); Page.save(); render(); }
});
document.addEventListener('keydown', (event) => {
  if (!doc() || event.metaKey || event.ctrlKey || event.altKey || event.target.closest?.('input, textarea')) return;
  if (event.key === ' ' || event.key === 'Enter') { if (event.target.closest?.('#send')) return; event.preventDefault(); flip(); }
  else if (event.key === 'ArrowLeft' || event.key === '1') judge('missed');
  else if (event.key === 'ArrowRight' || event.key === '2') judge('knew');
});
$('send').addEventListener('click', () => Page.send(message(), () => { study().round.sent = true; study().sent_at = Date.now(); }));

Page.start({
  own: ['study'],
  valid: (v) => Array.isArray(v.cards),
  prepare: (v) => {
    const s = v.study && typeof v.study === 'object' ? v.study : {};
    s.rounds = Array.isArray(s.rounds) ? s.rounds : [];
    v.study = s;
  },
  render,
});
