import test from 'node:test';
import assert from 'node:assert/strict';
import { webcrypto } from 'node:crypto';
import { describeQuestion, nativeAnswer, questionRace, sameNativeAnswer } from '../hooks/questions.js';
import { TaskSnapshots } from '../hooks/tasks.js';
import { NativeBridge, ComposerReadiness, approvalText, commandList, describeConfirmation, describeElicitation, heldBand, sharedPluginDirs, shownInput, shownUsage, skillDescription, skillsReminder } from '../hooks/bridge.js';
import { register } from '../hooks/register.js';
import { cleanTitle, fallbackTitle } from '../hooks/titles.js';
import { CONTINUE } from '../hooks/continuation.js';

const id = 'a'.repeat(32);
const commandId = 'b'.repeat(32);
const input = () => ({ tool: 'AskUserQuestion', tool_use_id: 'tool-1', questions: [{ question: 'Which?', header: 'Pick', options: [{ label: 'A', description: 'First' }, { label: 'B', description: 'Second', preview: 'preview' }], multiSelect: false }] });
const answer = (overrides = {}) => ({ id: commandId, session_id: 'session', op: 'answer', question_id: id, cancel: false, answers: [{ id: '0', selected_options: ['A'] }], ...overrides });
const fixture = () => {
  const bridge = new NativeBridge();
  bridge.session = 'session'; bridge.cwd = '/project'; bridge.socket = '/private/control'; bridge.state = 'idle';
  const calls = [];
  const $ = { session: { id: async () => 'session', cwd: async () => '/project' }, http: { fetch: async (url, init) => { calls.push({ url, body: JSON.parse(init.body) }); return { ok: true, text: '{"v":1,"ok":true}' }; } }, prompt: { submit: async ({ text }) => ({ text }) } };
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
    if (guard === 'permission') bridge.tools.set('permission-pending', { tool: 'Bash', checking: true });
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

// Exercise the registered lifecycle hooks and the real poll/dispatch path.
// Only the declared host API is simulated; bridge state is observed over /state.
async function nativeHookHarness({ starting = async () => {}, sessionId = async () => 'session', wait = true } = {}) {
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
  const store = new Map();
  const clockNow = { value: 1_000_000 };
  let queued = null;
  register((event, matcher, fn) => { hooks.push({ event, matcher: fn ? matcher : null, fn: fn ?? matcher }); });
  const $ = {
    session: { id: () => sessionId(), cwd: async () => '/project' },
    clock: {
      now: async () => clockNow.value,
      every: (ms, fn) => { timers.set(ms, fn); return { cancel: () => timers.delete(ms) }; },
      after: (ms, fn) => { const pause = { ms, fn, live: true }; pauses.push(pause); return { cancel: () => { pause.live = false; } }; },
    },
    process: { spawn: async function* () {
      yield { stream: 'stdout', text: JSON.stringify({ v: 1, control_socket: '/private/control', identity: { provider: 'claude', pid: 123, process_start: '456', session_id: 'session' } }) + '\n' };
      await stopped.promise;
      return { code: 0, signal: null };
    } },
    http: { fetch: async (url, init) => {
      const body = JSON.parse(init.body);
      let response = { v: 1, ok: true };
      if (url.endsWith('/state')) {
        states.push(body);
        ready.resolve();
        for (const waiter of waiters) if (waiter.matches(body)) waiter.resolve(body);
      } else if (url.endsWith('/poll')) {
        response = { v: 1, command: queued };
        queued = null;
      } else if (url.endsWith('/settle')) { settles.push(body); settled.resolve(body); }
      else if (url.endsWith('/delivery')) deliveries.push(body);
      return { ok: true, text: JSON.stringify(response) };
    } },
    prompt: { submit: async ({ text }) => ({ text }) },
    env: { get: async () => undefined },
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
  await invoke('session.start', { cwd: '/project', isInteractive: true, surface: 'terminal' },
    async () => { await starting(invoke); return { cwd: '/project' }; });
  if (wait) await ready.promise;
  return {
    $, invoke, states, settled, settles, deliveries, store, pauses, clockNow, timers, ready,
    poll(command) { queued = command; timers.get(250)(); },
    heartbeat() { timers.get(500)(); },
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

test('root API-error completion restores idle and permits the next remote prompt', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    await harness.invoke('turn.start', { turnId: 'failed-turn', text: 'first' }, async () => ({ turnId: 'failed-turn' }));
    const completed = { text: '' };
    assert.equal(await harness.invoke('turn.complete', { turnId: 'failed-turn', reason: 'error', isAborted: false }, async () => completed), completed);
    assert.equal(harness.states.at(-1).state, 'idle');
    assert.equal(harness.states.at(-1).can_submit, true);
    let received;
    harness.$.prompt.submit = async args => { received = args; return { text: args.text }; };
    harness.poll({ id: commandId, session_id: 'session', op: 'submit', text: 'try again', require_idle: true });
    assert.equal((await harness.settled.promise).status, 'accepted');
    assert.deepEqual(received, { text: 'try again', asUser: true });
  } finally { await harness.close(); }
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

test('a running tool takes queued prompts once its check allows it, and a prompt once entered, without waiting for a heartbeat', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  const local = deferred();
  let call;
  try {
    const entered = deferred();
    const entering = harness.invoke('prompt.submit', { text: 'run', origin: { kind: 'user' } }, () => entered.promise);
    await harness.stateWhere(state => state.state === 'running' && !state.can_submit);
    entered.resolve({ text: 'run' });
    await entering;
    assert.equal(harness.states.at(-1).can_submit, true);
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    const e = { tool: 'Bash', tool_use_id: 'tool-3', command: 'sleep 9' };
    const before = harness.states.length;
    call = harness.invoke('tool.call', e, () => local.promise);
    await harness.stateWhere(state => harness.states.length > before && state.state === 'running');
    await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: 'tool-3', input: {} }, async () => {
      assert.equal(harness.states.at(-1).can_submit, false);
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

test('an ask for the person blocks remote input until its call ends, its turn running after', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  const local = deferred();
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    const e = { tool: 'Bash', tool_use_id: 'tool-2', command: 'true' };
    const before = harness.states.length;
    call = harness.invoke('tool.call', e, () => local.promise);
    // An ordinary running tool accepts a queued prompt until its permission check asks.
    await harness.stateWhere(state => harness.states.length > before && state.state === 'running' && state.can_submit);
    await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: 'tool-2', input: {}, approver: 'person' }, async () => ({ decision: 'ask' }));
    assert.equal((await harness.stateWhere(state => state.state === 'unknown')).can_submit, false);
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

test('a call that runs after its ask, as auto mode reviews it, reads running through the run; a refused one once it ends (#225)', { timeout: 2000 }, async () => {
  for (const decision of ['ask', 'deny']) {
    const harness = await nativeHookHarness();
    const local = deferred();
    let call;
    try {
      await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
      const started = harness.states.length;
      call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'tool-4', command: 'make' }, () => local.promise);
      await harness.stateWhere(state => harness.states.length > started && state.state === 'running' && state.can_submit);
      // Auto mode's check reads as an ask for the person; its classifier decides after.
      await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: 'tool-4', input: {}, approver: 'person' }, async () => ({ decision }));
      assert.equal((await harness.stateWhere(state => state.state === 'unknown')).can_submit, false, decision);
      if (decision === 'ask') {
        const before = harness.states.length;
        await harness.invoke('tool.run', { tool: 'Bash', tool_use_id: 'tool-4', command: 'make' }, async () => ({ text: '' }));
        const running = await harness.stateWhere(state => harness.states.length > before && state.state === 'running');
        assert.equal(running.can_submit, true);
      }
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
    await new Promise(resolve => setTimeout(resolve, 20));
    assert.equal(harness.states.length, before);
  } finally { await harness.close(); }
});

const permission = async (harness, { id, agent, tool = 'Bash', input = { command: 'rm -f sheets/*' }, approver = 'person', decision }) => {
  await harness.invoke('tool.check', { tool, tool_use_id: id, input, approver, ...(agent ? { agentId: agent } : {}) }, async () => ({ decision: 'ask' }));
  await harness.invoke('classic.PermissionRequest', { hook_event_name: 'PermissionRequest', tool_name: tool, tool_input: input, ...(agent ? { agent_id: agent } : {}) },
    async () => (decision ? { decision } : {}));
};

test('a background subagent\'s permission dialog reads as an approval until its call ends', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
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
    // A subagent's dialog outlives the main loop's call, until its own turn ends.
    await permission(harness, { id: 'child-bash', agent: 'child' });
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
  while (harness.settles.length < count) await new Promise(resolve => setTimeout(resolve, 5));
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
  await bridge.responded(api);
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
  await responded.responded(api);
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

test('Escape in the terminal stands until the person types; Vendetta\'s own abort is not one', () => {
  const bridge = new NativeBridge();
  // Vendetta aborted this turn itself.
  bridge.aborting = 'own';
  bridge.turnEnded({ turnId: 'own', reason: 'aborted' });
  assert.equal(bridge.stopped, false);
  assert.equal(bridge.aborting, null);
  bridge.turnEnded({ turnId: 'answered', reason: 'answer' });
  assert.equal(bridge.stopped, false);
  // The person's Escape.
  bridge.turnEnded({ turnId: 'escaped', reason: 'aborted' });
  assert.equal(bridge.stopped, true);
  assert.equal(bridge.snapshot().stopped, true);
  // A Mod's prompt, or a dropped one, is not the person's input.
  bridge.inputEntered({ text: 'from vendetta', origin: { kind: 'plugin', name: 'vendetta', asUser: true } }, { text: 'from vendetta' });
  bridge.inputEntered({ text: 'typed' }, { drop: 'blocked' });
  assert.equal(bridge.stopped, true);
  bridge.inputEntered({ text: 'typed' }, { text: 'typed' });
  assert.equal(bridge.stopped, false);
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

test('a call shows only the first line of its input\'s string fields', () => {
  const long = 'x'.repeat(300);
  assert.deepEqual(shownInput({ tool: 'Bash', tool_use_id: 'id', agentId: 'child', consent: 'yes', requestMeta: { a: 'b' },
    command: '\n  git status\n  git diff', paths: ['a', 'b'], mixed: ['a', 1], timeout: 5, nested: { command: 'no' },
    empty: '  ', [`k${'y'.repeat(64)}`]: 'dropped', file_path: long }),
  { command: 'git status', paths: 'a b', empty: '', file_path: 'x'.repeat(200) });
});

test('a permission dialog shows its command and edit text whole, clipped', () => {
  const long = 'y'.repeat(2100);
  assert.deepEqual(approvalText({ command: 'cd /tmp &&\r\n  ls\u0007 -la\n\n', description: 'List it', file_path: '/a',
    old_string: 'a\n\tb', new_string: '   ', content: long, timeout: 5 }),
  { command: 'cd /tmp &&\n  ls  -la', old_string: 'a\n\tb', content: 'y'.repeat(1999) + '\u2026' });
  assert.deepEqual(approvalText(null), {});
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

test('unknown slash text is rejected before dispatch; a failed run is uncertain', async () => {
  const { bridge, $, calls } = fixture();
  let runs = 0;
  $.command = { list: async () => [{ name: 'goal' }], run: async () => { runs++; throw new Error('refused'); } };
  await bridge.dispatch($, { id, session_id: 'session', op: 'submit', text: '/tmp/file is broken', require_idle: false }, bridge.socket);
  assert.equal(runs, 0);
  assert.equal(calls.filter(c => c.url.endsWith('/settle')).at(-1).body.status, 'rejected');
  await bridge.dispatch($, { id, session_id: 'session', op: 'submit', text: '/goal', require_idle: false }, bridge.socket);
  assert.equal(runs, 1);
  assert.equal(calls.filter(c => c.url.endsWith('/settle')).at(-1).body.status, 'uncertain');
  assert.equal(bridge.pending, null);
});

test('a command whose dialog holds the terminal is told, and the session takes nothing until it is answered', async () => {
  const { bridge, $, calls } = fixture();
  const run = deferred();
  let fills = 0;
  let dialog = false;
  $.clock = { after: (ms, callback) => { const timer = setTimeout(callback, 1); return { cancel: () => clearTimeout(timer) }; } };
  $.prompt.fill = async ({ text, mode }) => { fills++; assert.equal(text, ''); assert.equal(mode, 'append'); return dialog ? { isFilled: false, refusal: 'dialog', text: '' } : { isFilled: true, text: '' }; };
  $.command = { list: async () => [{ name: 'model' }], run: () => run.promise };
  const settled = () => calls.filter(c => c.url.endsWith('/settle')).map(c => c.body.status);
  const states = () => calls.filter(c => c.url.endsWith('/state')).map(c => c.body);
  const dispatched = bridge.dispatch($, { id, session_id: 'session', op: 'submit', text: '/model opus', require_idle: false }, bridge.socket);
  // Slow, with no dialog: the run is awaited, the switch is the owner's.
  while (fills < 2) await new Promise(resolve => setTimeout(resolve, 2));
  assert.deepEqual(settled(), []);
  assert.equal(bridge.switchChosen({ source: 'command', requested_model: 'Opus' }), true);
  assert.equal(bridge.switchChosen({ source: 'command', requested_model: 'sonnet' }), false);
  assert.equal(bridge.switchChosen({ source: 'picker', requested_model: 'opus' }), false);
  dialog = true;
  while (!settled().length) await new Promise(resolve => setTimeout(resolve, 2));
  assert.deepEqual(settled(), ['terminal']);
  assert.equal(bridge.canSubmit(), false);
  assert.equal(bridge.snapshot().terminal_prompt, 'model');
  // Answered in the terminal: nothing more is told, and input opens again.
  run.resolve({ text: 'Set model to Opus 5.5' });
  await dispatched;
  assert.deepEqual(settled(), ['terminal']);
  assert.equal(bridge.pending, null);
  assert.equal(bridge.canSubmit(), true);
  assert.equal(bridge.snapshot().terminal_prompt, undefined);
  assert.equal(bridge.switchChosen({ source: 'command', requested_model: 'opus' }), false);
  assert.ok(states().length);
});

// Owner, 2026-12-02: /compact from the app outlasted the helper's deadline and
// read uncertain. One still running with no dialog is accepted; what comes
// meanwhile waits held and goes once it has run.
test('a long command like /compact is accepted while it runs, and prompts sent meanwhile wait for it', async () => {
  const { bridge, $, calls } = fixture();
  const run = deferred();
  let now = 0;
  const submitted = [];
  $.clock = { now: async () => now, after: (ms, callback) => { const timer = setTimeout(() => { now += ms; callback(); }, 1); return { cancel: () => clearTimeout(timer) }; } };
  $.prompt.fill = async () => ({ isFilled: true, text: '' });
  $.prompt.submit = async ({ text }) => { submitted.push(text); return { text }; };
  $.held = heldStore();
  $.command = { list: async () => [{ name: 'compact' }], run: () => run.promise };
  const settled = () => calls.filter(c => c.url.endsWith('/settle')).map(c => c.body.status);
  await bridge.dispatch($, { id, session_id: 'session', op: 'submit', text: '/compact', require_idle: false }, bridge.socket);
  assert.deepEqual(settled(), ['accepted']);
  assert.equal(bridge.pending, null);
  assert.equal(bridge.canSubmit(), true);
  // Sent while it compacts: held, accepted as waiting, not yet submitted.
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'after compaction', require_idle: false }, bridge.socket);
  assert.deepEqual(settled(), ['accepted', 'accepted']);
  assert.deepEqual(submitted, []);
  assert.deepEqual((await $.held.get()).value.map(({ text }) => text), ['after compaction']);
  // Compacted: the held prompt goes to Claude.
  run.resolve({ context: [] });
  while (!submitted.length) await new Promise(resolve => setTimeout(resolve, 2));
  assert.deepEqual(submitted, ['after compaction']);
  assert.equal(bridge.commandRun, null);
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
  await new Promise(resolve => setTimeout(resolve, 10));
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
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.deepEqual(events.map(([kind]) => kind), ['prompt']);
  bridge.state = 'idle';
  await submit('Vendetta team update: …', 'none');
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.deepEqual(events.map(([kind]) => kind), ['prompt', 'prompt']);
  // The owner's first prompt names it before it runs, though it is not fresh.
  bridge.state = 'idle';
  await submit('Ship the video player', { from: 'Ship the video player' });
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.deepEqual(events.slice(2), [['rename', 'Title for Ship the video player'], ['prompt', 'Ship the video player']]);
  // A manager briefed with a request is named from the request alone.
  turns = 0; events.length = 0; bridge.firstNamed = null; bridge.state = 'idle';
  await submit('You are a Vendetta manager…\n\nThe owner\'s request:\nFix the login', { from: 'Fix the login' });
  await new Promise(resolve => setTimeout(resolve, 10));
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
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.deepEqual(renames, []);
  bridge.renamed = null; bridge.named = 'session'; bridge.state = 'idle';
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Ship it', naming: { from: 'Ship it' } }, bridge.socket);
  await new Promise(resolve => setTimeout(resolve, 10));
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
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.deepEqual(renames, []);
  turns = 0; bridge.state = 'idle';
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Check the cluster. Then report.' }, bridge.socket);
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.deepEqual(renames, [{ command: 'rename', args: 'Check the cluster.' }]);
  // As in a fresh session, where a prompt typed while the title is made wins.
  turns = 0; bridge.state = 'idle'; bridge.firstNamed = null;
  $.model.complete = async () => { turns++; return { isAnswered: true, text: 'Late title' }; };
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Raced by a typed prompt' }, bridge.socket);
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.equal(renames.length, 1);
});

test('a session Claude started with --name keeps it', { timeout: 2000 }, async () => {
  const { bridge, $ } = fixture();
  let turns = 0;
  const renames = [];
  $.process = { spawn: async function* () {
    yield { stream: 'stdout', text: JSON.stringify({ v: 1, control_socket: '/private/control', named: true, identity: { provider: 'claude', pid: 123, process_start: '456', session_id: 'session' } }) + '\n' };
  } };
  bridge.spawn($);
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.equal(bridge.named, 'session');
  bridge.socket = '/private/control';
  $.prompt.submit = async ({ text }) => { turns++; return { text }; };
  $.session.turns = async () => turns;
  $.model = { complete: async () => ({ isAnswered: true, text: 'Model title' }) };
  $.command = { run: async input => { renames.push(input); return {}; } };
  await bridge.dispatch($, { id: commandId, session_id: 'session', op: 'submit', text: 'Find gym refunds' }, bridge.socket);
  await bridge.goalTitle($, { text: '/goal Ship', command: { name: 'goal', args: 'Ship' } }, bridge.epoch);
  await new Promise(resolve => setTimeout(resolve, 10));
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
    assert.deepEqual(row.message.content[1], { type: 'text', text: steered('also check the logs') });
    await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(harness.deliveries, [{ v: 1, session_id: 'session', id: commandId, state: 'read' }]);
    assert.equal((await append(harness, toolRow())).message.content.length, 1);
    await harness.invoke('turn.complete', { turnId: 'turn', reason: 'end_turn', isAborted: false }, async () => ({ text: '' }));
    assert.equal(submitted, 0);
  } finally { await harness.close(); }
});

const held = (n, text) => ({ id: String(n).repeat(32), text });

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
  await bridge.flushHeld($);
  assert.deepEqual(submitted, ['send this now']);
  // A later turn's tool results take held prompts again.
  bridge.currentTurn = 'next';
  store = { value: [held(2, 'later')], version: store.version };
  assert.equal((await bridge.deliverHeld($, row, async e => e)).message.content.length, 2);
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

test('held prompts and commands run in the order they came; a refused command is dropped', async () => {
  const { bridge, $, calls } = fixture();
  const order = [];
  $.held = heldStore();
  await $.held.set([held(1, 'one'), held(2, 'two'), held(3, '/model opus'), held(4, 'four'), held(5, '/probe')], 0);
  $.prompt.submit = async ({ text }) => { order.push(text); return { text }; };
  $.command = { run: input => { order.push(`/${input.command} ${input.args}`); return input.command === 'probe' ? Promise.reject(new Error('refused')) : new Promise(() => {}); } };
  await bridge.flushHeld($);
  assert.deepEqual(order, ['one\n\ntwo', '/model opus', 'four', '/probe ']);
  // The owner's model switch from an app passes Claude's check while it runs.
  assert.equal(bridge.switchChosen({ source: 'command', requested_model: 'opus' }), true);
  await new Promise(resolve => setImmediate(resolve));
  const dropped = calls.filter(c => c.url.endsWith('/delivery') && c.body.state === 'dropped').map(c => c.body.id);
  assert.deepEqual(dropped, ['5'.repeat(32)]);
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
  assert.deepEqual(joined.message.content.slice(1).map(({ text }) => text), [steered('keep this')]);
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
    bridge => { running(bridge); bridge.tools.set('tool-1', { tool: 'Bash', checking: true }); },
  ]) {
    const { bridge, $, calls } = fixture();
    const aborts = [];
    $.turn = { abort: async args => { aborts.push(args); } };
    setup(bridge);
    await bridge.dispatch($, interrupt, bridge.socket);
    assert.deepEqual(aborts, [], 'idle, a question, or a permission check aborts nothing');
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
    const asking = await harness.stateWhere(state => state.state === 'approval' && state.approval);
    assert.match(asking.approval.id, /^[a-f0-9]{32}$/);
    assert.equal(asking.approval.tool, 'Bash');
    assert.deepEqual(asking.approval.input, { command: 'rm -f /tmp/scratch/archive.zip' });
    assert.deepEqual(asking.approval.full, { command: 'rm -f /tmp/scratch/archive.zip' });
    // A stale or malformed answer changes nothing.
    harness.poll(approve('f'.repeat(32), false));
    assert.equal((await settledWhere(harness, 1)).status, 'rejected');
    harness.poll(approve(asking.approval.id, 'yes'));
    assert.equal((await settledWhere(harness, 2)).status, 'rejected');
    harness.poll(approve(asking.approval.id, false));
    const result = await call;
    assert.match(result.deny, /declined/);
    assert.equal((await settledWhere(harness, 3)).status, 'accepted');
    const after = await harness.stateWhere(state => state.state !== 'approval');
    assert.equal(after.approval, undefined);
    // The turn goes on with the refusal: running, never unknown.
    assert.equal(after.state, 'running');
    // The dialog's call is over: a second answer has nothing to answer.
    harness.poll(approve(asking.approval.id, true));
    assert.equal((await settledWhere(harness, 4)).status, 'rejected');
  } finally {
    local.resolve({ result: 'never' });
    if (call) await call.catch(() => {});
    await harness.close();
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
    const asking = await harness.stateWhere(state => state.approval);
    harness.poll(approve(asking.approval.id, true));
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

test('an approval waits two minutes; a subagent\'s dialog or a person-only tool is never answerable remotely', { timeout: 2000 }, async () => {
  globalThis.crypto ??= webcrypto;
  const harness = await nativeHookHarness();
  const local = deferred();
  const command = 'make release';
  let call;
  try {
    await harness.invoke('turn.start', { turnId: 'turn', text: 'run' }, async () => ({ turnId: 'turn' }));
    call = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'root-bash', command }, () => local.promise);
    await permission(harness, { id: 'root-bash', input: { command } });
    const asking = await harness.stateWhere(state => state.approval);
    harness.poll(approve(asking.approval.id, true));
    await call;
    harness.clockNow.value += 120_001;
    let verdict;
    await harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'late', command }, async () => {
      verdict = await harness.invoke('tool.check', { tool: 'Bash', tool_use_id: 'late', input: { command }, approver: 'person' }, async () => ({ decision: 'ask' }));
      return { result: 'ran' };
    });
    assert.equal(verdict.decision, 'ask', 'an expired approval allows nothing');
    // A subagent's dialog reads as an approval but offers no remote answer.
    await harness.invoke('turn.start', { turnId: 'child-turn', text: 'sheets', agentId: 'child' }, async () => ({ turnId: 'child-turn' }));
    const child = deferred();
    const childCall = harness.invoke('tool.call', { tool: 'Bash', tool_use_id: 'child-bash', agentId: 'child', command }, () => child.promise);
    await permission(harness, { id: 'child-bash', agent: 'child', input: { command } });
    const shown = await harness.stateWhere(state => state.state === 'approval');
    assert.equal(shown.approval, undefined);
    child.resolve({ result: 'done' });
    await childCall;
  } finally {
    local.resolve({ result: 'never' });
    if (call) await call.catch(() => {});
    await harness.close();
  }
});

test('a reminder names the shared skills that came, changed, or went, and nothing when none did', () => {
  assert.equal(skillDescription('---\nname: probe\ndescription: "Probe things"\n---\nBody'), 'Probe things');
  assert.equal(skillDescription('No front matter'), '');
  assert.deepEqual(sharedPluginDirs('/x/own:/var/lib/vendetta-claude/ana/host/shared/plugin'),
    ['/var/lib/vendetta-claude/ana/host/shared/plugin']);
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
  // A running loop kept is not idle.
  turns = 3;
  const running = instance(); running.state = 'running'; running.currentTurn = 't';
  await running.rememberLoop(api);
  const next = instance();
  await next.restoreLoop(api);
  assert.equal(next.state, 'unknown');
});

test('a session unread when bound is bound by the next heartbeat', { timeout: 2000 }, async () => {
  let reads = 0;
  const harness = await nativeHookHarness({ wait: false,
    sessionId: async () => { if (++reads === 1) throw new Error('Not ready'); return 'session'; } });
  try {
    assert.equal(harness.states.length, 0);
    assert.ok(harness.timers.has(500) && harness.timers.has(250));
    harness.heartbeat();
    await harness.ready.promise;
    assert.equal(harness.states.at(-1).identity?.session_id ?? 'session', 'session');
  } finally { await harness.close(); }
});

test('a timer Claude stopped is armed again by the other', { timeout: 2000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    const heartbeat = harness.timers.get(500);
    harness.timers.delete(500);
    for (let i = 0; i < 17; i++) harness.timers.get(250)();
    assert.ok(harness.timers.has(500));
    assert.notEqual(harness.timers.get(500), heartbeat);
    const poll = harness.timers.get(250);
    harness.timers.delete(250);
    for (let i = 0; i < 9; i++) harness.timers.get(500)();
    assert.ok(harness.timers.has(250));
    assert.notEqual(harness.timers.get(250), poll);
    // Ticking alongside each other, neither is armed again.
    const both = [harness.timers.get(500), harness.timers.get(250)];
    for (let i = 0; i < 40; i++) { harness.timers.get(250)(); if (i % 2) harness.timers.get(500)(); }
    assert.deepEqual([harness.timers.get(500), harness.timers.get(250)], both);
  } finally { await harness.close(); }
});

test('a heartbeat stuck on a native call is left behind', { timeout: 2000 }, async () => {
  let hang = false;
  let reads = 0;
  const harness = await nativeHookHarness({
    sessionId: () => { reads++; return hang ? new Promise(() => {}) : Promise.resolve('session'); } });
  try {
    await new Promise(resolve => setTimeout(resolve, 10));
    hang = true;
    harness.heartbeat();
    await new Promise(resolve => setTimeout(resolve, 10));
    const stuck = reads;
    for (let i = 0; i < 20; i++) harness.heartbeat();
    assert.equal(reads, stuck);
    hang = false;
    const before = harness.states.length;
    harness.heartbeat();
    await harness.stateWhere(() => harness.states.length > before);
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
    for (let beat = 0; beat < 8; beat++) { harness.heartbeat(); await new Promise(resolve => setTimeout(resolve, 5)); }
    assert.ok(fills.length >= 6, `${fills.length} looks`);
    assert.ok(fills.every(fill => fill.text === '' && fill.mode === 'append' && fill.cursor === 2));
    assert.ok(harness.states.at(-1).dialog);
    covered = false;
    for (let beat = 0; beat < 8; beat++) { harness.heartbeat(); await new Promise(resolve => setTimeout(resolve, 5)); }
    const closed = await harness.stateWhere(state => !state.dialog);
    assert.notEqual(closed.state, 'input');
    // A redraw of the answered dialog is never told again.
    await harness.invoke('ui.render', confirm, async () => drawn, { component: 'AskUserQuestion' });
    await new Promise(resolve => setTimeout(resolve, 5));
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
    await new Promise(resolve => setTimeout(resolve, 5));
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
    for (let beat = 0; beat < 4; beat++) { harness.heartbeat(); await new Promise(resolve => setTimeout(resolve, 5)); }
    assert.ok(harness.states.at(-1).dialog);
    covered = false;
    for (let beat = 0; beat < 4; beat++) { harness.heartbeat(); await new Promise(resolve => setTimeout(resolve, 5)); }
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

test('a running turn gone quiet under a dialog nothing told of is told as one, and an active one is not looked at', { timeout: 4000 }, async () => {
  const harness = await nativeHookHarness();
  try {
    let covered = true;
    const fills = [];
    harness.$.prompt.read = async () => ({ text: '', cursor: 0 });
    harness.$.prompt.fill = async input => { fills.push(input); return covered ? { isFilled: false, refusal: 'dialog', text: '' } : { isFilled: true, text: '', cursor: 0 }; };
    await harness.invoke('turn.start', { turnId: 'quiet-turn', text: 'go' }, async () => ({ turnId: 'quiet-turn' }));
    const beat = async count => { for (let i = 0; i < count; i++) { harness.heartbeat(); await new Promise(resolve => setTimeout(resolve, 3)); } };
    // Activity keeps the prompt untouched.
    await beat(10);
    assert.equal(fills.length, 0);
    await beat(30);
    const told = await harness.stateWhere(state => state.dialog);
    assert.equal(told.state, 'input');
    assert.equal(told.can_submit, false);
    assert.deepEqual(told.dialog.options, []);
    assert.equal(told.dialog.question, undefined);
    covered = false;
    await beat(12);
    await harness.stateWhere(state => !state.dialog);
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
  const send = async (text, n) => bridge.dispatch($, { id: String(n).repeat(32), session_id: 'session', op: 'submit', text }, bridge.socket);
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
  $.process = { spawn: async function* (request) { started.push(request); } };
  bridge.spawn($);
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.equal(started.length, 1);
  assert.equal(started[0].cwd, '/');
  assert.equal(JSON.parse(started[0].input).cwd, '/project');
});
