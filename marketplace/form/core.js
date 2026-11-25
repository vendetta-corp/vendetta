// State for this page: loads it, saves only the page's own keys onto the latest
// stored state (the agent's writes stay), follows a new `session`, and reloads
// when the page comes back to the screen.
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
  let pending;
  P.save = () => {
    if (!P.loaded || !app) return;
    clearTimeout(pending);
    pending = setTimeout(flush, 300);
  };
  async function flush() {
    clearTimeout(pending);
    if (!P.loaded || !app || !P.doc) return;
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
  };
  return P;
})();
