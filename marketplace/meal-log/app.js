// Meal log: the day's targets and planned meals from the agent; the owner ticks
// what they ate, adds their own with amounts, sees totals against the targets,
// and sends the day. The page writes only `log`.
const { $, esc } = Page;
const doc = () => Page.doc;
const log = () => doc().log;
const KEYS = [['kcal', 'kcal', ''], ['protein', 'Protein', 'g'], ['carbs', 'Carbs', 'g'], ['fat', 'Fat', 'g']];
const n = (v) => (v === '' || v == null || !Number.isFinite(Number(v)) ? 0 : Number(v));
const round = (v) => Math.round(v);
const itemId = (item, m, i) => String(item.id ?? `${m}-${i}`);

// Every food with its meal: the plan's, then the owner's.
function foods() {
  const out = [];
  doc().meals.forEach((meal, m) => {
    const mid = String(meal.id ?? m);
    (meal.items || []).forEach((item, i) => out.push({ ...item, id: itemId(item, mid, i), meal: mid, mealName: meal.name }));
    log().added.filter((a) => a.meal === mid).forEach((a) => out.push({ ...a, mealName: meal.name, mine: true }));
  });
  return out;
}
const eaten = (f) => (f.mine ? true : !!log().eaten[f.id]);
function sum(list) { const t = { kcal: 0, protein: 0, carbs: 0, fat: 0 }; list.forEach((f) => KEYS.forEach(([k]) => { t[k] += n(f[k]); })); return t; }
const macros = (f) => `${round(n(f.kcal))} kcal · P ${round(n(f.protein))} · C ${round(n(f.carbs))} · F ${round(n(f.fat))}`;

function renderTotals() {
  const t = sum(foods().filter(eaten)), targets = doc().targets || {};
  $('totals').innerHTML = KEYS.map(([k, label, unit]) => {
    const goal = n(targets[k]), have = round(t[k]);
    const pct = goal ? Math.min(100, (have / goal) * 100) : 0;
    return `<div class="total"><span class="name">${label}</span>
      <div class="meter${goal && have > goal * 1.05 ? ' over' : ''}" role="meter" aria-valuenow="${have}" aria-valuemax="${goal}" aria-label="${label}"><div style="width:${pct}%"></div></div>
      <span class="nums"><b>${have}</b>${goal ? ` / ${round(goal)}` : ''}${unit ? ` ${unit}` : ''}</span></div>`;
  }).join('');
}

function render() {
  if (!doc()) return;
  renderTotals();
  const all = foods();
  $('meals').innerHTML = doc().meals.map((meal, m) => {
    const mid = String(meal.id ?? m), list = all.filter((f) => f.meal === mid);
    const planned = list.filter((f) => !f.mine), allEaten = planned.length && planned.every(eaten);
    const rows = list.map((f) => `<div class="food${eaten(f) ? ' eaten' : ''}" data-id="${esc(f.id)}">
      ${f.mine ? '<span class="tick" aria-hidden="true">✓</span>' : `<button class="tick" aria-pressed="${eaten(f)}" aria-label="Ate ${esc(f.name)}">✓</button>`}
      <span class="text">${esc(f.name)}${f.amount ? ` <span class="amount">${esc(f.amount)}</span>` : ''}${f.mine ? '<span class="mine">added</span>' : ''}<span class="macros">${macros(f)}</span></span>
      ${f.mine ? `<button class="remove" aria-label="Remove ${esc(f.name)}">×</button>` : ''}</div>`).join('');
    return `<section class="card">
      <div class="meal-head"><h2>${esc(meal.name)}</h2>${meal.time ? `<span class="muted">${esc(meal.time)}</span>` : ''}
      ${planned.length ? `<button class="s" data-all="${esc(mid)}">${allEaten ? 'Untick all' : 'Ate all'}</button>` : ''}</div>
      ${rows || '<p class="muted small">Nothing planned.</p>'}</section>`;
  }).join('');
  const select = $('add-meal'), keep = select.value;
  select.innerHTML = doc().meals.map((meal, m) => `<option value="${esc(String(meal.id ?? m))}">${esc(meal.name)}</option>`).join('');
  if (keep) select.value = keep;
  $('foods').innerHTML = (doc().foods || []).map((f) => `<option value="${esc(f.name)}">`).join('');
  $('add').hidden = doc().allow_add === false;
  if (document.activeElement !== $('note')) $('note').value = log().note || '';
  status();
}

function status() {
  const t = sum(foods().filter(eaten)), goal = n(doc().targets?.kcal);
  $('status').textContent = `${round(t.kcal)}${goal ? ` of ${round(goal)}` : ''} kcal`;
  const snap = JSON.stringify({ e: log().eaten, a: log().added, n: log().note || '' });
  $('send').disabled = false;
  $('send').textContent = log().sent && log().sent !== snap ? 'Send again' : log().sent ? 'Sent' : 'Send the day';
  $('send').disabled = log().sent === snap;
}

function message() {
  const all = foods(), t = sum(all.filter(eaten)), g = doc().targets || {};
  const head = KEYS.map(([k, label, unit]) => `${k === 'kcal' ? '' : label[0] + ' '}${round(t[k])}${g[k] ? `/${round(g[k])}` : ''}${unit ? ' ' + unit : ' kcal'}`).join(' · ');
  const lines = [`${doc().title || 'Meal log'}${doc().date ? ` · ${doc().date}` : ''}: ${head}`];
  const byMeal = (list, show) => doc().meals.map((meal, m) => {
    const its = list.filter((f) => f.meal === String(meal.id ?? m));
    return its.length ? `- ${meal.name}: ${its.map(show).join('; ')}` : '';
  }).filter(Boolean);
  const plain = (f) => `${f.name}${f.amount ? ` ${f.amount}` : ''}`;
  const ate = byMeal(all.filter((f) => !f.mine && eaten(f)), plain);
  const skipped = byMeal(all.filter((f) => !f.mine && !eaten(f)), plain);
  const added = byMeal(all.filter((f) => f.mine), (f) => `${plain(f)} (${macros(f)})`);
  if (ate.length) lines.push('Eaten as planned:', ...ate);
  if (skipped.length) lines.push('Not eaten:', ...skipped);
  if (added.length) lines.push('Added:', ...added);
  const note = (log().note || '').trim();
  if (note) lines.push(`Note: ${note}`);
  return lines.join('\n');
}

// A known food with grams fills the numbers: its values are per `per` grams (100).
function fillFromFood() {
  const f = $('add-form').elements, food = (doc().foods || []).find((x) => x.name.toLowerCase() === f.name.value.trim().toLowerCase());
  if (!food) return;
  const grams = n(f.grams.value.replace(',', '.')) || n(food.per || 100), k = grams / n(food.per || 100);
  if (!f.grams.value) f.grams.value = grams;
  KEYS.forEach(([key]) => { f[key].value = food[key] != null ? Math.round(n(food[key]) * k * 10) / 10 : ''; });
}

document.addEventListener('click', (event) => {
  if (!doc()) return;
  const row = event.target.closest('.food');
  if (event.target.closest('button.tick') && row) { const e = log().eaten; if (e[row.dataset.id]) delete e[row.dataset.id]; else e[row.dataset.id] = true; Page.save(); render(); return; }
  if (event.target.closest('.remove') && row) { log().added = log().added.filter((a) => a.id !== row.dataset.id); Page.save(); render(); return; }
  const all = event.target.closest('[data-all]');
  if (all) {
    const planned = foods().filter((f) => f.meal === all.dataset.all && !f.mine), on = !planned.every(eaten);
    planned.forEach((f) => { if (on) log().eaten[f.id] = true; else delete log().eaten[f.id]; });
    Page.save(); render();
  }
});
$('add-form').addEventListener('input', (event) => { if (event.target.name === 'name' || event.target.name === 'grams') fillFromFood(); });
$('add-form').addEventListener('submit', (event) => {
  event.preventDefault();
  const f = event.target.elements, name = f.name.value.trim();
  if (!name) { f.name.focus(); return; }
  const grams = f.grams.value.trim().replace(',', '.');
  const item = { id: `own-${Date.now().toString(36)}`, meal: f.meal.value, name, amount: grams ? `${grams} g` : '' };
  KEYS.forEach(([k]) => { item[k] = n(f[k].value.replace(',', '.')); });
  log().added.push(item);
  ['name', 'grams', 'kcal', 'protein', 'carbs', 'fat'].forEach((k) => { f[k].value = ''; });
  Page.save(); render();
  Page.toast(`Added to ${doc().meals.find((m, i) => String(m.id ?? i) === item.meal)?.name ?? 'the day'}`);
});
$('note').addEventListener('input', () => { log().note = $('note').value; Page.save(); status(); });
$('send').addEventListener('click', () => Page.send(message(), () => {
  log().sent = JSON.stringify({ e: log().eaten, a: log().added, n: log().note || '' });
  log().sent_at = Date.now();
}));

Page.start({
  own: ['log'],
  valid: (v) => Array.isArray(v.meals),
  prepare: (v) => {
    const l = v.log && typeof v.log === 'object' ? v.log : {};
    l.eaten = l.eaten && typeof l.eaten === 'object' ? l.eaten : {};
    l.added = Array.isArray(l.added) ? l.added : [];
    v.log = l;
  },
  render,
});
