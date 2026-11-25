// State for this page: loads it, saves only the page's own keys onto the latest
// stored state (the agent's writes stay), follows the state file live where the
// client can (vendetta.state.onchange) and on coming back to the screen, and
// switches to a new `session`.
const Page = (() => {
  const app = window.vendetta; // undefined outside the Vendetta app
  const P = {
    app, doc: null, loaded: false, VERSION: 1,
    own: [], // the keys this page writes
    valid: (value) => !!value, // whether a loaded value holds something to draw
    prepare: () => {}, // fills in the page's own keys on a loaded value
    render: () => {},
  };
  const $ = (id) => document.getElementById(id);
  P.$ = $;
  P.esc = (text) => String(text ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);

  let toastTimer;
  P.toast = (text) => {
    const t = $('toast'); t.textContent = text; t.classList.add('show');
    clearTimeout(toastTimer); toastTimer = setTimeout(() => t.classList.remove('show'), 2600);
  };

  function normalize(value) {
    if (!value || typeof value !== 'object' || !P.valid(value)) return null;
    P.prepare(value);
    return value;
  }

  // Draws the notices and hands the session to the app's render.
  P.draw = () => {
    const doc = P.doc;
    $('empty').hidden = !(P.loaded && !doc);
    $('newer').hidden = !(doc && doc.version > P.VERSION);
    document.querySelectorAll('[data-needs-doc]').forEach((el) => { el.hidden = !doc; });
    if (doc) {
      $('title').textContent = doc.title || document.querySelector('title').dataset.name;
      document.title = $('title').textContent;
      $('lede').textContent = doc.note || '';
      $('lede').hidden = !doc.note;
    }
    P.render();
  };

  const plan = (value) => JSON.stringify({ ...value, ...Object.fromEntries(P.own.map((k) => [k, null])) });
  let pending, dirty = false; // dirty: the page's own keys have changes not saved yet
  P.save = () => {
    if (!P.loaded || !app) return;
    dirty = true;
    clearTimeout(pending);
    pending = setTimeout(flush, 300);
  };
  async function flush() {
    clearTimeout(pending);
    if (!P.loaded || !app || !P.doc) return;
    dirty = false;
    try {
      const stored = normalize(await app.state.load());
      if (stored && stored.session !== P.doc.session) {
        P.doc = stored; P.draw(); P.toast('A new one arrived from your agent');
        return;
      }
      const next = { ...(stored ?? P.doc) };
      for (const key of P.own) next[key] = P.doc[key];
      await app.state.save(next);
      const changed = stored && plan(stored) !== plan(P.doc);
      P.doc = next;
      if (changed) P.draw();
    } catch {
      P.toast('Not saved');
    }
  }
  P.flush = flush;

  // Redraws now, or once the owner leaves the field they are typing in.
  let deferred = false;
  const typing = () => document.activeElement?.matches?.('input:not([readonly]), textarea, select');
  function redraw() { if (typing()) deferred = true; else P.draw(); }
  document.addEventListener('focusout', () => setTimeout(() => { if (deferred && !typing()) { deferred = false; P.draw(); } }, 0));

  // A new value from the state file (the agent) or another device's save.
  function adopt(value) {
    const next = normalize(value);
    if (!next || !P.loaded) return;
    if (!P.doc || next.session !== P.doc.session) {
      const had = !!P.doc;
      P.doc = next; deferred = false; P.draw();
      if (had) P.toast('A new one arrived from your agent');
      return;
    }
    if (dirty) for (const key of P.own) next[key] = P.doc[key]; // unsaved edits here win
    P.doc = next;
    redraw();
  }

  async function reload() {
    try {
      P.doc = normalize(await app.state.load());
      P.loaded = true;
    } catch {
      $('offline').hidden = false;
    }
    P.draw();
  }

  // Sends from a tap handler (vendetta.send needs one); `after` runs once sent.
  P.send = async (text, after) => {
    if (!text) return;
    if (!app) { $('offline').hidden = false; P.toast('Sending needs the Vendetta app'); return; }
    try {
      await app.send(text);
      after?.();
      P.save(); P.draw();
      P.toast('Sent');
    } catch (error) {
      P.toast(`Not sent: ${error?.message ?? error}`);
    }
  };

  P.start = async (options) => {
    Object.assign(P, options);
    document.addEventListener('visibilitychange', () => {
      if (!P.loaded) return;
      if (document.hidden) flush(); else reload();
    });
    if (!app) { $('offline').hidden = false; P.draw(); return; }
    await reload();
    try { if (typeof app.state.onchange === 'function') P.unwatch = app.state.onchange(adopt); } catch {}
  };
  return P;
})();
