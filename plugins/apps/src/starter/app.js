// The page is generic: what to track is the state the agent writes
// (state.json's shape), and the owner's ticks are saved into it.
const app = window.vendetta; // undefined outside the Vendetta app
let state = { version: 1, title: 'Tracker', items: [], done: {} };
let loaded = false; // never save over state the page could not read
const $ = (id) => document.getElementById(id);
const esc = (text) => String(text).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);

function render() {
  $('title').textContent = state.title;
  $('items').innerHTML = state.items.map((item, i) => `<div class="item${state.done[i] ? ' is-done' : ''}" data-i="${i}">
      <span>${esc(item)}</span><button class="done" aria-label="Done">✓</button></div>`).join('');
  const count = state.items.filter((_, i) => state.done[i]).length;
  $('status').textContent = count ? `${count} of ${state.items.length} done` : 'Nothing done yet';
}

function save() {
  if (loaded) app?.state.save(state).catch(() => { $('status').textContent = 'Not saved'; });
}

document.addEventListener('click', (event) => {
  const row = event.target.closest('button.done')?.closest('.item');
  if (!row) return;
  state.done[row.dataset.i] = !state.done[row.dataset.i];
  save();
  render();
});

$('send').addEventListener('click', async () => {
  const done = state.items.filter((_, i) => state.done[i]);
  if (!done.length) return;
  if (!app) { $('offline').hidden = false; return; }
  try {
    await app.send(`Done:\n${done.join('\n')}`); // inside the tap handler
    $('status').textContent = 'Sent';
  } catch (error) {
    $('status').textContent = `Not sent: ${error?.message ?? error}`;
  }
});

(async () => {
  try {
    if (!app) throw new Error('outside the app');
    state = { ...state, ...(await app.state.load()) };
    loaded = true;
  } catch {
    $('offline').hidden = false;
  }
  render();
})();
