import test from 'node:test';
import assert from 'node:assert/strict';
import { webcrypto } from 'node:crypto';
import { describeQuestion, nativeAnswer, questionRace, sameNativeAnswer } from '../hooks/questions.js';
import { TaskSnapshots } from '../hooks/tasks.js';
import { NativeBridge, ComposerReadiness, approvalText, commandList, headerEffort, describeConfirmation, describeElicitation, heldBand, sharedPluginDirs, shownInput, shownUsage, skillDescription, skillsReminder, watchStop } from '../hooks/bridge.js';
import { LiveReply } from '../hooks/live.js';
import { register } from '../hooks/register.js';
import { PLAN_LOOK_MS } from '../hooks/plans.js';
import { cleanTitle, fallbackTitle } from '../hooks/titles.js';
import { CONTINUE } from '../hooks/continuation.js';

// Until the work under way has run: the bridge's fakes answer within
// promise callbacks, which all run before the next turn of the event loop.
const settle = () => new Promise(resolve => setImmediate(resolve));

const id = 'a'.repeat(32);
const commandId = 'b'.repeat(32);
const input = () => ({ tool: 'AskUserQuestion', tool_use_id: 'tool-1', questions: [{ question: 'Which?', header: 'Pick', options: [{ label: 'A', description: 'First' }, { label: 'B', description: 'Second', preview: 'preview' }], multiSelect: false }] });
const answer = (overrides = {}) => ({ id: commandId, session_id: 'session', op: 'answer', question_id: id, cancel: false, answers: [{ id: '0', selected_options: ['A'] }], ...overrides });
const fixture = () => {
  const bridge = new NativeBridge();
  bridge.session = 'session'; bridge.cwd = '/project'; bridge.socket = '/private/control'; bridge.state = 'idle';
  const calls = [];
  const $ = { session: { id: async () => 'session', cwd: async () => '/project' }, http: { fetch: async (url, init) => { calls.push({ url, body: JSON.parse(init.body) }); return { ok: true, text: '{"v":1,"ok":true}' }; } }, prompt: { submit: async ({ text }) => ({ text }) },
    // Remembers none: most tests send each of theirs under one id.
    taken: { get: async () => ({ value: [], version: 0 }), set: async () => ({ isSet: true }) } };
  return { bridge, $, calls };
};
const deferred = () => { let resolve, reject; const promise = new Promise((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; };

test('question validation preserves native fields and rejects ambiguous mappings', () => {
  const e = input(); e.annotations = { 'Which?': { existing: 'untouched' } };
  const wire = describeQuestion(e, id);
  const result = nativeAnswer(e, wire, answer());
  assert.deepEqual(result.questions, e.questions);
  assert.deepEqual(result.annotations, e.annotations);
  assert.equal(result.answers['Which?'], 'A');
  assert.equal(nativeAnswer(e, wire, answer({ cancel: true })), null);
  assert.equal(nativeAnswer(e, wire, answer({ question_id: 'stale' })), null);
  assert.equal(nativeAnswer(e, wire, answer({ answers: [{ id: '0', selected_options: ['A', 'B'] }] })), null);
  assert.equal(nativeAnswer(e, wire, answer({ answers: [{ id: '0', selected_options: ['A'], custom_input: 'custom' }] })), null);
  // A note is Claude's own annotation of that question; others stay.
  const noted = nativeAnswer(e, wire, answer({ answers: [{ id: '0', selected_options: ['A'], note: 'Why A' }] }));
  assert.equal(noted.answers['Which?'], 'A');
  assert.deepEqual(noted.annotations, { 'Which?': { existing: 'untouched', notes: 'Why A' } });
  assert.deepEqual(e.annotations, { 'Which?': { existing: 'untouched' } });
  assert.equal(nativeAnswer(e, wire, answer({ answers: [{ id: '0', selected_options: ['A'], note: 7 }] })), null);
  assert.equal(nativeAnswer(e, wire, answer({ answers: [{ id: '0', selected_options: ['A'], note: 'x'.repeat(16385) }] })), null);
  e.questions.push(e.questions[0]); assert.equal(describeQuestion(e, id), null);
});

test('a multi-select answer takes picks and own words together', () => {
  const e = input();
  e.questions[0].multiSelect = true;
  const wire = describeQuestion(e, id);
  const result = nativeAnswer(e, wire, answer({ answers: [{ id: '0', selected_options: ['A', 'B'], custom_input: 'C' }] }));
  assert.equal(result.answers['Which?'], 'A, B, C');
  assert.equal('annotations' in result, false);
});

test('number/text questions validate constraints rather than discard them', () => {
  const e = input();
  e.questions = [{ question: 'Count?', header: 'Count', kind: 'number', options: [], multiSelect: false, min: 1, max: 5, step: 2 }];
  const wire = describeQuestion(e, id);
  const custom = value => answer({ answers: [{ id: '0', selected_options: [], custom_input: value }] });
  assert.equal(nativeAnswer(e, wire, custom('3')).answers['Count?'], '3');
  for (const value of ['2', '6', 'Infinity', '0x3', '']) assert.equal(nativeAnswer(e, wire, custom(value)), null);
  e.questions[0] = { question: 'Text?', header: 'Text', kind: 'text', options: [], multiSelect: false };
  assert.equal(nativeAnswer(e, describeQuestion(e, id), custom('literal text')).answers['Text?'], 'literal text');
  e.questions[0].maxLength = 2; assert.equal(describeQuestion(e, id), null);
});

test('local settlement and abort win atomically against stale remote input', () => {
  for (const winner of ['local', 'aborted', 'stale']) {
    const race = questionRace(); assert.equal(race.claim(winner), true); assert.equal(race.claim('remote', {}), false);
  }
});

test('remote result remains unacknowledged until outer native tool settles', async () => {
  const { bridge, $, calls } = fixture();
  const e = input(); bridge.tools.set(e.tool_use_id, {});
  globalThis.crypto ??= webcrypto;
  const entry = bridge.openQuestion(e); entry.wire.id = id;
  await bridge.dispatch($, answer(), bridge.socket);
  assert.equal(calls.at(-1).body.status, 'rejected'); // not yet a native dialog
  calls.length = 0;
  bridge.showQuestion({ requestId: e.tool_use_id, props: { questions: e.questions } });
  await bridge.dispatch($, answer(), bridge.socket);
  assert.equal(calls.some(c => c.body.status === 'accepted'), false);
  const result = await entry.race.remote;
  await bridge.finishTool($, e, result, false, bridge.epoch);
  assert.equal(calls.filter(c => c.body.status === 'accepted').length, 1);
});

test('an answer the open question cannot take is invalid, and the question stays open', async () => {
  const { bridge, $, calls } = fixture(); const e = input(); bridge.tools.set(e.tool_use_id, {});
  globalThis.crypto ??= webcrypto;
  const entry = bridge.openQuestion(e); entry.wire.id = id; entry.visible = true;
  await bridge.dispatch($, answer({ answers: [{ id: '0', selected_options: ['A', 'B'] }] }), bridge.socket);
  assert.equal(calls.at(-1).body.status, 'invalid');
  assert.equal(bridge.question(), entry.wire);
  await bridge.dispatch($, answer(), bridge.socket);
  assert.deepEqual((await entry.race.remote).result.answers, { 'Which?': 'A' });
});

test('native result error after remote claim is uncertain, never accepted', async () => {
  const { bridge, $, calls } = fixture(); const e = input(); bridge.tools.set(e.tool_use_id, {});
  const entry = bridge.openQuestion(e); entry.wire.id = id; entry.visible = true;
  await bridge.dispatch($, answer(), bridge.socket);
  await bridge.finishTool($, e, { deny: 'native refused' }, false, bridge.epoch);
  assert.equal(calls.some(c => c.body.status === 'accepted'), false);
  assert.equal(calls.some(c => c.body.status === 'uncertain'), true);
});

test('text accepts only native receipt; drop rejects and throw is uncertain', async () => {
  for (const [submit, status] of [[async () => ({ text: 'hello' }), 'accepted'], [async () => ({ drop: 'blocked' }), 'rejected'], [async () => { throw Error('lost'); }, 'uncertain']]) {
    const { bridge, $, calls } = fixture(); $.prompt.submit = submit;
    await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'hello', require_idle: true }, bridge.socket);
    assert.equal(calls.find(c => c.url.endsWith('/settle')).body.status, status);
    assert.equal(bridge.state, status === 'rejected' ? 'idle' : status === 'accepted' ? 'running' : 'unknown');
  }
});

test('submit guards are atomic and preserve input on failure', async () => {
  for (const guard of ['stale', 'running', 'question', 'permission', 'unknown', 'suspended']) {
    const { bridge, $, calls } = fixture(); let submitted = 0; $.prompt.submit = async () => { submitted++; return { text: 'hello' }; };
    if (guard === 'running' || guard === 'unknown') bridge.state = guard;
    if (guard === 'question') bridge.tools.set('question', { tool: 'AskUserQuestion' });
    if (guard === 'permission') bridge.asks.set('permission-open', { shown: true });
    if (guard === 'suspended') bridge.suspended = true;
    await bridge.dispatch($, { id: commandId, session_id: guard === 'stale' ? 'old' : 'session', op: 'submit', text: 'hello', require_idle: true }, bridge.socket);
    assert.equal(submitted, 0); assert.equal(calls.at(-1).body.status, 'rejected');
  }
});

test('a running root tool still accepts a queued prompt', async () => {
  const { bridge, $, calls } = fixture(); let submitted = 0; $.prompt.submit = async () => { submitted++; return { text: 'hello' }; };
  bridge.state = 'running';
  bridge.tools.set('bash', { tool: 'Bash' });
  assert.equal(bridge.canSubmit(), true);
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'hello' }, bridge.socket);
  assert.equal(submitted, 1); assert.equal(calls.find(c => c.url.endsWith('/settle')).body.status, 'accepted');
});

test('rebind clears questions and authoritative todos with monotonic sequence', async () => {
  const { bridge, $ } = fixture(); bridge.tools.set('old', {});
  bridge.tasks.observe({ tool: 'TaskList' }, { result: { tasks: [] } });
  const before = bridge.snapshot().seq; $.session.id = async () => 'new'; $.session.cwd = async () => '/new';
  await bridge.refresh($);
  assert.equal(bridge.session, 'new'); assert.equal(bridge.cwd, '/new'); assert.equal(bridge.tasks.snapshot(), null); assert.equal(bridge.tools.size, 0); assert.equal(bridge.state, 'unknown'); assert.ok(bridge.snapshot().seq > before);
});

test('tasks require authoritative root results and invalidate unprovable patches', () => {
  const tasks = new TaskSnapshots();
  tasks.observe({ tool: 'TaskCreate' }, { result: { task: { id: '1', subject: 'One' } } }); assert.equal(tasks.snapshot(), null);
  tasks.observe({ tool: 'TaskList', agentId: 'child' }, { result: { tasks: [] } }); assert.equal(tasks.snapshot(), null);
  tasks.observe({ tool: 'TaskList' }, { result: { tasks: [{ id: '1', subject: 'One', status: 'pending' }] } });
  tasks.observe({ tool: 'TaskUpdate' }, { result: { success: true, taskId: '1', updatedFields: ['status'], statusChange: { from: 'pending', to: 'completed' } } });
  assert.equal(tasks.snapshot().phases[0].items[0].status, 'done');
  tasks.observe({ tool: 'TaskUpdate' }, { result: { success: true, taskId: '1', updatedFields: ['subject'] } }); assert.equal(tasks.snapshot(), null);
  tasks.observe({ tool: 'TodoWrite' }, { result: { newTodos: [] } }); assert.deepEqual(tasks.snapshot().phases[0].items, []);
  tasks.observe({ tool: 'TodoWrite' }, { isError: true, result: { newTodos: [{ content: 'Bad', status: 'pending' }] } }); assert.deepEqual(tasks.snapshot().phases[0].items, []);
});

test('native local question result passes through unchanged and child completion is ignored', async () => {
  const hooks = [];
  register((event, matcher, fn) => { hooks.push({ event, matcher: fn ? matcher : null, fn: fn ?? matcher }); });
  const { $ } = fixture(); $.clock = { every: () => ({ cancel() {} }) };
  const generic = hooks.find(h => h.event === 'tool.call' && !h.matcher).fn;
  const question = hooks.find(h => h.event === 'tool.call' && h.matcher).fn;
  const local = deferred(); const signal = new AbortController().signal;
  const e = input();
  const result = generic($, e, event => question($, event, Object.assign(() => local.promise, { signal })));
  const native = { result: { questions: e.questions, answers: { 'Which?': 'B' } } };
  local.resolve(native); assert.equal(await result, native);
  const complete = hooks.find(h => h.event === 'turn.complete').fn;
  const childResult = { text: 'child' };
  assert.equal(await complete($, { agentId: 'child' }, async () => childResult), childResult);
});

test('native text receipt is not acknowledged early and never retried', async () => {
  const { bridge, $, calls } = fixture();
  const receipt = deferred();
  let submitted = 0;
  $.prompt.submit = () => { submitted++; return receipt.promise; };
  const command = { id: commandId, session_id: 'session', op: 'submit', text: 'hello', require_idle: true };
  const pending = bridge.dispatch($, command, bridge.socket);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(submitted, 1);
  assert.equal(calls.some(c => c.url.endsWith('/settle')), false);
  assert.equal(bridge.canSubmit(), false);
  receipt.resolve({ text: 'hello' });
  await pending;
  assert.equal(submitted, 1);
  assert.equal(calls.find(c => c.url.endsWith('/settle')).body.status, 'accepted');
});

test('a prompt under a panel or dialog someone opened in the terminal is refused there and the dialog told', async () => {
  const { bridge, $, calls } = fixture();
  let submitted = 0;
  $.prompt.submit = async ({ text }) => { submitted++; return { text }; };
  $.prompt.read = async () => ({ text: '', cursor: 0 });
  $.prompt.fill = async () => ({ isFilled: false, refusal: 'dialog' });
  bridge.publish = async () => {};
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'hello' }, bridge.socket);
  assert.equal(submitted, 0, 'never left in Claude\'s queue behind the panel');
  assert.equal(calls.find(c => c.url.endsWith('/settle')).body.status, 'terminal');
  assert.ok(bridge.dialog && bridge.dialog.key === `covered:${commandId}`);
  assert.equal(bridge.canSubmit(), false);
  // Free keys: the prompt goes as ever.
  const free = fixture();
  free.$.prompt.read = async () => ({ text: '', cursor: 0 });
  free.$.prompt.fill = async () => ({ isFilled: true });
  await free.bridge.dispatch(free.$, { id: commandId, session_id: 'session', op: 'submit', text: 'hello' }, free.bridge.socket);
  assert.equal(free.calls.find(c => c.url.endsWith('/settle')).body.status, 'accepted');
  assert.equal(free.bridge.dialog, null);
});

test('heartbeat republishes fresh state independently of an outstanding native receipt', async () => {
  const { bridge, $, calls } = fixture();
  bridge.enabled = true;
  bridge.child = {};
  bridge.pending = { id: commandId };
  await bridge.heartbeat($);
  $.session.cwd = async () => '/moved';
  await bridge.heartbeat($);
  const states = calls.filter(c => c.url.endsWith('/state')).map(c => c.body);
  assert.equal(states.length, 2);
  assert.ok(states[1].seq > states[0].seq);
  assert.equal(states[1].cwd, '/moved');
  assert.equal(states[1].can_submit, false);
});

test('question and task size limits fail closed rather than export truncated data', () => {
  const e = input();
  e.questions[0].options[0].preview = 'x'.repeat(65536);
  assert.equal(describeQuestion(e, id), null);
  const tasks = new TaskSnapshots();
  tasks.observe({ tool: 'TaskList' }, { result: { tasks: Array.from({ length: 257 }, (_, i) => ({ id: String(i), subject: 'Task', status: 'pending' })) } });
  assert.equal(tasks.snapshot(), null);
  tasks.observe({ tool: 'TaskList' }, { result: { tasks: [null] } });
  assert.equal(tasks.snapshot(), null);
});

test('initial interactive native composer establishes readiness without a user turn', () => {
  const readiness = new ComposerReadiness();
  const idle = { view: {}, isWorking: false, hasSurvey: false };
  assert.equal(readiness.eligible(idle, 0), false);
  readiness.start(true);
  assert.equal(readiness.eligible(idle, 0), true);
  const bridge = new NativeBridge();
  if (readiness.eligible(idle, 0)) bridge.state = 'idle';
  assert.equal(bridge.canSubmit(), true);
});

test('headless, child, working and survey renderers never establish startup readiness', () => {
  const readiness = new ComposerReadiness();
  const idle = { view: {}, isWorking: false, hasSurvey: false };
  readiness.start(false);
  assert.equal(readiness.eligible(idle, 0), false);
  readiness.start(true);
  for (const props of [{ ...idle, view: { agentId: 'child' } }, { ...idle, isWorking: true }, { ...idle, hasSurvey: true }, { isWorking: false, hasSurvey: false }]) {
    assert.equal(readiness.eligible(props, 0), false);
  }
});

test('stale idle render cannot reopen readiness after root activity or failure', () => {
  const readiness = new ComposerReadiness();
  readiness.start(true);
  const frame = readiness.generation;
  const idle = { view: {}, isWorking: false, hasSurvey: false };
  readiness.activity();
  assert.equal(readiness.eligible(idle, frame), false);
  assert.equal(readiness.eligible(idle, readiness.generation), false);
  // A heartbeat or another renderer cannot open the closed startup window.
  readiness.start(true);
  assert.equal(readiness.eligible(idle, readiness.generation), false);
});

test('clear requires a fresh root composer after native session end settles', () => {
  const readiness = new ComposerReadiness();
  const idle = { view: {}, isWorking: false, hasSurvey: false };
  readiness.start(true);
  const oldFrame = readiness.generation;
  readiness.clear();
  assert.equal(readiness.eligible(idle, readiness.generation), false);
  readiness.start(readiness.interactive);
  assert.equal(readiness.eligible(idle, oldFrame), false);
  assert.equal(readiness.eligible(idle, readiness.generation), true);
});

test('explicit drop never restores readiness over newer activity or another prompt', async () => {
  for (const changed of ['activity', 'session', 'prompt']) {
    const { bridge, $ } = fixture();
    $.prompt.submit = async () => {
      if (changed === 'activity') bridge.activity++;
      if (changed === 'session') bridge.invalidate();
      if (changed === 'prompt') bridge.activePrompts++;
      bridge.state = 'unknown';
      return { drop: 'refused' };
    };
    await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'hello', require_idle: true }, bridge.socket);
    assert.equal(bridge.state, 'unknown');
  }
});

test('a composer drawn while the start settles counts once it has, unless anything came since', () => {
  const idle = { view: {}, isWorking: false, hasSurvey: false };
  const drawn = new ComposerReadiness();
  drawn.seen(idle, drawn.generation);
  assert.equal(drawn.drawnBeforeStart(), false);
  drawn.start(true);
  assert.equal(drawn.drawnBeforeStart(), true);
  // The last frame decides: a working or child frame after it is not idle.
  const working = new ComposerReadiness();
  working.seen(idle, working.generation);
  working.seen({ ...idle, isWorking: true }, working.generation);
  working.start(true);
  assert.equal(working.drawnBeforeStart(), false);
  // Activity after the frame, a stale frame, a headless session, or a clear.
  const active = new ComposerReadiness();
  active.seen(idle, active.generation);
  active.activity();
  active.start(true);
  assert.equal(active.drawnBeforeStart(), false);
  const stale = new ComposerReadiness();
  const frame = stale.generation;
  stale.activity();
  stale.seen(idle, frame);
  stale.start(true);
  assert.equal(stale.drawnBeforeStart(), false);
  const headless = new ComposerReadiness();
  headless.seen(idle, headless.generation);
  headless.start(false);
  assert.equal(headless.drawnBeforeStart(), false);
  const cleared = new ComposerReadiness();
  cleared.seen(idle, cleared.generation);
  cleared.clear();
  cleared.start(true);
  assert.equal(cleared.drawnBeforeStart(), false);
});

test('documented rejection can restore startup window but not override intervening activity', () => {
  const readiness = new ComposerReadiness();
  readiness.start(true);
  readiness.activity();
  assert.equal(readiness.rejected(readiness.generation, true), true);
  assert.equal(readiness.eligible({ view: {}, isWorking: false, hasSurvey: false }, readiness.generation), true);
  readiness.activity();
  const pending = readiness.generation;
  readiness.activity();
  assert.equal(readiness.rejected(pending, true), false);
});

// `$.process` with a helper behind `open`: it says hello once it has the first line, then answers
// each event under its number. `over` settles as it exits.
function helperProcess({ hello = {}, heard = async () => ({ v: 1, ok: true }), over = () => new Promise(() => {}), closed = () => {}, opened = () => {} } = {}) {
  const children = new Map();
  let count = 0;
  const say = (child, value) => { child.said.push({ stream: 'stdout', text: typeof value === 'string' ? value : JSON.stringify(value) + '\n' }); child.wake.resolve(); };
  return {
    open: async request => {
      const token = `child-${++count}`;
      const child = { said: [], wake: deferred(), greeted: false };
      children.set(token, child);
      child.request = request;
      return { token };
    },
    send: async ({ token, text }) => {
      const child = children.get(token);
      if (!child) throw new Error('No such child');
      for (const line of text.split('\n').filter(Boolean)) {
        const { n, event, ...body } = JSON.parse(line);
        if (!child.greeted) {
          child.greeted = true;
          opened(child.request, body);
          say(child, { v: 1, control_socket: '/private/control', identity: { provider: 'claude', pid: 123, process_start: '456', session_id: 'session' }, ...hello });
          void Promise.resolve(over()).then(() => { child.said.push({ exit: { code: 0, signal: null } }); child.wake.resolve(); });
          continue;
        }
        void heard(event, body, value => say(child, value)).then(reply => { if (n !== undefined && reply) say(child, { ...reply, re: n }); },
          () => say(child, { v: 1, ok: false, failed: true, re: n }));
      }
    },
    read: async ({ token }) => {
      const child = children.get(token);
      if (!child) throw new Error('No such child');
      while (!child.said.length) { child.wake = deferred(); await child.wake.promise; }
      const piece = child.said.shift();
      if (piece.exit) children.delete(token);
      return piece;
    },
    close: async ({ token }) => { if (!children.delete(token)) throw new Error('No such child'); closed(); },
  };
}

// Exercise the registered lifecycle hooks and the real poll/dispatch path.
// Only the declared host API is simulated; bridge state is observed as the helper is told it.
async function nativeHookHarness({ starting = async () => {}, sessionId = async () => 'session', wait = true, variables = {}, decisionHeld = null, interactive = true, pipe = true } = {}) {
  const hooks = [];
  const timers = new Map();
  const pauses = [];
  const states = [];
  const waiters = [];
  const ready = deferred();
  const stopped = deferred();
  const settled = deferred();
  const settles = [];
  const deliveries = [];
  const polls = [];
  const rows = [];
  const decisions = [];
  const store = new Map();
  const clockNow = { value: 1_000_000 };
  let queued = null;
  let held = null;
  let helperEnd = deferred();
  const helped = [];
  const posted = [];
  let helpersClosed = 0;
  const answerPoll = reply => { const { resolve } = held; held = null; resolve({ v: 1, ...reply }); };
  // What the helper does with an event, however it came.
  const control = async (event, body) => {
    if (event === 'state') {
      states.push(body);
      ready.resolve();
      for (const waiter of waiters) if (waiter.matches(body)) waiter.resolve(body);
    } else if (event === 'poll') {
      // Held until there is a command, as the helper does.
      polls.push(body);
      const polled = deferred();
      held = polled;
      if (queued) { answerPoll({ command: queued }); queued = null; }
      return polled.promise;
    } else if (event === 'settle') { settles.push(body); settled.resolve(body); }
    else if (event === 'delivery') {
      if (body.session_id !== states.at(-1)?.session_id) throw new Error('Invalid prompt delivery');
      deliveries.push(body);
    } else if (event === 'row') rows.push(body);
    else if (event === 'decision') { decisions.push(body); await decisionHeld; }
    return { v: 1, ok: true };
  };
  register((event, matcher, fn) => { hooks.push({ event, matcher: fn ? matcher : null, fn: fn ?? matcher }); });
  const $ = {
    session: { id: () => sessionId(), cwd: async () => '/project' },
    clock: {
      now: async () => clockNow.value,
      every: (ms, fn) => { timers.set(ms, fn); return { cancel: () => timers.delete(ms) }; },
      after: (ms, fn) => { const pause = { ms, fn, live: true }; pauses.push(pause); return { cancel: () => { pause.live = false; } }; },
    },
    process: helperProcess({
      hello: { pipe }, heard: async (event, body) => { helped.push(event); return control(event, body); },
      over: () => Promise.race([stopped.promise, helperEnd.promise]).then(() => { helperEnd = deferred(); }), closed: () => { helpersClosed++; },
    }),
    http: { fetch: async (url, init) => {
      posted.push(url);
      return { ok: true, text: JSON.stringify(await control(url.slice(url.lastIndexOf('/') + 1), JSON.parse(init.body))) };
    } },
    prompt: { submit: async ({ text }) => ({ text }) },
    env: { get: async name => variables[name] },
    state: {
      get: async ref => ({ value: store.get(ref.key)?.value, version: store.get(ref.key)?.version ?? 0 }),
      set: async (ref, value, { ifVersion } = {}) => {
        const version = store.get(ref.key)?.version ?? 0;
        if (ifVersion !== undefined && ifVersion !== version) return { isSet: false, version };
        store.set(ref.key, { value, version: version + 1 });
        return { isSet: true, version: version + 1 };
      },
    },
  };
  const invoke = (event, e, next, matcher = null) => {
    const hook = hooks.find(h => h.event === event && JSON.stringify(h.matcher) === JSON.stringify(matcher));
    assert.ok(hook, `Missing native hook ${event}`);
    return hook.fn($, e, next);
  };
  await invoke('session.start', { cwd: '/project', isInteractive: interactive, surface: 'terminal' },
    async () => { await starting(invoke); return { cwd: '/project' }; });
  if (wait) await ready.promise;
  return {
    $, hooks, invoke, helped, posted, get helpersClosed() { return helpersClosed; }, states, settled, settles, deliveries, polls, rows, decisions, store, pauses, clockNow, timers, ready,
    answer: reply => answerPoll(reply),
    // The helper ends the poll it held; the Mod's next request takes the command.
    poll(command) { queued = command; if (held) answerPoll({ command: null, again: true }); else timers.get(500)(); },
    // The helper answers the held poll without a command.
    pollEnds(reply) { answerPoll({ command: null, ...reply }); },
    helperEnds() { helperEnd.resolve(); },
    get polled() { return held !== null; },
    // A quiet session's comes each 30 s, looked after each 75 s.
    slow() { return timers.has(75000); },
    heartbeat() { timers.get(this.slow() ? 30000 : 500)(); },
    stateWhere(matches) {
      if (states.length && matches(states.at(-1))) return Promise.resolve(states.at(-1));
      return new Promise(resolve => waiters.push({ matches, resolve }));
    },
    async close() {
      await invoke('session.end', { reason: 'prompt_input_exit' }, async () => ({ sessionId: 'session' }));
      stopped.resolve();
    },
  };
}

test('a compaction is published until it settles, whatever comes of it, and a subagent\'s or one made ahead never', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    for (const [trigger, fails] of [['manual', false], ['auto', true]]) {
      const held = deferred();
      const before = harness.states.at(-1).state;
      const said = harness.stateWhere(state => state.compacting === true);
      const compaction = harness.invoke('session.compact', { trigger, messages: [] }, () => held.promise);
      assert.equal((await said).state, before);
      const ended = harness.stateWhere(state => state.compacting === undefined);
      if (fails) held.reject(new Error('stopped')); else held.resolve({ kept: true });
      if (fails) await assert.rejects(compaction, /stopped/); else assert.deepEqual(await compaction, { kept: true });
      await ended;
    }
    const seen = harness.states.length;
    const held = deferred();
    const others = [{ trigger: 'auto', agentId: 'a1' }, { trigger: 'precompute' }].map(e => harness.invoke('session.compact', e, () => held.promise));
    await harness.invoke('turn.start', { turnId: 't1', text: '' }, async () => ({ turnId: 't1' }));
    await harness.stateWhere(state => state.state === 'running');
    assert.ok(harness.states.slice(seen).every(state => state.compacting === undefined));
    held.resolve({});
    await Promise.all(others);
  } finally { await harness.close(); }
});

test('root API-error completion restores idle and permits the next remote prompt', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    await harness.invoke('turn.start', { turnId: 'failed-turn', text: 'first' }, async () => ({ turnId: 'failed-turn' }));
    const completed = { text: '' };
    assert.equal(await harness.invoke('turn.complete', { turnId: 'failed-turn', reason: 'error', isAborted: false }, async () => completed), completed);
    assert.equal(harness.states.at(-1).state, 'idle');
    assert.equal(harness.states.at(-1).can_submit, true);
    assert.equal(harness.states.at(-1).keeps_ids, true);
    let received;
    harness.$.prompt.submit = async args => { received = args; return { text: args.text }; };
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'try again', require_idle: true });
    assert.equal((await harness.settled.promise).status, 'accepted');
    assert.deepEqual(received, { text: 'try again', asUser: true });
  } finally { await harness.close(); }
});

test('a session no one sits at asks for its request for commands to end with the turn; one in a terminal, or on the pipe, does not', { timeout: 2000 }, async () => {
  for (const [interactive, pipe] of [[true, false], [false, false], [false, true]]) {
    const harness = await nativeHookHarness({ interactive, pipe });
    try {
      while (!harness.polls.length) await new Promise(setImmediate);
      assert.equal(harness.polls[0].turn, !interactive && !pipe);
    } finally { await harness.close(); }
  }
});

test('a turn ended on the usage limit is published with Claude\'s words until another starts, and never continued', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    const message = "You've hit your 5-hour limit · resets 5:50pm (Europe/Athens)";
    await harness.invoke('turn.start', { turnId: 't1', text: '' }, async () => ({ turnId: 't1' }));
    await harness.invoke('classic.StopFailure', { hook_event_name: 'StopFailure', error: 'rate_limit',
      last_assistant_message: `${message}\nmore` }, async () => ({}));
    await harness.invoke('turn.complete', { turnId: 't1', reason: 'error', isAborted: false }, async () => ({ text: '' }));
    const limited = await harness.stateWhere(state => state.state === 'idle' && state.limit);
    assert.deepEqual(limited.limit, { message });
    assert.equal(harness.pauses.filter(pause => pause.live).length, 0);
    // A subagent's failure is not the session's.
    await harness.invoke('turn.start', { turnId: 't2', text: '' }, async () => ({ turnId: 't2' }));
    const running = await harness.stateWhere(state => state.state === 'running');
    assert.equal(running.limit, undefined);
    await harness.invoke('classic.StopFailure', { hook_event_name: 'StopFailure', error: 'rate_limit', agent_id: 'a1',
      last_assistant_message: message }, async () => ({}));
    await harness.invoke('turn.complete', { turnId: 't2', reason: 'answer', isAborted: false }, async () => ({ text: 'ok' }));
    const idle = await harness.stateWhere(state => state.state === 'idle');
    assert.equal(idle.limit, undefined);
  } finally { await harness.close(); }
});

test('a turn ended on a refused login is published until another starts, and never continued', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    await harness.invoke('turn.start', { turnId: 't1', text: '' }, async () => ({ turnId: 't1' }));
    await harness.invoke('classic.StopFailure', { hook_event_name: 'StopFailure', error: 'authentication_failed',
      last_assistant_message: 'Login expired · Please run /login' }, async () => ({}));
    await harness.invoke('turn.complete', { turnId: 't1', reason: 'error', isAborted: false }, async () => ({ text: '' }));
    const failed = await harness.stateWhere(state => state.state === 'idle' && state.auth_failed);
    assert.equal(failed.auth_failed, true);
    assert.equal(harness.pauses.filter(pause => pause.live).length, 0);
    await harness.invoke('turn.start', { turnId: 't2', text: '' }, async () => ({ turnId: 't2' }));
    const running = await harness.stateWhere(state => state.state === 'running');
    assert.equal(running.auth_failed, undefined);
    // A subagent's refused login is not the session's; Claude's words alone are enough.
    await harness.invoke('classic.StopFailure', { hook_event_name: 'StopFailure', error: 'authentication_failed', agent_id: 'a1',
      last_assistant_message: 'Login expired · Please run /login' }, async () => ({}));
    await harness.invoke('turn.complete', { turnId: 't2', reason: 'answer', isAborted: false }, async () => ({ text: 'ok' }));
    assert.equal((await harness.stateWhere(state => state.state === 'idle')).auth_failed, undefined);
    await harness.invoke('turn.start', { turnId: 't3', text: '' }, async () => ({ turnId: 't3' }));
    await harness.invoke('classic.StopFailure', { hook_event_name: 'StopFailure', error: 'unknown',
      last_assistant_message: 'OAuth token revoked · Please run /login' }, async () => ({}));
    await harness.invoke('turn.complete', { turnId: 't3', reason: 'error', isAborted: false }, async () => ({ text: '' }));
    assert.equal((await harness.stateWhere(state => state.state === 'idle' && state.auth_failed)).auth_failed, true);
  } finally { await harness.close(); }
});

test('turns cut by transient API errors continue a few times, then stop', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    const submitted = [];
    harness.$.prompt.submit = async args => { submitted.push(args); return { text: args.text }; };
    const live = () => harness.pauses.filter(pause => pause.live);
    const fail = async (error, turnId, stopFirst = true) => {
      await harness.invoke('turn.start', { turnId, text: '' }, async () => ({ turnId }));
      const stop = () => harness.invoke('classic.StopFailure', { hook_event_name: 'StopFailure', error }, async () => ({}));
      if (stopFirst) await stop();
      await harness.invoke('turn.complete', { turnId, reason: 'error', isAborted: false }, async () => ({ text: '' }));
      if (!stopFirst) await stop();
    };
    const fire = () => { const [pause] = live(); pause.live = false; pause.fn(); return pause.ms; };
    const continued = () => harness.invoke('prompt.submit',
      { text: CONTINUE, origin: { kind: 'plugin', name: 'vendetta' }, wait: false }, async () => ({ text: CONTINUE }));

    await fail('server_error', 't1');
    assert.equal(fire(), 5_000);
    assert.deepEqual(submitted, [{ text: CONTINUE }]);
    await continued();
    // The turn's completion may be heard before its error kind.
    await fail('overloaded', 't2', false);
    assert.equal(fire(), 30_000);
    await continued();
    await fail('server_error', 't3');
    assert.equal(fire(), 120_000);
    await continued();
    await fail('server_error', 't4');
    assert.equal(live().length, 0);
    assert.equal(submitted.length, 3);

    // After giving up, the next error tries again; the user's own prompt cancels the pause.
    await fail('server_error', 't5');
    assert.equal(live().length, 1);
    await harness.invoke('prompt.submit', { text: 'mine', origin: { kind: 'user' }, wait: false }, async () => ({ text: 'mine' }));
    assert.equal(live().length, 0);

    // Other errors do not clear on their own.
    await fail('authentication_failed', 't6');
    assert.equal(live().length, 0);

    // Activity during the pause wins over the continuation.
    await fail('server_error', 't7');
    await harness.invoke('turn.start', { turnId: 't8', text: '' }, async () => ({ turnId: 't8' }));
    fire();
    assert.equal(submitted.length, 3);
  } finally { await harness.close(); }
});

test('root completion before prompt receipt keeps idle after the receipt settles', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  const receipt = deferred();
  const entered = deferred();
  try {
    // Establish a genuine settled root turn before the remote require_idle check.
    await harness.invoke('turn.start', { turnId: 'initial', text: 'initial' }, async () => ({ turnId: 'initial' }));
    await harness.invoke('turn.complete', { turnId: 'initial', reason: 'answer', isAborted: false }, async () => ({ text: 'done' }));
    harness.$.prompt.submit = ({ text }) => harness.invoke('prompt.submit',
      { text, origin: { kind: 'plugin', name: 'vendetta', asUser: true }, wait: false },
      async () => {
        await harness.invoke('turn.start', { turnId: 'fast-turn', text }, async () => ({ turnId: 'fast-turn' }));
        entered.resolve();
        return receipt.promise;
      });
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'fast', require_idle: true });
    await entered.promise;
    const completion = deferred();
    const completing = harness.invoke('turn.complete', { turnId: 'fast-turn', reason: 'answer', isAborted: false }, () => completion.promise);
    assert.equal(harness.states.at(-1).state, 'running');
    completion.resolve({ text: 'finished' });
    await completing;
    assert.equal(harness.states.at(-1).state, 'idle');
    assert.equal(harness.states.at(-1).can_submit, false);
    const available = harness.stateWhere(state => state.state === 'idle' && state.can_submit);
    receipt.resolve({ text: 'fast' });
    assert.equal((await harness.settled.promise).status, 'accepted');
    assert.equal((await available).state, 'idle');
  } finally {
    receipt.resolve({ text: 'fast' });
    await harness.close();
  }
});

function cancellationFixture() {
  const base = fixture();
  const { bridge, $ } = base;
  const aborted = deferred();
  const settlement = deferred();
  const aborts = [];
  let timeout;
  let timerCancelled = false;
  $.turn = { abort: args => { aborts.push(args); return aborted.promise; } };
  $.clock = { after: (ms, callback) => {
    assert.equal(ms, 2000);
    timeout = callback;
    return { cancel: () => { timerCancelled = true; } };
  } };
  const fetch = $.http.fetch;
  $.http.fetch = async (url, init) => {
    const result = await fetch(url, init);
    if (url.endsWith('/settle')) settlement.resolve(JSON.parse(init.body));
    return result;
  };
  bridge.currentTurn = 'root-turn';
  bridge.state = 'running';
  const e = input();
  bridge.tools.set(e.tool_use_id, {});
  const entry = bridge.openQuestion(e);
  entry.wire.id = id;
  entry.visible = true;
  return { ...base, e, entry, aborted, settlement, aborts,
    expire: () => timeout(), timerCancelled: () => timerCancelled,
    command: answer({ cancel: true, answers: [] }) };
}

test('cancel requires successful native abort, root aborted completion and outer question unwind', async () => {
  for (const order of ['tool-first', 'completion-first', 'abort-last']) {
    const { bridge, $, calls, e, aborted, settlement, aborts, command, timerCancelled } = cancellationFixture();
    const epoch = bridge.epoch;
    await bridge.dispatch($, command, bridge.socket);
    assert.deepEqual(aborts, [{ turnId: 'root-turn' }]);
    assert.equal(calls.some(c => c.body.status === 'accepted'), false);
    if (order !== 'abort-last') { aborted.resolve(); await aborted.promise; }
    const completed = { turnId: 'root-turn', reason: 'aborted', isAborted: true };
    if (order === 'completion-first') {
      await bridge.completeTurn($, completed, epoch);
      assert.equal(calls.some(c => c.body.status === 'accepted'), false);
      await bridge.finishTool($, e, undefined, true, epoch);
    } else {
      await bridge.finishTool($, e, undefined, true, epoch);
      assert.equal(calls.some(c => c.body.status === 'accepted'), false);
      await bridge.completeTurn($, completed, epoch);
    }
    if (order === 'abort-last') {
      assert.equal(calls.some(c => c.body.status === 'accepted'), false);
      aborted.resolve();
    }
    assert.equal((await settlement.promise).status, 'accepted');
    assert.equal(aborts.length, 1);
    assert.equal(bridge.pending, null);
    assert.equal(bridge.question(), null);
    assert.equal(bridge.state, 'idle');
    assert.equal(timerCancelled(), true);
  }
});

test('stale, hidden, locally resolved or unbound-turn cancellation rejects without aborting', async () => {
  for (const stale of ['question', 'session', 'hidden', 'local', 'missing-turn', 'new-turn']) {
    const { bridge, $, entry, settlement, aborts, command } = cancellationFixture();
    if (stale === 'question') command.question_id = 'old';
    if (stale === 'session') command.session_id = 'old';
    if (stale === 'hidden') entry.visible = false;
    if (stale === 'local') entry.race.claim('local');
    if (stale === 'missing-turn') bridge.currentTurn = null;
    if (stale === 'new-turn') bridge.currentTurn = 'different-turn';
    await bridge.dispatch($, command, bridge.socket);
    assert.equal((await settlement.promise).status, 'rejected');
    assert.equal(aborts.length, 0);
  }
});

test('abort rejection, expiry and non-aborted completion are uncertain and never retry', async () => {
  for (const failure of ['throw', 'timeout', 'answered']) {
    const { bridge, $, e, command, aborted, settlement, aborts, expire, calls } = cancellationFixture();
    await bridge.dispatch($, command, bridge.socket);
    if (failure === 'throw') aborted.reject(Error('native dispatch failed'));
    if (failure === 'timeout') expire();
    if (failure === 'answered') await bridge.completeTurn($, { turnId: 'root-turn', reason: 'answer', isAborted: false }, bridge.epoch);
    assert.equal((await settlement.promise).status, 'uncertain');
    aborted.resolve();
    await bridge.finishTool($, e, undefined, true, bridge.epoch);
    await bridge.completeTurn($, { turnId: 'root-turn', reason: 'aborted', isAborted: true }, bridge.epoch);
    assert.equal(calls.some(c => c.body.status === 'accepted'), false);
    assert.equal(aborts.length, 1);
    assert.equal(bridge.pending, null);
  }
});

test('session rebind invalidates in-flight cancel without accepting old completion', async () => {
  const { bridge, $, command, aborted, calls, timerCancelled } = cancellationFixture();
  const epoch = bridge.epoch;
  await bridge.dispatch($, command, bridge.socket);
  bridge.invalidate();
  aborted.resolve();
  await aborted.promise;
  await bridge.completeTurn($, { turnId: 'root-turn', reason: 'aborted', isAborted: true }, epoch);
  assert.equal(calls.some(c => c.body.status === 'accepted'), false);
  assert.equal(timerCancelled(), true);
  assert.equal(bridge.pending, null);
});

test('registered hooks cancel the visible question through native turn abort without fabricated result', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  const local = deferred();
  const abortSignal = new AbortController();
  const aborts = [];
  let question;
  try {
    harness.$.clock.after = () => ({ cancel() {} });
    await harness.invoke('turn.start', { turnId: 'question-turn', text: 'ask' }, async () => ({ turnId: 'question-turn' }));
    const e = input();
    const nextLocal = Object.assign(() => local.promise, { signal: abortSignal.signal });
    question = harness.invoke('tool.call', e, event => harness.invoke('tool.call', event, nextLocal, { tool: 'AskUserQuestion' }));
    const questionStopped = question.catch(error => error);
    await harness.stateWhere(state => state.state === 'running' && !state.can_submit);
    await harness.invoke('ui.render', { requestId: e.tool_use_id, props: { questions: e.questions } }, async () => null, { component: 'AskUserQuestion' });
    const wire = harness.states.at(-1).question;
    assert.ok(wire);
    assert.equal(harness.states.at(-1).question_call, e.tool_use_id);
    harness.$.turn = { abort: async args => {
      aborts.push(args);
      abortSignal.abort();
      local.reject(Error('native interrupted'));
      await questionStopped;
      await harness.invoke('turn.complete', { turnId: 'question-turn', reason: 'aborted', isAborted: true }, async () => ({ text: '' }));
    } };
    harness.poll(answer({ cancel: true, answers: [], question_id: wire.id }));
    assert.equal((await harness.settled.promise).status, 'accepted');
    assert.deepEqual(aborts, [{ turnId: 'question-turn' }]);
    assert.equal((await questionStopped).message, 'native interrupted');
    const available = await harness.stateWhere(state => state.state === 'idle' && state.can_submit);
    assert.equal(available.question, null);
  } finally {
    local.resolve({ result: { questions: input().questions, answers: {} } });
    if (question) await question.catch(() => {});
    await harness.close();
  }
});

test('a root question dialog is input even when drawn with reordered keys after an ask check', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  const local = deferred();
  let question;
  try {
    await harness.invoke('turn.start', { turnId: 'question-turn', text: 'ask' }, async () => ({ turnId: 'question-turn' }));
    const e = input();
    const nextLocal = Object.assign(() => local.promise, { signal: new AbortController().signal });
    question = harness.invoke('tool.call', e, event => harness.invoke('tool.call', event, nextLocal, { tool: 'AskUserQuestion' }));
    await harness.stateWhere(state => state.state === 'running' && !state.can_submit);
    // Claude asks for the question through the permission path, then draws it.
    await harness.invoke('tool.check', { tool: e.tool, tool_use_id: e.tool_use_id, input: e }, async () => ({ decision: 'ask' }));
    const drawn = e.questions.map(({ multiSelect, ...rest }) => ({ multiSelect, ...rest }));
    await harness.invoke('ui.render', { requestId: e.tool_use_id, props: { questions: drawn } }, async () => null, { component: 'AskUserQuestion' });
    const shown = await harness.stateWhere(state => state.question !== null);
    assert.equal(shown.state, 'input');
    assert.equal(shown.can_submit, false);
  } finally {
    local.resolve({ result: { questions: input().questions, answers: {} } });
    if (question) await question.catch(() => {});
    await harness.close();
  }
});

test('a prompt entering takes others, and a running tool while it is checked, without waiting for a heartbeat', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  const local = deferred();
  let call;
  try {
    const entered = deferred();
    const entering = harness.invoke('prompt.submit', { text: 'run', origin: { kind: 'user' } }, () => entered.promise);
    await harness.stateWhere(state => state.state === 'running' && state.can_submit);
    entered.resolve({ text: 'run' });
    await entering;
    assert.equal(harness.states.at(-1).can_submit, true);
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    const e = { tool: 'Bash', tool_use_id: 'tool-3', command: 'sleep 9' };
    call = harness.invoke('tool.call', e, () => local.promise);
    await settle();
    assert.equal(harness.states.at(-1).state, 'running');
    await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: 'tool-3', input: {} }, async () => {
      assert.equal(harness.states.at(-1).can_submit, true);
      return { decision: 'allow' };
    });
    assert.equal(harness.states.at(-1).state, 'running');
    assert.equal(harness.states.at(-1).can_submit, true);
  } finally {
    local.resolve({ result: 'ok' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('a dialog for the person blocks remote input until its call ends, its turn running after', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  const local = deferred();
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    const e = { tool: 'Bash', tool_use_id: 'tool-2', command: 'true' };
    call = harness.invoke('tool.call', e, () => local.promise);
    await settle();
    // An ordinary running tool accepts a queued prompt until its dialog opens.
    await harness.stateWhere(state => state.state === 'running' && state.can_submit);
    await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: 'tool-2', input: {}, approver: 'person' }, async () => ({ decision: 'ask' }));
    assert.equal(harness.states.at(-1).can_submit, true);
    await harness.invoke('classic.PermissionRequest', { hook_event_name: 'PermissionRequest', tool_name: 'Bash', tool_input: {} }, async () => ({}));
    assert.equal((await harness.stateWhere(state => state.state === 'approval')).can_submit, false);
    // Answered in the terminal, the call runs and ends; the model goes on (#225).
    local.resolve({ result: 'ok' });
    await call;
    const after = harness.states.at(-1);
    assert.equal(after.state, 'running');
    assert.equal(after.can_submit, true);
  } finally {
    local.resolve({ result: 'ok' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('a call reads running and takes prompts while auto mode reviews it, through its run or refusal (#225, #1056)', { timeout: 2000 }, async () => {
  for (const decision of ['ask', 'deny']) {
    const harness = await nativeHookHarness();
    const local = deferred();
    let call;
    try {
      await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
      call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'tool-4', command: 'make' }, () => local.promise);
      await settle();
      await harness.stateWhere(state => state.state === 'running' && state.can_submit);
      const before = harness.states.length;
      // Auto mode's check reads as an ask for the person; its classifier decides after.
      await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: 'tool-4', input: {}, approver: 'person' }, async () => ({ decision }));
      // Sent during the review, it is held for the call's result.
      harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'meanwhile' });
      assert.equal((await harness.settled.promise).status, 'accepted', decision);
      assert.deepEqual(harness.store.get('held').value.map(held => held.text), ['meanwhile']);
      if (decision === 'ask') await harness.invoke('tool.run', { tool: 'Bash', tool_use_id: 'tool-4', command: 'make' }, async () => ({ text: '' }));
      assert.ok(harness.states.slice(before).every(state => state.state === 'running'), decision);
      local.resolve({ result: decision === 'ask' ? 'built' : 'refused' });
      await call;
      assert.equal(harness.states.at(-1).state, 'running', decision);
    } finally {
      local.resolve({ result: 'built' });
      if (call) await call.catch(() => {});
      await harness.close();
    }
  }
});

test('a subagent\'s call running, or one the main loop does not know, changes nothing', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    await harness.stateWhere(state => state.state === 'running');
    const before = harness.states.length;
    await harness.invoke('tool.run', { tool: 'Bash', tool_use_id: 'child-run', agentId: 'child' }, async () => ({ text: '' }));
    await harness.invoke('tool.run', { tool: 'Bash', tool_use_id: 'stranger' }, async () => ({ text: '' }));
    await settle();
    assert.equal(harness.states.length, before);
  } finally { await harness.close(); }
});

const permission = async (harness, { id, agent, tool = 'Bash', input = { command: 'rm -f sheets/*' }, approver = 'person', decision }) => {
  await harness.invoke('tool.check', { tool, tool_use_id: id, input, approver, ...(agent ? { agentId: agent } : {}) }, async () => ({ decision: 'ask' }));
  await harness.invoke('classic.PermissionRequest', { hook_event_name: 'PermissionRequest', tool_name: tool, tool_input: input, ...(agent ? { agent_id: agent } : {}) },
    async () => (decision ? { decision } : {}));
};

test('a background subagent\'s permission dialog reads as an approval until its call runs or ends', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  harness.$.agent = { list: async () => [{ id: 'child', status: 'running', description: 'Render\u2026\u0007the sheets' }] };
  const local = deferred();
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'render' }, async () => ({ turnId: 'turn' }));
    await harness.invoke('turn.start', { turnId: 'child-turn', text: 'sheets', agentId: 'child' }, async () => ({ turnId: 'child-turn' }));
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'answer', isAborted: false }, async () => ({ text: 'launched' }));
    assert.equal(harness.states.at(-1).state, 'idle');
    call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'child-bash', agentId: 'child', command: 'rm -f sheets/*' }, () => local.promise);
    await permission(harness, { id: 'child-bash', agent: 'child' });
    const asking = await harness.stateWhere(state => state.state === 'approval');
    assert.equal(asking.can_submit, false);
    assert.equal(asking.approvals[0].agent, 'Render\u2026 the sheets');
    assert.equal(asking.approvals[0].terminal, undefined);
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'next', require_idle: false });
    assert.equal((await harness.settled.promise).status, 'rejected');
    local.resolve({ result: 'done' });
    await call;
    const after = await harness.stateWhere(state => state.state !== 'approval');
    assert.equal(after.state, 'idle');
    assert.equal(after.can_submit, true);
  } finally {
    local.resolve({ result: 'done' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('a root permission dialog reads as an approval; a loop\'s end clears its own', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  const local = deferred();
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'root-bash', command: 'make' }, () => local.promise);
    await permission(harness, { id: 'root-bash', input: { command: 'make' } });
    assert.equal((await harness.stateWhere(state => state.state === 'approval')).can_submit, false);
    assert.equal(harness.states.at(-1).approvals[0].terminal, undefined);
    // A subagent's dialog outlives the main loop's call, until its own turn
    // ends; one whose call the Mod can't end is the terminal's.
    await permission(harness, { id: 'child-bash', agent: 'child' });
    const both = await harness.stateWhere(state => state.approvals?.length === 2);
    assert.deepEqual(both.approvals.map(open => [open.input.command, open.terminal]), [['make', undefined], ['rm -f sheets/*', true]]);
    local.resolve({ result: 'built' });
    await call;
    assert.equal(harness.states.at(-1).state, 'approval');
    await harness.invoke('turn.complete', { turnId: 'child-turn', agentId: 'child', reason: 'answer', isAborted: false }, async () => ({ text: '' }));
    assert.notEqual((await harness.stateWhere(state => state.state !== 'approval')).state, 'approval');
  } finally {
    local.resolve({ result: 'built' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('with Claude\'s removal prompts off the Mod leaves its dialog event alone, and other dialogs are read from its state', { timeout: 2000 }, async () => {
  const heard = harness => harness.hooks.filter(hook => hook.event === 'classic.PermissionRequest').length;
  for (const value of [undefined, '', '0', 'true']) {
    const usual = await nativeHookHarness({ variables: { CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS: value } });
    // Once, though a session starts again after /clear.
    await usual.invoke('session.start', { cwd: '/project', isInteractive: true, surface: 'terminal' }, async () => ({ cwd: '/project' }));
    assert.equal(heard(usual), 1, String(value));
    await usual.close();
  }
  const harness = await nativeHookHarness({ variables: { CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS: '1' } });
  harness.$.agent = { list: async () => [{ id: 'child', status: 'running', description: 'Render the sheets' }] };
  const ask = (id, agent, command) => harness.invoke('tool.check', { tool: 'Bash', tool_use_id: id, input: { command }, approver: 'person', ...(agent ? { agentId: agent } : {}) }, async () => ({ decision: 'ask' }));
  const state = e => harness.invoke('session.state', e, async () => ({ status: e.status }));
  const waiting = () => state({ status: 'waiting', waitingFor: 'permission prompt' });
  const local = deferred();
  let call;
  try {
    assert.equal(heard(harness), 0);
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'root-bash', command: 'make' }, () => local.promise);
    // An ask alone is no dialog: auto mode may decide it.
    await ask('root-bash', null, 'make');
    await settle();
    assert.equal(harness.states.some(sent => sent.state === 'approval'), false);
    await waiting();
    const root = await harness.stateWhere(sent => sent.state === 'approval');
    assert.equal(root.approvals[0].input.command, 'make');
    assert.equal(root.approvals[0].terminal, undefined);
    assert.equal(root.approvals[0].call, 'root-bash');
    // Another asked while Claude waits has its dialog behind this one.
    await ask('child-bash', 'child', 'ls');
    assert.deepEqual((await harness.stateWhere(sent => sent.approvals?.length === 2)).approvals.map(open => open.input.command), ['make', 'ls']);
    local.resolve({ result: 'built' });
    await call;
    const child = await harness.stateWhere(sent => sent.approvals?.[0].agent);
    assert.equal(child.approvals[0].agent, 'Render the sheets');
    assert.equal(child.approvals[0].call, 'child-bash');
  } finally {
    local.resolve({ result: 'built' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('with dialogs read from Claude\'s state, a call nobody is asked about never stays an approval', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness({ variables: { CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS: '1' } });
  harness.$.agent = { list: async () => [{ id: 'child', status: 'running', description: 'Render the sheets' }] };
  const ask = (id, agent, command) => harness.invoke('tool.check', { tool: 'Bash', tool_use_id: id, input: { command }, approver: 'person', ...(agent ? { agentId: agent } : {}) }, async () => ({ decision: 'ask' }));
  const runs = (id, agent) => harness.invoke('tool.run', { tool: 'Bash', tool_use_id: id, ...(agent ? { agentId: agent } : {}) }, async () => ({}));
  const state = e => harness.invoke('session.state', e, async () => ({ status: e.status }));
  const waiting = () => state({ status: 'waiting', waitingFor: 'permission prompt' });
  const local = deferred();
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    // Auto mode let this one run: it is no dialog's, however long it runs.
    await ask('child-make', 'child', 'make');
    await runs('child-make', 'child');
    // This one it still reviews while the main loop's dialog opens.
    await ask('child-test', 'child', 'make test');
    call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'root-rm', command: 'rm x' }, () => local.promise);
    await ask('root-rm', null, 'rm x');
    await waiting();
    await harness.stateWhere(sent => sent.state === 'approval');
    await runs('child-test', 'child');
    const alone = await harness.stateWhere(sent => sent.approvals?.length === 1 && !sent.approvals[0].agent);
    assert.equal(alone.approvals[0].input.command, 'rm x');
    // Answered in the terminal, while one more is under review.
    await ask('child-lint', 'child', 'make lint');
    await runs('root-rm');
    await state({ status: 'busy' });
    await harness.stateWhere(sent => sent.state === 'running' && sent.can_submit);
    // Its review ends in a dialog after all.
    await waiting();
    assert.equal((await harness.stateWhere(sent => sent.approvals?.[0].agent)).approvals[0].input.command, 'make lint');
  } finally {
    local.resolve({ result: '' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('a question open beside a subagent\'s dialog shows alone, then the dialog', () => {
  const bridge = new NativeBridge();
  bridge.state = 'running';
  bridge.checked({ tool: 'Bash', tool_use_id: 'child-bash', agentId: 'child', input: { command: 'ls' }, approver: 'person' }, { decision: 'ask' });
  assert.equal(bridge.permissionShown({ agent_id: 'child', tool_name: 'Bash', tool_input: { command: 'ls' } }), true);
  bridge.tools.set('ask', { tool: 'AskUserQuestion', wire: { id: 'question' }, visible: true, race: { winner: null } });
  const both = bridge.snapshot();
  assert.equal(both.state, 'input');
  assert.equal(both.approvals, undefined, 'the helper refuses an approval outside one');
  bridge.tools.delete('ask');
  assert.equal(bridge.snapshot().state, 'approval');
  assert.equal(bridge.snapshot().approvals[0].terminal, true);
});

test('asks no dialog follows read no approval: a settings hook decided, or no person is asked', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    await permission(harness, { id: 'decided', agent: 'child', decision: { behavior: 'allow' } });
    await permission(harness, { id: 'hosted', agent: 'child', approver: 'host' });
    // The root question is input, never an approval.
    await permission(harness, { id: 'question', tool: 'AskUserQuestion', input: input() });
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    assert.equal(harness.states.some(state => state.state === 'approval'), false);
  } finally { await harness.close(); }
});

const settledWhere = async (harness, count) => {
  while (harness.settles.length < count) await settle();
  return harness.settles.at(count - 1);
};

test('a turn that ends while background work runs names it for the worker and takes prompts', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  let agents = [];
  harness.$.agent = { list: async () => agents };
  const submitted = [];
  harness.$.prompt.submit = async args => { submitted.push(args.text); return { text: args.text }; };
  const local = deferred();
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'render' }, async () => ({ turnId: 'turn' }));
    // A build the agent waited on until its timeout moved it to the background,
    // a dev server it started there, and a watch: every one counts.
    await harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'build', command: 'make', run_in_background: false },
      async () => ({ result: { stdout: '', stderr: '', interrupted: false, backgroundTaskId: 'b-build', timedOutAfterMs: 120000 } }));
    await harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'serve', command: 'npm run dev', run_in_background: true },
      async () => ({ result: { stdout: '', stderr: '', interrupted: false, backgroundTaskId: 'b-serve' } }));
    await harness.invoke('tool.call', { tool: 'Monitor', tool_use_id: 'watch', description: 'until ready', timeout_ms: 60000, command: 'until x; do sleep 1; done' },
      async () => ({ result: { taskId: 'b-watch', timeoutMs: 60000 } }));
    // A background subagent Claude lists as working, outliving the turn.
    agents = [{ id: 'child', status: 'running', description: 'sheets', type: 'general-purpose' }];
    await harness.invoke('turn.start', { turnId: 'child-turn', text: 'sheets', agentId: 'child' }, async () => ({ turnId: 'child-turn' }));
    await harness.invoke('classic.Stop', { hook_event_name: 'Stop', stop_hook_active: false, last_assistant_message: 'Report: done.',
      background_tasks: [{ id: 'b-build', type: 'shell', status: 'running', description: 'make' },
        { id: 'b-serve', type: 'shell', status: 'running', description: 'dev server' },
        { id: 'b-watch', type: 'monitor', status: 'running', description: 'until ready' },
        { id: 'child', type: 'subagent', status: 'running', description: 'sheets' },
        { id: 'w-1', type: 'workflow', status: 'running', description: 'review' }] }, async () => ({}));
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'answer', isAborted: false }, async () => ({ text: 'Report: done.' }));
    // The main loop's turn ended: it reads idle and takes prompts; what still
    // runs goes to the worker, which reads it as working.
    const finished = harness.states.at(-1);
    assert.equal(finished.state, 'idle');
    assert.equal(finished.can_submit, true);
    assert.deepEqual(finished.background, [
      { id: 'child', kind: 'subagent' },
      { id: 'b-build', kind: 'shell' },
      { id: 'b-serve', kind: 'shell' },
      { id: 'b-watch', kind: 'monitor' },
      { id: 'w-1', kind: 'task' },
    ]);
    assert.deepEqual(finished.left, { at: harness.clockNow.value, named: ['b-build', 'b-serve', 'b-watch', 'w-1'] });
    // The subagent's calls show while it works.
    call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'child-bash', agentId: 'child',
      command: 'sleep 30\necho done', description: 'Wait', timeout: 60000 }, () => local.promise);
    harness.heartbeat();
    const working = await harness.stateWhere(state => state.seq > finished.seq && state.tools.length === 1);
    assert.equal(working.state, 'idle');
    assert.deepEqual(working.tools, [{ tool: 'Bash', input: { command: 'sleep 30', description: 'Wait' }, done: false }]);
    // A prompt that must find the main loop idle finds it so.
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'only if idle', require_idle: true });
    assert.equal((await settledWhere(harness, 1)).status, 'accepted');
    assert.deepEqual(submitted, ['only if idle']);
    await harness.invoke('turn.start', { turnId: 'turn-2', text: 'only if idle' }, async () => ({ turnId: 'turn-2' }));
    await harness.invoke('classic.Stop', { hook_event_name: 'Stop', stop_hook_active: false, last_assistant_message: 'ok',
      background_tasks: [{ id: 'b-serve', type: 'shell', status: 'running', description: 'dev server' }] }, async () => ({}));
    await harness.invoke('turn.complete', { turnId: 'turn-2', reason: 'answer', isAborted: false }, async () => ({ text: 'ok' }));
    assert.deepEqual(harness.states.at(-1).background,
      [{ id: 'child', kind: 'subagent' }, { id: 'b-serve', kind: 'shell' }]);
    // The subagent ends: until its report starts a turn, it still counts.
    local.resolve({ result: 'done' });
    await call;
    agents = [{ id: 'child', status: 'completed', description: 'sheets', type: 'general-purpose' }];
    harness.heartbeat();
    await harness.invoke('turn.complete', { turnId: 'child-turn', agentId: 'child', reason: 'answer', isAborted: false }, async () => ({ text: 'report' }));
    await harness.stateWhere(state => state.tools.length === 0);
    assert.deepEqual(harness.states.at(-1).background,
      [{ id: 'child', kind: 'subagent' }, { id: 'b-serve', kind: 'shell' }]);
    await harness.invoke('turn.start', { turnId: 'turn-3', text: '<task-notification>' }, async () => ({ turnId: 'turn-3' }));
    await harness.invoke('classic.Stop', { hook_event_name: 'Stop', stop_hook_active: false, last_assistant_message: 'read',
      background_tasks: [{ id: 'b-serve', type: 'shell', status: 'running', description: 'dev server' }] }, async () => ({}));
    await harness.invoke('turn.complete', { turnId: 'turn-3', reason: 'answer', isAborted: false }, async () => ({ text: 'read' }));
    assert.deepEqual(harness.states.at(-1).background, [{ id: 'b-serve', kind: 'shell' }]);
    assert.equal(harness.states.at(-1).state, 'idle');
  } finally {
    local.resolve({ result: 'done' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('working subagents are listed for the apps with their task, model, start, and calls, whatever the turn', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  let agents = [];
  harness.$.agent = { list: async () => agents };
  const local = deferred();
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'go' }, async () => ({ turnId: 'turn' }));
    agents = [{ id: 'child', status: 'running', description: 'Review the diff', type: 'Explore', model: 'claude-sonnet-5-5',
      startTime: 1700000000000, label: 'Reading src/lib.rs', kind: 'local_agent' },
      { id: 'done', status: 'completed', description: 'Old task', type: 'general-purpose' },
      { id: 'parked', status: 'waiting', description: '  Wait\n for review ', startTime: 1700000001000, label: 'Wait for review' }];
    await harness.invoke('turn.start', { turnId: 'child-turn', text: 'review', agentId: 'child' }, async () => ({ turnId: 'child-turn' }));
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'answer', isAborted: false }, async () => ({ text: 'Started.' }));
    const idle = harness.states.at(-1);
    assert.equal(idle.state, 'idle', 'the list is display only');
    assert.deepEqual(idle.subagents, [
      { id: 'child', description: 'Review the diff', status: 'running', kind: 'Explore', model: 'claude-sonnet-5-5',
        started_ms: 1700000000000, activity: 'Reading src/lib.rs', tools: [] },
      { id: 'parked', description: 'Wait for review', status: 'waiting', started_ms: 1700000001000, tools: [] },
    ], 'working ones only, oldest started first; an activity that repeats the task is left out');
    call = harness.invoke('tool.call', { tool: 'Read', tool_use_id: 'child-read', agentId: 'child', file_path: '/repo/src/lib.rs' },
      () => local.promise);
    const reading = await harness.stateWhere(state => state.subagents?.[0]?.tools.length === 1);
    assert.deepEqual(reading.subagents[0].tools, [{ tool: 'Read', input: { file_path: '/repo/src/lib.rs' }, done: false }]);
    local.resolve({ result: 'ok' });
    await call;
    const read = await harness.stateWhere(state => state.subagents?.[0]?.tools[0]?.done === true);
    assert.deepEqual(read.subagents[0].tools, [{ tool: 'Read', input: { file_path: '/repo/src/lib.rs' }, done: true }]);
    agents = [];
    await harness.invoke('turn.complete', { turnId: 'child-turn', agentId: 'child', reason: 'answer', isAborted: false }, async () => ({ text: 'report' }));
    await harness.stateWhere(state => state.subagents.length === 0);
  } finally {
    local.resolve({ result: 'ok' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('Claude\'s own forks never keep a turn that ended running', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  harness.$.agent = { list: async () => [] };
  const local = deferred();
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'render' }, async () => ({ turnId: 'turn' }));
    // Claude's own forks (compaction, memory) run loops no list names.
    await harness.invoke('turn.start', { turnId: 'fork-turn', text: '', agentId: 'fork' }, async () => ({ turnId: 'fork-turn' }));
    call = harness.invoke('tool.call', { tool: 'Write', tool_use_id: 'fork-write', agentId: 'fork', file_path: '/memory/notes.md' }, () => local.promise);
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'answer', isAborted: false }, async () => ({ text: 'done' }));
    assert.equal(harness.states.at(-1).state, 'idle');
    assert.deepEqual(harness.states.at(-1).tools, []);
  } finally {
    local.resolve({ result: 'done' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('usage: each window is as of when its value last changed; the cost is read on heartbeats', async () => {
  const bridge = new NativeBridge();
  let now = 1000;
  let usage = { rateLimits: [{ kind: 'five_hour', percentUsed: 12, resetsAt: '2026-11-01T22:00:00Z' }, { kind: 'bad', percentUsed: NaN }],
    cost: { usd: 1.5 } };
  const api = { clock: { now: async () => now }, session: { usage: async () => usage } };
  // Read before any measurement, the windows may be an old response's: no time.
  await bridge.readUsage(api);
  assert.deepEqual(bridge.usage, { limits: [{ kind: 'five_hour', used_percent: 12, resets_at: '2026-11-01T22:00:00Z', at_ms: null }],
    cost_usd: 1.5 });
  // A measurement of the same value does not date it.
  now = 2000;
  assert.equal(await bridge.measured(api, { ...usage, cost: { usd: 2 } }, true), true);
  assert.deepEqual([bridge.usage.limits[0].at_ms, bridge.usage.cost_usd], [null, 2]);
  // Heartbeats read the cost every few seconds.
  now = 3000;
  usage = { ...usage, cost: { usd: 2.5 } };
  for (let tick = 0; tick < 9; tick++) await bridge.readUsage(api);
  assert.equal(bridge.usage.cost_usd, 2);
  await bridge.readUsage(api);
  assert.equal(bridge.usage.cost_usd, 2.5);
  // A window that moved is as of then; one a later read leaves unchanged keeps that time.
  now = 4000;
  usage = { ...usage, rateLimits: [{ kind: 'five_hour', percentUsed: 13 }] };
  for (let tick = 0; tick < 10; tick++) await bridge.readUsage(api);
  assert.deepEqual(bridge.usage, { limits: [{ kind: 'five_hour', used_percent: 13, resets_at: null, at_ms: 4000 }], cost_usd: 2.5 });
  now = 5000;
  assert.equal(await bridge.measured(api, usage, true), false);
  assert.equal(bridge.usage.limits[0].at_ms, 4000);
  // Off a subscription: no windows.
  assert.equal(await bridge.measured(api, { rateLimits: [], cost: { usd: 3 } }, true), true);
  assert.deepEqual(bridge.usage, { limits: [], cost_usd: 3 });
  assert.deepEqual(shownUsage({ rateLimits: [{ kind: 'x'.repeat(65), percentUsed: 1 }, { kind: 'spend_limit', percentUsed: 1001 }],
    cost: { usd: -1 } }), { limits: [], cost_usd: null });
});

test('usage: a weekly window Claude kept from before a reset stays undated while the 5-hour one moves', async () => {
  const bridge = new NativeBridge();
  let now = 1000;
  let usage = { rateLimits: [{ kind: 'five_hour', percentUsed: 40, resetsAt: '2026-11-16T10:40:00Z' },
    { kind: 'seven_day', percentUsed: 97, resetsAt: '2026-11-18T14:00:00Z' }], cost: { usd: 1 } };
  const api = { clock: { now: async () => now }, session: { usage: async () => usage } };
  // Loaded after earlier responses: both windows are of an unknown time.
  await bridge.readUsage(api);
  assert.deepEqual(bridge.usage.limits.map(limit => limit.at_ms), [null, null]);
  // Responses move the 5-hour window and leave the weekly one as Claude kept it.
  now = 2000;
  usage = { ...usage, rateLimits: [{ ...usage.rateLimits[0], percentUsed: 5 }, usage.rateLimits[1]] };
  assert.equal(await bridge.measured(api, usage, true), true);
  assert.deepEqual(bridge.usage.limits.map(limit => [limit.kind, limit.at_ms]), [['five_hour', 2000], ['seven_day', null]]);
  // Once the weekly one moves, it is as of then.
  now = 3000;
  usage = { ...usage, rateLimits: [usage.rateLimits[0], { ...usage.rateLimits[1], percentUsed: 13 }] };
  assert.equal(await bridge.measured(api, usage, true), true);
  assert.deepEqual(bridge.usage.limits.map(limit => [limit.kind, limit.used_percent, limit.at_ms]),
    [['five_hour', 5, 2000], ['seven_day', 13, 3000]]);
});

test('usage: windows first seen after a response or a first read are as of then', async () => {
  let now = 1000;
  const usage = { rateLimits: [{ kind: 'seven_day', percentUsed: 63 }], cost: { usd: 1 } };
  const api = { clock: { now: async () => now }, session: { usage: async () => usage } };
  // A new session: the first response comes before the first read.
  const responded = new NativeBridge();
  await responded.measured(api, usage, true);
  assert.equal(responded.usage.limits[0].at_ms, 1000);
  // A first read with no windows yet: the ones that appear later are new.
  const fresh = new NativeBridge();
  await fresh.measured(api, { rateLimits: [], cost: { usd: 0 } }, false);
  now = 2000;
  await fresh.measured(api, usage, false);
  assert.equal(fresh.usage.limits[0].at_ms, 2000);
  // A clock that fails leaves the time unknown, never breaks the read.
  const broken = new NativeBridge();
  await broken.measured({ clock: { now: async () => { throw new Error('no clock'); } } }, usage, true);
  assert.equal(broken.usage.limits[0].at_ms, null);
});

test('what Claude refuses after Escape, over a turn or a command, says so until someone types; no other refusal does', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  const { $ } = harness;
  let stands = false;
  $.prompt.submit = async ({ text }) => stands ? { drop: 'any words of Claude\'s' } : { text };
  $.command = { list: async () => [{ name: 'compact' }], run: async () => { if (stands) throw new Error('any words of Claude\'s'); return {}; } };
  const send = async (text, id) => {
    harness.poll({ id: id.repeat(32), session_id: 'session', op: 'submit', text });
    for (let i = 0; i < 100 && harness.settles.at(-1)?.id !== id.repeat(32); i++) await settle();
    return harness.settles.at(-1).status;
  };
  const escape = () => { stands = true; return harness.invoke('session.stop', { isTurnRunning: true }, async e => e); };
  const composer = { kind: 'composer' };
  try {
    await harness.invoke('turn.start', { turnId: 't', text: '' }, async () => ({ turnId: 't' }));
    // Vendetta's own abort of a turn is no Escape.
    await harness.invoke('turn.complete', { turnId: 't', reason: 'aborted', isAborted: true }, async () => ({ text: '' }));
    stands = true;
    assert.equal(await send('hello', '1'), 'rejected');
    await escape();
    assert.equal(await send('hello', '2'), 'stopped');
    assert.equal(await send('/compact', '3'), 'stopped');
    // Refused whatever stands.
    assert.equal(await send('/clear', '4'), 'rejected');
    // A command typed there lifts it, as a prompt does; Vendetta's own does not.
    await harness.invoke('command.run', { command: 'cost', args: '', origin: { kind: 'plugin', name: 'vendetta' } }, async () => ({}));
    assert.equal(await send('hello', '5'), 'stopped');
    await harness.invoke('command.run', { command: 'cost', args: '', origin: composer }, async () => ({}));
    assert.equal(await send('hello', '6'), 'rejected');
    assert.equal(await send('/compact', '7'), 'uncertain');
    await escape();
    await harness.invoke('prompt.submit', { text: 'typed', origin: composer }, async () => ({ drop: 'blocked' }));
    assert.equal(await send('hello', '8'), 'stopped');
    await harness.invoke('prompt.submit', { text: 'typed', origin: composer }, async e => ({ text: e.text }));
    assert.equal(await send('hello', '9'), 'rejected');
    // What Claude takes from its own apps lifts it too; what nobody sent does not.
    const enters = {
      prompt: origin => harness.invoke('prompt.submit', { text: 'sent', origin }, async e => ({ text: e.text })),
      command: origin => harness.invoke('command.run', { command: 'cost', args: '', origin }, async () => ({})),
    };
    let id = 10;
    for (const [what, enter] of Object.entries(enters)) {
      for (const [kind, status] of [['task-notification', 'stopped'], ['scheduled-trigger', 'stopped'], ['bridge', 'rejected']]) {
        await escape();
        await enter({ kind });
        await harness.invoke('turn.complete', { turnId: 't', reason: 'aborted', isAborted: true }, async () => ({ text: '' }));
        assert.equal(await send('hello', (id++).toString(16)), status, `${what} ${kind}`);
      }
    }
  } finally { await harness.close(); }
});

test('a prompt Claude had queued as Escape came, and a command it cut off, are told apart', async () => {
  const { bridge, $, calls } = fixture();
  const status = () => calls.findLast(c => c.url.endsWith('/settle')).body.status;
  const entered = deferred();
  $.prompt.submit = () => entered.promise;
  const sent = bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'hello', require_idle: false }, bridge.socket);
  await settle();
  bridge.stopped = true;
  entered.resolve({ drop: 'removed' });
  await sent;
  assert.equal(status(), 'stopped');
  // It ran when Escape came: nobody says it was not sent.
  bridge.stopped = false;
  const run = deferred();
  $.command = { list: async () => [{ name: 'compact' }], run: () => run.promise };
  const ran = bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: '/compact', require_idle: false }, bridge.socket);
  await settle();
  assert.ok(bridge.command);
  bridge.stopped = true;
  run.reject(new Error('stopped'));
  await ran;
  assert.equal(status(), 'uncertain');
});

test('a measurement reaches the helper with the snapshot', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  harness.$.clock.now = async () => 5000;
  try {
    const measured = { context: {}, rateLimits: [{ kind: 'seven_day', percentUsed: 60, resetsAt: '2026-11-03T08:00:00Z' }],
      cost: { usd: 4.25 }, changed: ['rateLimits', 'cost'] };
    assert.deepEqual(await harness.invoke('session.measure', measured, async e => ({ changed: e.changed })), { changed: ['rateLimits', 'cost'] });
    assert.deepEqual((await harness.stateWhere(state => state.usage)).usage,
      { limits: [{ kind: 'seven_day', used_percent: 60, resets_at: '2026-11-03T08:00:00Z', at_ms: 5000 }], cost_usd: 4.25 });
  } finally {
    await harness.close();
  }
});

test('the header tells the model and effort the next prompt runs with', { timeout: 2000 }, async () => {
  const variables = {};
  const harness = await nativeHookHarness({ variables });
  let settings = {};
  harness.$.settings = { read: async () => settings };
  const draw = (model, isLive = true) => harness.invoke('ui.render', { component: 'Welcome', props: { model, isLive } },
    async e => e.props.model, { component: 'Welcome' });
  const told = async (model, effort) => {
    assert.equal(await draw(model), model, 'the header itself is left alone');
    await settle();
    assert.deepEqual(harness.states.at(-1).effort, effort, model);
  };
  try {
    await told('Sonnet 5.6 with high effort', { model: 'Sonnet 5.6', level: 'high' });
    // None chosen: the model's default, which the helper knows, under the person's cap.
    await told('Fable 5.1', { model: 'Fable 5.1' });
    settings = { maxEffortLevel: 'medium' };
    await told('Opus 5.6', { model: 'Opus 5.6', cap: 'medium' });
    // A copy of the header, such as an export's, tells nothing.
    await draw('Haiku 5.5 with low effort', false);
    await settle();
    assert.deepEqual(harness.states.at(-1).effort, { model: 'Opus 5.6', cap: 'medium' });
    settings = {};
    variables.CLAUDE_CODE_EFFORT_LEVEL = 'low';
    await told('Sonnet 5.6', { model: 'Sonnet 5.6', wanted: 'low' });
    // Claude sends no level, or one it does not say.
    variables.CLAUDE_CODE_EFFORT_LEVEL = 'auto';
    await told('Opus 5.6', { model: 'Opus 5.6', unknown: true });
    delete variables.CLAUDE_CODE_EFFORT_LEVEL;
    settings = { modelSettings: { 'claude-opus-5-6': { maxEffortLevel: 'low' } } };
    await told('Fable 5.1', { model: 'Fable 5.1', unknown: true });
    await told('Opus 5.6 with extreme effort', { model: 'Opus 5.6', unknown: true });
  } finally {
    await harness.close();
  }
});

test('a header drawn while an earlier one is read wins', async () => {
  const { bridge, $ } = fixture();
  const slow = deferred();
  const api = { ...$, effortLevel: () => slow.promise, settings: { read: async () => ({}) } };
  const first = bridge.header(api, { model: 'Fable 5.1', isLive: true });
  await bridge.header(api, { model: 'Opus 5.6 with max effort', isLive: true });
  slow.resolve(undefined);
  await first;
  assert.deepEqual(bridge.snapshot().effort, { model: 'Opus 5.6', level: 'max' });
  assert.deepEqual(await headerEffort({ effortLevel: async () => 'unset' }, 'Fable 5.1'), { model: 'Fable 5.1', unknown: true });
});

test('a call shows only the first line of its input\'s string fields', () => {
  const long = 'x'.repeat(300);
  assert.deepEqual(shownInput({ tool: 'Bash', tool_use_id: 'id', agentId: 'child', consent: 'yes', requestMeta: { a: 'b' },
    command: '\n  git status\n  git diff', paths: ['a', 'b'], mixed: ['a', 1], timeout: 5, nested: { command: 'no' },
    empty: '  ', [`k${'y'.repeat(64)}`]: 'dropped', file_path: long }),
  { command: 'git status', paths: 'a b', empty: '', file_path: 'x'.repeat(200) });
  // Only what the helper takes: it would refuse the whole update otherwise.
  assert.deepEqual(shownInput({ tool: 'mcp__x__y', command: 'ls\t-la \u001b[1m\ud800', 'a\nb': 'no', '': 'no', '\udc00': 'no' }),
    { command: 'ls -la  [1m\ufffd' });
});

test('a permission dialog says every argument of its call', () => {
  // What Claude's own dialog leaves out too is not missed; a flag that is on is said.
  assert.deepEqual(approvalText('Bash', { command: 'cd /tmp &&\r\n  ls\u0007 -la\rrm', description: 'List it',
    dangerouslyDisableSandbox: true, timeout: 5, run_in_background: true }),
  { full: { command: 'cd /tmp &&\n  ls\\x07 -la\\x0drm', description: 'List it', dangerouslyDisableSandbox: 'true', run_in_background: 'true' }, whole: true });
  assert.deepEqual(approvalText('Bash', { command: 'ls', run_in_background: false }), { full: { command: 'ls' }, whole: true });
  assert.deepEqual(approvalText('Edit', { file_path: '/a', old_string: 'a\n\tb\n', new_string: '', replace_all: false }),
    { full: { file_path: '/a', old_string: 'a\n\tb\n', new_string: '' }, whole: true });
  // Another tool's flag that is off may be what matters.
  const people = Array.from({ length: 5 }, (_, at) => ({ name: `Person ${at}` }));
  assert.deepEqual(approvalText('mcp__mail__send', { draft: false, timeout: 5, to: ['ana@example.com'], people }),
    { full: { draft: 'false', timeout: '5', to: '["ana@example.com"]', people: JSON.stringify(people, null, 2) }, whole: true });
  for (const none of [null, undefined, {}]) assert.deepEqual(approvalText('Bash', none), { full: {}, whole: true });
});

test('a permission dialog that cannot say all of its call says so', () => {
  const size = full => Object.entries(full).reduce((sum, [name, text]) => sum + Buffer.byteLength(name + text), 0);
  // The longest argument is the one cut, never inside a character.
  const cut = approvalText('Write', { content: '\u{1f600}'.repeat(5000), file_path: '/a' });
  assert.equal(cut.whole, false);
  assert.equal(cut.full.file_path, '/a');
  assert.match(cut.full.content, /^(\u{1f600})+\u2026$/u);
  assert.ok(size(cut.full) <= 16384 && size(cut.full) > 16384 - 4, String(size(cut.full)));
  const exact = approvalText('Write', { content: 'y'.repeat(16384 - 'content'.length) });
  assert.equal(exact.whole, true);
  assert.equal(size(exact.full), 16384);
  // More arguments than fit, a name that cannot be shown, a value nothing can say.
  const many = approvalText('call', Object.fromEntries(Array.from({ length: 33 }, (_, at) => [`k${at}`, at])));
  assert.equal(Object.keys(many.full).length, 32);
  assert.equal(many.whole, false);
  const loop = {};
  loop.self = loop;
  for (const odd of [{ '': 1 }, { ['k'.repeat(65)]: 1 }, { 'a\nb': 1 }, { '\ud800': 1 }, { loop }, { missing: undefined }]) {
    assert.deepEqual(approvalText('call', { to: 'ana', ...odd }), { full: { to: 'ana' }, whole: false });
  }
  // A name an object would swallow is said like any other.
  const swallowed = approvalText('call', JSON.parse('{"__proto__": "hidden"}'));
  assert.equal(JSON.stringify(swallowed), '{"full":{"__proto__":"hidden"},"whole":true}');
});

test('native answers match regardless of key order', () => {
  const e = input();
  const expected = { questions: e.questions, answers: { 'Which?': 'A' }, annotations: undefined };
  const reordered = e.questions.map(({ question, ...rest }) => ({ ...rest, question }));
  assert.equal(sameNativeAnswer({ result: { questions: reordered, answers: { 'Which?': 'A' } } }, expected), true);
  assert.equal(sameNativeAnswer({ result: { questions: reordered, answers: { 'Which?': 'B' } } }, expected), false);
});

test('remote reset text is rejected without native submission or pending state', async () => {
  for (const text of ['/new', '/clear', ' /new argument ', '/clear argument']) {
    const { bridge, $, calls } = fixture();
    let submitted = 0;
    $.prompt.submit = async () => { submitted++; return { text }; };
    await bridge.dispatch($, { id, session_id: 'session', op: 'submit', text, require_idle: true }, bridge.socket);
    assert.equal(submitted, 0);
    assert.equal(calls.at(-1).body.status, 'rejected');
    assert.equal(bridge.pending, null);
    assert.equal(bridge.state, 'idle');
    assert.equal(bridge.session, 'session');
  }
});

test('slash commands run natively, never as prompt text', async () => {
  const { bridge, $, calls } = fixture();
  const runs = []; let submitted = 0;
  $.prompt.submit = async () => { submitted++; return { text: 'x' }; };
  $.held = { get: async () => { throw new Error('held prompts are not touched'); } };
  $.command = { list: async () => [{ name: 'goal' }, { name: 'rename' }], run: async input => { runs.push(input); return { context: [] }; } };
  await bridge.dispatch($, { id, session_id: 'session', op: 'submit', text: ' /goal clear now ', require_idle: false }, bridge.socket);
  assert.deepEqual(runs, [{ command: 'goal', args: 'clear now' }]);
  assert.equal(submitted, 0);
  assert.equal(calls.find(c => c.url.endsWith('/settle')).body.status, 'accepted');
  assert.equal(bridge.pending, null);
});

test('text whose slash is no command goes as text; a failed run is uncertain', async () => {
  const { bridge, $, calls } = fixture();
  let runs = 0;
  const submitted = [];
  $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
  $.command = { list: async () => [{ name: 'goal' }], run: async () => { runs++; throw new Error('refused'); } };
  await bridge.dispatch($, { id, session_id: 'session', op: 'submit', text: '/tmp/file is broken', require_idle: false }, bridge.socket);
  assert.equal(runs, 0);
  assert.deepEqual(submitted, ['\u2060/tmp/file is broken']);
  assert.equal(calls.filter(c => c.url.endsWith('/settle')).at(-1).body.status, 'accepted');
  bridge.state = 'idle';
  await bridge.dispatch($, { id, session_id: 'session', op: 'submit', text: '/goal', require_idle: false }, bridge.socket);
  assert.equal(runs, 1);
  assert.equal(calls.filter(c => c.url.endsWith('/settle')).at(-1).body.status, 'uncertain');
  assert.equal(bridge.pending, null);
});

// #455: the helper gives up on a command `left_ms` after it hands it over, however long Claude takes to list its
// commands. One still running is accepted before that, and never past 4.5 s.
test('a command that outlasts the helper\'s wait is accepted before the helper gives up on it', { timeout: 4000 }, async () => {
  for (const [left_ms, limit] of [[8000, 4500], [6000, 4000], [4000, 2000], [1500, 0], [undefined, 4500]]) {
    const { bridge, $, calls } = fixture();
    const list = deferred(), waits = [];
    $.clock = { after: (ms, elapse) => { waits.push({ ms, elapse }); return { cancel() {} }; } };
    $.command = { list: () => list.promise, run: () => new Promise(() => {}) };
    const sent = bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: '/compact', require_idle: false, left_ms }, bridge.socket);
    await settle();
    assert.deepEqual(waits.map(({ ms }) => ms), [limit]);
    waits[0].elapse();
    await settle();
    assert.deepEqual(calls.filter(c => c.url.endsWith('/settle')), [], 'settled before it ran');
    list.resolve([{ name: 'compact' }]);
    await sent;
    assert.equal(calls.filter(c => c.url.endsWith('/settle')).at(-1).body.status, 'accepted');
  }
});

// One command of Vendetta's in Claude: `beat` is a heartbeat's look, `screen.open` whether something covers the
// prompt, `elapse` the 4.5 s after which a command still running is accepted. Sent now, or held behind a turn.
const commanded = async (text, { busy = false, behind = false, model } = {}) => {
  const { bridge, $, calls } = fixture();
  if (model) $.session.model = async () => model;
  const screen = { open: false }, submitted = [], runs = [];
  let elapse;
  $.clock = { after: (ms, callback) => { elapse = callback; return { cancel() {} }; } };
  $.prompt.read = async () => ({ text: '', cursor: 0 });
  $.prompt.fill = async () => screen.open ? { isFilled: false, refusal: 'dialog', text: '' } : { isFilled: true, text: '' };
  $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
  $.held = heldStore();
  $.command = { list: async () => ['model', 'compact', 'slow'].map(name => ({ name })), run: input => {
    const run = deferred();
    // As Claude does: the run returns no text, and the rows of the command and of what it printed follow it.
    const resolve = (result, printed = 'Kept model as `Fable 5.2`') => {
      run.resolve(result);
      setImmediate(() => rows(`<command-name>/${input.command}</command-name>\n<command-args>${input.args}</command-args>`,
        `<local-command-stdout>${printed}</local-command-stdout>`));
    };
    runs.push({ ...run, ...input, resolve });
    return run.promise;
  } };
  const rows = (...texts) => texts.forEach(text => bridge.commandRow({ message: { type: 'user', role: 'user', content: [{ type: 'text', text }] }, door: 'command' }));
  const send = (sent, key = commandId) => bridge.dispatch($, { id: key, session_id: 'session', op: 'submit', text: sent, require_idle: false }, bridge.socket);
  const says = (status, waitingFor) => bridge.sessionState($, { status, waitingFor });
  const settled = () => calls.filter(c => c.url.endsWith('/settle')).map(c => c.body.status);
  const held = async () => (await $.held.get()).value.map(({ text }) => text);
  const beat = async count => { for (let i = 0; i < count; i++) await bridge.watchDialog($); };
  if (busy) says('busy');
  if (behind) { bridge.state = 'running'; bridge.currentTurn = 'turn'; }
  const sent = send(text, id);
  for (let i = 0; i < 3; i++) await settle();
  if (behind) { bridge.state = 'idle'; bridge.currentTurn = null; await bridge.flushHeld($); await settle(); }
  assert.equal(runs.length, 1);
  // Runs the switch's hooks as Claude does, past the Mod's own.
  const hooks = (result, model = 'haiku') => bridge.checkSwitch({ source: 'command', requested_model: model }, async () => result);
  return { bridge, $, calls, screen, submitted, runs, rows, send, sent, says, settled, held, beat, hooks, elapse: async () => { elapse(); await sent; } };
};
// #1142: what waits behind a command in the inbox goes on by its fate alone.
test('a command sent now is told as read once it ends, one that opened its dialog too', { timeout: 4000 }, async () => {
  for (const asks of [false, true]) {
    const c = await commanded('/slow');
    const fates = () => c.calls.filter(({ url }) => url.endsWith('/delivery')).map(({ body }) => [body.id, body.state]);
    if (asks) {
      c.says('waiting', 'dialog open');
      c.screen.open = true;
      await c.beat(2);
      await c.sent;
    } else await c.elapse();
    const { status, delivery } = c.calls.find(({ url }) => url.endsWith('/settle')).body;
    assert.deepEqual([status, delivery], asks ? ['terminal', 'waiting'] : ['accepted', undefined]);
    assert.deepEqual(fates(), []);
    c.runs[0].resolve(asks ? undefined : { text: '' });
    while (!fates().length) await settle();
    assert.deepEqual(fates(), [[id, 'read']]);
  }
});
test('a held message whose slash is no command joins or goes as text', { timeout: 4000 }, async () => {
  const c = await commanded('/slow');
  await c.elapse();
  await c.send('/tmp is full');
  assert.deepEqual(await c.held(), ['/tmp is full']);
  c.runs[0].resolve({ text: '' });
  while (!c.submitted.length) await settle();
  assert.deepEqual(c.submitted, ['\u2060/tmp is full']);
  assert.equal(c.runs.length, 1);
});
// Each state of a command, sent now or held behind a turn: what comes meanwhile waits and goes after it.
const waitsAndGoes = async (c, behind) => {
  assert.equal(c.bridge.dialog, null);
  assert.notEqual(c.bridge.snapshot().state, 'input');
  if (!behind) await c.elapse();
  await c.send('after it');
  assert.deepEqual(c.settled(), ['accepted', 'accepted']);
  assert.deepEqual(await c.held(), ['after it']);
  assert.deepEqual(c.submitted, []);
  c.screen.open = false;
  c.runs[0].resolve({ text: '' });
  while (!c.submitted.length) await settle();
  assert.deepEqual(c.submitted, ['after it']);
  assert.equal(c.bridge.command, null);
};

for (const behind of [false, true]) {
  const how = behind ? 'held behind a turn' : 'sent now';

  test(`a command ${how} that opens nothing runs, beside a background subagent too`, { timeout: 4000 }, async () => {
    for (const busy of [false, true]) {
      const c = await commanded('/compact', { behind, busy });
      await c.beat(20);
      await waitsAndGoes(c, behind);
    }
  });

  test(`what covers the prompt over a command ${how} is never told while Claude does not say it waits`, { timeout: 4000 }, async () => {
    for (const busy of [false, true]) {
      const c = await commanded('/compact', { behind, busy });
      c.says('busy');
      if (busy) c.bridge.working.add('a1');
      c.screen.open = true;
      await c.beat(20);
      await waitsAndGoes(c, behind);
    }
  });

  test(`a model switch ${how} asks nothing here while its hooks run nor after, however long; the worker is named what it may ask`, { timeout: 4000 }, async () => {
    for (const status of ['busy', 'waiting']) {
      const c = await commanded('/model haiku', { behind });
      c.says(status, status === 'waiting' ? 'dialog open' : undefined);
      c.screen.open = true;
      // Covered before the Mod's own hook too: an organization's run first.
      await c.beat(20);
      const { id: named, ...unseen } = c.bridge.snapshot().unseen;
      assert.match(named, /^[a-f0-9]{32}$/);
      assert.deepEqual(unseen, { asks: true, header: '/model', question: 'Switch model?', options: [] });
      const checked = deferred();
      const hooks = c.hooks(checked.promise);
      await c.beat(20);
      checked.resolve({});
      assert.deepEqual(await hooks, { permissionDecision: 'allow' });
      await c.beat(60);
      assert.equal(c.bridge.snapshot().unseen.id, named);
      // One a turn started ahead of asks nothing yet: what the screen shows is the conversation's.
      c.bridge.currentTurn = 'typed';
      assert.equal(c.bridge.snapshot().unseen, undefined);
      c.bridge.currentTurn = null;
      await waitsAndGoes(c, behind);
      assert.equal(c.bridge.snapshot().unseen, undefined);
    }
  });

  test(`a model switch ${how} whose hooks are the organization's alone tells no dialog itself, asking or not`, { timeout: 4000 }, async () => {
    // Claude never calls the Mod's hook then, and an empty append is refused under their progress as under the question.
    for (const status of ['busy', 'waiting']) {
      const c = await commanded('/model haiku', { behind });
      c.says(status, status === 'waiting' ? 'dialog open' : undefined);
      c.screen.open = true;
      await c.beat(80);
      assert.equal(c.bridge.snapshot().unseen.question, 'Switch model?');
      await waitsAndGoes(c, behind);
    }
  });

  test(`a model switch ${how} is told running, then by the model Claude runs on what took`, { timeout: 4000 }, async () => {
    for (const [now, took] of [['Haiku', 'haiku'], ['Opus', undefined], [null, undefined]]) {
      const c = await commanded('/model haiku', { behind, model: 'Opus' });
      assert.deepEqual(c.bridge.snapshot().switch, { id, running: true, took: undefined });
      c.says('busy');
      if (!behind) await c.elapse();
      c.$.session.model = async () => { if (now === null) throw new Error('unknown'); return now; };
      c.runs[0].resolve({ text: '' });
      while (c.bridge.command) await settle();
      assert.deepEqual(c.bridge.snapshot().switch, { id, running: false, took });
      // One refused after it leaves what took, told while that one runs too; Claude moved elsewhere since, nothing.
      const next = async (key, on) => {
        const read = deferred(), model = c.$.session.model;
        c.$.session.model = async () => { await read.promise; return model(); };
        const sent = c.send('/model fable', key);
        while (!c.bridge.command) await settle();
        assert.equal(c.bridge.snapshot().switch.took, undefined, 'told before Claude was seen to run on it');
        read.resolve();
        for (let i = 0; i < 3; i++) await settle();
        assert.deepEqual(c.bridge.snapshot().switch, { id: key, running: true, took: on });
        c.runs.at(-1).resolve({ text: '' });
        await sent;
      };
      await next('e'.repeat(32), took);
      assert.deepEqual(c.bridge.snapshot().switch, { id: 'e'.repeat(32), running: false, took });
      c.$.session.model = async () => 'Sonnet';
      await next('f'.repeat(32));
      assert.equal(c.bridge.snapshot().switch.took, undefined);
    }
    // Two names Claude runs on one model: its own line tells whether the switch took.
    for (const [text, took] of [['Set model to `Opus in plan mode, else Sonnet` and saved as your default for new sessions', 'opusplan'],
      ['Kept model as `Sonnet 5.6`', undefined],
      ['Model switch to Opus in plan mode, else Sonnet was blocked by a PreModelSwitch hook: Set model to no', undefined]]) {
      const c = await commanded('/model opusplan', { behind, model: 'Sonnet' });
      if (!behind) await c.elapse();
      for (const message of [undefined, { content: 'text' }]) c.bridge.commandRow({ message, door: 'command' });
      // Another command's rows, and a switch typed to another name, are not this one's.
      c.rows('<command-name>/model</command-name><command-args>fable</command-args>', '<local-command-stdout>Set model to `Fable 5.2`</local-command-stdout>');
      c.rows('<command-name>/effort</command-name><command-args>opusplan</command-args>', '<local-command-stdout>Set model to `no`</local-command-stdout>');
      c.runs[0].resolve({}, text);
      while (c.bridge.command) await settle();
      assert.deepEqual(c.bridge.snapshot().switch, { id, running: false, took }, text);
      // One sent after it that took is told in its place.
      const sent = c.send('/model Sonnet', 'e'.repeat(32));
      while (!c.bridge.command) await settle();
      c.runs.at(-1).resolve({}, 'Set model to `Sonnet 5.6`');
      await sent;
      assert.deepEqual(c.bridge.snapshot().switch, { id: 'e'.repeat(32), running: false, took: 'Sonnet' });
    }
    // With no row in time, it took nothing, and what was sent meanwhile goes.
    const quiet = await commanded('/model opusplan', { behind, model: 'Sonnet' });
    if (!behind) await quiet.elapse();
    const late = deferred();
    quiet.$.clock = { after: (ms, callback) => { late.resolve(callback); return { cancel() {} }; } };
    quiet.bridge.commandRow = () => {};
    quiet.runs[0].resolve({});
    (await late.promise)();
    while (quiet.bridge.command) await settle();
    assert.deepEqual(quiet.bridge.snapshot().switch, { id, running: false, took: undefined });
    const other = await commanded('/compact', { behind, model: 'Opus' });
    assert.equal(other.bridge.snapshot().switch, undefined);
  });

  test(`a question or approval open over a command ${how} is told alone, and what comes meanwhile refused`, { timeout: 4000 }, async () => {
    const c = await commanded('/compact', { behind });
    c.bridge.asks.set('asks', { agent: 'a1', tool: 'Bash', input: '{}', shown: true });
    c.says('waiting', 'permission prompt');
    c.screen.open = true;
    await c.beat(20);
    assert.equal(c.bridge.dialog, null);
    assert.equal(c.bridge.snapshot().state, 'approval');
    if (!behind) await c.elapse();
    await c.send('too early');
    assert.deepEqual(c.settled(), ['accepted', 'rejected']);
    c.bridge.asks.clear();
    c.screen.open = false;
    c.says('busy');
    await c.send('after it');
    assert.deepEqual(await c.held(), ['after it']);
    c.runs[0].resolve({ text: '' });
    while (!c.submitted.length) await settle();
    assert.deepEqual(c.submitted, ['after it']);
  });

  test(`a dialog of a command ${how} is told and refuses what comes; closed, what comes waits for the command`, { timeout: 4000 }, async () => {
    // Claude's word, or a model switch's dialog over which a background subagent keeps it busy.
    for (const [text, status] of [['/slow', 'waiting'], ['/model haiku', 'waiting'], ['/model haiku', 'busy']]) {
      const c = await commanded(text, { behind });
      if (text !== '/slow') assert.deepEqual(await c.hooks({ permissionDecision: 'ask' }), { permissionDecision: 'ask' });
      c.says(status, status === 'waiting' ? 'dialog open' : undefined);
      c.screen.open = true;
      await c.beat(1);
      assert.equal(c.bridge.dialog, null);
      const { unseen } = c.bridge.snapshot();
      await c.beat(1);
      const told = c.bridge.snapshot();
      assert.equal(told.state, 'input');
      assert.equal(told.can_submit, false);
      const { id: first, ...shown } = told.dialog;
      // The same dialog as the worker may have read off the screen before.
      if (text !== '/slow') assert.equal(first, unseen.id);
      assert.equal(told.unseen, undefined);
      assert.deepEqual(shown, { asks: true, header: text.split(' ')[0], options: [] });
      if (!behind) await c.sent;
      assert.deepEqual(c.settled(), [behind ? 'accepted' : 'terminal']);
      await c.send('under it');
      assert.equal(c.settled().at(-1), 'rejected');
      await c.beat(20);
      assert.equal(c.bridge.snapshot().dialog.id, first);
      // Closed with the command still at work.
      c.screen.open = false;
      await c.beat(2);
      assert.equal(c.bridge.dialog, null);
      await c.send('after it');
      assert.equal(c.settled().at(-1), 'accepted');
      assert.deepEqual(await c.held(), ['after it']);
      // It asks once more, and ends with that dialog open.
      c.screen.open = true;
      await c.beat(2);
      assert.notEqual(c.bridge.snapshot().dialog.id, first);
      c.runs[0].resolve({ text: '' });
      while (!c.submitted.length) await settle();
      assert.equal(c.bridge.dialog, null);
      assert.deepEqual(c.submitted, ['after it']);
    }
  });
}

test('a command queued behind a turn is told nothing of, whatever Claude waits on there, and holds what comes', { timeout: 4000 }, async () => {
  const c = await commanded('/slow', { behind: true });
  // A prompt held before it, or one typed there, runs first.
  c.bridge.state = 'running'; c.bridge.currentTurn = 'first';
  c.says('waiting', 'dialog open');
  c.screen.open = true;
  await c.beat(3);
  assert.equal(c.bridge.dialog, null);
  await c.send('after it');
  assert.deepEqual(await c.held(), ['after it']);
  // That turn's end takes nothing past the command.
  await c.bridge.flushHeld(c.$);
  assert.deepEqual(await c.held(), ['after it']);
  assert.equal(c.runs.length, 1);
});

test('until a command sent now settles, nothing else is taken, its text neither held nor lost', { timeout: 4000 }, async () => {
  const c = await commanded('/compact');
  assert.equal(c.bridge.snapshot().can_submit, false);
  await c.send('too early');
  assert.deepEqual(c.settled(), ['rejected']);
  assert.deepEqual(await c.held(), []);
  await c.elapse();
  assert.equal(c.bridge.snapshot().can_submit, true);
  await waitsAndGoes({ ...c, settled: () => c.settled().slice(1) }, true);
});

test('a command settles with its run or as accepted, its state told first; a new conversation waits for none', { timeout: 4000 }, async () => {
  const done = await commanded('/compact');
  done.runs[0].resolve({ context: [] });
  await done.sent;
  assert.deepEqual(done.settled(), ['accepted']);
  await done.send('next');
  assert.deepEqual(done.submitted, ['next']);
  const left = await commanded('/compact');
  await left.elapse();
  assert.equal(left.bridge.pending, null);
  assert.equal(left.bridge.canSubmit(), true);
  left.bridge.invalidate();
  left.bridge.state = 'idle';
  await left.send('in the new one');
  assert.deepEqual(left.submitted, ['in the new one']);
});

test('a switch the owner chose passes Claude\'s own check while it runs; no other does', async () => {
  const c = await commanded('/model Opus');
  const check = (source, requested_model) => c.bridge.checkSwitch({ source, requested_model }, async () => ({}));
  assert.deepEqual(await check('command', 'opus'), { permissionDecision: 'allow' });
  assert.deepEqual(await check('command', 'sonnet'), {});
  assert.deepEqual(await check('picker', 'opus'), {});
  assert.deepEqual(await c.hooks({ block: 'no' }, 'opus'), { block: 'no' });
  // However slow its hooks, past the command's acceptance.
  await c.elapse();
  assert.deepEqual(await check('command', 'opus'), { permissionDecision: 'allow' });
  c.runs[0].resolve({ text: '' });
  while (c.bridge.command) await settle();
  assert.deepEqual(await check('command', 'opus'), {});
});

test('a switch between two names of one model is told taken by the rows Claude keeps of it', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    await harness.invoke('turn.start', { turnId: 't1', text: '' }, async () => ({ turnId: 't1' }));
    await harness.invoke('turn.complete', { turnId: 't1', reason: 'answer', isAborted: false }, async () => ({ text: 'ok' }));
    harness.$.session.model = async () => 'claude-sonnet-5-6';
    harness.$.command = { list: async () => [{ name: 'model' }], run: async () => ({}) };
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: '/model opusplan' });
    // Its run is over, and waits for its rows.
    for (let i = 0; i < 50; i++) await settle();
    assert.deepEqual(harness.settles, []);
    const row = text => ({ door: 'command', uuid: 'row', origin: { kind: 'plugin', name: 'vendetta' }, message: { type: 'user', role: 'user', content: [{ type: 'text', text }] } });
    for (const e of [row('<command-name>/model</command-name>\n<command-args>opusplan</command-args>'),
      row('<local-command-stdout>Set model to `Opus in plan mode, else Sonnet`</local-command-stdout>')]) {
      assert.equal(await harness.invoke('session.append', e, async kept => kept, { door: 'command' }), e);
    }
    assert.equal((await harness.stateWhere(state => state.switch?.running === false)).switch.took, 'opusplan');
    assert.equal((await harness.settled.promise).status, 'accepted');
  } finally { await harness.close(); }
});

test('a model switch Vendetta did not run is checked as Claude would', async () => {
  const hooks = [];
  register((event, matcher, fn) => { hooks.push({ event, matcher: fn ? matcher : null, fn: fn ?? matcher }); });
  const hook = hooks.find(h => h.event === 'classic.PreModelSwitch').fn;
  const e = { hook_event_name: 'PreModelSwitch', source: 'command', requested_model: 'opus', from_model: 'claude-fable-5-2[1m]', to_model: 'claude-opus-5-5' };
  assert.deepEqual(await hook({}, e, async () => ({})), {});
  assert.deepEqual(await hook({}, e, async () => ({ permissionDecision: 'ask' })), { permissionDecision: 'ask' });
});

test('questions beyond the described header and label limits stay remotely answerable', () => {
  const e = input();
  e.questions[0].header = 'Design system';
  e.questions[0].options[0].label = 'Yes, expose it publicly behind auth (Recommended)';
  const wire = describeQuestion(e, id);
  assert.ok(wire);
  const result = nativeAnswer(e, wire, answer({ answers: [{ id: '0', selected_options: [e.questions[0].options[0].label] }] }));
  assert.equal(result.answers['Which?'], e.questions[0].options[0].label);
  e.questions[0].multiSelect = true;
  assert.equal(describeQuestion(e, id), null, 'multi-select answers join labels with commas');
});

const heldStore = () => {
  let stored = { value: [], version: 0 };
  return {
    get: async () => stored,
    set: async (value, version) => version === stored.version ? (stored = { value, version: version + 1 }, { isSet: true }) : { isSet: false },
  };
};

test('a fresh session is renamed from its first Vendetta prompt before that prompt runs', { timeout: 2000 }, async () => {
  const { bridge, $, calls } = fixture();
  let turns = 0;
  const events = [];
  const model = deferred();
  const requests = [];
  $.held = heldStore();
  $.prompt.submit = async ({ text }) => { turns++; events.push(['prompt', text]); return { text }; };
  $.session.turns = async () => turns;
  $.model = { complete: request => { requests.push(request); return model.promise; } };
  $.command = { run: async input => { events.push(['rename', input.args]); return {}; } };
  const submit = text => bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text }, bridge.socket);
  const first = submit('Run the Tesla news job');
  await settle();
  // Held, the prompt is accepted at once; the title never holds acceptance up.
  assert.equal(calls.find(call => call.url.endsWith('/settle')).body.status, 'accepted');
  assert.equal(requests[0].model, 'haiku');
  assert.equal(requests[0].prompt, 'Run the Tesla news job');
  // A prompt sent meanwhile waits with the first.
  await submit('And the BMW one');
  assert.deepEqual(events, []);
  model.resolve({ isAnswered: true, text: '"Tesla news research."\n' });
  await first;
  assert.deepEqual(events, [['rename', 'Tesla news research'], ['prompt', 'Run the Tesla news job\n\nAnd the BMW one']]);
  // Later prompts run at once and keep the name.
  bridge.state = 'idle';
  await submit('Another prompt');
  assert.deepEqual(events.at(-1), ['prompt', 'Another prompt']);
  assert.equal(requests.length, 1);
  assert.equal(events.filter(([kind]) => kind === 'rename').length, 1);
});

test('a manager is named from its owner\'s request, never from its brief or team updates', { timeout: 2000 }, async () => {
  const { bridge, $ } = fixture();
  let turns = 0;
  const events = [];
  $.held = heldStore();
  $.prompt.submit = async ({ text }) => { turns++; events.push(['prompt', text]); return { text }; };
  $.session.turns = async () => turns;
  $.model = { complete: async request => ({ isAnswered: true, text: `Title for ${request.prompt}` }) };
  $.command = { run: async input => { events.push(['rename', input.args]); return {}; } };
  const submit = (text, naming) => bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text, naming }, bridge.socket);
  // The brief of a manager with no request runs as it is, unnamed.
  await submit('You are a Vendetta manager… wait for the owner\'s request.', 'none');
  await settle();
  assert.deepEqual(events.map(([kind]) => kind), ['prompt']);
  bridge.state = 'idle';
  await submit('Vendetta team update: …', 'none');
  await settle();
  assert.deepEqual(events.map(([kind]) => kind), ['prompt', 'prompt']);
  // The owner's first prompt names it before it runs, though it is not fresh.
  bridge.state = 'idle';
  await submit('Ship the video player', { from: 'Ship the video player' });
  await settle();
  assert.deepEqual(events.slice(2), [['rename', 'Title for Ship the video player'], ['prompt', 'Ship the video player']]);
  // A manager briefed with a request is named from the request alone.
  turns = 0; events.length = 0; bridge.firstNamed = null; bridge.state = 'idle';
  await submit('You are a Vendetta manager…\n\nThe owner\'s request:\nFix the login', { from: 'Fix the login' });
  await settle();
  assert.deepEqual(events[0], ['rename', 'Title for Fix the login']);
});

test('a manager renamed in its terminal, or started with --name, keeps its name', { timeout: 2000 }, async () => {
  const { bridge, $ } = fixture();
  const renames = [];
  $.held = heldStore();
  $.prompt.submit = async ({ text }) => ({ text });
  $.session.turns = async () => 3;
  $.model = { complete: async () => ({ isAnswered: true, text: 'Request title' }) };
  $.command = { run: async input => { renames.push(input); return {}; } };
  await bridge.goalTitle($, { command: { name: 'rename', args: 'Mine' }, origin: { kind: 'user' } }, bridge.epoch);
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Ship it', naming: { from: 'Ship it' } }, bridge.socket);
  await settle();
  assert.deepEqual(renames, []);
  bridge.renamed = null; bridge.named = 'session'; bridge.state = 'idle';
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Ship it', naming: { from: 'Ship it' } }, bridge.socket);
  await settle();
  assert.deepEqual(renames, []);
});

test('titled or concurrently typed sessions keep their names; model failure falls back', { timeout: 2000 }, async () => {
  const { bridge, $ } = fixture();
  let turns = 4;
  const renames = [];
  $.held = heldStore();
  $.prompt.submit = async ({ text }) => { turns++; return { text }; };
  $.session.turns = async () => turns;
  $.model = { complete: async () => { throw new Error('offline'); } };
  $.command = { run: async input => { renames.push(input); return {}; } };
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Resumed work' }, bridge.socket);
  await settle();
  assert.deepEqual(renames, []);
  turns = 0; bridge.state = 'idle';
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Check the cluster. Then report.' }, bridge.socket);
  await settle();
  assert.deepEqual(renames, [{ command: 'rename', args: 'Check the cluster.' }]);
  // As in a fresh session, where a prompt typed while the title is made wins.
  turns = 0; bridge.state = 'idle'; bridge.firstNamed = null;
  $.model.complete = async () => { turns++; return { isAnswered: true, text: 'Late title' }; };
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Raced by a typed prompt' }, bridge.socket);
  await settle();
  assert.equal(renames.length, 1);
});

test('a session Claude started with --name keeps it', { timeout: 2000 }, async () => {
  const { bridge, $ } = fixture();
  let turns = 0;
  const renames = [];
  $.process = helperProcess({ hello: { named: true } });
  bridge.spawn($);
  await settle();
  assert.equal(bridge.named, 'session');
  bridge.socket = '/private/control';
  $.prompt.submit = async ({ text }) => { turns++; return { text }; };
  $.session.turns = async () => turns;
  $.model = { complete: async () => ({ isAnswered: true, text: 'Model title' }) };
  $.command = { run: async input => { renames.push(input); return {}; } };
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Find gym refunds' }, bridge.socket);
  await bridge.goalTitle($, { text: '/goal Ship', command: { name: 'goal', args: 'Ship' } }, bridge.epoch);
  await settle();
  assert.deepEqual(renames, []);
});

test('the first prompt after /clear renames the session unless it was launch-named', { timeout: 2000 }, async () => {
  const { bridge, $ } = fixture();
  let session = 'first';
  let stored = { value: 'first', version: 1 };
  const renames = [];
  $.session.id = async () => session;
  $.titled = {
    get: async () => stored,
    set: async (value, version) => version === stored.version ? (stored = { value, version: version + 1 }, { isSet: true }) : { isSet: false },
  };
  $.model = { complete: async ({ prompt }) => ({ isAnswered: true, text: `${prompt.split(' ')[1]} repair` }) };
  $.command = { run: async input => { renames.push(input); return {}; } };
  const typed = text => ({ text, origin: { kind: 'composer' } });
  const clear = async next => { bridge.cleared(session); session = next; await bridge.refresh($); };

  // Claude keeps the ended conversation's name through /clear.
  await clear('second');
  await bridge.goalTitle($, { ...typed('/effort high'), command: { name: 'effort', args: 'high' } }, bridge.epoch);
  await bridge.goalTitle($, typed('my noctalia shell failed'), bridge.epoch);
  assert.deepEqual(renames, [{ command: 'rename', args: 'noctalia repair' }]);
  await bridge.goalTitle($, typed('and another thing'), bridge.epoch);
  assert.equal(renames.length, 1);

  // Vendetta's own first prompt is named before it runs, not here.
  await clear('third');
  await bridge.goalTitle($, { text: 'Run the job', origin: { kind: 'plugin', name: 'vendetta', asUser: true } }, bridge.epoch);
  await bridge.goalTitle($, typed('a later typed prompt'), bridge.epoch);
  assert.equal(renames.length, 1);

  // A launch name passes to the conversation after the /clear.
  bridge.named = session;
  await clear('fourth');
  assert.equal(bridge.named, 'fourth');
  await bridge.goalTitle($, typed('my noctalia shell failed'), bridge.epoch);
  assert.equal(renames.length, 1);
});

test('a session started with /goal is named from it; titled sessions keep their names', { timeout: 2000 }, async () => {
  const { bridge, $ } = fixture();
  let stored = { value: undefined, version: 0 };
  let turns = 0;
  const renames = [];
  $.titled = {
    get: async () => stored,
    set: async (value, version) => version === stored.version ? (stored = { value, version: version + 1 }, { isSet: true }) : { isSet: false },
  };
  $.session.turns = async () => turns;
  $.model = { complete: async ({ prompt }) => ({ isAnswered: true, text: `Title: ${prompt.split(' ')[0]} goal` }) };
  $.command = { run: async input => { renames.push(input); return {}; } };
  const goal = args => ({ text: `/goal ${args}`, command: { name: 'goal', args }, origin: { kind: 'composer' } });
  // Local commands neither title nor mark the session.
  await bridge.goalTitle($, { text: '/effort high', command: { name: 'effort', args: 'high' } }, bridge.epoch);
  await bridge.goalTitle($, goal('Build the web app'), bridge.epoch);
  assert.deepEqual(renames, [{ command: 'rename', args: 'Build goal' }]);
  await bridge.goalTitle($, goal('Second goal'), bridge.epoch);
  assert.equal(renames.length, 1);

  // Claude titles an ordinary first prompt itself; a later goal keeps that name.
  stored = { value: 'other-session', version: 3 };
  await bridge.goalTitle($, { text: 'Fix the bug', origin: { kind: 'composer' } }, bridge.epoch);
  assert.equal(stored.value, 'session');
  await bridge.goalTitle($, goal('Ship it'), bridge.epoch);
  assert.equal(renames.length, 1);

  // A session that already had prompts when the mod started is never renamed.
  stored = { value: undefined, version: 0 }; turns = 3;
  await bridge.markTitled($);
  await bridge.goalTitle($, goal('Resumed goal'), bridge.epoch);
  assert.equal(renames.length, 1);
  stored = { value: undefined, version: 0 }; turns = 0;
  await bridge.markTitled($);
  assert.equal(stored.value, undefined);
  // An invalidated bridge does not apply a late title.
  const epoch = bridge.epoch; bridge.invalidate();
  await bridge.goalTitle($, goal('Stale goal'), epoch);
  assert.equal(renames.length, 1);
});

test('generated titles are single bounded lines with a prompt fallback', () => {
  assert.equal(cleanTitle('Title: Kubernetes health check\nextra'), 'Kubernetes health check');
  assert.equal(cleanTitle('x'.repeat(61)), '');
  assert.equal(cleanTitle(undefined), '');
  assert.equal(fallbackTitle('  Short   prompt  '), 'Short prompt');
  const long = fallbackTitle('word '.repeat(30));
  assert.equal([...long].length, 50);
  assert.ok(long.endsWith('…'));
});

const steered = text => `The user sent a new message while you were working:\n${text}`;
// As the Mod gives one: its mark is the line end.
const ours = text => `${steered(text)}\n`;
test('a subagent run during the turn leaves its end to make the session idle', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    let received;
    harness.$.prompt.submit = async args => { received = args; return { text: args.text }; };
    await harness.invoke('turn.start', { turnId: 'turn', text: 'research' }, async () => ({ turnId: 'turn' }));
    await harness.invoke('turn.start', { turnId: 'child-turn', text: 'survey', agentId: 'child' }, async () => ({ turnId: 'child-turn' }));
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'answer', isAborted: false }, async () => ({ text: 'done' }));
    assert.equal(harness.states.at(-1).state, 'idle');
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'next', require_idle: true });
    assert.equal((await harness.settled.promise).status, 'accepted');
    assert.deepEqual(received, { text: 'next', asUser: true });
    assert.equal(harness.store.get('held'), undefined);
  } finally { await harness.close(); }
});

const toolRow = (extra = {}) => ({ door: 'tool-result', uuid: 'row', origin: { kind: 'tool', tool: 'Bash' },
  message: { type: 'user', role: 'user', content: [{ type: 'tool_result', tool_use_id: 'bash', content: 'done' }] }, ...extra });
const append = (harness, e) => harness.invoke('session.append', e, async row => row, { door: 'tool-result' });

test('a prompt sent mid-turn joins the next root tool result as typed input does', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    let submitted = 0;
    harness.$.prompt.submit = async ({ text }) => { submitted++; return { text }; };
    await harness.invoke('turn.start', { turnId: 'turn', text: 'first' }, async () => ({ turnId: 'turn' }));
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'also check the logs' });
    const settlement = await harness.settled.promise;
    assert.deepEqual([settlement.status, settlement.delivery], ['accepted', 'waiting']);
    assert.equal(submitted, 0);
    assert.equal(harness.states.at(-1).can_submit, true);
    const subagent = await append(harness, toolRow({ agentId: 'worker' }));
    assert.equal(subagent.message.content.length, 1);
    assert.deepEqual(harness.deliveries, []);
    const row = await append(harness, toolRow());
    assert.equal(row.message.content[0].type, 'tool_result');
    assert.deepEqual(row.message.content[1], { type: 'text', text: ours('also check the logs') });
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(harness.deliveries, [{ v: 1, session_id: 'session', id: commandId, state: 'read' }]);
    assert.equal((await append(harness, toolRow())).message.content.length, 1);
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    assert.equal(submitted, 0);
  } finally { await harness.close(); }
});

const held = (n, text) => ({ id: String(n).repeat(32), text });
const given = { kind: 'plugin', name: 'vendetta', asUser: true };
const promptRow = (uuid, text, origin = given, rest = {}) =>
  ({ door: 'prompt', origin, uuid, message: { type: 'user', content: [{ type: 'text', text }] }, ...rest });
const stores = async (harness, row) => {
  await harness.invoke('session.append', row, async e => e, { door: 'prompt' });
  await new Promise(resolve => setImmediate(resolve));
};
test('the helper is told which row each message is: one, several given as one, or joined to a result', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    harness.$.prompt.submit = async ({ text }) => ({ text });
    await harness.invoke('turn.start', { turnId: 'turn', text: 'first' }, async () => ({ turnId: 'turn' }));
    harness.store.set('held', { value: [held(1, 'one'), held(2, 'two')], version: 1 });
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    // A rename's reminder, a subagent's row, the same words typed there, and other words are not it.
    await stores(harness, promptRow('reminder', 'one\n\ntwo', { kind: 'plugin', name: 'vendetta' }));
    await stores(harness, promptRow('subagent', 'one\n\ntwo', given, { agentId: 'worker' }));
    await stores(harness, promptRow('typed', 'one\n\ntwo', { kind: 'composer' }));
    await stores(harness, promptRow('other', 'two', given));
    assert.deepEqual(harness.rows, []);
    await stores(harness, promptRow('row', 'one\n\ntwo'));
    const told = (row, ...prompts) => ({ v: 1, session_id: 'session', row, prompts });
    const [one, two, three] = [1, 2, 3].map(n => held(n).id);
    assert.deepEqual(harness.rows, [told('row', { id: one, part: 0 }, { id: two, part: 1 })]);
    await stores(harness, promptRow('again', 'one\n\ntwo'));
    assert.equal(harness.rows.length, 1);
    // Behind a message that joined the same result before it.
    await harness.invoke('turn.start', { turnId: 'next', text: 'next' }, async () => ({ turnId: 'next' }));
    harness.store.set('held', { value: [held(3, '<three>'), held(4, 'four')], version: 9 });
    const result = toolRow({ uuid: 'result' });
    // Tagged context, as another session's message is, counts for none.
    for (const text of ['typed there', '<tag>']) result.message.content.push({ type: 'text', text: steered(text) });
    await append(harness, result);
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(harness.rows.slice(1), [told('result', { id: three, part: 1 }, { id: held(4).id, part: 2 })]);
    // The helper after a reload may hear them only now: ids alone are kept.
    assert.doesNotMatch(JSON.stringify(harness.store.get('rows')), /one|two|three/);
    const before = harness.rows.splice(0);
    harness.helperEnds();
    await settle();
    harness.heartbeat();
    for (let i = 0; i < 100 && harness.rows.length < before.length; i++) await settle();
    assert.deepEqual(harness.rows, before);
  } finally { await harness.close(); }
});
test('a message Claude refused is no row, though its words come again', async () => {
  const harness = await nativeHookHarness();
  try {
    harness.$.prompt.submit = async () => ({ drop: 'refused' });
    harness.store.set('held', { value: [held(1, 'yes')], version: 1 });
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    await stores(harness, promptRow('late', 'yes'));
    assert.deepEqual(harness.rows, []);
  } finally { await harness.close(); }
});

const heldOf = held;

test('a prompt held when Vendetta interrupts a running tool runs right after the turn, not inside the refused result', async () => {
  const { bridge, $ } = fixture();
  let store = { value: [held(1, 'send this now')], version: 1 };
  $.held = {
    get: async () => store,
    set: async (value, version) => version === store.version ? (store = { value, version: version + 1 }, { isSet: true }) : { isSet: false },
  };
  const submitted = [];
  $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
  $.clock = { after: () => ({ cancel: () => {} }) };
  bridge.currentTurn = 'turn';
  bridge.state = 'running';
  bridge.tools.set('bash', { tool: 'Bash', interrupt: () => {} });
  void bridge.dispatch($, { id: commandId, session_id: 'session', op: 'interrupt' }, bridge.socket);
  const row = { message: { content: [{ type: 'tool_result', tool_use_id: 'bash', content: 'denied' }] } };
  // The refused tool's result takes no held prompt: no request would answer it.
  const result = await bridge.deliverHeld($, row, async e => e);
  assert.equal(result.message.content.length, 1);
  assert.deepEqual(store.value.map(({ text }) => text), ['send this now']);
  // The turn ends; the held prompt runs as the next one.
  bridge.turnEnded({ turnId: 'turn', reason: 'end_turn' });
  bridge.currentTurn = null;
  await bridge.flushHeld($);
  assert.deepEqual(submitted, ['send this now']);
  // A later turn's tool results take held prompts again.
  bridge.currentTurn = 'next';
  store = { value: [held(2, 'later')], version: store.version };
  assert.equal((await bridge.deliverHeld($, row, async e => e)).message.content.length, 2);
});

test('Send now interrupts only while a prompt is still held: one that joined the turn first leaves it running', async () => {
  const settled = calls => calls.filter(call => call.url.endsWith('/settle')).map(call => call.body.status);
  const sendNow = { id: commandId, session_id: 'session', op: 'interrupt', held: true };
  const storeOf = value => {
    let store = { value, version: 1 };
    const gate = { write: null };
    return {
      held: {
        get: async () => store,
        set: async (value, version) => {
          if (gate.write) await gate.write;
          return version === store.version ? (store = { value, version: version + 1 }, { isSet: true }) : { isSet: false };
        },
      },
      gate,
      value: () => store.value,
    };
  };
  const running = (bridge, $) => {
    bridge.currentTurn = 'turn';
    bridge.state = 'running';
    $.clock = { after: () => ({ cancel: () => {} }) };
  };
  const row = { message: { content: [{ type: 'tool_result', tool_use_id: 'bash', content: 'done' }] } };

  // Already joined: nothing held, so the turn runs on and nothing is refused.
  {
    const { bridge, $, calls } = fixture();
    const held = storeOf([]);
    $.held = held.held;
    const aborts = [];
    $.turn = { abort: async args => { aborts.push(args); } };
    running(bridge, $);
    const refusals = [];
    bridge.tools.set('bash', { tool: 'Bash', interrupt: result => refusals.push(result) });
    await bridge.dispatch($, sendNow, bridge.socket);
    assert.deepEqual(settled(calls), ['taken']);
    assert.deepEqual(aborts, []);
    assert.deepEqual(refusals, []);
    assert.equal(bridge.refusesCall({ tool_use_id: 'next' }), null, 'the turn goes on');
    assert.equal(bridge.pending, null);
  }

  // The join is writing when the press arrives: the interrupt waits for it, then leaves the turn running.
  {
    const { bridge, $, calls } = fixture();
    const held = storeOf([heldOf(1, 'answer this')]);
    $.held = held.held;
    $.turn = { abort: async () => { throw new Error('nothing is aborted'); } };
    running(bridge, $);
    const write = deferred();
    held.gate.write = write.promise;
    const joining = bridge.deliverHeld($, row, async e => e);
    const interrupting = bridge.dispatch($, sendNow, bridge.socket);
    write.resolve();
    const joined = await joining;
    await interrupting;
    assert.equal(joined.message.content.length, 2, 'the prompt joined the turn');
    assert.deepEqual(settled(calls), ['taken']);
    assert.equal(bridge.refusesCall({ tool_use_id: 'next' }), null);
  }

  // The turn took the owner's text and a command still waits: the turn goes
  // on with the text, and the command stays held for its end.
  {
    const { bridge, $, calls } = fixture();
    const held = storeOf([heldOf(3, 'answer this'), heldOf(4, '/compact')]);
    $.held = held.held;
    $.turn = { abort: async () => { throw new Error('nothing is aborted'); } };
    running(bridge, $);
    const joined = await bridge.deliverHeld($, row, async e => e);
    assert.equal(joined.message.content.length, 2, 'the text joined the turn');
    assert.deepEqual(held.value().map(({ text }) => text), ['/compact']);
    await bridge.dispatch($, sendNow, bridge.socket);
    assert.deepEqual(settled(calls), ['taken']);
    assert.equal(bridge.refusesCall({ tool_use_id: 'next' }), null, 'the turn goes on');
    assert.deepEqual(held.value().map(({ text }) => text), ['/compact']);
  }

  // Send now names its message: A joined the turn, B came after and is
  // held. Pressed on A, it was taken and the turn goes on; pressed on B, the
  // turn ends and B stays held for the next.
  {
    const { bridge, $, calls } = fixture();
    const held = storeOf([heldOf(5, 'A')]);
    $.held = held.held;
    const aborts = [];
    $.turn = { abort: async args => { aborts.push(args); bridge.currentTurn = null; } };
    running(bridge, $);
    await bridge.deliverHeld($, row, async e => e);
    const store = await held.held.get();
    await held.held.set([heldOf(6, 'B')], store.version);
    await bridge.dispatch($, { ...sendNow, prompt: heldOf(5).id }, bridge.socket);
    assert.equal(bridge.refusesCall({ tool_use_id: 'next' }), null, 'the turn goes on');
    assert.deepEqual(aborts, []);
    await bridge.dispatch($, { ...sendNow, prompt: heldOf(6).id }, bridge.socket);
    assert.deepEqual(aborts, [{ turnId: 'turn' }]);
    assert.deepEqual(settled(calls), ['taken', 'accepted']);
    assert.deepEqual(held.value().map(({ text }) => text), ['B']);
  }

  // The turn took one and the store cannot be read: that may be the one
  // pressed, so the turn goes on.
  {
    const { bridge, $, calls } = fixture();
    const held = storeOf([heldOf(7, 'A')]);
    $.held = held.held;
    $.turn = { abort: async () => { throw new Error('nothing is aborted'); } };
    running(bridge, $);
    await bridge.deliverHeld($, row, async e => e);
    $.held = { ...held.held, get: async () => { throw new Error('unreadable'); } };
    await bridge.dispatch($, { ...sendNow, prompt: heldOf(7).id }, bridge.socket);
    assert.deepEqual(settled(calls), ['taken']);
    assert.equal(bridge.refusesCall({ tool_use_id: 'next' }), null, 'the turn goes on');
  }

  // Still held: the turn stops, and the prompt runs as the next one.
  {
    const { bridge, $, calls } = fixture();
    const held = storeOf([heldOf(2, 'send this now')]);
    $.held = held.held;
    const aborts = [];
    $.turn = { abort: async args => { aborts.push(args); bridge.currentTurn = null; } };
    running(bridge, $);
    await bridge.dispatch($, { ...sendNow, prompt: heldOf(2).id }, bridge.socket);
    assert.deepEqual(aborts, [{ turnId: 'turn' }]);
    assert.deepEqual(settled(calls), ['accepted']);
    assert.deepEqual(held.value().map(({ text }) => text), ['send this now']);
  }
});

test('prompts held when the turn ends without a tool result run next, once, and are read', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    const submitted = [];
    harness.$.prompt.submit = async ({ text, asUser }) => { submitted.push({ text, asUser }); return { text }; };
    await harness.invoke('turn.start', { turnId: 'turn', text: 'first' }, async () => ({ turnId: 'turn' }));
    harness.store.set('held', { value: [held(1, 'one')], version: 1 });
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    harness.store.set('held', { value: [held(2, 'two'), held(3, 'three')], version: 3 });
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'aborted', isAborted: true }, async () => ({ text: '' }));
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    assert.deepEqual(submitted, [{ text: 'one', asUser: true }, { text: 'two\n\nthree', asUser: true }]);
    assert.deepEqual(harness.store.get('held').value, []);
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(harness.deliveries.map(({ id, state }) => [id[0], state]), [['1', 'read'], ['2', 'read'], ['3', 'read']]);
  } finally { await harness.close(); }
});

// Another prompt (a background task's end, one typed) on its way into Claude:
// `enter` lets it in, `result` what Claude made of it.
const entering = async harness => {
  const gate = deferred();
  const entered = harness.invoke('prompt.submit', { text: 'a task ended' }, () => gate.promise);
  await harness.stateWhere(state => state.state === 'running');
  return { enter: result => { gate.resolve(result); return entered; } };
};

test('a prompt sent while another enters is held, never refused, and goes once', { timeout: 4000 }, async () => {
  for (const turn of [true, false]) {
    const harness = await nativeHookHarness();
    try {
      const submitted = [];
      harness.$.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
      const other = await entering(harness);
      assert.equal(harness.states.at(-1).can_submit, true);
      harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'Done' });
      assert.equal((await harness.settled.promise).status, 'accepted');
      assert.deepEqual(submitted, []);
      assert.deepEqual(harness.store.get('held').value.map(({ text }) => text), ['Done']);
      // Let in, or refused with no turn to end: it goes either way.
      await other.enter(turn ? { text: 'a task ended' } : { drop: 'refused' });
      await settle();
      assert.deepEqual(submitted, ['Done']);
      assert.deepEqual(harness.store.get('held').value, []);
      assert.deepEqual(harness.deliveries.map(({ state }) => state), ['read']);
    } finally { await harness.close(); }
  }
});

test('a prompt overtaken by another while the screen is looked at is held', async () => {
  const { bridge, $, calls } = fixture();
  const submitted = [];
  $.held = heldStore();
  $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
  const looked = deferred();
  bridge.covered = () => looked.promise;
  const sent = bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Done' }, bridge.socket);
  await settle();
  bridge.activePrompts++; bridge.state = 'running';
  looked.resolve(false);
  await sent;
  assert.equal(calls.find(call => call.url.endsWith('/settle')).body.status, 'accepted');
  assert.deepEqual(submitted, []);
  assert.deepEqual((await $.held.get()).value.map(({ text }) => text), ['Done']);
});

test('a prompt that must find Claude idle is refused while another enters', async () => {
  const { bridge, $, calls } = fixture();
  $.held = heldStore();
  bridge.activePrompts++; bridge.state = 'running';
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Done', require_idle: true }, bridge.socket);
  assert.equal(calls.at(-1).body.status, 'rejected');
  assert.deepEqual((await $.held.get()).value, []);
});

test('a prompt held while another enters joins the turn that one starts, ahead of any sent later', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    const submitted = [];
    harness.$.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
    const other = await entering(harness);
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'Done' });
    await harness.settled.promise;
    // Claude tells of the turn just before the prompt that starts it is in.
    const started = harness.invoke('turn.start', { turnId: 'turn', text: 'a task ended' }, async () => ({ turnId: 'turn' }));
    await other.enter({ text: 'a task ended' });
    await started;
    await settle();
    assert.deepEqual(submitted, []);
    assert.deepEqual(harness.store.get('held').value.map(({ text }) => text), ['Done']);
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    await settle();
    assert.deepEqual(submitted, ['Done']);
  } finally { await harness.close(); }
});

test('a turn that ends while another prompt enters leaves Claude working: what needs it idle is refused', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'first' }, async () => ({ turnId: 'turn' }));
    const other = await entering(harness);
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    assert.equal(harness.states.at(-1).state, 'running');
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'scheduled', require_idle: true });
    assert.equal((await harness.settled.promise).status, 'rejected');
    // Refused with no turn to come, that prompt leaves Claude idle.
    await other.enter({ drop: 'refused' });
    await settle();
    assert.equal(harness.states.at(-1).state, 'idle');
  } finally { await harness.close(); }
});

test('a command that must find Claude idle is refused once a prompt enters while it is looked up', async () => {
  const { bridge, $, calls } = fixture();
  $.held = heldStore();
  bridge.covered = async () => false;
  const listed = deferred();
  const ran = [];
  $.command = { list: () => listed.promise, run: async ({ command }) => { ran.push(command); return {}; } };
  const sent = bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: '/compact', require_idle: true }, bridge.socket);
  await settle();
  bridge.activePrompts++; bridge.state = 'running';
  listed.resolve([{ name: 'compact' }]);
  await sent;
  assert.equal(calls.find(call => call.url.endsWith('/settle')).body.status, 'rejected');
  assert.deepEqual(ran, []);
  assert.deepEqual((await $.held.get()).value, []);
});

test('a command never overtakes the prompt held ahead of it as that one is taken', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  const events = [];
  try {
    harness.$.prompt.submit = async ({ text }) => { events.push(text); return { text }; };
    const listed = deferred();
    harness.$.command = { list: () => listed.promise, run: async ({ command }) => { events.push(`/${command}`); return { text: '' }; } };
    const other = await entering(harness);
    harness.poll({ id: '1'.repeat(32), session_id: 'session', op: 'submit', text: 'first' });
    await harness.settled.promise; await settle();
    harness.poll({ id: '2'.repeat(32), session_id: 'session', op: 'submit', text: '/compact' });
    await settle(); await settle();
    void other.enter({ drop: 'refused' });
    listed.resolve([{ name: 'compact' }]);
    for (let i = 0; i < 6; i++) await settle();
    assert.deepEqual(events, ['first', '/compact']);
  } finally { await harness.close(); }
});

test('a prompt held as the ones before it are taken is held all the same, and goes after them', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  const submitted = [];
  try {
    harness.$.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
    const other = await entering(harness);
    harness.poll({ id: '1'.repeat(32), session_id: 'session', op: 'submit', text: 'first' });
    await harness.settled.promise; await settle();
    const get = harness.$.state.get;
    const gate = deferred();
    let reads = 0;
    harness.$.state.get = async ref => { const read = await get(ref); if (ref.key === 'held' && ++reads === 1) await gate.promise; return read; };
    harness.poll({ id: '2'.repeat(32), session_id: 'session', op: 'submit', text: 'second' });
    await settle(); await settle();
    void other.enter({ drop: 'refused' });
    for (let i = 0; i < 4; i++) await settle();
    gate.resolve();
    for (let i = 0; i < 4; i++) await settle();
    assert.deepEqual(harness.settles.map(({ status }) => status), ['accepted', 'accepted']);
    assert.deepEqual(submitted, ['first', 'second']);
  } finally { await harness.close(); }
});

test('a prompt that ends entering as the session gets its name strands nothing', { timeout: 4000 }, async () => {
  // At every step after the naming looked whether it may send.
  for (let gap = 0; gap < 12; gap++) {
    const { bridge, $ } = fixture();
    const submitted = [];
    $.held = heldStore();
    $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
    $.session.turns = async () => 0;
    $.model = { complete: async () => ({ isAnswered: true, text: 'Title' }) };
    $.command = { run: async () => { bridge.activePrompts++; bridge.state = 'running'; return {}; } };
    const flush = bridge.flushHeld.bind(bridge);
    let first = true;
    bridge.flushHeld = api => {
      const flushed = flush(api);
      if (first) {
        first = false;
        void (async () => {
          for (let i = 0; i < gap; i++) await null;
          bridge.activePrompts--;
          if (!bridge.naming) void bridge.flushHeld(api);
        })();
      }
      return flushed;
    };
    await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Done' }, bridge.socket);
    for (let i = 0; i < 4; i++) await settle();
    assert.deepEqual(submitted, ['Done'], `gap ${gap}`);
  }
});

const submit = (n, text, more = {}) => ({ id: String(n).repeat(32), session_id: 'session', op: 'submit', text, ...more });
// A turn come and gone: Claude idle, as a real session starts.
const idle = async harness => {
  await harness.invoke('turn.start', { turnId: 'before', text: 'before' }, async () => ({ turnId: 'before' }));
  await harness.invoke('turn.complete', { turnId: 'before', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
};
const steps = async () => { for (let i = 0; i < 6; i++) await settle(); };

test('a prompt being held as the conversation is cleared never lands in the next one', { timeout: 4000 }, async () => {
  let session = 'session';
  const harness = await nativeHookHarness({ sessionId: async () => session });
  const submitted = [];
  try {
    harness.$.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
    await harness.invoke('turn.start', { turnId: 'turn', text: 'first' }, async () => ({ turnId: 'turn' }));
    harness.store.set('held', { value: [], version: 7 });
    const get = harness.$.state.get;
    const gate = deferred();
    let reads = 0;
    harness.$.state.get = async ref => { const read = await get(ref); if (ref.key === 'held' && ++reads === 1) await gate.promise; return read; };
    harness.poll(submit(1, 'for the old conversation'));
    await steps();
    // Claude starts its session state over with the new conversation.
    await harness.invoke('session.end', { reason: 'clear', sessionId: 'session' }, async () => { session = 'fresh'; harness.store.clear(); return {}; });
    gate.resolve();
    await steps();
    assert.deepEqual(harness.store.get('held')?.value ?? [], []);
    await harness.invoke('turn.start', { turnId: 'next', text: 'new' }, async () => ({ turnId: 'next' }));
    await harness.invoke('turn.complete', { turnId: 'next', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    await steps();
    assert.deepEqual(submitted, []);
  } finally { await harness.close(); }
});

// Claude's own queue, as `/clear` typed during a turn stands in it before what the Mod gives at the turn's end.
const clearedMidTurn = async (commands = []) => {
  let session = 'session';
  const harness = await nativeHookHarness({ sessionId: async () => session });
  const queue = [];
  const ran = [];
  const enters = (event, e, run) => new Promise((resolve, reject) => {
    queue.push(() => harness.invoke(event, { ...e, origin: { kind: 'plugin', name: 'vendetta', asUser: true } },
      async () => { ran.push([session, run]); return { text: '' }; }).then(resolve, reject));
  });
  harness.$.prompt.submit = ({ text }) => enters('prompt.submit', { text }, text);
  harness.$.command = { list: async () => commands.map(name => ({ name })), run: ({ command, args }) => enters('command.run', { command, args }, `/${command}`) };
  return {
    ...harness, queue, ran, invoke: harness.invoke,
    fates: () => harness.deliveries.map(({ id, state, session_id }) => [id[0], state, session_id]),
    async starts(turnId) { await harness.invoke('turn.start', { turnId, text: turnId }, async () => ({ turnId })); },
    async ends(turnId) { await harness.invoke('turn.complete', { turnId, reason: 'end_turn', isAborted: false }, async () => ({ text: '' })); await steps(); },
    async clears() {
      await harness.invoke('session.end', { reason: 'clear', sessionId: 'session' }, async () => { session = 'fresh'; harness.store.clear(); return {}; });
      await harness.invoke('session.start', { cwd: '/project', isInteractive: true, surface: 'terminal' }, async () => ({ cwd: '/project' }));
      await steps();
    },
    async drains() { while (queue.length) { await queue.shift()(); await steps(); } },
  };
};

test('a held prompt Claude queued behind /clear never runs in the next conversation, and is dropped', { timeout: 4000 }, async () => {
  const claude = await clearedMidTurn();
  try {
    await claude.starts('turn');
    claude.poll(submit(1, 'for the old conversation'));
    await steps();
    await claude.ends('turn');
    assert.equal(claude.queue.length, 1);
    await claude.clears();
    await claude.drains();
    assert.deepEqual(claude.ran, []);
    assert.deepEqual(claude.fates().map(([id, state]) => [id, state]), [['1', 'dropped']]);
    // The next conversation takes the same words as its own, and is not taken to be at work.
    assert.notEqual(claude.states.at(-1).state, 'running');
    await claude.starts('next');
    claude.poll({ ...submit(2, 'for the old conversation'), session_id: 'fresh' });
    await steps();
    await claude.ends('next');
    await claude.drains();
    assert.deepEqual(claude.ran, [['fresh', 'for the old conversation']]);
    assert.deepEqual(claude.fates().at(-1), ['2', 'read', 'fresh']);
  } finally { await claude.close(); }
});

test('a held command Claude queued behind /clear never runs there, and what was held behind it is dropped with it', { timeout: 4000 }, async () => {
  const claude = await clearedMidTurn(['compact']);
  try {
    await claude.starts('turn');
    claude.poll(submit(1, '/compact'));
    await steps();
    claude.poll(submit(2, 'after it'));
    await steps();
    await claude.ends('turn');
    assert.equal(claude.queue.length, 1);
    await claude.clears();
    // Told while the helper still knows the conversation it was for.
    assert.deepEqual(claude.fates(), [['2', 'dropped', 'session']]);
    await claude.drains();
    assert.deepEqual(claude.ran, []);
    assert.deepEqual(claude.fates(), [['2', 'dropped', 'session'], ['1', 'dropped', 'fresh']]);
  } finally { await claude.close(); }
});

test('held prompts taken as the conversation is cleared are never given to Claude', { timeout: 4000 }, async () => {
  const claude = await clearedMidTurn();
  try {
    await claude.starts('turn');
    claude.poll(submit(1, 'for the old conversation'));
    await steps();
    const set = claude.$.state.set;
    const gate = deferred();
    claude.$.state.set = async (ref, ...rest) => { const wrote = await set(ref, ...rest); if (ref.key === 'held') await gate.promise; return wrote; };
    void claude.ends('turn');
    await steps();
    await claude.clears();
    gate.resolve();
    await steps();
    assert.deepEqual(claude.queue, []);
    assert.deepEqual(claude.fates().map(([id, state]) => [id, state]), [['1', 'dropped']]);
  } finally { await claude.close(); }
});

test('a prompt sent as a held one enters is held behind it, and more are taken during its turn', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  const submitted = [];
  const entries = [];
  try {
    // Claude may raise no hook of the Mod's for the Mod's own prompt.
    harness.$.prompt.submit = ({ text }) => { submitted.push(text); entries.push(deferred()); return entries.at(-1).promise; };
    await idle(harness);
    const other = await entering(harness);
    harness.poll(submit(1, 'one'));
    await steps();
    await other.enter({ drop: 'refused' });
    await steps();
    assert.equal(harness.states.at(-1).state, 'running');
    harness.poll(submit(2, 'two'));
    await steps();
    assert.deepEqual(submitted, ['one']);
    await harness.invoke('turn.start', { turnId: 'turn', text: 'one' }, async () => ({ turnId: 'turn' }));
    entries[0].resolve({ text: 'one' });
    await steps();
    assert.equal(harness.states.at(-1).can_submit, true);
    harness.poll(submit(3, 'three'));
    await steps();
    assert.deepEqual(harness.settles.map(({ status }) => status), ['accepted', 'accepted', 'accepted']);
    assert.deepEqual(harness.store.get('held').value.map(({ text }) => text), ['two', 'three']);
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    await steps();
    assert.deepEqual(submitted, ['one', 'two\n\nthree']);
    for (const entry of entries) entry.resolve({ text: '' });
  } finally { await harness.close(); }
});

test('a prompt held behind a held one Claude refuses still goes', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  const submitted = [];
  const first = deferred();
  try {
    harness.$.prompt.submit = async ({ text }) => { submitted.push(text); return text === 'one' ? first.promise : { text }; };
    await idle(harness);
    const other = await entering(harness);
    harness.poll(submit(1, 'one'));
    await steps();
    await other.enter({ drop: 'refused' });
    await steps();
    harness.poll(submit(2, 'two'));
    await steps();
    first.resolve({ drop: 'refused' });
    await steps();
    assert.deepEqual(submitted, ['one', 'two']);
    assert.deepEqual(harness.deliveries.map(({ id, state }) => [id[0], state]), [['1', 'dropped'], ['2', 'read']]);
  } finally { await harness.close(); }
});

test('what needs Claude idle is refused while held prompts are on their way', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  const entry = deferred();
  try {
    harness.$.prompt.submit = () => entry.promise;
    await harness.invoke('turn.start', { turnId: 'turn', text: 'first' }, async () => ({ turnId: 'turn' }));
    harness.poll(submit(1, 'one'));
    await steps();
    const get = harness.$.state.get;
    const gate = deferred();
    harness.$.state.get = async ref => { if (ref.key === 'held') await gate.promise; return get(ref); };
    void harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    await steps();
    harness.poll(submit(2, 'scheduled', { require_idle: true }));
    await steps();
    gate.resolve();
    await steps();
    assert.equal(harness.settles.at(-1).status, 'rejected');
    entry.resolve({ text: 'one' });
    await steps();
  } finally { await harness.close(); }
});

test('a command never overtakes one held behind prompts on their way', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  const events = [];
  let gate = null;
  try {
    harness.$.prompt.submit = async ({ text }) => { events.push(text); return { text }; };
    harness.$.command = {
      list: async () => { if (gate) await gate.promise; return [{ name: 'c1' }, { name: 'c2' }]; },
      run: async ({ command }) => { events.push(`/${command}`); return { text: '' }; },
    };
    await harness.invoke('turn.start', { turnId: 'turn', text: 'x' }, async () => ({ turnId: 'turn' }));
    harness.poll(submit(1, 'first'));
    await steps();
    harness.poll(submit(2, '/c1'));
    await steps();
    gate = deferred();
    harness.poll(submit(3, '/c2'));
    await steps();
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    gate.resolve();
    await steps();
    await harness.invoke('turn.start', { turnId: 'own', text: 'first' }, async () => ({ turnId: 'own' }));
    await harness.invoke('turn.complete', { turnId: 'own', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    await steps();
    assert.deepEqual(events, ['first', '/c1', '/c2']);
  } finally { await harness.close(); }
});

test('held prompts Claude refuses as the turn ends, as after Escape, are dropped, never sent again', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    let submitted = 0;
    harness.$.prompt.submit = async () => { submitted++; return { drop: 'Escape' }; };
    await harness.invoke('turn.start', { turnId: 'turn', text: 'first' }, async () => ({ turnId: 'turn' }));
    harness.store.set('held', { value: [held(4, 'four')], version: 1 });
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'aborted', isAborted: true }, async () => ({ text: '' }));
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(submitted, 1);
    assert.deepEqual(harness.deliveries.map(({ id, state }) => [id[0], state]), [['4', 'dropped']]);
    assert.deepEqual(harness.store.get('held').value, []);
  } finally { await harness.close(); }
});

test('a slash command sent mid-turn is held, takes no tool result, and runs once as the turn ends', async () => {
  const { bridge, $, calls } = fixture();
  bridge.state = 'running'; bridge.currentTurn = 'turn';
  const runs = []; const submitted = [];
  const run = deferred();
  $.held = heldStore();
  $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
  $.command = { list: async () => [{ name: 'probe' }, { name: 'model' }], run: input => { runs.push(input); return run.promise; } };
  await bridge.dispatch($, { id, session_id: 'session', op: 'submit', text: '/probe now', require_idle: false }, bridge.socket);
  // Accepted at once as waiting, and the session takes more input meanwhile.
  const settle = calls.find(c => c.url.endsWith('/settle')).body;
  assert.deepEqual([settle.status, settle.delivery], ['accepted', 'waiting']);
  assert.equal(bridge.pending, null);
  assert.equal(bridge.canSubmit(), true);
  assert.deepEqual(runs, []);
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'also this', require_idle: false }, bridge.socket);
  assert.deepEqual((await $.held.get()).value.map(({ text }) => text), ['/probe now', 'also this']);
  // A tool result takes the prompt, never the command.
  const row = { message: { content: [{ type: 'tool_result', tool_use_id: 'bash', content: 'ok' }] } };
  const joined = await bridge.deliverHeld($, row, async e => e);
  assert.equal(joined.message.content.length, 2);
  assert.match(joined.message.content[1].text, /also this/);
  assert.deepEqual((await $.held.get()).value.map(({ text }) => text), ['/probe now']);
  // The turn ends: the command runs, once, and is read once it has.
  bridge.turnEnded({ turnId: 'turn', reason: 'end_turn' });
  await bridge.completeTurn($, { turnId: 'turn', reason: 'end_turn' }, bridge.epoch);
  await bridge.flushHeld($);
  await bridge.flushHeld($);
  assert.deepEqual(runs, [{ command: 'probe', args: 'now' }]);
  assert.deepEqual(submitted, []);
  assert.deepEqual((await $.held.get()).value, []);
  const deliveries = () => calls.filter(c => c.url.endsWith('/delivery')).map(c => [c.body.id, c.body.state]);
  assert.deepEqual(deliveries().filter(([which]) => which === id), []);
  run.resolve({ context: [] });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(deliveries().filter(([which]) => which === id), [[id, 'read']]);
});

// Held prompts and commands, and a turn's start and end as register.js tells them.
const queued = async texts => {
  const { bridge, $, calls } = fixture();
  const order = [], submissions = [], models = [];
  $.held = heldStore();
  await $.held.set(texts.map((text, i) => held(i + 1, text)), 0);
  $.prompt.submit = ({ text }) => { order.push(text); const entered = deferred(); submissions.push({ ...entered, text }); return entered.promise; };
  $.command = { run: input => {
    order.push(`/${input.command}`);
    if (input.command === 'probe') return Promise.reject(new Error('refused'));
    const run = deferred(); models.push(run); return run.promise;
  } };
  const settled = async () => { for (let i = 0; i < 5; i++) await settle(); };
  const starts = turnId => { bridge.state = 'running'; bridge.currentTurn = turnId; bridge.loopStarted(); };
  const ends = async turnId => { bridge.turnOver = turnId; bridge.state = 'idle'; await bridge.completeTurn($, { turnId }, bridge.epoch); await bridge.flushHeld($); await settled(); };
  const send = text => bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text, require_idle: false }, bridge.socket);
  const left = async () => (await $.held.get()).value.map(({ text }) => text);
  const fates = state => calls.filter(c => c.url.endsWith('/delivery') && c.body.state === state).map(c => c.body.id[0]);
  await bridge.flushHeld($);
  return { bridge, $, order, submissions, models, settled, starts, ends, send, left, fates };
};

test('held prompts and commands run in the order they came, a command once the turn of the prompts ahead of it ends', async () => {
  const q = await queued(['one', 'two', '/model opus', 'four', '/probe']);
  assert.deepEqual(q.order, ['one\n\ntwo']);
  // What comes before that turn starts, or a flush, takes nothing past the command.
  await q.send('five');
  q.submissions[0].resolve({ text: 'one\n\ntwo' });
  await q.settled();
  await q.bridge.flushHeld(q.$);
  assert.deepEqual(q.order, ['one\n\ntwo']);
  assert.deepEqual(q.fates('read'), ['1', '2']);
  q.starts('turn');
  await q.bridge.flushHeld(q.$);
  assert.deepEqual(q.order, ['one\n\ntwo']);
  assert.deepEqual(await q.left(), ['/model opus', 'four', '/probe', 'five']);
  await q.ends('turn');
  // One command at a time: what is behind it stays held until it has run.
  await q.bridge.flushHeld(q.$);
  assert.deepEqual(q.order, ['one\n\ntwo', '/model']);
  q.models[0].resolve({ text: '' });
  await q.settled();
  assert.deepEqual(q.order, ['one\n\ntwo', '/model', 'four']);
  q.submissions[1].resolve({ text: 'four' });
  q.starts('next');
  await q.settled();
  await q.ends('next');
  // A refused command is dropped, and what is behind it goes.
  assert.deepEqual(q.order, ['one\n\ntwo', '/model', 'four', '/probe', 'five']);
  assert.deepEqual(q.fates('dropped'), ['5']);
});

test('a command behind held prompts Claude takes none of runs at once', async () => {
  for (const outcome of [{ drop: 'Escape' }, {}, null]) {
    const q = await queued(['one', '/model opus']);
    if (outcome) q.submissions[0].resolve(outcome);
    else q.submissions[0].reject(new Error('refused'));
    await q.settled();
    assert.deepEqual(q.order, ['one', '/model']);
    assert.deepEqual(q.fates('dropped'), outcome?.drop ? ['1'] : []);
  }
});

test('a command behind held prompts waits for their own turn, not one typed before them; a new conversation waits for none', async () => {
  const q = await queued(['one', '/model opus']);
  // A prompt typed in the terminal runs first.
  q.starts('typed');
  // Claude reads the held one as that turn ends, before its end is told here.
  q.bridge.turnOver = 'typed';
  q.submissions[0].resolve({ text: 'one' });
  await q.settled();
  await q.ends('typed');
  assert.deepEqual(q.order, ['one']);
  q.starts('own');
  await q.ends('own');
  assert.deepEqual(q.order, ['one', '/model']);
  // The turn started before the reading was told.
  const early = await queued(['one', '/model opus']);
  early.starts('own');
  early.submissions[0].resolve({ text: 'one' });
  await early.settled();
  assert.deepEqual(early.order, ['one']);
  await early.ends('own');
  assert.deepEqual(early.order, ['one', '/model']);
  const left = await queued(['one', '/model opus']);
  left.bridge.invalidate();
  await left.bridge.flushHeld(left.$);
  await left.settled();
  assert.deepEqual(left.order, ['one', '/model']);
});

test('the owner withdraws a held prompt: it leaves the band, never joins or runs, and is cancelled', async () => {
  const { bridge, $, calls } = fixture();
  bridge.state = 'running'; bridge.currentTurn = 'turn';
  $.held = heldStore();
  const submitted = [];
  $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
  await $.held.set([held(1, 'keep this'), held(2, 'never mind')], 0);
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'withdraw', prompt: '2'.repeat(32) }, bridge.socket);
  const settle = calls.filter(c => c.url.endsWith('/settle')).at(-1).body;
  assert.equal(settle.status, 'accepted');
  assert.equal(bridge.pending, null);
  assert.deepEqual((await $.held.get()).value.map(({ text }) => text), ['keep this']);
  const fates = () => calls.filter(c => c.url.endsWith('/delivery')).map(c => [c.body.id[0], c.body.state]);
  assert.deepEqual(fates(), [['2', 'cancelled']]);
  // The rest still goes, the withdrawn one never.
  const row = { message: { content: [{ type: 'tool_result', tool_use_id: 'bash', content: 'ok' }] } };
  const joined = await bridge.deliverHeld($, row, async e => e);
  assert.deepEqual(joined.message.content.slice(1).map(({ text }) => text), [ours('keep this')]);
  bridge.turnEnded({ turnId: 'turn', reason: 'end_turn' });
  await bridge.flushHeld($);
  assert.deepEqual(submitted, []);
});

test('the owner withdraws a held slash command before the turn ends: it never runs', async () => {
  const { bridge, $, calls } = fixture();
  bridge.state = 'running'; bridge.currentTurn = 'turn';
  $.held = heldStore();
  const runs = [];
  $.command = { list: async () => [{ name: 'probe' }], run: async input => { runs.push(input); return {}; } };
  await bridge.dispatch($, { id, session_id: 'session', op: 'submit', text: '/probe now', require_idle: false }, bridge.socket);
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'withdraw', prompt: id }, bridge.socket);
  assert.equal(calls.filter(c => c.url.endsWith('/settle')).at(-1).body.status, 'accepted');
  bridge.turnEnded({ turnId: 'turn', reason: 'end_turn' });
  await bridge.flushHeld($);
  assert.deepEqual(runs, []);
  assert.deepEqual(calls.filter(c => c.url.endsWith('/delivery')).map(c => [c.body.id, c.body.state]), [[id, 'cancelled']]);
});

test('a prompt no longer held is never withdrawn: once joined, or not a held id, it is refused', async () => {
  const { bridge, $, calls } = fixture();
  bridge.state = 'running'; bridge.currentTurn = 'turn';
  $.held = heldStore();
  await $.held.set([held(3, 'already going')], 0);
  const row = { message: { content: [{ type: 'tool_result', tool_use_id: 'bash', content: 'ok' }] } };
  await bridge.deliverHeld($, row, async e => e);
  for (const prompt of ['3'.repeat(32), 'not-an-id']) {
    await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'withdraw', prompt }, bridge.socket);
    assert.equal(calls.filter(c => c.url.endsWith('/settle')).at(-1).body.status, 'rejected');
  }
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls.filter(c => c.url.endsWith('/delivery')).map(c => c.body.state), ['read']);
});

test('a withdraw racing the turn end has the prompt only if its write wins; the loser changes nothing', async () => {
  const { bridge, $, calls } = fixture();
  $.held = heldStore();
  await $.held.set([held(4, 'raced')], 0);
  const submitted = [];
  $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
  // The flush reads, then the withdraw takes it first: the flush's write fails, it reads again and finds none.
  const real = $.held.get;
  let first = true;
  $.held.get = async () => {
    const read = await real();
    if (first) {
      first = false;
      await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'withdraw', prompt: '4'.repeat(32) }, bridge.socket);
    }
    return read;
  };
  await bridge.flushHeld($);
  assert.deepEqual(submitted, []);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls.filter(c => c.url.endsWith('/delivery')).map(c => c.body.state), ['cancelled']);
});

test('a composer drawn while the session starts reads idle once it has, with no frame after', { timeout: 2000 }, async () => {
  const frame = props => invoke => invoke('ui.render', { surface: 'terminal', props: { hasSurvey: false, isWorking: false, view: {}, ...props } },
    async () => null, { component: 'AbovePrompt' });
  const harness = await nativeHookHarness({ starting: frame({}) });
  try {
    assert.equal((await harness.stateWhere(state => state.state === 'idle')).can_submit, true);
  } finally { await harness.close(); }
  // A working frame proves nothing.
  const working = await nativeHookHarness({ starting: frame({ isWorking: true }) });
  try {
    working.heartbeat();
    await new Promise(resolve => setImmediate(resolve));
    assert.equal(working.states.at(-1).state, 'unknown');
  } finally { await working.close(); }
});

// Claude's message box: `fill` as Claude answers it, `refusal` while something covers it.
const composerBox = (text = '', cursor = text.length) => {
  const box = { text, cursor, refusal: null };
  return { box, prompt: {
    submit: async () => ({ drop: 'stopped' }),
    read: async () => ({ text: box.text, cursor: box.cursor }),
    fill: async ({ text, mode = 'replace', cursor }) => {
      if (box.refusal) return { isFilled: false, refusal: box.refusal, text: box.text, cursor: box.cursor };
      box.text = mode === 'append' ? box.text + text : text;
      box.cursor = cursor ?? box.text.length;
      return { isFilled: true, text: box.text, cursor: box.cursor };
    },
  } };
};
const typing = (n, text) => submit(n, text, { op: 'type' });

test('after Escape the owner\'s message stands in Claude\'s prompt until it is entered, then the draft is back', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  const { $, settles, deliveries } = harness;
  const { box, prompt } = composerBox('half a thought', 4);
  $.prompt = prompt;
  $.command = { list: async () => [{ name: 'compact' }], run: async () => ({}) };
  const type = async (n, text) => {
    harness.poll(typing(n, text));
    for (let i = 0; i < 100 && settles.at(-1)?.id !== String(n).repeat(32); i++) await settle();
    return settles.at(-1).status;
  };
  const composer = { kind: 'composer' };
  const enter = async (text, origin = composer) => {
    box.text = ''; box.cursor = 0;
    await harness.invoke('prompt.submit', { text, origin }, async e => ({ text: e.text }));
    for (let i = 0; i < 5; i++) await settle();
  };
  const escape = () => harness.invoke('session.stop', { isTurnRunning: false }, async e => e);
  try {
    await idle(harness);
    assert.equal(await type(1, 'go on'), 'rejected', 'nothing was stopped');
    await escape();
    assert.equal(await type(2, ' go on\nwith @src '), 'accepted');
    assert.equal(settles.at(-1).delivery, 'waiting');
    assert.deepEqual([box.text, box.cursor], ['go on\nwith @src', 0]);
    assert.equal(await type(3, 'another'), 'rejected', 'one at a time');
    await enter('go on\nwith @src');
    assert.deepEqual([box.text, box.cursor], ['half a thought', 4]);
    assert.deepEqual(deliveries.map(({ id, state }) => [id[0], state]), [['2', 'read']]);
    assert.ok(harness.pauses.filter(pause => pause.ms === 30000).every(pause => !pause.live));
    await stores(harness, promptRow('typed', 'go on\nwith @src', composer));
    assert.deepEqual(harness.rows, [{ v: 1, session_id: 'session', row: 'typed', prompts: [{ id: '2'.repeat(32), part: 0 }] }]);
    // The stop is over: what comes next goes as ever.
    await idle(harness);
    assert.equal(await type(4, 'more'), 'rejected');
    // One another hook drops is no row, though its words are typed again.
    await escape();
    assert.equal(await type(6, 'dropped once'), 'accepted');
    box.text = '';
    await harness.invoke('prompt.submit', { text: 'dropped once', origin: composer }, async () => ({ drop: 'blocked' }));
    for (let i = 0; i < 5; i++) await settle();
    await stores(harness, promptRow('later', 'dropped once', composer));
    assert.equal(harness.rows.length, 1);
    // A command, and the prompt Escape put back, sent again: no draft of anyone's.
    await escape();
    box.text = '/compact';
    assert.equal(await type(5, '/compact'), 'accepted');
    assert.equal(box.text, '/compact');
    box.text = '';
    await harness.invoke('command.run', { command: 'compact', args: '', origin: composer }, async () => ({}));
    await settle();
    assert.equal(box.text, '');
    assert.deepEqual(deliveries.at(-1).id[0], '5');
  } finally { await harness.close(); }
});

test('a message Claude\'s prompt cannot take whole, or as a message, leaves the prompt as it was', async () => {
  const typed = async (text, { draft = 'draft', change = () => {} } = {}) => {
    const { bridge, $, calls } = fixture();
    const { box, prompt } = composerBox(draft);
    Object.assign($, { prompt, clock: { after: () => ({ cancel() {} }) } });
    bridge.stopped = true;
    change({ box, prompt, bridge });
    await bridge.dispatch($, typing(1, text), bridge.socket);
    assert.equal(box.text, draft, text);
    assert.equal(bridge.typing, null, text);
    return calls.findLast(c => c.url.endsWith('/settle')).body.status;
  };
  assert.equal(await typed('!rm -rf build'), 'stopped');
  assert.equal(await typed('/model opus'), 'stopped');
  assert.equal(await typed('/clear'), 'rejected');
  assert.equal(await typed('/config'), 'rejected');
  assert.equal(await typed('hello', { draft: 'see [Image #1]' }), 'stopped');
  assert.equal(await typed('hello', { change: ({ box }) => { box.refusal = 'dialog'; } }), 'terminal');
  assert.equal(await typed('hello', { change: ({ prompt, box }) => {
    const { fill } = prompt;
    prompt.fill = async input => { const put = await fill(input); if (input.text !== 'draft') { box.text = 'cut'; put.text = 'cut'; } return put; };
    prompt.read = async () => ({ text: box.text === 'cut' ? 'hello' : box.text, cursor: 0 });
  } }), 'stopped');
  assert.equal(await typed('hello', { change: ({ bridge }) => { bridge.state = 'running'; bridge.currentTurn = 'turn'; } }), 'rejected');
  // Not read, nothing was put there; what a failed call put there is not known.
  assert.equal(await typed('hello', { change: ({ prompt }) => { prompt.read = async () => { throw Error('lost'); }; } }), 'stopped');
  const { bridge, $, calls } = fixture();
  const { prompt } = composerBox('');
  prompt.fill = async () => { throw Error('lost'); };
  Object.assign($, { prompt, clock: { after: () => ({ cancel() {} }) } });
  bridge.stopped = true;
  await bridge.dispatch($, typing(1, 'hello'), bridge.socket);
  assert.equal(calls.findLast(c => c.url.endsWith('/settle')).body.status, 'uncertain');
});

test('a message not entered is taken back out: by the worker, or by itself; one entered never is', async () => {
  const start = async (text = 'hello') => {
    const f = fixture();
    const { box, prompt } = composerBox('draft', 2);
    const timers = [];
    Object.assign(f.$, { prompt, clock: { after: (ms, fn) => { timers.push(fn); return { cancel() {} }; } }, held: heldStore() });
    f.bridge.stopped = true;
    await f.bridge.dispatch(f.$, typing(1, text), f.bridge.socket);
    const said = path => f.calls.findLast(c => c.url.endsWith(path))?.body;
    const withdraw = async () => {
      await f.bridge.dispatch(f.$, submit(2, '', { op: 'withdraw', prompt: '1'.repeat(32) }), f.bridge.socket);
      return said('/settle').status;
    };
    return { ...f, box, timers, said, withdraw };
  };
  const back = await start();
  assert.equal(back.box.text, 'hello');
  assert.equal(await back.withdraw(), 'accepted');
  assert.deepEqual([back.box.text, back.box.cursor], ['draft', 2]);
  const late = await start();
  late.timers[0]();
  for (let i = 0; i < 5; i++) await settle();
  assert.deepEqual([late.box.text, late.said('/delivery').state], ['draft', 'dropped']);
  // Enter took it, and Claude has not said so yet.
  const entered = await start();
  entered.box.text = '';
  assert.equal(await entered.withdraw(), 'rejected');
  const typed = entered.bridge.takeTyped({ text: 'hello', origin: { kind: 'composer' } });
  // The owner typed on meanwhile: the draft goes after it.
  entered.box.text = 'also';
  await entered.bridge.typedOver(entered.$, typed, 'read');
  assert.equal(entered.box.text, 'also\ndraft');
  // A panel over the prompt: put back once it is gone.
  const covered = await start();
  covered.box.text = '';
  covered.box.refusal = 'dialog';
  await covered.bridge.typedOver(covered.$, covered.bridge.takeTyped({ text: 'hello', origin: { kind: 'composer' } }), 'read');
  assert.equal(covered.box.text, '');
  covered.box.refusal = null;
  await covered.bridge.restoreDraft(covered.$);
  assert.equal(covered.box.text, 'draft');
  // The owner typed beside it: said before Enter, and kept as the message is taken out.
  const asked = async f => {
    await f.bridge.dispatch(f.$, submit(3, '', { op: 'alone', prompt: '1'.repeat(32) }), f.bridge.socket);
    return f.said('/settle').status;
  };
  const beside = await start();
  const alone = () => asked(beside);
  assert.equal(await alone(), 'accepted');
  Object.assign(beside.box, { text: 'xhello', cursor: 1 });
  assert.equal(await alone(), 'rejected');
  assert.equal(await beside.withdraw(), 'accepted');
  assert.deepEqual([beside.box.text, beside.box.cursor], ['drxaft', 3]);
  assert.equal(await alone(), 'rejected', 'taken out');
  // Their key went with it: Claude has the message, and it is told so.
  const joined = await start();
  assert.equal(await asked(joined), 'accepted');
  joined.box.text = '';
  const both = joined.bridge.takeTyped({ text: 'xhello', origin: { kind: 'composer' } });
  await joined.bridge.typedOver(joined.$, both, 'read');
  assert.deepEqual([joined.box.text, joined.said('/delivery').state], ['draft', 'read']);
  assert.equal(await joined.withdraw(), 'rejected');
  // The owner's own prompt with the message's letters in it, sent before Enter was due, is not it;
  // nor is any once the box no longer held it.
  const cleared = await start('y');
  cleared.box.text = '';
  assert.equal(cleared.bridge.takeTyped({ text: 'yes', origin: { kind: 'composer' } }), null);
  assert.equal(await asked(cleared), 'rejected');
  assert.equal(cleared.bridge.takeTyped({ text: 'y', origin: { kind: 'composer' } }), null);
  assert.equal(await cleared.withdraw(), 'rejected');
  assert.deepEqual([cleared.box.text, cleared.said('/delivery')], ['draft', undefined]);
  // Their letters may be the message's own: what stands last is it.
  const same = await start('y');
  Object.assign(same.box, { text: 'yesy', cursor: 3 });
  assert.equal(await same.withdraw(), 'accepted');
  assert.deepEqual([same.box.text, same.box.cursor], ['dryesaft', 5]);
  // A word added and sent before Enter was due: the message went with it. Not once an edit reached into it.
  const edit = (f, start, end, inputText) => {
    const e = { text: f.box.text, cursor: f.box.cursor, start, end, inputText };
    Object.assign(f.box, { text: e.text.slice(0, start) + inputText + e.text.slice(end), cursor: start + inputText.length });
    return f.bridge.edited(f.$, e, f.box.text);
  };
  for (const [edits, sent] of [
    [[[0, 0, 'so '], [8, 8, ' there']], 'so hello there'],
    [[[0, 0, 'sso '], [0, 1, '']], 'so hello'],
    [[[4, 5, '']], null],
    [[[0, 5, ''], [0, 0, 'hello you']], null],
  ]) {
    const added = await start();
    for (const [from, to, text] of edits) await edit(added, from, to, text);
    const { text } = added.box;
    added.box.text = '';
    const taken = added.bridge.takeTyped({ text, origin: { kind: 'composer' } });
    assert.equal(taken?.entered ?? null, sent, text);
    if (!taken) continue;
    await added.bridge.typedOver(added.$, taken, 'read');
    assert.deepEqual([added.box.text, added.said('/delivery').state], ['draft', 'read']);
  }
  // Entered while it is taken out: Claude's word stands, and the draft is there once.
  const raced = await start();
  const { fill } = raced.$.prompt;
  raced.$.prompt.fill = async input => {
    raced.$.prompt.fill = fill;
    const taken = raced.bridge.takeTyped({ text: 'hello', origin: { kind: 'composer' } });
    const put = await fill(input);
    await raced.bridge.typedOver(raced.$, taken, 'read');
    return put;
  };
  assert.equal(await raced.withdraw(), 'rejected');
  assert.deepEqual([raced.box.text, raced.said('/delivery').state], ['draft', 'read']);
  // Gone from the box with no word from Claude: never said to be dropped.
  const gone = await start();
  gone.box.text = 'something else';
  gone.timers[0]();
  for (let i = 0; i < 5; i++) await settle();
  assert.equal(gone.said('/delivery'), undefined);
  assert.equal(gone.bridge.typing, null);
  // Only what came from the prompt is the owner's message.
  const other = await start();
  assert.equal(other.bridge.takeTyped({ text: 'hello', origin: { kind: 'plugin', name: 'x' } }), null);
  assert.equal(other.bridge.takeTyped({ text: 'something else', origin: { kind: 'composer' } }), null);
});

test('a message sent again and again while the owner types leaves their words as typed', async () => {
  const words = ['please ', 'look at ', 'the login ', 'page before'];
  const { bridge, $, calls } = fixture();
  const { box, prompt } = composerBox();
  const clock = { value: 1_000_000 };
  Object.assign($, { prompt, clock: { now: async () => clock.value, after: () => ({ cancel() {} }) } });
  bridge.stopped = true;
  let n = 0;
  const ask = async (op, more = {}) => {
    await bridge.dispatch($, submit(++n, 'hello', { op, ...more }), bridge.socket);
    return calls.findLast(c => c.url.endsWith('/settle')).body.status;
  };
  const write = text => {
    const e = { text: box.text, cursor: box.cursor, start: box.cursor, end: box.cursor, inputText: text };
    Object.assign(box, { text: e.text.slice(0, e.start) + text + e.text.slice(e.end), cursor: e.start + text.length });
    return bridge.edited($, e, box.text);
  };
  // Each word after a pause, the message in the box by then.
  for (const word of words) {
    clock.value += 5000;
    assert.equal(await ask('type'), 'accepted');
    const command = String(n).repeat(32);
    await write(word);
    assert.equal(await ask('alone', { prompt: command }), 'rejected');
    assert.equal(await ask('withdraw', { prompt: command }), 'accepted');
    n = 0;
  }
  assert.deepEqual([box.text, box.cursor], [words.join(''), words.join('').length]);
  // Typed just now, the box is theirs: nothing is put there.
  const { fill } = prompt;
  prompt.fill = async () => assert.fail('the box was touched');
  await write('.');
  clock.value += 4999;
  assert.equal(await ask('type'), 'busy');
  // So it is where they start as it looks.
  clock.value += 5000;
  const { read } = prompt;
  prompt.read = async () => { prompt.read = read; void write('.'); return read(); };
  assert.equal(await ask('type'), 'busy');
  assert.equal(bridge.typing, null);
  Object.assign(prompt, { fill });
  clock.value += 5000;
  assert.equal(await ask('type'), 'accepted');
  assert.equal(box.text, 'hello');
});

test('what a turn left is kept over a reload in the same process, and a list cut short names no end', async () => {
  let stored = { version: 0 };
  const left = {
    get: async () => stored,
    set: async (value, version) => version === stored.version ? (stored = { value, version: version + 1 }, { isSet: true }) : { isSet: false },
  };
  const instance = (root = '1:2') => {
    const { bridge, $ } = fixture();
    bridge.root = root;
    Object.assign($, { left, clock: { now: async () => 5000.5 } });
    return { bridge, $ };
  };
  const watch = id => ({ id, type: 'monitor' });
  const first = instance();
  await first.bridge.turnLeft(first.$, [watch('m1'), { id: 'child', type: 'subagent' }]);
  const kept = { at: 5000, named: ['m1'] };
  assert.deepEqual(first.bridge.snapshot().left, kept);
  // More than it reports, or one it can't name: the last whole list stands.
  for (const tasks of [Array.from({ length: 65 }, (_, n) => watch(`m${n}`)), [{ type: 'monitor' }]]) {
    await first.bridge.turnLeft(first.$, tasks);
    assert.deepEqual(first.bridge.snapshot().left, kept);
  }
  for (const [root, left] of [['1:2', kept], ['3:4', undefined]]) {
    const next = instance(root);
    await next.bridge.restoreLeft(next.$);
    assert.deepEqual(next.bridge.snapshot().left, left);
  }
});

test('a reload of the Mod keeps Escape\'s stop, in the same session and process alone', async () => {
  let stored = { version: 0 };
  const stop = {
    get: async () => stored,
    set: async (value, version) => version === stored.version ? (stored = { value, version: version + 1 }, { isSet: true }) : { isSet: false },
  };
  const instance = (root = '1:2', more = {}) => {
    const { bridge, $ } = fixture();
    Object.assign(bridge, { root }, more);
    $.stop = stop;
    return { bridge, $ };
  };
  const first = instance();
  await first.bridge.restoreStop(first.$);
  assert.equal(first.bridge.stopped, false);
  first.bridge.stopped = true;
  await first.bridge.rememberStop(first.$);
  for (const [root, more, stopped] of [['3:4', {}, false], ['1:2', { activity: 1 }, false]]) {
    const kept = stored;
    const next = instance(root, more);
    await next.bridge.restoreStop(next.$);
    assert.equal(next.bridge.stopped, stopped, root);
    stored = kept;
  }
  const next = instance();
  await next.bridge.restoreStop(next.$);
  assert.equal(next.bridge.stopped, true);
  next.bridge.typed({ origin: { kind: 'composer' } });
  await next.bridge.rememberStop(next.$);
  const last = instance();
  await last.bridge.restoreStop(last.$);
  assert.equal(last.bridge.stopped, false);
});

// Whoever hears a settlement sends their next message at once, judged by the state the helper holds then.
test('however a message, answer or interrupt ends, the helper holds the state it leaves before it is told', { timeout: 4000 }, async () => {
  globalThis.crypto ??= webcrypto;
  const send = async ({ bridge, $ }, more) => bridge.dispatch($, submit(1, 'hello', more), bridge.socket);
  const running = bridge => { bridge.state = 'running'; bridge.currentTurn = 'turn'; };
  // Claude takes its time: a heartbeat tells the state meanwhile.
  const beat = ({ bridge, $ }) => bridge.publish($, true);
  const drops = f => { f.$.prompt.submit = async () => { await beat(f); return { drop: 'no' }; }; };
  const aborts = f => { f.$.turn = { abort: () => beat(f) }; };
  const question = ({ bridge }) => {
    running(bridge);
    const e = input();
    bridge.tools.set(e.tool_use_id, {});
    const entry = bridge.openQuestion(e);
    entry.wire.id = id;
    entry.visible = true;
    return { e, entry };
  };
  const ways = {
    'a prompt Claude refused': ['rejected', 'idle', async f => { drops(f); await send(f); }],
    'a prompt refused after Escape': ['stopped', 'idle', async f => { f.bridge.stopped = true; drops(f); await send(f); }],
    'a prompt Claude took': ['accepted', 'running', send],
    'a command that ran': ['accepted', 'idle', f => send(f, { text: '/compact' })],
    'a command refused after Escape': ['stopped', 'idle', async f => {
      f.bridge.stopped = true;
      f.$.command.run = async () => { await beat(f); throw new Error('no'); };
      await send(f, { text: '/compact' });
    }],
    'a command Claude does not know': ['accepted', 'running', f => send(f, { text: '/unknown' })],
    'a prompt held': ['accepted', 'running', async f => { running(f.bridge); await send(f); }],
    'a held prompt withdrawn': ['accepted', 'running', async f => {
      running(f.bridge);
      await f.$.held.set([held(2, 'held')], 0);
      await f.bridge.dispatch(f.$, submit(1, '', { op: 'withdraw', prompt: '2'.repeat(32) }), f.bridge.socket);
    }],
    'an interrupt': ['accepted', 'running', async f => {
      running(f.bridge);
      aborts(f);
      await f.bridge.dispatch(f.$, submit(1, '', { op: 'interrupt' }), f.bridge.socket);
    }],
    'an answer': ['accepted', 'running', async f => {
      const { e, entry } = question(f);
      await f.bridge.dispatch(f.$, answer(), f.bridge.socket);
      await beat(f);
      await f.bridge.finishTool(f.$, e, await entry.race.remote, false, f.bridge.epoch);
    }],
    'a question cancelled': ['accepted', 'idle', async f => {
      const { e } = question(f);
      aborts(f);
      await f.bridge.dispatch(f.$, answer({ cancel: true, answers: [] }), f.bridge.socket);
      await f.bridge.finishTool(f.$, e, undefined, true, f.bridge.epoch);
      await f.bridge.completeTurn(f.$, { turnId: 'turn', reason: 'aborted', isAborted: true }, f.bridge.epoch);
    }],
    'a permission dialog answered': ['accepted', 'running', async f => {
      running(f.bridge);
      const command = submit(1, '', { op: 'approve' });
      const entry = { approval: { command, socket: f.bridge.socket } };
      f.bridge.pending = command;
      await beat(f);
      await f.bridge.answered(f.$, entry, false);
    }],
  };
  for (const [way, [status, state, run]] of Object.entries(ways)) {
    const f = fixture();
    const { bridge, $ } = f;
    $.held = heldStore();
    $.clock = { after: () => ({ cancel() {} }) };
    $.command = { list: async () => { await beat(f); return [{ name: 'compact' }]; }, run: async () => { await beat(f); return {}; } };
    $.prompt.submit = async ({ text }) => { await beat(f); return { text }; };
    const { get } = $.held;
    $.held.get = async () => { await beat(f); return get(); };
    bridge.named = 'session';
    let holds = null;
    const told = [];
    $.http.fetch = async (url, init) => {
      const body = JSON.parse(init.body);
      if (url.endsWith('/state')) {
        // The helper has it only once the post is through.
        await settle();
        holds = body;
      } else if (url.endsWith('/settle')) told.push([body.status, holds?.state, holds?.can_submit]);
      return { ok: true, text: '{"v":1,"ok":true}' };
    };
    // As it stood before: told already.
    await bridge.publish($);
    await run(f);
    while (!told.length) await settle();
    assert.deepEqual(told, [[status, state, true]], way);
  }
});

test('a message refused as the conversation is cleared is told so before the new one is', { timeout: 2000 }, async () => {
  const { bridge, $, calls } = fixture();
  bridge.named = 'session';
  $.clock = { after: () => ({ cancel() {} }) };
  $.prompt.submit = async () => {
    bridge.invalidate();
    bridge.session = 'fresh';
    return { drop: 'no' };
  };
  await bridge.dispatch($, submit(1, 'hello'), bridge.socket);
  await bridge.publish($);
  const told = calls.filter(({ url }) => /\/(state|settle)$/.test(url)).map(({ body }) => body.status ?? body.session_id);
  assert.deepEqual([...new Set(told)], ['session', 'rejected', 'fresh']);
});

test('a prompt submitted while idle settles as read', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    harness.$.session.turns = async () => 1;
    harness.$.prompt.submit = async ({ text }) => ({ text });
    await harness.invoke('ui.render', { surface: 'terminal', props: { hasSurvey: false, isWorking: false, view: {} } },
      async () => null, { component: 'AbovePrompt' });
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'look' });
    const settlement = await harness.settled.promise;
    assert.deepEqual([settlement.status, settlement.delivery], ['accepted', 'read']);
  } finally { await harness.close(); }
});

test('the band shows each held prompt as one bounded paragraph, and nothing without one', () => {
  assert.equal(heldBand(undefined), null);
  assert.equal(heldBand([]), null);
  assert.equal(heldBand([held(1, ' \n '), 7, 'text', { id: 'short', text: 'x' }]), null);
  assert.deepEqual(heldBand([held(1, 'also  check\nthe logs')]),
    { prompts: ['also check the logs'], hint: 'Sent from Vendetta · Claude reads it after its current step' });
  const band = heldBand([held(1, 'one'), held(2, 'x'.repeat(600))]);
  assert.equal(band.hint, 'Sent from Vendetta · Claude reads them after its current step');
  assert.equal([...band.prompts[1]].length, 500);
  assert.ok(band.prompts[1].endsWith('…'));
});

test('held prompts show above the prompt from acceptance until they join the turn or run next', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  globalThis.h = (tag, props, ...children) => ({ tag, props, children });
  harness.$.ui = { resolve: () => ({ Box: 'Box', Text: 'Text' }) };
  const words = node => typeof node === 'string' ? node : (node?.children ?? []).map(words).join('');
  const draw = (beneath = null, props = {}) => harness.invoke('ui.render',
    { surface: 'terminal', props: { hasSurvey: false, isWorking: true, view: {}, ...props } },
    async () => beneath, { component: 'AbovePrompt' });
  try {
    assert.equal(await draw(), null);
    await harness.invoke('turn.start', { turnId: 'turn', text: 'first' }, async () => ({ turnId: 'turn' }));
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'also  check\nthe logs' });
    assert.equal((await harness.settled.promise).status, 'accepted');
    assert.equal(words(await draw()), '❯ also check the logsSent from Vendetta · Claude reads it after its current step');
    // Drawn over what the band holds beneath; a survey keeps the band.
    const other = { tag: 'Other', props: null, children: ['theirs'] };
    assert.equal((await draw(other)).children.at(-1), other);
    assert.equal(await draw(other, { hasSurvey: true }), other);
    // Joined to the tool result, it leaves the band.
    await append(harness, toolRow());
    assert.equal(await draw(), null);
    // One still held as the turn ends runs next, and leaves the band too.
    harness.store.set('held', { value: [held(5, 'later')], version: 5 });
    assert.equal(words(await draw()), '❯ laterSent from Vendetta · Claude reads it after its current step');
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    assert.equal(await draw(), null);
  } finally { delete globalThis.h; await harness.close(); }
});

test('holding fails closed when native state is full or refuses the write', async () => {
  for (const [held, set, status] of [
    [Array(16).fill('x'), async () => ({ isSet: true }), 'rejected'],
    [[], async () => ({ isSet: false }), 'rejected'],
    [[], async () => { throw Error('lost'); }, 'uncertain'],
  ]) {
    const { bridge, $, calls } = fixture(); let submitted = 0;
    $.prompt.submit = async () => { submitted++; return { text: 'hello' }; };
    $.held = { get: async () => ({ value: held, version: 1 }), set };
    bridge.state = 'running'; bridge.currentTurn = 'turn';
    await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'hello' }, bridge.socket);
    assert.equal(submitted, 0);
    assert.equal(calls.find(c => c.url.endsWith('/settle')).body.status, status);
  }
});

test('the command list keeps one bounded word per runnable name', () => {
  assert.equal(commandList(null), null);
  const listed = commandList([
    { name: 'compact', description: '  Free up\n context ', source: 'builtin' },
    { name: 'compact', description: 'duplicate', source: 'builtin' },
    { name: 'marketing-skills:copywriting', description: 'd'.repeat(500), source: 'plugin', plugin: 'marketing-skills' },
    { name: 'github:pr (MCP)', description: '', source: 'mcp' },
    { name: '/slash', description: '', source: 'user' },
    { name: 'tab\there', description: '', source: 'user' },
    { name: 'x'.repeat(129), description: '', source: 'user' },
    { name: 'odd', description: '', source: 'other' },
    { name: 'deploy', source: 'user' },
  ]);
  assert.deepEqual(listed.map(c => c.name), ['compact', 'marketing-skills:copywriting', 'deploy']);
  assert.equal(listed[0].description, 'Free up context');
  assert.equal([...listed[1].description].length, 240);
  assert.ok(listed[1].description.endsWith('\u2026'));
  assert.equal(listed[2].description, '');
  assert.deepEqual(Object.keys(listed[1]), ['name', 'description', 'source']);
  const many = commandList(Array.from({ length: 600 }, (_, i) => ({ name: `c${i}`, description: 'd'.repeat(240), source: 'user' })));
  assert.ok(many.length <= 512);
  assert.ok(new TextEncoder().encode(JSON.stringify(many)).length <= 200000);
});

test('the helper gets the session\'s commands once per change, helper, and session, never running one', async () => {
  const { bridge, $, calls } = fixture();
  let list = [{ name: 'compact', description: 'Free up context', source: 'builtin' }];
  let reads = 0; let ran = 0;
  $.command = { list: async () => { reads++; return list; }, run: async () => { ran++; return {}; } };
  const posted = () => calls.filter(c => c.url.endsWith('/commands')).map(c => c.body);
  await bridge.syncCommands($);
  assert.deepEqual(posted(), [{ v: 1, session_id: 'session', commands: list }]);
  // Unchanged, the list is reread only every so many heartbeats and not resent.
  for (let i = 0; i < 29; i++) await bridge.syncCommands($);
  assert.equal(reads, 1);
  await bridge.syncCommands($);
  assert.equal(reads, 2);
  assert.equal(posted().length, 1);
  // A turn's end rereads at once; a change is sent.
  list = [...list, { name: 'deploy', description: 'Ship it', source: 'user' }];
  bridge.commandsStale = true;
  await bridge.syncCommands($);
  assert.equal(posted().length, 2);
  assert.equal(posted()[1].commands[1].name, 'deploy');
  // A new helper or session gets the list again.
  bridge.socket = '/private/replacement';
  await bridge.syncCommands($);
  bridge.session = 'next';
  await bridge.syncCommands($);
  assert.deepEqual(posted().slice(2).map(body => body.session_id), ['session', 'next']);
  // Nothing goes out while suspended or without a helper, or when the read fails.
  const before = posted().length;
  bridge.suspended = true; bridge.commandsStale = true;
  await bridge.syncCommands($);
  bridge.suspended = false; bridge.socket = null;
  await bridge.syncCommands($);
  bridge.socket = '/private/control';
  $.command.list = async () => { throw Error('unavailable'); };
  await bridge.syncCommands($);
  assert.equal(posted().length, before);
  assert.equal(ran, 0);
});

test('sessions are pointed at the vendetta skill once, after the engine\'s sections; bare sessions and teammates are not', async () => {
  const hooks = [];
  register((event, matcher, fn) => { hooks.push({ event, matcher: fn ? matcher : null, fn: fn ?? matcher }); });
  const compose = hooks.find(h => h.event === 'prompt.compose').fn;
  const engine = { sections: [{ id: 'intro', text: 'Intro', scope: 'shared' }, { id: 'memory', text: 'Memory', scope: 'session' }] };
  const result = await compose({}, { traits: ['skills'] }, async () => engine);
  assert.deepEqual(result.sections.slice(0, 2), engine.sections);
  assert.equal(result.sections.length, 3);
  const note = result.sections[2];
  assert.equal(note.id, 'vendetta:owner');
  assert.equal(note.scope, 'session');
  assert.match(note.text, /`vendetta` skill/);
  assert.equal(await compose({}, { traits: [] }, async () => result), result);
  for (const trait of ['bare', 'teammate'])
    assert.equal(await compose({}, { traits: [trait] }, async () => engine), engine);
});

test('a root session reads the owner\'s workflows after the note, at most every 30 s; the last text stands while a read fails', async () => {
  const hooks = [];
  register((event, matcher, fn) => { hooks.push({ event, matcher: fn ? matcher : null, fn: fn ?? matcher }); });
  const compose = hooks.find(h => h.event === 'prompt.compose').fn;
  let now = 1000;
  const reads = [];
  let answer = { text: '# The owner\'s workflows\n## careful\nReview first.' };
  const $ = {
    clock: { now: async () => now, after: () => ({ cancel() {} }) },
    process: { spawn: async function* ({ argv }) {
      reads.push(argv.slice(1));
      if (answer) yield { stream: 'stdout', text: JSON.stringify(answer) + '\n' };
      return { code: answer ? 0 : 1 };
    } },
  };
  const engine = { sections: [{ id: 'intro', text: 'Intro', scope: 'shared' }] };
  const first = await compose($, { traits: [] }, async () => engine);
  assert.deepEqual(first.sections.map(section => section.id), ['intro', 'vendetta:owner', 'vendetta:workflows']);
  assert.equal(first.sections[2].text, answer.text);
  assert.equal(first.sections[2].scope, 'session');
  assert.deepEqual(reads, [['workflows']]);
  now += 10000;
  assert.equal((await compose($, { traits: [] }, async () => engine)).sections[2].text, answer.text);
  assert.equal(reads.length, 1);
  const kept = answer.text;
  answer = null;
  now += 30000;
  assert.equal((await compose($, { traits: [] }, async () => engine)).sections[2].text, kept);
  assert.equal(reads.length, 2);
  answer = { text: '' };
  now += 30000;
  assert.deepEqual((await compose($, { traits: [] }, async () => engine)).sections.map(section => section.id), ['intro', 'vendetta:owner']);
  for (const trait of ['bare', 'teammate'])
    assert.equal(await compose($, { traits: [trait] }, async () => engine), engine);
  assert.equal(reads.length, 3);
});

test('an interrupt aborts only the running main turn, once, and settles by the abort', async () => {
  const interrupt = { id: commandId, session_id: 'session', op: 'interrupt' };
  const settled = calls => calls.filter(call => call.url.endsWith('/settle')).map(call => call.body.status);
  const running = bridge => { bridge.currentTurn = 'root-turn'; bridge.state = 'running'; };
  for (const setup of [
    () => {},
    bridge => { running(bridge); bridge.tools.set('tool-1', { tool: 'AskUserQuestion' }); },
  ]) {
    const { bridge, $, calls } = fixture();
    const aborts = [];
    $.turn = { abort: async args => { aborts.push(args); } };
    setup(bridge);
    await bridge.dispatch($, interrupt, bridge.socket);
    assert.deepEqual(aborts, [], 'idle or a question aborts nothing');
    assert.deepEqual(settled(calls), ['rejected']);
  }

  const { bridge, $, calls } = fixture();
  const aborted = deferred();
  const aborts = [];
  $.turn = { abort: args => { aborts.push(args); return aborted.promise; } };
  running(bridge);
  const dispatching = bridge.dispatch($, interrupt, bridge.socket);
  assert.deepEqual(aborts, [{ turnId: 'root-turn' }]);
  await bridge.dispatch($, { ...interrupt, id: 'c'.repeat(32) }, bridge.socket);
  assert.deepEqual(settled(calls), ['rejected'], 'a second waits for nothing and aborts nothing');
  aborted.resolve();
  await dispatching;
  assert.equal(aborts.length, 1);
  assert.deepEqual(settled(calls), ['rejected', 'accepted']);

  for (const [ended, status] of [[true, 'rejected'], [false, 'uncertain']]) {
    const { bridge, $, calls } = fixture();
    $.turn = { abort: async () => { if (ended) bridge.currentTurn = null; throw new Error('not the running turn'); } };
    running(bridge);
    await bridge.dispatch($, interrupt, bridge.socket);
    assert.deepEqual(settled(calls), [status], 'a refused abort of an ended turn aborted nothing');
  }
});

test('an interrupt that names its turn ends it only while that message alone has it', { timeout: 5000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    let aborts = 0;
    let asked = 0;
    harness.$.turn = { abort: async () => { aborts++; } };
    const [one, two, three] = [1, 2, 3].map(n => held(n).id);
    const ends = async turn => {
      const before = aborts;
      harness.poll({ id: String(++asked).padStart(32, '0'), session_id: 'session', op: 'interrupt', turn });
      while (harness.settles.length < asked) await settle();
      assert.equal(harness.settles.at(-1).status, aborts > before ? 'accepted' : 'other_turn');
      return aborts > before;
    };
    const starts = turnId => harness.invoke('turn.start', { turnId, text: '' }, async () => ({ turnId }));
    const over = turnId => harness.invoke('turn.complete', { turnId, reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    const holds = (...prompts) => harness.store.set('held', { value: prompts, version: (harness.store.get('held')?.version ?? 0) + 1 });
    // What is held goes as the turn after `turnId`.
    const gives = async (turnId, prompt, next) => {
      holds(prompt);
      await over(turnId);
      await stores(harness, promptRow(`row-${next}`, prompt.text));
      await starts(next);
    };
    await starts('t0');
    assert.equal(await ends(one), false, 'one the Mod did not see begin');
    await gives('t0', held(1, 'one'), 't1');
    assert.equal(await ends(two), false);
    assert.equal(await ends(one), true);
    // A task that wakes Claude goes on with it; what was typed there does not.
    await over('t1');
    await stores(harness, promptRow('task', 'done', { kind: 'task-notification' }));
    await starts('t2');
    assert.equal(await ends(one), true);
    await over('t2');
    await stores(harness, promptRow('typed', 'mine', { kind: 'composer' }));
    await starts('t3');
    assert.equal(await ends(one), false);
    // Typed into its turn, or held and joined to it: it is not that message's alone.
    await gives('t3', held(2, 'two'), 't4');
    assert.equal(await ends(two), true);
    await harness.invoke('prompt.submit', { text: 'mine', origin: { kind: 'composer' } }, async e => e);
    assert.equal(await ends(two), false);
    await gives('t4', held(2, 'two'), 't5');
    holds(held(3, 'three'));
    await append(harness, toolRow());
    assert.equal(await ends(two), false);
    assert.equal(await ends(three), false);
  } finally { await harness.close(); }
});

test('an interrupt refuses running tools and ends the turn at its next step, never aborting it', async () => {
  for (const ends of [true, false]) {
    const { bridge, $, calls } = fixture();
    const aborts = [];
    let expire;
    $.turn = { abort: async args => { aborts.push(args); } };
    $.clock = { after: (ms, callback) => { assert.equal(ms, 2000); expire = callback; return { cancel: () => {} }; } };
    bridge.currentTurn = 'root-turn';
    bridge.state = 'running';
    const refusals = [];
    bridge.tools.set('tool-1', { tool: 'Bash', interrupt: result => refusals.push(result) });
    const dispatching = bridge.dispatch($, { id: commandId, session_id: 'session', op: 'interrupt' }, bridge.socket);
    assert.deepEqual(refusals, [{ deny: 'The owner interrupted this turn from Vendetta.' }]);
    assert.equal(bridge.interruptsStep({ turnId: 'root-turn', index: 1 }), true);
    assert.equal(bridge.interruptsStep({ turnId: 'root-turn', index: 1, agentId: 'sub' }), false, 'a subagent steps on');
    assert.equal(bridge.interruptsStep({ turnId: 'other', index: 0 }), false);
    if (ends) await bridge.completeTurn($, { turnId: 'root-turn', reason: 'completed' }, bridge.epoch);
    else expire();
    await dispatching;
    assert.deepEqual(aborts, [], 'aborting the turn would background a running shell');
    const statuses = calls.filter(call => call.url.endsWith('/settle')).map(call => call.body.status);
    assert.deepEqual(statuses, [ends ? 'accepted' : 'uncertain']);
    // Uncertain, the interrupt still holds the turn until it ends.
    assert.equal(bridge.interruptsStep({ turnId: 'root-turn', index: 2 }), !ends);
    if (!ends) await bridge.completeTurn($, { turnId: 'root-turn', reason: 'completed' }, bridge.epoch);
    assert.equal(bridge.interruptsStep({ turnId: 'root-turn', index: 2 }), false, 'the next turn runs');
    assert.equal(bridge.refusesCall({ tool_use_id: 'later' }), null);
  }
});

test('an interrupt refuses the calls Claude queued behind the running one, and those still streamed', async () => {
  const { bridge, $, calls } = fixture();
  const aborts = [];
  let expire;
  $.turn = { abort: async args => { aborts.push(args); } };
  $.clock = { after: (ms, callback) => { expire = callback; return { cancel: () => {} }; } };
  bridge.currentTurn = 'root-turn';
  bridge.state = 'running';
  assert.equal(bridge.refusesCall({ tool_use_id: 'first' }), null, 'nothing is refused before an interrupt');
  bridge.tools.set('first', { tool: 'mcp__printer__print', interrupt: () => bridge.tools.delete('first') });
  const dispatching = bridge.dispatch($, { id: commandId, session_id: 'session', op: 'interrupt' }, bridge.socket);
  assert.deepEqual(bridge.refusesCall({ tool_use_id: 'queued' }), { deny: 'The owner interrupted this turn from Vendetta.' });
  assert.equal(bridge.refusesCall({ tool_use_id: 'queued', agentId: 'sub' }), null, 'a subagent\'s call is its own');
  // The model is still streaming: with no tool running, the turn is aborted.
  expire();
  await dispatching;
  assert.deepEqual(aborts, [{ turnId: 'root-turn' }]);
  assert.deepEqual(calls.filter(call => call.url.endsWith('/settle')).map(call => call.body.status), ['accepted']);
  assert.deepEqual(bridge.refusesCall({ tool_use_id: 'streamed' }), { deny: 'The owner interrupted this turn from Vendetta.' });
  await bridge.completeTurn($, { turnId: 'root-turn', reason: 'aborted', isAborted: true }, bridge.epoch);
  bridge.currentTurn = 'next-turn';
  assert.equal(bridge.refusesCall({ tool_use_id: 'next' }), null, 'the next turn runs its calls');
});


const approve = (approval_id, allow, overrides = {}) => ({ id: crypto.randomUUID().replaceAll('-', ''), session_id: 'session', op: 'approve', approval_id, allow, ...overrides });

test('the owner declines the main loop\'s permission dialog from Vendetta: the call is refused, once', { timeout: 2000 }, async () => {
  globalThis.crypto ??= webcrypto;
  const harness = await nativeHookHarness();
  const local = deferred();
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    // Claude checks the call's permission, and shows its dialog, inside the call.
    call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'root-bash', command: 'rm -f /tmp/scratch/archive.zip' }, async () => {
      await permission(harness, { id: 'root-bash', input: { command: 'rm -f /tmp/scratch/archive.zip' } });
      return local.promise;
    });
    const asking = await harness.stateWhere(state => state.state === 'approval' && state.approvals);
    assert.match(asking.approvals[0].id, /^[a-f0-9]{32}$/);
    assert.equal(asking.approvals[0].tool, 'Bash');
    assert.deepEqual(asking.approvals[0].input, { command: 'rm -f /tmp/scratch/archive.zip' });
    assert.deepEqual(asking.approvals[0].full, { command: 'rm -f /tmp/scratch/archive.zip' });
    assert.equal(asking.approvals[0].whole, true);
    // A stale or malformed answer changes nothing.
    harness.poll(approve('f'.repeat(32), false));
    assert.equal((await settledWhere(harness, 1)).status, 'rejected');
    harness.poll(approve(asking.approvals[0].id, 'yes'));
    assert.equal((await settledWhere(harness, 2)).status, 'rejected');
    harness.poll(approve(asking.approvals[0].id, false));
    const result = await call;
    assert.match(result.deny, /declined/);
    assert.equal((await settledWhere(harness, 3)).status, 'accepted');
    const after = await harness.stateWhere(state => state.state !== 'approval');
    assert.equal(after.approvals, undefined);
    // The turn goes on with the refusal: running, never unknown.
    assert.equal(after.state, 'running');
    // The dialog's call is over: a second answer has nothing to answer.
    harness.poll(approve(asking.approvals[0].id, true));
    assert.equal((await settledWhere(harness, 4)).status, 'rejected');
  } finally {
    local.resolve({ result: 'never' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

// A plan the main loop asks to go on with, its dialog open: `file` is what its plan file holds.
// `byState`, its dialog is known by Claude's state alone; `modes` are those the session was in.
const planning = async ({ plan = '# Ship it\n\n- one\n- two\n', check = {}, more = {}, byState = false, modes = [] } = {}) => {
  globalThis.crypto ??= webcrypto;
  const harness = await nativeHookHarness(byState ? { variables: { CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS: '1' } } : {});
  for (const mode of modes) {
    harness.store.set('mode', { value: mode, version: 1 });
    await harness.invoke('state.set', { value: mode }, async () => ({ isSet: true }), { plugin: 'engine', key: 'mode' });
  }
  const { after } = harness.$.clock;
  harness.$.clock.after = (ms, fn) => (ms === PLAN_LOOK_MS ? new Promise(resolve => setImmediate(resolve)) : after(ms, fn));
  const it = { harness, plan, file: plan, local: deferred(), reads: 0, dialogs: 0 };
  harness.$.fs = { read: async path => {
    assert.equal(path, '/plans/a.md');
    it.reads++;
    if (it.file === null) throw new Error('No such file');
    return it.file;
  } };
  const input = { plan, planFilePath: '/plans/a.md', ...more };
  await harness.invoke('turn.start', { turnId: 'turn', text: 'plan' }, async () => ({ turnId: 'turn' }));
  it.call = harness.invoke('tool.call', { tool: 'ExitPlanMode', tool_use_id: 'plan', ...input }, async () => {
    const asked = { ...input, plan: it.file };
    await harness.invoke('tool.check', { tool: 'ExitPlanMode', tool_use_id: 'plan', input: asked, approver: 'person', ...check }, async () => ({ decision: 'ask', reason: 'Exit plan mode?' }));
    if (byState) {
      await harness.invoke('session.state', { status: 'waiting', waitingFor: 'permission prompt' }, async () => ({}));
      it.dialogs++;
      return it.local.promise;
    }
    // Claude's: the hook beside its dialog, whichever ends first.
    const decided = harness.invoke('classic.PermissionRequest', { tool_name: 'ExitPlanMode', tool_input: asked }, async () => ({}));
    it.hook = decided;
    const { decision } = await Promise.race([decided.then(said => said.decision ? said : new Promise(() => {})), it.local.promise]);
    if (decision.behavior === 'deny') return { result: `Error: ${decision.message}`, text: decision.message, isError: true };
    it.approved = decision.updatedInput;
    return harness.invoke('tool.run', { tool: 'ExitPlanMode', tool_use_id: 'plan' }, async () => ({ result: { plan: it.taken ?? decision.updatedInput.plan }, text: 'User has approved your plan.' }));
  });
  it.asking = matches => harness.stateWhere(state => state.approvals?.[0] && (matches ?? (() => true))(state.approvals[0]));
  it.close = async () => {
    it.local.resolve({ decision: { behavior: 'deny', message: 'over' } });
    await it.call;
    await it.hook;
    await harness.close();
  };
  return it;
};

test('the owner approves a plan from Vendetta: Claude goes on with exactly the one shown, and no other mode', { timeout: 2000 }, async () => {
  // The commands it asks to run unasked are not shown, so not approved.
  const it = await planning({ more: { allowedPrompts: [{ tool: 'Bash', prompt: 'run anything' }] } });
  try {
    const [open] = (await it.asking(ask => ask.plan)) && it.harness.states.at(-1).approvals;
    assert.equal(open.plan, it.plan);
    assert.equal(open.terminal, undefined);
    // Its words are in one place, and never said to be all of it to who reads no plan.
    assert.deepEqual([open.input, open.full, open.whole, open.reason], [{}, {}, false, null]);
    // A stale id, and words with an approval, do nothing.
    it.harness.poll(approve('f'.repeat(32), true));
    assert.equal((await settledWhere(it.harness, 1)).status, 'rejected');
    it.harness.poll(approve(open.id, true, { words: 'and more' }));
    assert.equal((await settledWhere(it.harness, 2)).status, 'rejected');
    it.harness.poll(approve(open.id, true));
    await it.call;
    // The hook's whole answer: the plan, and nothing that sets a mode.
    assert.deepEqual((await it.hook).decision, { behavior: 'allow', updatedInput: { plan: it.plan, planFilePath: '/plans/a.md' } });
    assert.equal((await settledWhere(it.harness, 3)).status, 'accepted');
    const after = await it.harness.stateWhere(state => state.state !== 'approval');
    assert.equal(after.state, 'running');
    it.harness.poll(approve(open.id, true));
    assert.equal((await settledWhere(it.harness, 4)).status, 'rejected');
  } finally { await it.close(); }
});

test('the owner rejects a plan from Vendetta, and Claude reads their words', { timeout: 2000 }, async () => {
  for (const [words, says] of [['Smaller steps, please.', /Smaller steps, please\./], [undefined, /Stay in plan mode/], ['  ', /Stay in plan mode/]]) {
    const it = await planning();
    try {
      const { approvals: [open] } = await it.asking(ask => ask.plan);
      it.harness.poll(approve(open.id, false, { words: 'x'.repeat(4001) }));
      assert.equal((await settledWhere(it.harness, 1)).status, 'rejected');
      it.harness.poll(approve(open.id, false, words === undefined ? {} : { words }));
      const result = await it.call;
      assert.match(result.text, says);
      assert.equal(it.approved, undefined);
      assert.equal((await settledWhere(it.harness, 2)).status, 'accepted');
    } finally { await it.close(); }
  }
});

test('with dialogs read from Claude\'s state, the owner rejects a plan, and approves the one shown by its dialog alone', { timeout: 4000 }, async () => {
  for (const [modes, typed] of [[['bypassPermissions', 'plan'], 'bypassPermissions'], [['plan'], 'default']]) {
    const it = await planning({ byState: true, modes });
    try {
      const { approvals: [open] } = await it.asking(ask => ask.plan);
      assert.deepEqual([open.plan, open.typed, open.terminal], [it.plan, typed, undefined]);
      // Approved, it still waits: only the dialog's keys go on with it.
      it.harness.poll(approve(open.id, true));
      assert.equal((await settledWhere(it.harness, 1)).status, 'terminal');
      assert.equal(it.harness.states.at(-1).approvals[0].id, open.id);
      // Another plan by then, it is not for typing.
      it.file = '# Ship less\n';
      it.harness.poll(approve(open.id, true));
      assert.equal((await settledWhere(it.harness, 2)).status, 'rejected');
      const { approvals: [edited] } = await it.asking(ask => ask.plan === '# Ship less\n');
      assert.notEqual(edited.id, open.id);
      it.harness.poll(approve(edited.id, false, { words: 'Smaller steps, please.' }));
      assert.match((await it.call).deny, /Smaller steps, please\./);
      assert.equal((await settledWhere(it.harness, 3)).status, 'accepted');
      assert.equal((await it.harness.stateWhere(state => state.state !== 'approval')).state, 'running');
    } finally { await it.close(); }
  }
});

// The dialog's key on a `planning` by state: Claude leaves plan mode, and takes the plan as its file is by then.
const pressed = async it => {
  const { local } = it;
  it.local = deferred();
  await it.harness.invoke('session.state', { status: 'busy' }, async () => ({}));
  await it.harness.invoke('tool.run', { tool: 'ExitPlanMode', tool_use_id: 'plan' }, async () => ({}));
  local.resolve({ result: { plan: it.file }, text: `## Approved Plan:\n${it.file}` });
};

test('a plan approved for its dialog\'s key goes on as the one shown, and another by then is asked about anew', { timeout: 4000 }, async () => {
  for (const changes of [0, 1, 2]) {
    const it = await planning({ byState: true, modes: ['bypassPermissions', 'plan'] });
    const entered = [];
    it.harness.$.tool = { call: async args => { entered.push(args); return { result: { message: 'Entered plan mode.' } }; } };
    let ended = false;
    void it.call.then(() => { ended = true; });
    try {
      let { approvals: [open] } = await it.asking(ask => ask.plan);
      for (let change = 1; change <= changes; change++) {
        it.harness.poll(approve(open.id, true));
        assert.equal((await settledWhere(it.harness, change)).status, 'terminal');
        it.file = `# Another plan ${change}\n`;
        const from = it.harness.states.length;
        await pressed(it);
        const { approvals: [again] } = await it.asking(ask => ask.plan === it.file);
        while (it.dialogs <= change) await settle();
        // One plan or the other is told all along: none reads as answered.
        assert.equal(it.harness.states.slice(from).every(state => state.approvals?.length === 1), true);
        assert.notEqual(again.id, open.id);
        assert.equal(again.typed, 'bypassPermissions');
        assert.equal(ended, false, 'Claude read a plan nobody approved');
        assert.deepEqual(entered, Array(change).fill({ tool: 'EnterPlanMode' }));
        open = it.harness.states.at(-1).approvals[0];
        assert.equal(open.plan, it.file);
      }
      assert.deepEqual(it.harness.decisions, []);
      it.harness.poll(approve(open.id, true));
      assert.equal((await settledWhere(it.harness, changes + 1)).status, 'terminal');
      await pressed(it);
      assert.equal((await it.call).result.plan, it.file);
      assert.equal(entered.length, changes);
      assert.equal((await it.harness.stateWhere(state => state.state !== 'approval')).state, 'running');
      assert.deepEqual(it.harness.decisions.map(({ tool, allowed }) => [tool, allowed]), [['ExitPlanMode', true]]);
    } finally { await it.close(); }
  }
});

test('a plan answered in its hook that Claude took from its changed file is asked about anew', { timeout: 2000 }, async () => {
  const it = await planning();
  const entered = [];
  it.harness.$.tool = { call: async args => { entered.push(args); return { result: { message: 'Entered plan mode.' } }; } };
  try {
    const { approvals: [open] } = await it.asking(ask => ask.plan);
    // The hook has read the file as shown; Claude reads it changed.
    it.taken = '# Another plan\n';
    it.harness.poll(approve(open.id, true));
    assert.equal((await settledWhere(it.harness, 1)).status, 'rejected');
    it.file = it.taken;
    const { approvals: [again] } = await it.asking(ask => ask.plan === it.taken);
    assert.notEqual(again.id, open.id);
    assert.deepEqual(entered, [{ tool: 'EnterPlanMode' }]);
    assert.deepEqual(it.harness.decisions, []);
    it.harness.poll(approve(again.id, true));
    assert.equal((await it.call).result.plan, it.taken);
    assert.equal((await settledWhere(it.harness, 2)).status, 'accepted');
  } finally { await it.close(); }
});

test('an answer for a plan Claude has left its dialog with does nothing, and the next one is taken', { timeout: 4000 }, async () => {
  for (const byState of [true, false]) {
    const it = await planning({ byState });
    const { approvals: [open] } = await it.asking(ask => ask.plan);
    const said = byState ? 'terminal' : 'accepted';
    let told = 0;
    const answered = async (id, allow, status) => {
      it.harness.poll(approve(id, allow));
      assert.equal((await settledWhere(it.harness, ++told)).status, status);
    };
    // While Claude goes back to planning, the plan before is over.
    it.harness.$.tool = { call: async () => {
      if (!byState) {
        it.file = it.taken;
        told++;
      }
      await answered(open.id, true, 'rejected');
      await answered(open.id, false, 'rejected');
      return { result: { message: 'Entered plan mode.' } };
    } };
    try {
      if (byState) {
        await answered(open.id, true, 'terminal');
        it.file = '# Another plan\n';
        // The dialog is closed, its call not yet over: a rejection would leave plan mode behind.
        await it.harness.invoke('session.state', { status: 'busy' }, async () => ({}));
        await answered(open.id, false, 'rejected');
        await pressed(it);
      } else {
        it.taken = '# Another plan\n';
        it.harness.poll(approve(open.id, true));
      }
      const { approvals: [again] } = await it.asking(ask => ask.id !== open.id && ask.plan === '# Another plan\n');
      if (byState) {
        while (it.dialogs < 2) await settle();
        await answered(again.id, true, said);
        await pressed(it);
        assert.equal((await it.call).result.plan, it.file);
      } else {
        it.harness.poll(approve(again.id, true));
        assert.equal((await it.call).result.plan, it.taken);
        assert.equal((await settledWhere(it.harness, ++told)).status, said);
      }
    } finally { await it.close(); }
  }
});

test('a plan that changed is rejected as any other, or by ending the turn where Claude can\'t plan on', { timeout: 4000 }, async () => {
  for (const plans of [async () => ({ result: {} }), async () => ({ deny: 'No.' }),
    async () => ({ result: 'Error: not now', text: 'not now', isError: true }), async () => { throw new Error('No such tool'); }]) {
    const it = await planning({ byState: true });
    const aborted = [];
    it.harness.$.tool = { call: plans };
    it.harness.$.turn = { ...it.harness.$.turn, abort: async args => { aborted.push(args); } };
    try {
      const { approvals: [open] } = await it.asking(ask => ask.plan);
      it.harness.poll(approve(open.id, true));
      await settledWhere(it.harness, 1);
      it.file = '# Another plan\n';
      await pressed(it);
      const { result, isError } = await plans().catch(() => ({}));
      if (result && !isError) {
        while (it.dialogs < 2) await settle();
        const { approvals: [again] } = await it.asking(ask => ask.plan === it.file);
        it.harness.poll(approve(again.id, false, { words: 'Smaller steps, please.' }));
        assert.match((await it.call).deny, /Smaller steps, please\./);
        assert.deepEqual(aborted, []);
      } else {
        assert.match((await it.call).deny, /not approved/);
        assert.deepEqual(aborted, [{ turnId: 'turn' }]);
        assert.equal(it.dialogs, 1);
      }
    } finally { await it.close(); }
  }
});

test('an interrupt ends the call whose dialog is open, a plan\'s or a subagent\'s, for the owner alone', { timeout: 4000 }, async () => {
  const stop = (more = {}) => ({ id: [...webcrypto.getRandomValues(new Uint8Array(16))].map(byte => byte.toString(16).padStart(2, '0')).join(''), session_id: 'session', op: 'interrupt', ...more });
  for (const byState of [true, false]) {
    const it = await planning({ byState });
    try {
      await it.asking(ask => ask.plan);
      // A plain one, as an agent's sent before the dialog opened, and Send now's close none.
      for (const [nth, more] of [{}, { held: true }, { held: true, approval: true }].entries()) {
        it.harness.poll(stop(more));
        assert.equal((await settledWhere(it.harness, nth + 1)).status, 'rejected');
      }
      it.harness.poll(stop({ approval: true }));
      assert.match((await it.call).deny, /interrupted this turn/);
      assert.equal(it.approved, undefined);
      await it.harness.invoke('turn.complete', { turnId: 'turn', reason: 'completed', isAborted: false }, async () => ({ text: '' }));
      assert.equal((await settledWhere(it.harness, 4)).status, 'accepted');
      assert.equal((await it.harness.stateWhere(state => state.state !== 'approval')).approvals, undefined);
    } finally { await it.close(); }
  }
  // The main turn over, a subagent still asks.
  const { bridge, $, calls } = fixture();
  const ended = [];
  bridge.state = 'idle';
  bridge.asks.set('child-bash', { shown: true, agent: 'child' });
  bridge.agentCalls.set('child-bash', { interrupt: result => ended.push(result) });
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'interrupt', approval: true }, bridge.socket);
  assert.deepEqual(ended, [{ deny: 'The owner interrupted this turn from Vendetta.' }]);
  assert.deepEqual(calls.filter(call => call.url.endsWith('/settle')).map(call => call.body.status), ['accepted']);
});

test('a plan edited in the terminal is another plan: the answer for the one before does nothing', { timeout: 2000 }, async () => {
  const it = await planning();
  try {
    const { approvals: [open] } = await it.asking(ask => ask.plan);
    it.file = '# Ship less\n';
    it.harness.poll(approve(open.id, true));
    assert.equal((await settledWhere(it.harness, 1)).status, 'rejected');
    const { approvals: [edited] } = await it.asking(ask => ask.plan === '# Ship less\n');
    assert.notEqual(edited.id, open.id);
    it.harness.poll(approve(open.id, true));
    assert.equal((await settledWhere(it.harness, 2)).status, 'rejected');
    // Gone, it is the terminal's; back, it is shown again, unasked.
    it.file = null;
    assert.equal((await it.asking(ask => ask.terminal)).approvals[0].plan, undefined);
    it.file = '# Ship less\n';
    const { approvals: [back] } = await it.asking(ask => ask.plan);
    it.harness.poll(approve(back.id, true));
    await it.call;
    assert.equal(it.approved.plan, '# Ship less\n');
    assert.equal((await settledWhere(it.harness, 3)).status, 'accepted');
  } finally { await it.close(); }
});

test('an answer given while the changed plan is read is refused, and the next one is taken', { timeout: 2000 }, async () => {
  const it = await planning();
  try {
    const { approvals: [open] } = await it.asking(ask => ask.plan);
    const { read } = it.harness.$.fs;
    // The answer comes in the middle of a look at the file that finds it changed.
    it.harness.$.fs.read = async path => {
      it.harness.$.fs.read = read;
      it.file = '# Ship less\n';
      it.harness.poll(approve(open.id, true));
      for (let step = 0; step < 20; step++) await settle();
      return read(path);
    };
    assert.equal((await settledWhere(it.harness, 1)).status, 'rejected');
    const { approvals: [edited] } = await it.asking(ask => ask.plan === '# Ship less\n');
    it.harness.poll(approve(edited.id, true));
    await it.call;
    assert.equal((await settledWhere(it.harness, 2)).status, 'accepted');
    assert.equal(it.approved.plan, '# Ship less\n');
  } finally { await it.close(); }
});

test('a plan answered in the terminal first, or whose turn ended, takes no answer from Vendetta', { timeout: 2000 }, async () => {
  for (const ends of ['rejected', 'as the answer is on its way', 'stopped']) {
    const it = await planning();
    try {
      const { approvals: [open] } = await it.asking(ask => ask.plan);
      if (ends === 'rejected') {
        it.local.resolve({ decision: { behavior: 'deny', message: 'no' } });
        await it.call;
      } else if (ends === 'stopped') {
        await it.harness.invoke('turn.complete', { turnId: 'turn', reason: 'aborted', isAborted: true }, async () => ({ text: '' }));
      } else {
        // The terminal's rejection reaches Claude while the file is read.
        it.harness.$.fs.read = async () => { it.local.resolve({ decision: { behavior: 'deny', message: 'no' } }); return it.file; };
      }
      it.harness.poll(approve(open.id, true));
      assert.equal((await settledWhere(it.harness, 1)).status, 'rejected');
      assert.equal(it.approved, undefined);
      await it.harness.stateWhere(state => !state.approvals);
    } finally { await it.close(); }
  }
});

test('a plan too long to show whole, an empty one, or one under a ceiling stays the terminal\'s', { timeout: 2000 }, async () => {
  for (const [name, asked] of [['long', { plan: 'x'.repeat(50000) }], ['empty', { plan: ' \n' }], ['ceiling', { check: { ceiling: 'plan' } }]]) {
    const it = await planning(asked);
    try {
      const { approvals: [open] } = await it.asking();
      assert.deepEqual([open.terminal, open.plan], [true, undefined], name);
      it.harness.poll(approve(open.id, true));
      assert.equal((await settledWhere(it.harness, 1)).status, 'rejected', name);
    } finally { await it.close(); }
  }
});

test('an approved call ends unrun, and the same call made again soon runs once, never past a deny', { timeout: 2000 }, async () => {
  globalThis.crypto ??= webcrypto;
  const harness = await nativeHookHarness();
  const local = deferred();
  const command = 'rm -f /tmp/scratch/archive.zip';
  let call;
  const check = (id, input, decision = 'ask') =>
    harness.invoke('tool.check', { tool: 'Bash', tool_use_id: id, input, approver: 'person' }, async () => ({ decision }));
  // Claude checks a call's permission inside the call, as the hook's next runs.
  const retry = async (id, input, decision) => {
    let verdict;
    await harness.invoke('tool.call', { tool: 'Bash', tool_use_id: id, ...input }, async () => {
      verdict = await check(id, input, decision);
      return { result: 'ran' };
    });
    return verdict.decision;
  };
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'root-bash', command }, async () => {
      await permission(harness, { id: 'root-bash', input: { command } });
      return local.promise;
    });
    const asking = await harness.stateWhere(state => state.approvals);
    harness.poll(approve(asking.approvals[0].id, true));
    const result = await call;
    assert.match(result.deny, /approved this call from Vendetta, but it has not run/);
    assert.equal((await settledWhere(harness, 1)).status, 'accepted');
    // The turn goes on to make the call again: running, never unknown.
    assert.equal((await harness.stateWhere(state => state.state !== 'approval')).state, 'running');
    // Another call, or Claude's own deny, is not the approved one.
    assert.equal(await retry('other', { command: 'rm -rf /' }), 'ask');
    assert.equal(await retry('denied', { command }, 'deny'), 'deny');
    // The same call, made again: allowed once.
    assert.equal(await retry('again', { command }), 'allow');
    assert.equal(await retry('twice', { command }), 'ask');
  } finally {
    local.resolve({ result: 'never' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('an approval waits two minutes from Claude\'s next answer; a person-only tool or a ceiling is never answerable remotely', { timeout: 2000 }, async () => {
  globalThis.crypto ??= webcrypto;
  const harness = await nativeHookHarness();
  const local = deferred();
  const command = 'make release';
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'root-bash', command }, () => local.promise);
    await permission(harness, { id: 'root-bash', input: { command } });
    const asking = await harness.stateWhere(state => state.approvals);
    harness.poll(approve(asking.approvals[0].id, true));
    await call;
    await step(harness, { stopReason: 'tool_use' }, { index: 1 });
    harness.clockNow.value += 120_001;
    await step(harness, { stopReason: 'tool_use' }, { index: 2 });
    let verdict;
    await harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'late', command }, async () => {
      verdict = await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: 'late', input: { command }, approver: 'person' }, async () => ({ decision: 'ask' }));
      return { result: 'ran' };
    });
    assert.equal(verdict.decision, 'ask', 'an expired approval allows nothing');
    // What only a person in the terminal settles offers no remote answer, in either loop.
    const child = deferred();
    const childCall = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'child-bash', agentId: 'child', command }, () => child.promise);
    await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: 'child-bash', agentId: 'child', input: { command }, approver: 'person', ceiling: 'plan' }, async () => ({ decision: 'ask' }));
    await harness.invoke('classic.PermissionRequest', { tool_name: 'Bash', tool_input: { command }, agent_id: 'child' }, async () => ({}));
    const shown = await harness.stateWhere(state => state.state === 'approval');
    assert.deepEqual({ ...shown.approvals[0], id: '' }, { id: '', tool: 'Bash', input: { command }, full: { command },
      whole: true, reason: null, agent: 'unnamed', terminal: true, call: 'child-bash' });
    harness.poll(approve(shown.approvals[0].id, true));
    assert.equal((await settledWhere(harness, harness.settles.length + 1)).status, 'rejected');
    assert.equal(harness.states.at(-1).state, 'approval', 'its call goes on waiting');
    child.resolve({ result: 'done' });
    await childCall;
  } finally {
    local.resolve({ result: 'never' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('dialogs of two subagents and the main loop are open at once, each answered on its own', { timeout: 2000 }, async () => {
  globalThis.crypto ??= webcrypto;
  const harness = await nativeHookHarness();
  harness.$.agent = { list: async () => ['one', 'two'].map(id => ({ id, status: 'running', description: `Sheets ${id}` })) };
  const own = agent => (agent ? { agentId: agent } : {});
  const command = 'cd sheets && rm -rf *';
  const locals = [];
  const open = agent => {
    const local = deferred();
    locals.push(local);
    const id = `asks-${agent ?? 'root'}`;
    return harness.invoke('tool.call', { tool: 'Bash', tool_use_id: id, command, ...own(agent) }, async () => {
      await permission(harness, { id, agent, input: { command } });
      return local.promise;
    });
  };
  let tries = 0;
  const repeat = async agent => {
    const id = `again-${++tries}`;
    let verdict;
    await harness.invoke('tool.call', { tool: 'Bash', tool_use_id: id, command, ...own(agent) }, async () => {
      verdict = await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: id, input: { command }, approver: 'person', ...own(agent) }, async () => ({ decision: 'ask' }));
      return { result: 'ran' };
    });
    return verdict.decision;
  };
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    const calls = { one: open('one'), two: open('two'), root: open() };
    const asking = await harness.stateWhere(state => state.approvals?.length === 3 && state.approvals[1].agent === 'Sheets two');
    assert.deepEqual(asking.approvals.map(({ agent, terminal }) => [agent, terminal]),
      [['Sheets one', undefined], ['Sheets two', undefined], [undefined, undefined]]);
    const [one, two, root] = asking.approvals;
    // Not the one the terminal shows first: the second, then the others.
    harness.poll(approve(two.id, true));
    assert.match((await calls.two).deny, /approved this call/);
    assert.equal((await settledWhere(harness, 1)).status, 'accepted');
    assert.deepEqual((await harness.stateWhere(state => state.approvals?.length === 2)).approvals.map(left => left.id), [one.id, root.id]);
    // The same call of another loop still asks; its own runs once.
    assert.equal(await repeat('one'), 'ask');
    assert.equal(await repeat(), 'ask');
    assert.equal(await repeat('two'), 'allow');
    assert.equal(await repeat('two'), 'ask');
    harness.poll(approve(two.id, true));
    assert.equal((await settledWhere(harness, 2)).status, 'rejected', 'answered once');
    harness.poll(approve(one.id, false));
    assert.match((await calls.one).deny, /declined/);
    assert.equal((await settledWhere(harness, 3)).status, 'accepted');
    harness.poll(approve(root.id, true));
    assert.match((await calls.root).deny, /approved this call/);
    assert.equal((await settledWhere(harness, 4)).status, 'accepted');
    assert.equal((await harness.stateWhere(state => state.state !== 'approval')).state, 'running');
    assert.equal(await repeat(), 'allow');
  } finally {
    for (const local of locals) local.resolve({ result: 'never' });
    await harness.close();
  }
});

test('what the owner approved for a subagent waits two minutes from its own next answer, and ends with its turn', { timeout: 2000 }, async () => {
  const turn = await approvedTurn();
  const { harness } = turn;
  const child = { agentId: 'child' };
  try {
    await turn.asks('first', 'make release', child);
    // The main loop's steps are not its own.
    await turn.step();
    turn.minutes(5);
    await turn.step(child);
    turn.minutes(1);
    assert.equal(await turn.repeat('again', 'make release', child), 'allow');
    await turn.asks('second', 'make release', child);
    await turn.step(child);
    turn.minutes(3);
    await turn.step(child);
    assert.equal(await turn.repeat('late', 'make release', child), 'ask');
    await turn.asks('third', 'make release', child);
    await harness.invoke('turn.complete', { turnId: 'child-turn', reason: 'error', isAborted: false, ...child }, async () => ({ text: '' }));
    assert.equal(await turn.repeat('after', 'make release', child), 'ask');
    // One stopped with no end told, and started again: its new turn has none.
    await turn.asks('fourth', 'make release', child);
    await harness.invoke('turn.start', { turnId: 'child-again', text: 'go on', ...child }, async () => ({ turnId: 'child-again' }));
    assert.equal(await turn.repeat('resumed', 'make release', child), 'ask');
  } finally { await harness.close(); }
});

test('an approved call made again under a ceiling asks in the terminal', { timeout: 2000 }, async () => {
  const turn = await approvedTurn();
  try {
    for (const child of [{}, { agentId: 'child' }]) {
      const id = child.agentId ?? 'root';
      await turn.asks(`first-${id}`, `make ${id}`, child);
      assert.equal(await turn.repeat(`asked-${id}`, `make ${id}`, { ...child, asked: { ceiling: 'plan' } }), 'ask');
      assert.equal(await turn.repeat(`decided-${id}`, `make ${id}`, { ...child, decided: { ceiling: 'plan' } }), 'ask');
      assert.equal(await turn.repeat(`again-${id}`, `make ${id}`, child), 'allow');
    }
  } finally { await turn.harness.close(); }
});

test('a call allowed in the terminal has no dialog left once it runs: a late answer never ends it', { timeout: 2000 }, async () => {
  globalThis.crypto ??= webcrypto;
  for (const agent of [undefined, 'child']) {
    const harness = await nativeHookHarness();
    const own = agent ? { agentId: agent } : {};
    const local = deferred();
    try {
      await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
      const call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'deploy', command: './deploy.sh', ...own }, async () => {
        await permission(harness, { id: 'deploy', agent, input: { command: './deploy.sh' } });
        return local.promise;
      });
      const asking = await harness.stateWhere(state => state.approvals?.length === 1);
      await harness.invoke('tool.run', { tool: 'Bash', tool_use_id: 'deploy', command: './deploy.sh', ...own }, async () => ({ text: '' }));
      const running = await harness.stateWhere(state => state.state !== 'approval' && state.seq > asking.seq);
      assert.equal(running.state, 'running');
      assert.equal(running.approvals, undefined);
      harness.poll(approve(asking.approvals[0].id, true));
      assert.equal((await settledWhere(harness, 1)).status, 'rejected');
      local.resolve({ result: 'deployed' });
      assert.deepEqual(await call, { result: 'deployed' });
    } finally {
      local.resolve({ result: 'deployed' });
      await harness.close();
    }
  }
});

test('the helper is told of a dialog allowed in the terminal and of how a subagent\'s ended, never of its input', { timeout: 2000 }, async () => {
  const ends = async (id, agent, runs, result, options) => {
    const own = agent ? { agentId: agent } : {};
    const harness = await nativeHookHarness(options);
    try {
      await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
      await harness.invoke('tool.call', { tool: 'Bash', tool_use_id: id, command: 'secret words', ...own }, async () => {
        if (options?.variables) {
          await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: id, input: {}, approver: 'person', ...own }, async () => ({ decision: 'ask' }));
          await harness.invoke('session.state', { status: 'waiting', waitingFor: 'permission prompt' }, async () => ({ status: 'waiting' }));
        } else await permission(harness, { id, agent, input: { command: 'secret words' } });
        if (runs) await harness.invoke('tool.run', { tool: 'Bash', tool_use_id: id, command: 'secret words', ...own }, async () => ({ text: '' }));
        return result;
      });
      await settle();
      assert.ok(!JSON.stringify(harness.decisions).includes('secret'));
      return harness.decisions.map(({ call, tool, allowed, subagent, owner }) => ({ call, tool, allowed, subagent, owner }));
    } finally { await harness.close(); }
  };
  const refused = { isError: true, result: 'The user refused' };
  assert.deepEqual(await ends('a', undefined, true, { result: 'ok' }), [{ call: 'a', tool: 'Bash', allowed: true, subagent: false, owner: true }]);
  assert.deepEqual(await ends('b', 'child', true, { result: 'ok' }), [{ call: 'b', tool: 'Bash', allowed: true, subagent: true, owner: true }]);
  assert.deepEqual(await ends('c', 'child', false, refused), [{ call: 'c', tool: 'Bash', allowed: false, subagent: true, owner: true }]);
  // Its transcript says this one.
  assert.deepEqual(await ends('d', undefined, false, refused), []);
  // By Claude's state alone, auto mode may have decided it beside another's dialog.
  const byState = { variables: { CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS: '1' } };
  assert.equal((await ends('e', undefined, true, { result: 'ok' }, byState))[0].owner, false);
  assert.equal((await ends('f', 'child', false, refused, byState))[0].owner, false);
  // A helper that never answers holds up no call.
  const silent = { decisionHeld: new Promise(() => {}) };
  for (const runs of [true, false]) assert.equal((await ends('g', 'child', runs, refused, silent)).length, 1);
});

// A turn whose owner answers its dialogs: `asks` opens a call's dialog and
// approves it, `repeat` makes a call and gives its check's decision.
async function approvedTurn() {
  globalThis.crypto ??= webcrypto;
  const harness = await nativeHookHarness();
  const never = deferred();
  let answers = 0;
  let index = 0;
  await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
  const own = agentId => (agentId === undefined ? {} : { agentId });
  return {
    harness,
    minutes(count) { harness.clockNow.value += count * 60_000; },
    // Claude's next request, whose response takes this many minutes.
    async step(e = {}, takes = 0, stopReason = 'tool_use', cut = false) {
      const answer = deferred();
      const stepping = step(harness, answer.promise, { index: ++index, ...e });
      await settle();
      harness.clockNow.value += takes * 60_000;
      answer.resolve({ stopReason, cut });
      assert.deepEqual(await stepping, { stopReason }, 'the response passes on as it came');
    },
    async asks(id, command, { agentId } = {}) {
      const call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: id, command, ...own(agentId) }, async () => {
        await permission(harness, { id, agent: agentId, input: { command } });
        return never.promise;
      });
      const asking = await harness.stateWhere(state => state.approvals?.some(open => open.input.command === command));
      harness.poll(approve(asking.approvals[0].id, true));
      assert.match((await call).deny, /approved this call/);
      assert.equal((await settledWhere(harness, ++answers)).status, 'accepted');
    },
    // A call beside it that runs until the returned function is called.
    beside(id) {
      const done = deferred();
      const call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: id, command: 'make slow' }, () => done.promise);
      return async () => { done.resolve({ result: 'done' }); await call; };
    },
    async repeat(id, command, { agentId, runs = async () => {}, asked = {}, decided = {} } = {}) {
      let verdict;
      await harness.invoke('tool.call', { tool: 'Bash', tool_use_id: id, command, ...own(agentId) }, async () => {
        verdict = await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: id, input: { command }, approver: 'person', ...own(agentId), ...asked }, async () => ({ decision: 'ask', ...decided }));
        await runs();
        return { result: 'ran' };
      });
      return verdict.decision;
    },
  };
}

test('an approval waits for the slow call beside it, a subagent\'s steps not counted, then two minutes', { timeout: 2000 }, async () => {
  for (const [thinks, decision] of [[1.9, 'allow'], [2.1, 'ask']]) {
    const turn = await approvedTurn();
    try {
      const ends = turn.beside('slow');
      await turn.asks('first', 'make release');
      turn.minutes(5);
      // Another agent goes on meanwhile, which starts nothing of the main loop's.
      await turn.step({ turnId: 'child-turn', agentId: 'child' });
      turn.minutes(5);
      await ends();
      // However long Claude takes to answer first; another step gives no more.
      await turn.step({}, 5);
      await turn.step({}, thinks);
      assert.equal(await turn.repeat('again', 'make release'), decision);
      assert.equal(await turn.repeat('twice', 'make release'), 'ask', 'one approval runs one call');
    } finally { await turn.harness.close(); }
  }
});

test('two calls approved in one step each run once, the second however long the first runs before it', { timeout: 2000 }, async () => {
  const turn = await approvedTurn();
  try {
    const ends = turn.beside('slow');
    await turn.asks('one', 'make one');
    turn.minutes(3);
    await turn.asks('two', 'make two');
    turn.minutes(3);
    await ends();
    await turn.step();
    // Both made again in one response; Claude runs one after the other.
    assert.equal(await turn.repeat('one-again', 'make one', { runs: async () => turn.minutes(10) }), 'allow');
    assert.equal(await turn.repeat('two-again', 'make two'), 'allow');
    assert.equal(await turn.repeat('one-more', 'make one'), 'ask');
    assert.equal(await turn.repeat('two-more', 'make two'), 'ask');
  } finally { await turn.harness.close(); }
});

test('an approval left unused while its response\'s calls ran is over at the next step', { timeout: 2000 }, async () => {
  const turn = await approvedTurn();
  try {
    await turn.asks('first', 'make release');
    await turn.step();
    assert.equal(await turn.repeat('other', 'make other', { runs: async () => turn.minutes(10) }), 'ask');
    await turn.step();
    assert.equal(await turn.repeat('late', 'make release'), 'ask');
  } finally { await turn.harness.close(); }
});

test('a response cut off, refused, or already streaming as the owner approved starts no two minutes', { timeout: 2000 }, async () => {
  // Claude's result of a response cut off after its last block reads as ended.
  for (const [stopReason, cut] of [[null, true], ['end_turn', true], ['tool_use', true], ['refusal'], ['max_tokens'], ['model_context_window_exceeded']]) {
    const turn = await approvedTurn();
    try {
      await turn.asks('first', 'make release');
      await turn.step({}, 0, stopReason, cut);
      turn.minutes(5);
      await turn.step({}, 5);
      assert.equal(await turn.repeat('again', 'make release'), 'allow', `after ${stopReason}${cut ? ', cut' : ''}`);
    } finally { await turn.harness.close(); }
  }
  const turn = await approvedTurn();
  try {
    // Claude runs a call while its response still streams.
    const answer = deferred();
    const streaming = step(turn.harness, answer.promise, { index: 0 });
    await turn.asks('first', 'make release');
    answer.resolve({ stopReason: 'tool_use' });
    await streaming;
    turn.minutes(5);
    await turn.step();
    assert.equal(await turn.repeat('again', 'make release'), 'allow');
  } finally { await turn.harness.close(); }
});

test('a watched response that its reader leaves, or that fails, ends as it does unwatched', async () => {
  let ended = 0;
  const source = async function* () { try { yield { kind: 'text' }; yield { kind: 'text' }; } finally { ended++; } };
  const stream = watchStop(source(), () => assert.fail('it never came whole'));
  await stream.next();
  await stream.return();
  assert.equal(ended, 1);
  const failing = watchStop((async function* () { yield { kind: 'engine' }; throw new Error('lost'); })(), () => {});
  await failing.next();
  await assert.rejects(failing.next(), /lost/);
});

// How Claude words Vendetta's own prompt, and the origins it gives prompts.
const FRAMED = `The vendetta plugin sent a message:\n${CONTINUE}\n\nThis is not the user's own message.`;
const OWN = { kind: 'plugin', name: 'vendetta' };
const APP = { ...OWN, asUser: true };
const TYPED = { kind: 'composer' };

// A turn with an approval that an API error cut off, and what follows it.
async function cutTurn({ error = 'server_error', reason = 'error', stopFirst = true } = {}) {
  const turn = await approvedTurn();
  const { harness } = turn;
  const submitted = [];
  let answer = args => args;
  // Claude does not call the Mod's own prompt.submit hook for what it sends.
  harness.$.prompt.submit = async args => { submitted.push(args); return answer(args); };
  const cut = {
    ...turn, submitted,
    refuses() { answer = () => ({ drop: 'refused' }); },
    async fails(turnId) {
      await turn.step({ turnId }, 0, 'end_turn', true);
      turn.minutes(3);
      const stop = () => harness.invoke('classic.StopFailure', { hook_event_name: 'StopFailure', error }, async () => ({}));
      if (stopFirst) await stop();
      await harness.invoke('turn.complete', { turnId, reason, isAborted: false }, async () => ({ text: '' }));
      if (!stopFirst) await stop();
    },
    // The pause after the error ends.
    async continues() {
      for (const pause of harness.pauses.filter(pause => pause.live && pause.ms >= 5_000)) { pause.live = false; pause.fn(); }
      await settle();
    },
    async types(text) { await harness.invoke('prompt.submit', { text, origin: TYPED, wait: false }, async () => ({ text })); },
    row: (origin, text, e = {}) => harness.invoke('session.append',
      { door: 'prompt', origin, uuid: 'row', message: { type: 'user', content: [{ type: 'text', text }] }, ...e }, async e => e, { door: 'prompt' }),
    async starts(turnId, text, origin = null) {
      if (origin) await cut.row(origin, text);
      await harness.invoke('turn.start', { turnId, text }, async () => ({ turnId }));
    },
    // Whether the call, made again, still runs; never more than once.
    async runs() {
      await turn.step({}, 5);
      const decision = await turn.repeat('again', 'make release');
      assert.equal(await turn.repeat('twice', 'make release'), 'ask');
      return decision === 'allow';
    },
  };
  await turn.asks('first', 'make release');
  await cut.fails('turn');
  return cut;
}

test('an error Vendetta continues keeps the approval for that turn alone, within its hour', { timeout: 4000 }, async () => {
  const cases = [
    ['continued', {}, async cut => { await cut.continues(); await cut.starts('next', FRAMED, OWN); }, true],
    ['its error told after its end', { stopFirst: false }, async cut => { await cut.continues(); await cut.starts('next', FRAMED, OWN); }, true],
    ['cut twice', {}, async cut => {
      await cut.continues(); await cut.starts('next', FRAMED, OWN); await cut.fails('next');
      await cut.continues(); await cut.starts('third', FRAMED, OWN);
    }, true],
    ['a subagent\'s prompt beside it', {}, async cut => {
      await cut.continues(); await cut.row(TYPED, 'sheets', { agentId: 'child' }); await cut.starts('next', FRAMED, OWN);
    }, true],
    ['a rename\'s reminder before it is sent, and after', {}, async cut => {
      const reminds = () => cut.row(OWN, '<system-reminder>\nThe user named this session "Release"');
      await reminds(); await cut.continues(); await reminds(); await cut.starts('next', FRAMED, OWN);
    }, true],
    ['continued past the hour', {}, async cut => { cut.minutes(61); await cut.continues(); await cut.starts('next', FRAMED, OWN); }, false],
    ['the owner types first', {}, async cut => { await cut.types('Go on'); await cut.continues(); await cut.starts('next', 'Go on', TYPED); }, false],
    ['the owner types behind it', {}, async cut => { await cut.continues(); await cut.types('Go on'); await cut.starts('next', FRAMED, OWN); }, false],
    ['the continuation refused', {}, async cut => { cut.refuses(); await cut.continues(); await cut.starts('next', FRAMED, OWN); }, false],
    ['a turn before it is sent', {}, cut => cut.starts('next', FRAMED, OWN), false],
    ['a turn with no row of its own', {}, async cut => { await cut.continues(); await cut.starts('next', FRAMED); }, false],
    ['another turn first', {}, async cut => { await cut.continues(); await cut.starts('next', 'A background task ended', { kind: 'task-notification' }); }, false],
    ['a reminder\'s row, then another turn', {}, async cut => {
      await cut.continues(); await cut.row(OWN, `<system-reminder>\nThe user named this session ${CONTINUE}`); await cut.starts('next', FRAMED);
    }, false],
    // Whoever wrote it, a message's row says so, however it reads.
    ...[TYPED, APP, { kind: 'peer' }, { kind: 'plugin', name: 'other' }].map(origin =>
      [`a message by ${JSON.stringify(origin)} in the same words`, {}, async cut => { await cut.continues(); await cut.starts('next', FRAMED, origin); }, false]),
    ['an error nothing continues', { error: 'authentication_failed' }, async cut => { await cut.continues(); await cut.starts('next', FRAMED, OWN); }, false],
    ['told late, nothing continues', { error: 'authentication_failed', stopFirst: false }, async cut => { await cut.continues(); await cut.starts('next', FRAMED, OWN); }, false],
    ['the turn answered', { reason: 'answer' }, async cut => { await cut.continues(); await cut.starts('next', FRAMED, OWN); }, false],
  ];
  for (const [what, failure, follows, runs] of cases) {
    const cut = await cutTurn(failure);
    try {
      await follows(cut);
      assert.equal(await cut.runs(), runs, what);
    } finally { await cut.harness.close(); }
  }
});

test('whatever else Vendetta submits after the error ends the approval, before or after its continuation goes', { timeout: 4000 }, async () => {
  const quoting = `You wrote: ${CONTINUE}`;
  const send = text => async cut => {
    cut.harness.poll({ id: commandId, session_id: 'session', op: 'submit', text });
    for (let i = 0; i < 20; i++) await settle();
    assert.equal(cut.submitted.at(-1)?.text, text, 'the message went in');
  };
  const command = async cut => {
    const ran = [];
    cut.harness.$.command = { list: async () => [{ name: 'compact' }], run: async args => { ran.push(args.command); return {}; } };
    cut.harness.$.session.model = async () => 'm';
    cut.harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: '/compact' });
    for (let i = 0; i < 20; i++) await settle();
    assert.deepEqual(ran, ['compact']);
  };
  // Messages held for the turn's end go as one prompt (flushPrompts).
  const flush = async cut => {
    cut.harness.store.set('held', { value: [{ id: commandId, text: quoting }], version: 9 });
    await cut.harness.invoke('session.start', { cwd: '/project', isInteractive: true, surface: 'terminal' }, async () => ({ cwd: '/project' }));
    for (let i = 0; i < 20; i++) await settle();
    assert.deepEqual(cut.submitted.at(-1), { text: quoting, asUser: true });
  };
  for (const [what, submits] of [['a message', send('Go on')], ['one quoting the continuation', send(quoting)],
    ['one in Claude\'s own words for it', send(FRAMED)], ['a slash command', command], ['held messages', flush]]) {
    for (const first of [true, false]) {
      const cut = await cutTurn();
      try {
        // Even if Vendetta's own turn is the one that starts next.
        if (first) { await submits(cut); await cut.continues(); } else { await cut.continues(); await submits(cut); }
        await cut.starts('next', FRAMED, OWN);
        assert.equal(await cut.runs(), false, `${what}, ${first ? 'before' : 'after'}`);
      } finally { await cut.harness.close(); }
    }
  }
});

test('an approval waits an hour at most for the calls beside it', { timeout: 2000 }, async () => {
  for (const [waited, decision] of [[59, 'allow'], [61, 'ask']]) {
    const turn = await approvedTurn();
    try {
      const ends = turn.beside('slow');
      await turn.asks('first', 'make release');
      turn.minutes(waited);
      await ends();
      await turn.step();
      assert.equal(await turn.repeat('again', 'make release'), decision);
    } finally { await turn.harness.close(); }
  }
});

test('an approval ends with its turn, or as the owner interrupts it', { timeout: 2000 }, async () => {
  const turn = await approvedTurn();
  const { harness } = turn;
  try {
    // Escape in the terminal, or an ordinary end.
    await turn.asks('first', 'make release');
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'aborted', isAborted: true }, async () => ({ text: '' }));
    await harness.invoke('turn.start', { turnId: 'next', text: 'go' }, async () => ({ turnId: 'next' }));
    assert.equal(await turn.repeat('after', 'make release'), 'ask');
  } finally { await harness.close(); }
  const { bridge, $ } = fixture();
  $.clock = { now: async () => 1, after: () => ({ cancel: () => {} }) };
  $.turn = { abort: async () => {} };
  bridge.currentTurn = 'turn';
  bridge.state = 'running';
  bridge.approved.add('session', 'Bash', '{"command":"make release"}', 1);
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'interrupt' }, bridge.socket);
  assert.equal(bridge.takeApproval({ tool: 'Bash', input: { command: 'make release' } }, 1), false);
});

test('another agent\'s equal call never uses the main loop\'s approval', { timeout: 2000 }, async () => {
  const turn = await approvedTurn();
  try {
    await turn.asks('first', 'make release');
    await turn.step();
    assert.equal(await turn.repeat('child-call', 'make release', { agentId: 'child' }), 'ask');
    assert.equal(await turn.repeat('again', 'make release'), 'allow', 'and leaves it to its own');
  } finally { await turn.harness.close(); }
});

test('a reminder names the shared skills that came, changed, or went, and nothing when none did', () => {
  assert.equal(skillDescription('---\nname: probe\ndescription: "Probe things"\n---\nBody'), 'Probe things');
  assert.equal(skillDescription('No front matter'), '');
  assert.deepEqual(sharedPluginDirs('/x/own:/var/lib/vendetta-tools/ana/host/vendetta-tools/shared'),
    ['/var/lib/vendetta-tools/ana/host/vendetta-tools/shared']);
  const now = [{ name: 'shared:notes', description: 'Take notes' }, { name: 'shared:probe', description: 'Probe things' }];
  assert.equal(skillsReminder(now, now), null);
  const text = skillsReminder([{ name: 'shared:notes', description: 'Take notes' }, { name: 'shared:gone', description: 'x' }], now);
  assert.match(text, /^<system-reminder>/);
  assert.match(text, /Now available:\n- shared:probe: Probe things/);
  assert.match(text, /No longer available:\n- shared:gone/);
  assert.doesNotMatch(text, /shared:notes/);
});

test('a reloaded Mod takes up the idle loop the one before it kept, in the same process, with nothing since', async () => {
  const kept = { value: undefined, version: 0 };
  let turns = 3;
  const api = {
    session: { turns: async () => turns },
    loop: {
      get: async () => ({ value: kept.value, version: kept.version }),
      set: async (value, version) => {
        if (version !== kept.version) return { isSet: false };
        kept.value = value; kept.version++; return { isSet: true };
      },
    },
  };
  const instance = (root = '42:100') => {
    const bridge = new NativeBridge();
    bridge.session = 'session'; bridge.root = root;
    return bridge;
  };
  // The first instance settles idle, and keeps it.
  const before = instance(); before.state = 'idle';
  await before.rememberLoop(api);
  assert.deepEqual(kept.value, { session: 'session', root: '42:100', state: 'idle', turns: 3 });
  // Kept once per change, not every heartbeat.
  const version = kept.version;
  await before.rememberLoop(api);
  assert.equal(kept.version, version);
  // The next instance in the same process, untouched, reads idle at once.
  const after = instance();
  assert.equal(after.state, 'unknown');
  await after.restoreLoop(api);
  assert.equal(after.state, 'idle');
  // Never another process (a startup or a resume), a turn since, or anything already under way.
  const cases = [
    ['another process', b => { b.root = '43:200'; }],
    ['a turn since', () => { turns = 4; }],
    ['activity since', b => { b.activity = 1; }],
    ['a tool in flight', b => { b.tools.set('t', { tool: 'Bash' }); }],
    ['suspended', b => { b.suspended = true; }],
    ['a prompt going in', b => { b.pending = { id: 'x' }; }],
  ];
  for (const [what, change] of cases) {
    turns = 3;
    const bridge = instance();
    change(bridge);
    await bridge.restoreLoop(api);
    assert.equal(bridge.state, 'unknown', what);
  }
  // A turn over before a heartbeat saw it run is counted all the same.
  turns = 4;
  before.loopStarted();
  await before.rememberLoop(api);
  assert.equal(kept.value.turns, 4);
  // A dialog open while idle is taken up as it was, while something still covers the prompt.
  let covers = true;
  api.prompt = { read: async () => ({ text: '', cursor: 0 }), fill: async () => covers ? { refusal: 'dialog' } : { isFilled: true } };
  const shown = { asks: true, header: 'Model switch', options: [] };
  before.dialog = { key: 'x', id, shown: { ...shown, question: 'SECRET', options: [{ label: 'SECRET' }], answer: { kind: 'pick' } }, quiet: 0 };
  await before.rememberLoop(api);
  assert.equal(JSON.stringify(kept.value).includes('SECRET'), false);
  const asked = instance();
  await asked.restoreLoop(api);
  assert.deepEqual([asked.snapshot().state, asked.snapshot().dialog], ['input', { id, ...shown }]);
  covers = false;
  await asked.watchDialog(api); await asked.watchDialog(api);
  assert.equal(asked.snapshot().state, 'idle');
  const answered = instance();
  await answered.restoreLoop(api);
  assert.equal(answered.snapshot().state, 'idle');
  before.dialog = null;
  await before.rememberLoop(api);
  assert.equal(kept.value.dialog, undefined);
  // A running loop kept is not idle.
  turns = 3;
  const running = instance(); running.state = 'running'; running.currentTurn = 't';
  await running.rememberLoop(api);
  const next = instance();
  await next.restoreLoop(api);
  assert.equal(next.state, 'unknown');
});

test('a Mod that lost the loop asks Claude: idle takes prompts, busy and waiting only show', async () => {
  let says = 'busy';
  const api = { session: { info: async () => { if (says instanceof Error) throw says; return { state: { status: says } }; } } };
  const lost = () => Object.assign(new NativeBridge(), { session: 'session', root: '42:100' });
  const beats = async (bridge, count = 4) => { for (let beat = 0; beat < count; beat++) await bridge.askState(api); };
  const bridge = lost();
  // Unknown for a moment is not asked about.
  await beats(bridge, 3);
  assert.equal(bridge.snapshot().state, 'unknown');
  await beats(bridge, 1);
  assert.deepEqual([bridge.snapshot().state, bridge.snapshot().can_submit], ['running', false]);
  says = 'waiting';
  await beats(bridge, 1);
  assert.deepEqual([bridge.snapshot().state, bridge.snapshot().can_submit], ['input', false]);
  // What Claude does not say stays unknown.
  for (const none of [new Error('Not ready'), undefined, 'asleep']) {
    says = none;
    await beats(bridge, 1);
    assert.equal(bridge.snapshot().state, 'unknown');
  }
  says = 'idle';
  await beats(bridge, 1);
  assert.deepEqual([bridge.snapshot().state, bridge.snapshot().can_submit], ['idle', true]);
  // Never over what the Mod sees itself, nor over what began while it asked.
  const working = lost(); working.currentTurn = 't';
  await beats(working);
  assert.equal(working.state, 'unknown');
  const begins = lost();
  await beats(begins, 3);
  api.session.info = async () => { begins.activity++; return { state: { status: 'idle' } }; };
  await beats(begins, 1);
  assert.equal(begins.state, 'unknown');
});

test('a session unread when bound is bound by the next heartbeat', { timeout: 2000 }, async () => {
  let reads = 0;
  const harness = await nativeHookHarness({ wait: false,
    sessionId: async () => { if (++reads === 1) throw new Error('Not ready'); return 'session'; } });
  try {
    assert.equal(harness.states.length, 0);
    assert.ok(harness.timers.has(500));
    harness.heartbeat();
    await harness.ready.promise;
    assert.equal(harness.states.at(-1).identity?.session_id ?? 'session', 'session');
  } finally { await harness.close(); }
});

test('a timer Claude stopped is armed again by the other, whatever becomes of the polls', { timeout: 2000 }, async () => {
  for (const broken of ['nothing', 'polls', 'helper', 'session']) {
    let unread = false;
    const harness = await nativeHookHarness({ sessionId: async () => { if (unread) throw new Error('Not ready'); return 'session'; } });
    try {
      await settle();
      const heartbeat = harness.timers.get(500);
      harness.timers.delete(500);
      if (broken === 'polls') harness.pollEnds({});
      if (broken === 'helper') { harness.helperEnds(); harness.pollEnds({}); }
      if (broken === 'session') { unread = true; harness.pollEnds({}); }
      await settle();
      harness.timers.get(2000)();
      harness.timers.get(2000)();
      assert.ok(harness.timers.has(500), broken);
      assert.notEqual(harness.timers.get(500), heartbeat);
      unread = false;
      harness.heartbeat();
      await settle();
      await settle();
      harness.heartbeat();
      await settle();
      assert.ok(harness.polled, broken);
      const watch = harness.timers.get(2000);
      harness.timers.delete(2000);
      for (let i = 0; i < 9; i++) harness.heartbeat();
      assert.ok(harness.timers.has(2000), broken);
      assert.notEqual(harness.timers.get(2000), watch);
      // Ticking alongside each other, neither is armed again.
      const both = [harness.timers.get(500), harness.timers.get(2000)];
      for (let i = 0; i < 40; i++) { harness.heartbeat(); if (i % 4 === 3) harness.timers.get(2000)(); }
      assert.deepEqual([harness.timers.get(500), harness.timers.get(2000)], both);
    } finally { await harness.close(); }
  }
});

// A session idle beside its helper: each native call, post and timer is counted by name from here on, and time passes
// in 500 ms, the helper ending each poll after its 60 s.
async function idleHarness() {
  const harness = await nativeHookHarness();
  const { $ } = harness;
  $.agent = { list: async () => [] };
  $.command = { list: async () => [{ name: 'compact', description: 'Compact', source: 'builtin' }], run: async () => ({ text: '' }) };
  $.session.usage = async () => ({ limits: [], cost_usd: 1 });
  $.session.turns = async () => 1;
  harness.store.set('mode', { value: 'default', version: 1 });
  await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
  await harness.invoke('turn.complete', { turnId: 'turn', reason: 'completed', isAborted: false }, async () => ({ text: '' }));
  const counts = {};
  let i = 0;
  const beat = async (count, ends = false) => {
    for (const end = i + count; i < end;) {
      i++;
      for (const [ms, fire] of [...harness.timers]) {
        if (i % (ms / 500) !== 0) continue;
        counts.timers = (counts.timers ?? 0) + 1;
        fire();
      }
      await settle();
      if (ends && i % 120 === 0) { harness.pollEnds({ again: true }); await settle(); }
    }
  };
  await beat(12);
  assert.equal(harness.states.at(-1).state, 'idle');
  assert.ok(harness.slow());
  delete counts.timers;
  for (const [noun, methods] of Object.entries($)) for (const [method, fn] of Object.entries(methods)) {
    methods[method] = (...args) => {
      const name = method === 'send' ? `tell ${JSON.parse(args[0].text).event}` : `${noun}.${method}`;
      counts[name] = (counts[name] ?? 0) + 1;
      return fn(...args);
    };
  }
  return { harness, beat, counts };
}

test('an idle session costs next to nothing: one event and few native calls a minute', { timeout: 4000 }, async () => {
  const { harness, beat, counts } = await idleHarness();
  try {
    await beat(120, true);
    const told = Object.entries(counts).filter(([name]) => name.startsWith('tell '));
    // Each wakes Claude and the helper: only the polls the helper holds. No request, for which
    // Claude would read a file of every open session.
    assert.deepEqual(told, [['tell poll', 1]]);
    assert.equal(counts['http.fetch'], undefined);
    // Each fired wakes Claude: a heartbeat each 30 s, looked after each 75 s.
    const { timers, ...native } = counts;
    assert.ok(timers <= 3, `${timers} timers in an idle minute`);
    const calls = Object.values(native).reduce((sum, count) => sum + count, 0);
    assert.ok(calls <= 20, `${calls} native calls in an idle minute: ${JSON.stringify(counts)}`);
    assert.ok(counts['agent.list'] <= 2 && counts['command.list'] <= 2, JSON.stringify(counts));
  } finally { await harness.close(); }
});

test('a quiet session looks every 500 ms again as soon as something starts, and slows once it is over', { timeout: 4000 }, async () => {
  const { harness, beat } = await idleHarness();
  try {
    await harness.invoke('turn.start', { turnId: 'next', text: 'run' }, async () => ({ turnId: 'next' }));
    assert.ok(!harness.slow());
    await beat(12);
    assert.ok(!harness.slow());
    await harness.invoke('turn.complete', { turnId: 'next', reason: 'completed', isAborted: false }, async () => ({ text: '' }));
    await beat(12);
    assert.ok(harness.slow());
    // Its helper gone, the next one starts as soon as it did.
    harness.helperEnds();
    await settle();
    assert.ok(!harness.slow());
    await beat(12);
    assert.ok(harness.slow());
    // Claude waits on someone, as under a panel.
    await harness.invoke('session.state', { status: 'waiting', waitingFor: 'input needed' }, async () => null);
    assert.ok(!harness.slow());
    await harness.invoke('session.state', { status: 'idle' }, async () => null);
    await beat(12);
    assert.ok(harness.slow());
    // A slash command from an app, which may open a dialog.
    const runs = deferred();
    harness.$.command.run = () => runs.promise;
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: '/compact', require_idle: true });
    await settle();
    assert.ok(!harness.slow());
    runs.resolve({ text: '' });
    await settle();
  } finally { await harness.close(); }
});

test('a quiet look that fails is made good within seconds: a message is taken', { timeout: 4000 }, async () => {
  const { harness, beat } = await idleHarness();
  try {
    const { id } = harness.$.session;
    harness.$.session.info = async () => ({ state: { status: 'idle' } });
    let failed = 0;
    harness.$.session.id = async () => { failed++; throw new Error('Raced'); };
    while (!failed) await beat(1);
    harness.$.session.id = id;
    assert.ok(!harness.slow());
    await beat(10);
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'hello', require_idle: true });
    assert.equal((await harness.settled.promise).status, 'accepted');
  } finally { await harness.close(); }
});

test('a quiet look stuck on a native call is left behind within a minute', { timeout: 4000 }, async () => {
  const { harness, beat } = await idleHarness();
  try {
    const { id } = harness.$.session;
    let stuck = 0;
    harness.$.session.id = () => { stuck++; return new Promise(() => {}); };
    while (!stuck) await beat(1);
    let reads = 0;
    harness.$.session.id = () => { reads++; return id(); };
    // Overdue after 30 s, then 20 heartbeats of 500 ms, and those that slow it.
    await beat(100);
    assert.ok(reads > 0);
    assert.equal(harness.states.at(-1).state, 'idle');
  } finally { await harness.close(); }
});

test('whatever runs in a quiet session has its heartbeat look every 500 ms for what no event tells', { timeout: 4000 }, async () => {
  const { harness, beat } = await idleHarness();
  try {
    let agents = [];
    harness.$.agent.list = async () => agents;
    // A command of the terminal's that leaves a subagent working.
    await harness.invoke('command.run', { command: 'review', args: '' }, async () => ({ text: '' }));
    assert.ok(!harness.slow());
    agents = [{ id: 'a1', status: 'running', description: 'Review' }];
    await beat(4);
    assert.equal(harness.states.at(-1).subagents.length, 1);
    await beat(12);
    assert.ok(!harness.slow(), 'it works on');
    agents = [];
    await beat(40);
    assert.ok(harness.slow());
    await harness.invoke('session.state', { status: 'busy' }, async () => null);
    assert.ok(!harness.slow());
    await beat(12);
    assert.ok(harness.slow());
    // Escape at the prompt, its stop not kept: tried again at the next heartbeat.
    const { set } = harness.$.state;
    harness.$.state.set = async (ref, ...rest) => { if (ref.key === 'stopped') throw new Error('Raced'); return set(ref, ...rest); };
    await harness.invoke('session.stop', {}, async () => null);
    await settle();
    assert.ok(!harness.slow());
    harness.$.state.set = set;
    await beat(1);
    assert.ok(harness.store.get('stopped').value.session);
    await beat(12);
    assert.ok(harness.slow());
  } finally { await harness.close(); }
});

test('an idle session takes a command at once, and tells its permission mode as the band above its prompt redraws', { timeout: 4000 }, async () => {
  const { harness, beat, counts } = await idleHarness();
  try {
    harness.store.set('mode', { value: 'plan', version: 2 });
    const redraw = () => harness.invoke('ui.render', { component: 'AbovePrompt', props: { hasSurvey: true } }, async () => null, { component: 'AbovePrompt' });
    await redraw();
    await redraw();
    assert.equal(harness.states.at(-1).permission_mode, 'plan');
    assert.equal(counts['tell state'], 1);
    // The band not drawn, as under another view: Claude says so as well.
    harness.store.set('mode', { value: 'default', version: 3 });
    await harness.invoke('state.set', { value: 'default' }, async () => ({ isSet: true }), { plugin: 'engine', key: 'mode' });
    await settle();
    assert.equal(harness.states.at(-1).permission_mode, 'default');
    assert.equal(counts['tell state'], 2);
    // Told of by nothing, it is read by the next quiet heartbeat.
    harness.store.set('mode', { value: 'plan', version: 4 });
    await beat(60);
    assert.equal(harness.states.at(-1).permission_mode, 'plan');
    assert.equal(counts['tell state'], 3);
    // No heartbeat between the command and its settlement, nor to the poll after it.
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'next', require_idle: true });
    await settle();
    assert.equal(harness.settles.at(-1).status, 'accepted');
    assert.ok(harness.polled);
    assert.equal(harness.states.at(-1).state, 'running');
  } finally { await harness.close(); }
});

test('a state the helper did not get, or no longer has, is sent again; one with no poll held at every heartbeat', { timeout: 4000 }, async () => {
  const { harness, beat, counts } = await idleHarness();
  try {
    const { send } = harness.$.process;
    let lost = 1;
    harness.$.process.send = async input => {
      if (JSON.parse(input.text).event === 'state' && lost-- > 0) throw new Error('lost');
      return send(input);
    };
    harness.store.set('mode', { value: 'plan', version: 2 });
    await harness.invoke('state.set', { value: 'plan' }, async () => ({ isSet: true }), { plugin: 'engine', key: 'mode' });
    await settle();
    assert.equal(lost, 0);
    assert.notEqual(harness.states.at(-1).permission_mode, 'plan');
    await beat(1);
    assert.equal(harness.states.at(-1).permission_mode, 'plan');
    // Answered with nothing: the helper has no state. Sent with the next poll, which waits for a heartbeat.
    let states = harness.states.length;
    harness.pollEnds({});
    await settle();
    assert.ok(!harness.polled);
    await beat(1);
    assert.equal(harness.states.length, states + 1);
    assert.ok(harness.polled);
    // A command under way holds no poll: its heartbeats tell the helper that the Mod is there.
    const submitted = deferred();
    harness.$.prompt.submit = () => submitted.promise;
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'next', require_idle: true });
    await settle();
    states = harness.states.length;
    counts['tell poll'] = 0;
    await beat(4);
    assert.equal(harness.states.length, states + 4);
    assert.equal(counts['tell poll'], 0);
    submitted.resolve({ text: 'next' });
    await settle();
    assert.ok(harness.polled);
  } finally { await harness.close(); }
});

test('a heartbeat stuck on a native call is left behind', { timeout: 2000 }, async () => {
  let hang = false;
  let reads = 0;
  const harness = await nativeHookHarness({
    sessionId: () => { reads++; return hang ? new Promise(() => {}) : Promise.resolve('session'); } });
  try {
    await settle();
    hang = true;
    harness.heartbeat();
    await settle();
    const stuck = reads;
    for (let i = 0; i < 20; i++) harness.heartbeat();
    assert.equal(reads, stuck);
    hang = false;
    harness.heartbeat();
    await settle();
    assert.ok(reads > stuck);
  } finally { await harness.close(); }
});

test("Claude's own confirmation is told with its choices, holds input, and closes once answered in the terminal", { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    let covered = true;
    harness.$.prompt.read = async () => ({ text: 'draft', cursor: 2 });
    const fills = [];
    harness.$.prompt.fill = async input => { fills.push(input); return covered ? { isFilled: false, refusal: 'dialog', text: '' } : { isFilled: true, text: 'draft', cursor: 2 }; };
    // As Claude draws its model switch after a flagged message: no call of the model's behind it.
    const confirm = { component: 'AskUserQuestion', requestId: 'confirm-1', surface: 'terminal', props: {
      tool: 'AskUserQuestion', metadataSource: 'refusal_fallback_preference', questions: [{
        header: 'Model switch', multiSelect: false,
        question: "Fable 5.2's safeguards flagged this message. Switch to Opus 5.5 and keep going whenever this happens? You can change this later in /config.",
        options: [{ label: 'Switch automatically', description: 'Continue on Opus 5.5 now, and switch without asking from now on' },
          { label: 'Stay on Fable 5.2', description: 'Stop here without switching, and ask me each time a message is flagged' }] }] } };
    const drawn = { drawn: true };
    assert.equal(await harness.invoke('ui.render', confirm, async () => drawn, { component: 'AskUserQuestion' }), drawn);
    const told = await harness.stateWhere(state => state.dialog);
    assert.equal(told.state, 'input');
    assert.equal(told.can_submit, false);
    assert.match(told.dialog.id, /^[0-9a-f]{32}$/);
    assert.equal(told.dialog.header, 'Model switch');
    assert.match(told.dialog.question, /^Fable 5\.2's safeguards flagged this message\. Switch to Opus 5\.5/);
    assert.deepEqual(told.dialog.options.map(option => option.label), ['Switch automatically', 'Stay on Fable 5.2']);
    // A digit in its terminal picks one: the owner can answer it from an app.
    assert.deepEqual(told.dialog.answer, { kind: 'pick' });
    // Redrawn, it is the same dialog.
    await harness.invoke('ui.render', confirm, async () => drawn, { component: 'AskUserQuestion' });
    assert.equal(harness.states.at(-1).dialog.id, told.dialog.id);
    // Still covering the prompt: open, looked at every beat. Then answered: closed after two looks, the caret left where it was.
    for (let beat = 0; beat < 8; beat++) { harness.heartbeat(); await settle(); }
    assert.ok(fills.length >= 6, `${fills.length} looks`);
    assert.ok(fills.every(fill => fill.text === '' && fill.mode === 'append' && fill.cursor === 2));
    assert.ok(harness.states.at(-1).dialog);
    covered = false;
    for (let beat = 0; beat < 8; beat++) { harness.heartbeat(); await settle(); }
    const closed = await harness.stateWhere(state => !state.dialog);
    assert.notEqual(closed.state, 'input');
    // A redraw of the answered dialog is never told again.
    await harness.invoke('ui.render', confirm, async () => drawn, { component: 'AskUserQuestion' });
    await settle();
    assert.equal(harness.states.at(-1).dialog, undefined);
  } finally { await harness.close(); }
});

test("an MCP server's request is told while Claude's form is open, and closes with its result", { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    // Claude runs the hook before it draws the form: the request outlives it.
    const asked = await harness.invoke('classic.Elicitation', { hook_event_name: 'Elicitation', mcp_server_name: 'calendar',
      message: 'Which calendar should the event go in?', elicitation_id: 'e-1', mode: 'form',
      requested_schema: { type: 'object', properties: { calendar: { type: 'string', title: 'Calendar', enum: ['Work', 'Home'] } } } }, async () => ({}));
    assert.deepEqual(asked, {});
    const told = await harness.stateWhere(state => state.dialog);
    assert.deepEqual({ header: told.dialog.header, question: told.dialog.question, options: told.dialog.options, answer: told.dialog.answer },
      { header: 'calendar', question: 'Which calendar should the event go in? · Calendar',
        options: [{ label: 'Work' }, { label: 'Home' }, { label: 'Decline' }], answer: { kind: 'choice', values: 2 } });
    assert.equal(told.can_submit, false);
    // Another request's result closes nothing.
    await harness.invoke('classic.ElicitationResult', { hook_event_name: 'ElicitationResult', mcp_server_name: 'calendar',
      elicitation_id: 'e-2', action: 'accept' }, async () => ({}));
    await settle();
    assert.equal(harness.states.at(-1).dialog.id, told.dialog.id);
    await harness.invoke('classic.ElicitationResult', { hook_event_name: 'ElicitationResult', mcp_server_name: 'calendar',
      elicitation_id: 'e-1', action: 'accept', content: { calendar: 'Work' } }, async () => ({}));
    await harness.stateWhere(state => !state.dialog);
  } finally { await harness.close(); }
});

test("an MCP server's form that no longer holds Claude's keys closes", { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    let covered = true;
    harness.$.prompt.read = async () => ({ text: '', cursor: 0 });
    harness.$.prompt.fill = async () => covered ? { isFilled: false, refusal: 'dialog', text: '' } : { isFilled: true, text: '', cursor: 0 };
    await harness.invoke('classic.Elicitation', { hook_event_name: 'Elicitation', mcp_server_name: 'calendar',
      message: 'Go ahead?', elicitation_id: 'e-3', requested_schema: { type: 'object', properties: {} } }, async () => ({}));
    const told = await harness.stateWhere(state => state.dialog);
    assert.deepEqual(told.dialog.answer, { kind: 'confirm' });
    for (let beat = 0; beat < 4; beat++) { harness.heartbeat(); await settle(); }
    assert.ok(harness.states.at(-1).dialog);
    covered = false;
    for (let beat = 0; beat < 4; beat++) { harness.heartbeat(); await settle(); }
    await harness.stateWhere(state => !state.dialog);
  } finally { await harness.close(); }
});

test("each form Claude draws for an MCP server says how its terminal takes an answer, or that only it can", () => {
  const ask = (requested_schema, extra = {}) => describeElicitation({ mcp_server_name: 'srv', message: 'Asks', requested_schema, ...extra });
  assert.deepEqual(ask({ type: 'object', properties: {} }),
    { header: 'srv', question: 'Asks', options: [{ label: 'Accept' }, { label: 'Decline' }], answer: { kind: 'confirm' } });
  assert.deepEqual(ask({ type: 'object', properties: { name: { type: 'string', title: 'Name' } } }),
    { header: 'srv', question: 'Asks · Name', options: [{ label: 'Decline' }], answer: { kind: 'text' } });
  assert.deepEqual(ask({ type: 'object', properties: { c: { type: 'string', enum: ['red', 'green'] } } }),
    { header: 'srv', question: 'Asks · c', options: [{ label: 'red' }, { label: 'green' }, { label: 'Decline' }], answer: { kind: 'choice', values: 2 } });
  // A checkbox: Accept ticks it, unless it starts ticked.
  const check = ticked => ({ header: 'srv', question: 'Asks · I checked it', options: [{ label: 'Accept' }, { label: 'Decline' }], answer: { kind: 'check', ticked } });
  assert.deepEqual(ask({ type: 'object', required: ['ok'], properties: { ok: { type: 'boolean', title: 'I checked it' } } }), check(false));
  assert.deepEqual(ask({ type: 'object', properties: { ok: { type: 'boolean', title: 'I checked it', default: false } } }), check(false));
  assert.deepEqual(ask({ type: 'object', properties: { ok: { type: 'boolean', title: 'I checked it', default: true } } }), check(true));
  assert.deepEqual(ask({ type: 'object', properties: { ok: { type: 'boolean', title: 'I checked it', default: 'true' } } }), check(false));
  const terminalOnly = { header: 'srv', question: 'Asks', options: [] };
  for (const schema of [
    undefined,
    { type: 'object', properties: { a: { type: 'string' }, b: { type: 'string' } } },
    { type: 'object', properties: { ok: { type: 'boolean' }, n: { type: 'boolean' } } },
    { type: 'object', properties: { n: { type: 'number' } } },
    { type: 'object', properties: { e: { type: 'string', format: 'email' } } },
    { type: 'object', properties: { c: { type: 'string', enum: ['a', 'b'], enumNames: ['A', 'B'] } } },
    { type: 'object', properties: { c: { type: 'string', enum: ['Decline', 'b'] } } },
    { type: 'object', properties: { c: { type: 'string', enum: ['1', '2', '3', '4', '5', '6', '7', '8'] } } },
    { type: 'object', properties: { c: { type: 'string', enum: [1, 2] } } },
  ]) assert.deepEqual(ask(schema), terminalOnly, JSON.stringify(schema));
  assert.deepEqual(ask({ type: 'object', properties: {} }, { mode: 'url', url: 'https://example.test' }), terminalOnly);
  // Claude's own confirmations take a digit; more than one question, or several picks, only the terminal.
  const options = [{ label: 'Turn them on', description: '' }, { label: 'Not now', description: 'Later' }];
  assert.deepEqual(describeConfirmation([{ header: 'Mods', question: 'Turn on?', options, multiSelect: false }]),
    { header: 'Mods', question: 'Turn on?', options: [{ label: 'Turn them on' }, { label: 'Not now', description: 'Later' }], answer: { kind: 'pick' } });
  assert.equal(describeConfirmation([{ header: 'Mods', question: 'Turn on?', options, multiSelect: true }]).answer, undefined);
  assert.equal(describeConfirmation([{ question: 'a?', options }, { question: 'b?', options }]).answer, undefined);
  assert.equal(describeConfirmation([{ question: 'a?', options: [...options, ...options, ...options, ...options, { label: 'ninth' }] }]).answer, undefined);
});

// Claude refuses an empty fill under any panel, so that never tells a dialog: its own
// `session.state` does, `busy` in a turn under a panel the person opened.
async function coveredTurn(turnId = 'turn') {
  const harness = await nativeHookHarness();
  // Its first heartbeat over: the beats are counted from here.
  await settle();
  const fills = [];
  harness.$.prompt.read = async () => ({ text: '', cursor: 0 });
  harness.$.prompt.fill = async input => { fills.push(input); return { isFilled: false, refusal: 'dialog', text: '' }; };
  const says = (status, waitingFor) => harness.invoke('session.state', { status, ...(waitingFor ? { waitingFor } : {}) }, async () => ({ status }));
  const beat = async count => { for (let i = 0; i < count; i++) { harness.heartbeat(); await settle(); } };
  await harness.invoke('turn.start', { turnId, text: 'go' }, async () => ({ turnId }));
  await says('busy');
  return { harness, fills, says, beat, told: () => harness.states.filter(state => state.dialog || state.state === 'input') };
}

// Pumps a turn.step whose request ends only when `answer` settles; its stream
// says why the model stopped unless it was `cut`. Every step must return a
// result: Claude treats a streaming hook that returns nothing without reading
// `next(e)` to its end as a wrong shape. `seen.passed` counts the pieces yielded.
function step(harness, answer, e = {}, seen = { passed: 0 }) {
  const beneath = (async function* () {
    yield { kind: 'engine', ref: 1 };
    const { cut, ...result } = (await answer) ?? {};
    if (result.stopReason && !cut) yield { kind: 'stop', stopReason: result.stopReason, usage: null, ref: 2 };
    return result;
  })();
  const stream = harness.invoke('turn.step', { turnId: 'turn', index: 0, model: 'm', messageCount: 1, ...e }, () => beneath);
  return (async () => {
    for (;;) {
      const { done, value } = await stream.next();
      if (!done) seen.passed++;
      else { assert.notEqual(value, undefined, 'turn.step returned no result'); return value; }
    }
  })();
}

test('turn.step forwards every piece and returns the result even when neither an approval nor a reader waits', async () => {
  const turn = await approvedTurn();
  try {
    const pieces = async () => {
      const seen = { passed: 0 };
      assert.deepEqual(await step(turn.harness, Promise.resolve({ stopReason: 'tool_use' }), {}, seen), { stopReason: 'tool_use' });
      return seen.passed;
    };
    assert.equal(await pieces(), 2);
    await turn.asks('first', 'make release');
    assert.equal(await pieces(), 2);
    assert.equal(await turn.repeat('again', 'make release'), 'allow');
    assert.equal(await pieces(), 2);
  } finally { await turn.harness.close(); }
});

test('a dialog of its own that Claude waits on mid-request is told as one, once, and closed the moment it goes on', { timeout: 4000 }, async () => {
  const { harness, fills, says, beat } = await coveredTurn();
  try {
    // As Claude 2.1.354 draws "Session paused" after a flagged message: its request still in flight.
    const answer = deferred();
    const stepped = step(harness, answer.promise);
    await says('waiting', 'dialog open');
    await beat(3);
    assert.equal(harness.states.at(-1).dialog, undefined, 'one that describes itself comes first');
    await beat(1);
    const told = await harness.stateWhere(state => state.dialog);
    assert.equal(told.state, 'input');
    assert.equal(told.can_submit, false);
    assert.deepEqual(told.dialog, { id: told.dialog.id, asks: true, options: [] });
    await beat(30);
    assert.equal(harness.states.at(-1).dialog.id, told.dialog.id);
    assert.equal(fills.length, 0);
    // Answered there: closed with no look, whatever covers the prompt next.
    await says('busy');
    const closed = await harness.stateWhere(state => !state.dialog);
    assert.equal(closed.state, 'running');
    await beat(30);
    assert.equal(harness.states.at(-1).dialog, undefined);
    // Another in the same turn is a new one.
    await says('waiting', 'sandbox request');
    await beat(4);
    const next = await harness.stateWhere(state => state.dialog);
    assert.notEqual(next.dialog.id, told.dialog.id);
    assert.equal(next.dialog.header, 'sandbox request');
    answer.resolve({ turnId: 'turn', index: 0, answer: '', toolUses: [], stopReason: null, usage: null });
    await stepped;
    // Its turn over with no word from Claude: closed too.
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'refusal', isAborted: false }, async () => ({ text: '' }));
    await beat(1);
    assert.equal((await harness.stateWhere(state => !state.dialog)).state, 'idle');
  } finally { await harness.close(); }
});

test('a busy turn under a panel someone left open is never told as asking, whatever it is busy with', { timeout: 8000 }, async () => {
  const { harness, fills, says, beat, told } = await coveredTurn();
  try {
    // The model has not answered, is retried, throws, or is interrupted.
    const answer = deferred();
    const stepped = step(harness, answer.promise);
    await beat(60);
    answer.resolve({ turnId: 'turn', index: 0, answer: '', toolUses: [], stopReason: 'tool_use', usage: null });
    await stepped;
    await assert.rejects(step(harness, Promise.reject(new Error('overloaded')), { index: 1 }), /overloaded/);
    await beat(60);
    // A command says nothing for long, then ends, and a hook runs after it.
    const command = deferred();
    const call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'long', command: 'cargo clippy' }, async () => {
      await harness.invoke('tool.run', { tool: 'Bash', tool_use_id: 'long' }, async () => ({}));
      return command.promise;
    });
    await beat(60);
    command.resolve({ data: {} });
    await call;
    await beat(60);
    // A subagent works.
    await harness.invoke('turn.start', { turnId: 'sub', text: '', agentId: 'a1' }, async () => ({ turnId: 'sub' }));
    await beat(60);
    // The turn's end is slow, and to Claude the open panel then holds an idle session.
    await says('waiting', 'dialog open');
    const ended = deferred();
    const completed = harness.invoke('turn.complete', { turnId: 'turn', reason: 'answer', isAborted: false }, () => ended.promise);
    await beat(60);
    ended.resolve({ text: '' });
    await completed;
    await beat(60);
    assert.equal(harness.states.at(-1).state, 'idle');
    assert.deepEqual(told(), []);
    assert.equal(fills.length, 0);
  } finally { await harness.close(); }
});

test('a panel a message met is told no more once a turn works under it', { timeout: 4000 }, async () => {
  const { harness, says, beat } = await coveredTurn();
  try {
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'answer', isAborted: false }, async () => ({ text: '' }));
    await says('waiting', 'dialog open');
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'under a panel', require_idle: false });
    assert.equal((await harness.settled.promise).status, 'terminal');
    await beat(10);
    assert.equal(harness.states.at(-1).state, 'input');
    // A background subagent's report starts a turn, the panel still open.
    await harness.invoke('turn.start', { turnId: 'woken', text: '' }, async () => ({ turnId: 'woken' }));
    await says('busy');
    await beat(1);
    const working = await harness.stateWhere(state => !state.dialog);
    assert.equal(working.state, 'running');
    assert.equal(working.can_submit, true);
  } finally { await harness.close(); }
});

test('what Claude waits on is told once where its question or permission dialog already is', { timeout: 4000 }, async () => {
  const { harness, says, beat } = await coveredTurn();
  try {
    const answer = deferred();
    const call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'asks', command: 'rm x' }, async () => {
      await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: 'asks', input: { command: 'rm x' }, approver: 'person' }, async () => ({ decision: 'ask' }));
      await harness.invoke('classic.PermissionRequest', { tool_name: 'Bash', tool_input: { command: 'rm x' } }, async () => ({}));
      return answer.promise;
    });
    await says('waiting', 'permission prompt');
    await beat(20);
    const shown = harness.states.at(-1);
    assert.equal(shown.state, 'approval');
    assert.equal(shown.dialog, undefined);
    await says('busy');
    answer.resolve({ data: {} });
    await call;
    assert.equal(harness.states.filter(state => state.dialog).length, 0);
  } finally { await harness.close(); }
});

test('a final reply with broken vendetta links is sent back once, and its turn ends once', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    const checked = [];
    harness.$.process.spawn = async function* ({ argv, input }) {
      assert.equal(argv.at(-1), 'check-links');
      checked.push(input);
      yield { stream: 'stdout', text: JSON.stringify({ unresolved: [{ link: 'vendetta://conversation/00', reason: 'no conversation Vendetta knows has it' }] }) };
      return { code: 0, signal: null };
    };
    const reply = 'Done: [the fix](vendetta://conversation/00).';
    const stop = active => harness.invoke('classic.Stop', { hook_event_name: 'Stop', stop_hook_active: active, last_assistant_message: reply }, async () => ({}));
    await harness.invoke('turn.start', { turnId: 't1', text: 'go' }, async () => ({ turnId: 't1' }));
    const blocked = await stop(false);
    assert.match(blocked.block, /open nothing:\n- vendetta:\/\/conversation\/00: no conversation/);
    assert.match(blocked.block, /whole reply again/);
    // The turn goes on: a second stop in it passes unchecked, whatever it holds.
    assert.deepEqual(await stop(true), {});
    assert.deepEqual(await stop(false), {});
    assert.equal(checked.length, 1);
    assert.ok(!harness.states.slice(1).some(state => state.state === 'idle'), 'idle before the turn completed');
    await harness.invoke('turn.complete', { turnId: 't1', reason: 'end_turn', isAborted: false }, async () => ({ text: reply }));
    assert.equal(harness.states.filter(state => state.state === 'idle').length, 1);
    // A reply with no link, or a check that cannot answer, passes.
    await harness.invoke('turn.start', { turnId: 't2', text: 'go' }, async () => ({ turnId: 't2' }));
    assert.deepEqual(await harness.invoke('classic.Stop', { hook_event_name: 'Stop', stop_hook_active: false, last_assistant_message: 'No links.' }, async () => ({})), {});
    await harness.invoke('turn.start', { turnId: 't3', text: 'go' }, async () => ({ turnId: 't3' }));
    harness.$.process.spawn = async function* () { yield { stream: 'stdout', text: 'not json' }; return { code: 1 }; };
    assert.deepEqual(await stop(false), {});
    assert.equal(checked.length, 1);
    // Another hook's block in a turn keeps its text, the links' after it.
    harness.$.process.spawn = async function* () {
      yield { stream: 'stdout', text: JSON.stringify({ unresolved: [{ link: 'vendetta://conversation/00', reason: 'gone' }] }) };
      return { code: 0, signal: null };
    };
    await harness.invoke('turn.start', { turnId: 't4', text: 'go' }, async () => ({ turnId: 't4' }));
    const both = await harness.invoke('classic.Stop', { hook_event_name: 'Stop', stop_hook_active: false, last_assistant_message: reply },
      async () => ({ block: 'Vendetta: uncommitted changes you made: a.rs.' }));
    assert.match(both.block, /^Vendetta: uncommitted changes you made: a.rs.\n\nVendetta: these links/);
  } finally { await harness.close(); }
});

test('a vendetta.toml the agent writes is checked, and only an error goes back with the result', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    const checked = [];
    let answer = { error: 'agents.lead: unknown field `brif`' };
    harness.$.process.spawn = async function* ({ argv }) {
      assert.equal(argv.at(-2), 'check-project');
      checked.push(argv.at(-1));
      yield { stream: 'stdout', text: JSON.stringify({ path: argv.at(-1), ...answer }) };
      return { code: 0, signal: null };
    };
    const write = (tool_name, file_path) => harness.invoke('classic.PostToolUse',
      { hook_event_name: 'PostToolUse', tool_name, tool_input: { file_path }, tool_response: {} },
      async () => ({ additionalContext: ['another hook'] }));
    const told = await write('Write', '/project/vendetta.toml');
    assert.equal(told.additionalContext[0], 'another hook');
    assert.match(told.additionalContext[1], /^Vendetta: \/project\/vendetta.toml does not check: agents.lead: unknown field `brif`\n/);
    // Another file, or a relative path, is not checked; one that checks adds nothing.
    assert.deepEqual(await write('Edit', '/project/README.md'), { additionalContext: ['another hook'] });
    assert.deepEqual(await write('Read', '/project/vendetta.toml'), { additionalContext: ['another hook'] });
    answer = { error: null };
    assert.deepEqual(await write('Edit', '/project/vendetta.toml'), { additionalContext: ['another hook'] });
    assert.deepEqual(checked, ['/project/vendetta.toml', '/project/vendetta.toml']);
  } finally { await harness.close(); }
});

test('an info-only panel is answered in the chat and never run; a panel is refused unrun', async () => {
  const { bridge, $, calls } = fixture();
  const ran = [];
  $.command = { run: async input => { ran.push(input); return {}; }, list: async () => [] };
  $.state = { get: async () => ({ value: undefined }) };
  $.engine = {
    servers: async () => ({ value: [{ name: 'github', scope: 'user', state: 'connected' }, { name: 'jira', scope: 'project', state: 'failed' }] }),
    plugins: async () => ({ value: [{ name: 'vendetta', scope: 'user', state: 'enabled' }] }),
    rules: async () => ({ value: { rules: [{ behavior: 'allow', rule: 'Bash(ls:*)', source: 'userSettings' }], directories: [] } }),
    mode: async () => ({ value: 'default' }),
  };
  $.session.usage = async () => ({ context: { breakdown: { mcpTools: [{ name: 'a', serverName: 'github' }, { name: 'b', serverName: 'github' }],
    memoryFiles: [{ path: '/project/CLAUDE.md', type: 'Project', tokens: 1234 }], agents: [], skills: { skillFrontmatter: [] } } } });
  $.session.version = async () => ({ version: '2.1.336', base: '2.1.336', builtAt: '2026-12-01T10:00:00Z' });
  $.settings = { read: async () => ({ hooks: { PreToolUse: [{ matcher: 'Bash', hooks: [{ type: 'command', command: 'guard.sh' }] }] } }) };
  const settled = () => calls.filter(c => c.url.endsWith('/settle')).at(-1).body;
  const send = async (text, n, more) => bridge.dispatch($, { id: String(n).repeat(32), session_id: 'session', op: 'submit', text, ...more }, bridge.socket);
  await send('/mcp', 1);
  assert.equal(settled().status, 'accepted');
  assert.equal(settled().output, 'MCP servers (2):\n• github (user): connected, 2 tools\n• jira (project): failed');
  await send('/memory', 2);
  assert.equal(settled().output, 'Memory files loaded (1):\n• Project: /project/CLAUDE.md (1.2k tokens)');
  await send('/hooks', 3);
  assert.equal(settled().output, 'Hooks in settings (1):\n• PreToolUse [Bash]: guard.sh');
  await send('/permissions', 4);
  assert.equal(settled().output, 'Permission mode: default\n\nAllow (1):\n• Bash(ls:*) (userSettings)');
  await send('/doctor', 5);
  assert.equal(settled().output, 'Claude Code 2.1.336, built 2026-12-01\nPlugins: 1 on\nMCP servers: 1 connected; jira (failed)\nPermission mode: default');
  await send('/tasks', 6);
  assert.equal(settled().output, 'Nothing runs in the background.');
  await send('/tasks', 6, { background: [{ id: 'b1', kind: 'shell' }, { id: 'm1', kind: 'monitor' }, { id: 'a1', kind: 'subagent' }] });
  assert.equal(settled().output, 'Running in the background (2):\n• Shell: b1\n• Monitor: m1');
  for (const [text, n] of [['/config', 7], ['/model', 8], ['/mcp enable jira', 9]]) {
    await send(text, n);
    assert.equal(settled().status, 'rejected', text);
    assert.equal(settled().output, `/${text.slice(1).split(' ')[0]} opens a panel in Claude's terminal; run it there.`, text);
  }
  assert.deepEqual(ran, []);
  assert.equal(bridge.pending, null);
});

test('a post Claude refuses until its organization policy loads tells the helper, at most every 20 s', async () => {
  const { bridge, $ } = fixture();
  let now = 1000;
  $.clock = { now: async () => now };
  const notes = [];
  $.process = { spawn: async function* ({ argv, input }) { notes.push({ argv, input: JSON.parse(input) }); } };
  $.http.fetch = async () => { throw new Error("Couldn't verify your organization's policy for network access from plugins"); };
  await bridge.publish($);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(notes.length, 1);
  assert.equal(notes[0].argv[1], 'bridge-note');
  assert.deepEqual(notes[0].input, { v: 1, session_id: 'session' });
  await bridge.publish($);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(notes.length, 1);
  now += 20000;
  await bridge.publish($);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(notes.length, 2);
  // Any other failure tells nothing.
  now += 20000;
  $.http.fetch = async () => { throw new Error('connect ENOENT'); };
  await bridge.publish($);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(notes.length, 2);
});

test('the helper starts from /, so a session whose folder was deleted still gets one', { timeout: 2000 }, async () => {
  const { bridge, $ } = fixture();
  const started = [];
  $.process = helperProcess({ opened: (request, bootstrap) => started.push({ ...request, bootstrap }) });
  bridge.spawn($);
  await settle();
  assert.equal(started.length, 1);
  assert.equal(started[0].cwd, '/');
  assert.equal(started[0].bootstrap.cwd, '/project');
});

test('the helper is told everything on its pipe, and one of the release before with requests', { timeout: 4000 }, async () => {
  for (const pipe of [true, false]) {
    const harness = await nativeHookHarness({ pipe });
    try {
      await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
      await harness.invoke('turn.complete', { turnId: 'turn', reason: 'completed', isAborted: false }, async () => ({ text: '' }));
      await harness.stateWhere(state => state.state === 'idle');
      harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'hello' });
      assert.equal((await harness.settled.promise).status, 'accepted');
      for (const event of ['state', 'poll', 'settle']) {
        assert.equal(harness.helped.includes(event), pipe, event);
        assert.equal(harness.posted.includes(`http://localhost/${event}`), !pipe, event);
      }
    } finally { await harness.close(); }
    assert.equal(harness.helpersClosed, 1);
  }
});

test('answers on the pipe are taken by number, in pieces and out of turn; a failure, a silence, and an end each fail what waits', { timeout: 4000 }, async () => {
  const { bridge, $ } = fixture();
  $.http.fetch = async () => assert.fail('nothing is posted');
  const said = [];
  const over = deferred();
  $.process = helperProcess({ hello: { pipe: true }, over: () => over.promise,
    heard: async (event, body, say) => { said.push({ event, body, say }); return null; } });
  bridge.publish = async () => {};
  bridge.poll = async () => {};
  bridge.spawn($);
  await settle();
  const asks = ['row', 'delivery', 'settle', 'poll', 'commands'].map(event => bridge.post($, bridge.socket, event, { v: 1, of: event }));
  const [row, delivery, settleAsk, poll, commands] = asks;
  await settle();
  assert.deepEqual(said.map(({ event }) => event), ['row', 'delivery', 'settle', 'poll', 'commands']);
  assert.deepEqual(said[0].body, { v: 1, of: 'row' });
  const { say } = said[0];
  say('{"v":1,"re":2,"ok":true}\n{"v":1,"news":"of a later release"}\n{"v":1,"re"');
  say(':1,"ok":true,"which":"row"}\n{"v":1,"re":3,"ok":false,"failed":true}\n');
  assert.deepEqual(await delivery, { v: 1, ok: true });
  assert.deepEqual(await row, { v: 1, ok: true, which: 'row' });
  await assert.rejects(settleAsk);
  // One never answered is given up, a poll later than the rest; not at the first look, just after it was asked.
  bridge.overdue(30000);
  assert.equal(bridge.child.waiting.size, 2);
  bridge.overdue(30000);
  await assert.rejects(commands);
  assert.equal(bridge.child.waiting.size, 1);
  // The helper holds an idle session's poll for 60 s.
  bridge.overdue(30000);
  assert.equal(bridge.child.waiting.size, 1);
  over.resolve();
  await assert.rejects(poll);
  assert.equal(bridge.child, null);
  assert.equal(bridge.socket, null);
  // More than a line takes is refused before it is sent.
  const count = said.length;
  bridge.child = { pipe: true, socket: '/s', asked: 0, waiting: new Map() };
  await assert.rejects(bridge.post($, '/s', 'state', { pad: 'x'.repeat(262144) }));
  assert.equal(said.length, count);
});

test('a prompt that comes again under its id is only told how it stands', { timeout: 4000 }, async () => {
  const { bridge, $, calls } = fixture();
  $.taken = heldStore();
  $.held = heldStore();
  const submitted = [];
  $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
  const send = (n, text, by = bridge) => by.dispatch($, { id: String(n).repeat(32), session_id: 'session', op: 'submit', text }, by.socket);
  const last = async () => {
    for (let i = 0; i < 5; i++) await settle();
    const { status, delivery } = calls.filter(({ url }) => url.endsWith('/settle')).at(-1).body;
    return [status, delivery];
  };
  await send(1, 'one');
  assert.deepEqual(await last(), ['accepted', 'read']);
  await send(1, 'one');
  assert.deepEqual(await last(), ['accepted', 'read']);
  assert.deepEqual(submitted, ['one']);
  // Held behind a turn, it is held once.
  bridge.currentTurn = 'turn'; bridge.state = 'running';
  await send(2, 'two');
  await send(2, 'two');
  assert.deepEqual(await last(), ['accepted', 'waiting']);
  assert.deepEqual((await $.held.get()).value.map(({ text }) => text), ['two']);
  // Refused, it is new when it comes again.
  bridge.suspended = false; bridge.currentTurn = null; bridge.state = 'idle';
  await $.held.set([], (await $.held.get()).version);
  $.prompt.submit = async () => ({ drop: 'no' });
  await send(3, 'three');
  assert.deepEqual(await last(), ['rejected', undefined]);
  $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
  await send(3, 'three');
  assert.deepEqual(submitted, ['one', 'three']);
  // The Mod that gave it was replaced before it heard: nobody here can say.
  $.prompt.submit = () => { submitted.push('four'); return new Promise(() => {}); };
  void send(4, 'four');
  for (let i = 0; i < 5; i++) await settle();
  const next = new NativeBridge();
  Object.assign(next, { session: 'session', cwd: '/project', socket: bridge.socket, state: 'idle' });
  await send(4, 'four', next);
  assert.deepEqual(await last(), ['uncertain', undefined]);
  await send(1, 'one', next);
  assert.deepEqual(await last(), ['accepted', 'read']);
  assert.deepEqual(submitted, ['one', 'three', 'four']);
  // What cannot be noted is not given.
  $.taken.set = async () => ({ isSet: false });
  await send(5, 'five', next);
  assert.deepEqual(await last(), ['rejected', undefined]);
  assert.deepEqual(submitted, ['one', 'three', 'four']);
});

// The reply as whoever reads along holds it, from the lines sent, as the helper takes them.
function alongside() {
  const reply = new LiveReply();
  const seen = { lines: [], blocks: new Map(), fails: false };
  let due = null;
  reply.watch(true, async pieces => {
    if (seen.fails) throw new Error('too much waits on this pipe');
    seen.lines.push(pieces);
    for (const { block, whole, text, source, gone } of pieces) {
      const held = seen.blocks.get(block);
      assert.ok(whole || held, 'more of a block never begun');
      if (gone) seen.blocks.delete(block);
      else seen.blocks.set(block, { text: (whole ? '' : held.text) + text, source });
    }
  }, (_, run) => { assert.equal(due, null, 'one timer at a time'); due = run; });
  seen.tick = async () => { const run = due; due = null; run?.(); await settle(); return Boolean(run); };
  seen.all = async () => { while (await seen.tick()); return [...seen.blocks.values()].map(({ text, source }) => [text, source]); };
  const text = said => reply.piece({ kind: 'text', index: 0, text: said });
  const engine = () => reply.piece({ kind: 'engine', ref: 1 });
  const row = (uuid, more = {}) => reply.row({ uuid, message: { content: [{ type: 'text', text: '' }] }, ...more });
  return { reply, seen, text, engine, row };
}

test('what is written goes in one line each time, and each block becomes its row', async () => {
  const { reply, seen, text, engine, row } = alongside();
  assert.equal(reply.begins({ agentId: 'child' }), false);
  assert.equal(reply.begins({}), true);
  engine();
  text('Hel'); text('lo');
  assert.deepEqual(await seen.all(), [['Hello', undefined]]);
  assert.equal(seen.lines.length, 1);
  text(' you'); engine();
  row('child-row', { agentId: 'child' });
  reply.row({ uuid: 'thought', message: { content: [{ type: 'thinking' }] } });
  row('row-1');
  engine(); engine();
  reply.piece({ kind: 'thinking', index: 1, text: 'hidden' });
  text('Second'); engine(); row('row-2'); engine();
  assert.deepEqual(await seen.all(), [['Hello you', 'row-1'], ['Second', 'row-2']]);
  assert.equal(await seen.tick(), false, 'nothing is sent while nothing is new');
});

test('text a request cut off had goes as it is made again; after Escape it is its row; sent back by a Stop hook, its rows go', async () => {
  const { reply, seen, text, engine, row } = alongside();
  reply.begins({});
  text('Cut'); engine();
  assert.deepEqual(await seen.all(), [['Cut', undefined]]);
  engine();
  assert.deepEqual(await seen.all(), []);
  text('Again'); engine(); row('row'); engine();
  // The next response is cut off for good, and Claude makes a new one.
  text('Lost');
  assert.deepEqual(await seen.all(), [['Again', 'row'], ['Lost', undefined]]);
  reply.begins({});
  text('Sofar');
  row('after-escape');
  reply.lost();
  assert.deepEqual(await seen.all(), [['Again', 'row'], ['Sofar', 'after-escape']]);
  reply.sentBack();
  assert.deepEqual(await seen.all(), [['Again', 'row']]);
});

test('a line the pipe refuses is told whole later; a long text goes in parts that split no character', async () => {
  const { reply, seen, text, engine, row } = alongside();
  reply.begins({});
  text('One');
  await seen.tick();
  seen.fails = true;
  text(' two');
  await seen.tick();
  seen.fails = false;
  text(' three');
  assert.deepEqual(await seen.all(), [['One two three', undefined]]);
  const long = `x${'😀'.repeat(40000)}`;
  text(long); engine(); row('row');
  assert.deepEqual(await seen.all(), [[`One two three${long}`, 'row']]);
  for (const line of seen.lines) assert.ok(JSON.stringify(line).length < 200000 && line.every(({ text }) => text.isWellFormed()));
});

test('blocks a refused line held go again before newer ones, as the helper takes them', async () => {
  const { reply, seen, text, engine, row } = alongside();
  reply.begins({});
  text('Short'); engine(); row('one'); engine();
  text('y'.repeat(40000));
  seen.fails = true;
  await seen.tick();
  seen.fails = false;
  assert.deepEqual(await seen.all(), [['Short', 'one'], ['y'.repeat(40000), undefined]]);
  assert.equal(seen.lines[0][0].text, 'Short');
});

test('half a character at the end of a block holds up neither the timer nor its row, and a block has an end', async () => {
  const { reply, seen, text, engine, row } = alongside();
  reply.begins({});
  text('Hi \ud83d');
  assert.deepEqual(await seen.all(), [['Hi ', undefined]]);
  text('\ude00 there \ud83d'); engine(); row('row');
  assert.deepEqual(await seen.all(), [['Hi 😀 there ', 'row']]);
  engine(); text('z'.repeat(300000)); text('more');
  const [, [long]] = await seen.all();
  assert.equal(long.length, 256 * 1024);
});

test('as another conversation begins, nothing of the one before is told on', { timeout: 4000 }, async () => {
  for (const refused of [false, true]) {
    const { reply, seen, text, engine, row } = alongside();
    reply.begins({});
    text('Before'); engine(); row('before'); engine();
    text('Still');
    seen.fails = refused;
    // The line is on its way, or gathers yet, as the conversation ends.
    const sending = refused ? seen.tick() : null;
    reply.clear();
    await sending;
    seen.fails = false;
    text(' said');
    row('late');
    reply.sentBack();
    assert.deepEqual(await seen.all(), []);
    reply.begins({});
    text('After');
    assert.deepEqual(await seen.all(), [['After', undefined]]);
  }

  // `/clear` is one, in the session itself.
  let session = 'session';
  const harness = await nativeHookHarness({ sessionId: async () => session });
  const cleared = LiveReply.prototype.clear;
  let clears = 0;
  LiveReply.prototype.clear = function () { clears++; return cleared.call(this); };
  try {
    await idle(harness);
    clears = 0;
    await harness.invoke('session.end', { reason: 'clear', sessionId: 'session' }, async () => { session = 'fresh'; return {}; });
    assert.ok(clears >= 1);
  } finally { LiveReply.prototype.clear = cleared; await harness.close(); }
});

test('with nobody reading along nothing is read or sent; who comes back gets the open block whole', { timeout: 4000 }, async () => {
  const { reply, seen, text } = alongside();
  reply.begins({});
  text('Open');
  await seen.all();
  const { send, after } = reply;
  reply.watch(false);
  text(' and on');
  await seen.all();
  assert.equal(seen.lines.length, 1);
  reply.watch(true, send, after);
  assert.deepEqual(await seen.all(), [['Open and on', undefined]]);
  reply.watch(false);
  assert.equal(reply.begins({}), false);

  // In the session itself, by the helper's word with a poll's answer.
  const harness = await nativeHookHarness();
  const piece = LiveReply.prototype.piece;
  let read = 0;
  LiveReply.prototype.piece = function (value) { read++; return piece.call(this, value); };
  try {
    const readCount = async () => {
      read = 0;
      const seen = { passed: 0 };
      assert.deepEqual(await step(harness, Promise.resolve({ stopReason: 'end_turn' }), {}, seen), { stopReason: 'end_turn' });
      assert.equal(seen.passed, 2);
      return read;
    };
    const asked = async count => { while (harness.polls.length < count) await settle(); };
    assert.equal(harness.states.at(-1).live, true);
    assert.equal(await readCount(), 0);
    await asked(1);
    harness.answer({ command: null, again: true, live: true });
    await asked(2);
    assert.equal(await readCount(), 2);
    harness.answer({ command: null, again: true });
    await asked(3);
    assert.equal(await readCount(), 0);
  } finally { LiveReply.prototype.piece = piece; await harness.close(); }
});
