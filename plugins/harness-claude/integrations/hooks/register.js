import { NativeBridge, ComposerReadiness, heldBand, describeConfirmation, describeElicitation, brokenLinks, linksNotice, writtenProjectFile, projectFileError, projectFileNotice, Workflows, limitHit, authFailed, watchStop } from './bridge.js';
import { Continuation, continues, isContinuation } from './continuation.js';

// The native compiler follows $ only into same-file top-level functions.
// Keep every SDK call literal here; the imported state machine receives only
// these explicitly declared operations, never the native SDK object.
function nativeApi($) {
  return {
    session: {
      id: () => $.session.id(), cwd: () => $.session.cwd(), turns: () => $.session.turns(),
      usage: args => $.session.usage(args), model: () => $.session.model(),
      append: input => $.session.append(input),
      version: () => $.session.version(),
      info: () => $.session.info(),
    },
    // Claude's own readings, for the panels the Mod answers in the chat.
    engine: {
      servers: () => $.state.get({ plugin: 'engine', key: 'servers' }),
      plugins: () => $.state.get({ plugin: 'engine', key: 'plugins' }),
      rules: () => $.state.get({ plugin: 'engine', key: 'rules' }),
      mode: () => $.state.get({ plugin: 'engine', key: 'mode' }),
    },
    settings: { read: () => $.settings.read() },
    vcs: { detect: input => $.vcs.detect(input), diff: input => $.vcs.diff(input) },
    http: { fetch: (url, init) => $.http.fetch(url, init) },
    process: {
      spawn: request => $.process.spawn(request),
      open: request => $.process.open(request),
      send: input => $.process.send(input),
      read: input => $.process.read(input),
      close: input => $.process.close(input),
    },
    clock: {
      now: () => $.clock.now(),
      every: (ms, callback) => $.clock.every(ms, callback),
      after: (ms, callback) => $.clock.after(ms, callback),
    },
    prompt: { submit: input => $.prompt.submit(input), fill: input => $.prompt.fill(input), read: () => $.prompt.read() },
    turn: { abort: input => $.turn.abort(input) },
    tool: { call: input => $.tool.call(input) },
    command: { run: input => $.command.run(input), list: () => $.command.list() },
    // The plugin folders Claude loads, among them the admin's shared one.
    pluginDirs: () => $.env.get('CLAUDE_CODE_PLUGIN_DIRS'),
    effortLevel: () => $.env.get('CLAUDE_CODE_EFFORT_LEVEL'),
    skipsRemovalPrompts: () => $.env.get('CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS'),
    fs: { read: path => $.fs.read(path), list: path => $.fs.list(path) },
    model: { complete: request => $.model.complete(request) },
    agent: { list: () => $.agent.list() },
    held: {
      get: () => $.state.get({ plugin: 'vendetta', key: 'held' }),
      set: (value, version) => $.state.set({ plugin: 'vendetta', key: 'held' }, value, { ifVersion: version }),
    },
    taken: {
      get: () => $.state.get({ plugin: 'vendetta', key: 'taken' }),
      set: (value, version) => $.state.set({ plugin: 'vendetta', key: 'taken' }, value, { ifVersion: version }),
    },
    rows: {
      get: () => $.state.get({ plugin: 'vendetta', key: 'rows' }),
      set: (value, version) => $.state.set({ plugin: 'vendetta', key: 'rows' }, value, { ifVersion: version }),
    },
    titled: {
      get: () => $.state.get({ plugin: 'vendetta', key: 'titled' }),
      set: (value, version) => $.state.set({ plugin: 'vendetta', key: 'titled' }, value, { ifVersion: version }),
    },
    skills: {
      get: () => $.state.get({ plugin: 'vendetta', key: 'skills' }),
      set: (value, version) => $.state.set({ plugin: 'vendetta', key: 'skills' }, value, { ifVersion: version }),
    },
    stop: {
      get: () => $.state.get({ plugin: 'vendetta', key: 'stopped' }),
      set: (value, version) => $.state.set({ plugin: 'vendetta', key: 'stopped' }, value, { ifVersion: version }),
    },
    left: {
      get: () => $.state.get({ plugin: 'vendetta', key: 'left' }),
      set: (value, version) => $.state.set({ plugin: 'vendetta', key: 'left' }, value, { ifVersion: version }),
    },
    loop: {
      get: () => $.state.get({ plugin: 'vendetta', key: 'loop' }),
      set: (value, version) => $.state.set({ plugin: 'vendetta', key: 'loop' }, value, { ifVersion: version }),
    },
  };
}

// Held prompts show above the prompt, as Claude shows typed ones it queued,
// over whatever the band holds beneath; a survey keeps the band. The read
// subscribes the band, so each change of the held prompts redraws it.
async function drawHeld($, e, api, beneath) {
  if (e.props.hasSurvey) return beneath;
  let band;
  try { band = heldBand((await api.held.get()).value); } catch { return beneath; }
  if (!band) return beneath;
  const { Box, Text } = $.ui.resolve(e);
  return h(Box, { flexDirection: 'column' },
    ...band.prompts.map(text => h(Box, { flexDirection: 'row' }, h(Text, { dimColor: true }, '❯ '), h(Text, null, text))),
    h(Box, { paddingLeft: 2 }, h(Text, { dimColor: true }, band.hint)),
    ...(beneath ? [beneath] : []));
}

// The vendetta skill says what reaches the owner and how; this points every
// session at it. Keep in step with plugins/harness-omp/integrations/omp.ts.
const OWNER_NOTE = 'The owner may follow and answer this session away from this terminal, from their phone or another host, through Vendetta (its app, web client, Telegram, or Discord). Read the `vendetta` skill before sending them an image, asking them a question, building a page, setting an alert or timer, or scheduling a follow-up.';

/** @type {import('claude-code').Register} */
export const register = on => {
  const bridge = new NativeBridge();
  const readiness = new ComposerReadiness();
  const continuation = new Continuation({ sending: () => bridge.approved.continued(), none: () => bridge.approved.leftOver() });
  let turn = null;
  const bind = async api => {
    // Unread, the session is bound by the heartbeat: an idle one may see no
    // other event for days.
    try { await bridge.refresh(api); bridge.suspended = false; bridge.unbound = false; }
    catch { bridge.state = 'unknown'; bridge.suspended = true; bridge.unbound = true; bridge.stir(api); }
    bridge.start(api);
    void bridge.poll(api);
  };

  // Observed: the dialog is the owner's, in the terminal or from Vendetta
  // (bridge.approve); a plan's takes their answer here (bridge.planAnswered). A Mod that handles this event
  // turns Claude's own variable off, which runs its dangerous removals with no
  // prompt: set, the session's dialogs are read from its state instead, a plan's
  // too (bridge.plansShown).
  let dialogsHeard = false;
  const hearDialogs = async api => {
    if (dialogsHeard) return;
    dialogsHeard = true;
    try {
      bridge.dialogsByState = (await api.skipsRemovalPrompts()) === '1';
    } catch { /* Unread, they are heard as in any session. */ }
    if (bridge.dialogsByState) return;
    on('classic.PermissionRequest', async ($, e, next) => {
      const result = await next(e);
      if (!bridge.permissionShown(e, result)) return result;
      const api = nativeApi($);
      bridge.dialogShown(api, typeof e.agent_id === 'string' ? [e.agent_id] : []);
      const decision = await bridge.planAnswered(api, e);
      return decision ? { ...result, decision } : result;
    });
  };

  on('session.start', async ($, e, next) => {
    const api = nativeApi($);
    await hearDialogs(api);
    const result = await next(e);
    readiness.start(e.isInteractive);
    bridge.headless = e.isInteractive === false;
    await bridge.markTitled(api);
    // The shared skills the model was listed at start; kept across reloads.
    await bridge.skillsAtStart(api);
    await bind(api);
    await bridge.flushHeld(api);
    // Startup/resume alone does not prove an idle native input surface; a
    // composer drawn meanwhile, with nothing since, does.
    if (readiness.drawnBeforeStart() && turn === null && bridge.tools.size === 0 &&
        !bridge.pending && !bridge.suspended && bridge.state === 'unknown') {
      bridge.state = 'idle';
      void bridge.publish(api);
    }
    return result;
  });
  on('session.end', async ($, e, next) => {
    const api = nativeApi($);
    if (e.reason === 'clear') bridge.cleared(e.sessionId);
    readiness.clear();
    continuation.reset();
    bridge.limit = null;
    bridge.authFailed = false;
    bridge.suspended = true;
    bridge.unbound = false;
    bridge.invalidate();
    turn = null;
    void bridge.publish(api);
    // Before Claude starts the session's state over.
    if (e.reason === 'clear' || e.reason === 'resume') await bridge.leaves(api);
    try {
      const result = await next(e);
      if (e.reason === 'clear') readiness.start(readiness.interactive);
      return result;
    }
    finally {
      if (e.reason !== 'clear') {
        bridge.enabled = false;
        bridge.timer?.cancel();
        bridge.watchTimer?.cancel();
        bridge.endHelper(api);
      }
    }
  });
  on('prompt.submit', async ($, e, next) => {
    const outlived = bridge.outlived(e);
    if (outlived) return { drop: outlived };
    const api = nativeApi($);
    const before = { state: bridge.state, epoch: bridge.epoch, waiting: readiness.waiting };
    if (!isContinuation(e.origin)) { continuation.reset(); bridge.approved.leftOver(); }
    readiness.activity();
    const generation = readiness.generation;
    const entered = bridge.takeTyped(e);
    bridge.activePrompts++;
    bridge.state = 'running';
    await bind(api);
    bridge.state = 'running';
    void bridge.publish(api);
    try {
      const result = await next(e);
      bridge.inputEntered(e, result);
      if (entered) void bridge.typedOver(api, entered, result.drop === undefined ? 'read' : 'dropped');
      if (result.drop !== undefined) {
        if (before.epoch === bridge.epoch && bridge.activePrompts === 1 &&
            readiness.rejected(generation, before.waiting)) bridge.state = before.state;
        void bridge.publish(api);
      } else {
        bridge.activity++;
        void bridge.goalTitle(api, e, before.epoch);
      }
      return result;
    } catch (error) {
      bridge.activity++;
      bridge.state = 'unknown';
      if (entered) void bridge.typedOver(api, entered, null);
      void bridge.publish(api);
      throw error;
    }
    // What was sent meanwhile is held: it goes now, unless a turn took it over or
    // the session is still being named from it. Never awaited: Claude takes no
    // prompt of the Mod's until this hook is over.
    finally {
      bridge.activePrompts--;
      if (!bridge.naming) void bridge.flushHeld(api);
      void bridge.publish(api);
    }
  });
  // Observed: the owner types in the box, which a message of ours then leaves alone.
  on('prompt.edit', async ($, e, next) => {
    const box = await next(e);
    void bridge.edited(nativeApi($), e, box.text);
    return box;
  });
  on('turn.start', async ($, e, next) => {
    // A subagent's run is not the main loop's turn, which its end must close;
    // the session waits on it.
    if (e.agentId !== undefined) {
      bridge.agentApproved.delete(e.agentId);
      const result = await next(e);
      void bridge.agentsChanged(nativeApi($));
      return result;
    }
    const api = nativeApi($);
    bridge.approved.turnStarted(continues(e.text));
    readiness.activity();
    bridge.activity++;
    bridge.limit = null;
    bridge.authFailed = false;
    bridge.state = 'running';
    bridge.turn.starts();
    // Before any wait: the prompt that starts it may be in meanwhile, and what
    // was held behind that one is this turn's.
    bridge.currentTurn = e.turnId;
    await bind(api);
    await bridge.readMode(api);
    turn = e.turnId;
    bridge.currentTurn = e.turnId;
    bridge.loopStarted();
    bridge.state = 'running';
    void bridge.publish(api);
    try { return await next(e); }
    catch (error) { bridge.state = 'unknown'; void bridge.publish(api); throw error; }
  });
  on('turn.complete', async ($, e, next) => {
    if (e.agentId !== undefined) {
      try { return await next(e); }
      finally {
        const api = nativeApi($);
        if (bridge.loopEnded(e.agentId)) void bridge.publish(api);
        void bridge.agentsChanged(api);
      }
    }
    const api = nativeApi($);
    readiness.activity();
    bridge.activity++;
    bridge.turnOver = e.turnId;
    bridge.turn.over = true;
    bridge.reply.lost();
    bridge.approved.turnEnded(e.reason);
    await bind(api);
    const epoch = bridge.epoch;
    const generation = readiness.generation;
    try {
      const result = await next(e);
      bridge.turnEnded(e);
      // Background subagents the turn started may outlive it, and keep it
      // working (bridge.background); the main loop's turn ends all the same.
      await bridge.refreshAgents(api);
      bridge.loopEnded(undefined);
      if (epoch === bridge.epoch && generation === readiness.generation && (turn === null || turn === e.turnId)) {
        bridge.state = bridge.tools.size ? 'unknown' : 'idle';
        void bridge.publish(api);
      }
      await bridge.completeTurn(api, e, epoch);
      await bridge.flushHeld(api);
      // A turn can add skills or commands; the next heartbeat rereads them.
      bridge.commandsStale = true;
      bridge.stir(api);
      // Any prompt, turn or tool since this completion supersedes the continuation.
      const settled = readiness.generation;
      continuation.ended(api, e.reason, () => settled === readiness.generation);
      return result;
    } catch (error) { bridge.state = 'unknown'; void bridge.publish(api); throw error; }
  });

  // A --bare session keeps its one-line prompt; a teammate answers its lead,
  // not the owner. The owner's workflows follow the note, for this
  // session's role and project as the worker reads them.
  const workflows = new Workflows();
  on('prompt.compose', async ($, e, next) => {
    const result = await next(e);
    if (e.traits.includes('bare') || e.traits.includes('teammate') ||
        result.sections.some(section => section.id === 'vendetta:owner')) return result;
    const sections = [...result.sections, { id: 'vendetta:owner', text: OWNER_NOTE, scope: 'session' }];
    const text = await workflows.current(nativeApi($));
    if (text) sections.push({ id: 'vendetta:workflows', text, scope: 'session' });
    return { sections };
  });

  // Observed: Escape over a turn or a command, never Vendetta's own interrupt;
  // noted before Claude drops what it had queued. A command typed since lifts it.
  on('session.stop', ($, e, next) => {
    bridge.stopped = true;
    void bridge.rememberStop(nativeApi($));
    return next(e);
  });
  on('command.run', async ($, e, next) => {
    const outlived = bridge.outlived(e);
    if (outlived) return { text: outlived };
    const api = nativeApi($);
    const entered = bridge.takeTyped(e);
    bridge.typed(e);
    if (entered) void bridge.typedOver(api, entered, 'read');
    try { return await next(e); }
    finally { bridge.rouse(api); }
  });

  // Observed: whether Claude waits on the person, and on what.
  on('session.state', ($, e, next) => {
    bridge.sessionState(nativeApi($), e);
    return next(e);
  });

  // Observed: the main conversation is being compacted, by `/compact` or at its threshold, until
  // that settles, skipped, failed or stopped with Escape too. A summary made ahead changes nothing yet.
  on('session.compact', async ($, e, next) => {
    if (e.agentId !== undefined || e.trigger === 'precompute') return next(e);
    const api = nativeApi($);
    bridge.compactions++;
    void bridge.publish(api);
    try { return await next(e); }
    finally {
      bridge.compactions--;
      void bridge.publish(api);
    }
  });

  // Observed: what the status line reads, after each turn and as a limit moves.
  on('session.measure', async ($, e, next) => {
    const result = await next(e);
    const api = nativeApi($);
    if (await bridge.measured(api, e, true)) void bridge.publish(api);
    return result;
  });

  // Observed: the permission mode, whatever view the terminal shows.
  on('state.set', { plugin: 'engine', key: 'mode' }, async ($, e, next) => {
    const result = await next(e);
    const api = nativeApi($);
    if (await bridge.readMode(api)) void bridge.publish(api);
    return result;
  });

  on('classic.PreModelSwitch', ($, e, next) => bridge.checkSwitch(e, () => next(e)));

  // An MCP server asks the person for input through Claude's own form: told,
  // with how its terminal takes an answer, and closed with its result or
  // once the form no longer holds Claude's keys.
  const elicitations = new Map();
  on('classic.Elicitation', async ($, e, next) => {
    const api = nativeApi($);
    const key = `elicitation:${e.elicitation_id ?? crypto.randomUUID()}`;
    if (e.elicitation_id !== undefined) elicitations.set(e.elicitation_id, key);
    bridge.openDialog(api, key, describeElicitation(e));
    return next(e);
  });
  on('classic.ElicitationResult', async ($, e, next) => {
    const key = elicitations.get(e.elicitation_id);
    elicitations.delete(e.elicitation_id);
    if (key) bridge.closeDialog(nativeApi($), key);
    return next(e);
  });

  // A final reply whose `vendetta://` links open nothing goes back to the
  // agent once, to fix within the same turn, so the owner never gets it.
  // The turn goes on: its one end is still the turn.complete after.
  let linksChecked = null;
  on('classic.Stop', async ($, e, next) => {
    // What the main loop's turn leaves running in the background.
    if (e.agent_id === undefined) await bridge.turnLeft(nativeApi($), e.background_tasks);
    const result = await next(e);
    if (result.preventContinuation || e.stop_hook_active || turn === null || linksChecked === turn) return result;
    linksChecked = turn;
    const unresolved = await brokenLinks(nativeApi($), e.last_assistant_message);
    if (!unresolved.length) return result;
    bridge.reply.sentBack();
    // Another hook's block, such as this repository's for uncommitted edits, goes with it.
    return { ...result, block: result.block ? `${result.block}\n\n${linksNotice(unresolved)}` : linksNotice(unresolved) };
  });

  // A vendetta.toml the agent just wrote is checked as the worker will check
  // it: an error goes back with the tool's result; a file that checks adds nothing.
  on('classic.PostToolUse', async ($, e, next) => {
    const result = await next(e);
    const path = writtenProjectFile(e);
    if (!path) return result;
    const error = await projectFileError(nativeApi($), path);
    if (!error) return result;
    return { ...result, additionalContext: [...(result.additionalContext ?? []), projectFileNotice(path, error)] };
  });

  on('classic.StopFailure', async ($, e, next) => {
    if (e.agent_id === undefined) {
      continuation.failed(e.error);
      // The account's usage limit ended the turn: the session waits for its reset.
      bridge.limit = limitHit(e);
      // Its login was refused: a restart on the renewed login takes it up.
      bridge.authFailed = authFailed(e);
      if (bridge.limit || bridge.authFailed) void bridge.publish(nativeApi($));
    }
    return next(e);
  });

  // Observed: the row of the prompt a main-loop turn starts with, before it does.
  // Claude's reminder of a rename Vendetta made carries the same origin and
  // starts no turn: it changes nothing.
  // Stored, it may be a message of Vendetta's: the helper is told which.
  on('session.append', { door: 'prompt' }, async ($, e, next) => {
    const own = isContinuation(e.origin);
    const continuation = own && continues(e.message.content[0]?.text);
    if (e.agentId === undefined && (continuation || !own)) bridge.approved.row(continuation);
    const result = await next(e);
    bridge.rowStored(nativeApi($), e, result?.uuid);
    return result;
  });

  // Observed: what a model switch printed, which its run does not return.
  on('session.append', { door: 'command' }, ($, e, next) => {
    bridge.commandRow(e);
    return next(e);
  });
  // Observed: which row the block of the reply just written is.
  on('session.append', { door: 'response' }, ($, e, next) => {
    bridge.reply.row(e);
    return next(e);
  });
  on('session.append', { door: 'tool-result' }, ($, e, next) => bridge.deliverHeld(nativeApi($), e, next));

  // Claude listed the main loop's skills itself (with a typed prompt): the
  // shared ones it has now are told, and need no reminder.
  on('session.append', { door: 'attachment' }, async ($, e, next) => {
    const result = await next(e);
    if (e.message.name === 'skill_listing' && e.agentId === undefined) void bridge.skillsListed(nativeApi($));
    return result;
  });

  // An interrupted turn ends at its next step, with no request sent. Otherwise
  // `next(e)` is forwarded whole: Claude treats a streaming hook that returns
  // without reading `next(e)` to its end as a wrong shape. Pieces are inspected
  // only while an approval waits to learn how it ended, or someone had the chat
  // open as the response started.
  on('turn.step', async function* ($, e, next) {
    if (bridge.interruptsStep(e)) return { turnId: e.turnId, index: e.index, answer: '', toolUses: [], stopReason: null, usage: null };
    const approved = bridge.approvedIn(e.agentId);
    const live = bridge.reply.begins(e);
    const stream = next(e);
    const waits = approved?.stepStarted();
    if (!waits && !live) return yield* stream;
    let stopReason = null;
    const result = yield* watchStop(stream, reason => { stopReason = reason; }, live ? value => bridge.reply.piece(value) : undefined);
    if (waits) await approved.stepAnswered(nativeApi($), stopReason);
    return result;
  });

  // Registration order is nesting order in 2.1.296: this generic observer is
  // outside the specialized answer below. A receipt is sent only after its
  // next has settled the native validated result, never from the inner race.
  on('tool.call', async ($, e, next) => {
    if (e.agentId !== undefined) {
      const api = nativeApi($);
      const { entry, ended } = bridge.callStarted(e);
      void bridge.publish(api);
      let failed = true;
      let result;
      // The owner's answer returns while next is pending, which closes the
      // dialog beneath as Escape does.
      try { result = await Promise.race([next(e), ended]); failed = false; return result; }
      finally {
        void bridge.askEnds(api, e.tool_use_id, entry, result);
        const changed = bridge.callEnded(e.tool_use_id);
        await bridge.answered(api, entry, failed);
        if (changed) void bridge.publish(api);
      }
    }
    // A call Claude queued behind one the owner interrupted never starts.
    const refused = bridge.refusesCall(e);
    if (refused) return refused;
    const api = nativeApi($);
    readiness.activity();
    bridge.activity++;
    if (bridge.currentTurn === null) bridge.state = 'unknown';
    await bind(api);
    const epoch = bridge.epoch;
    const entry = { tool: e.tool };
    // An interrupt returns while next is pending, which aborts the tool beneath
    // as Escape does.
    const interrupted = new Promise(resolve => { entry.interrupt = resolve; });
    bridge.tools.set(e.tool_use_id, entry);
    bridge.state = 'running';
    void bridge.publish(api);
    let result;
    let failed = true;
    try {
      result = await Promise.race([next(e), interrupted]);
      while (bridge.planDiffers(api, e.tool_use_id, entry, result)) {
        result = await bridge.plansOn(api) ?? await Promise.race([next(e), interrupted]);
      }
      failed = false;
      return result;
    }
    finally { await bridge.finishTool(api, e, result, failed, epoch); }
  });
  on('tool.call', { tool: 'AskUserQuestion' }, async ($, e, next) => {
    if (e.agentId !== undefined) return next(e);
    const api = nativeApi($);
    const entry = bridge.openQuestion(e);
    if (!entry?.wire) return next(e);
    const abort = () => { entry.race.claim('aborted'); entry.visible = false; void bridge.publish(api); };
    next.signal.addEventListener('abort', abort, { once: true });
    try {
      // Returning while next is pending is the documented native cancellation
      // mechanism for the losing local dialog, NOT a fabricated user cancel.
      const local = next(e).then(result => {
        entry.race.claim('local');
        entry.visible = false;
        return result;
      }, error => { entry.race.claim('local'); entry.visible = false; throw error; });
      return await Promise.race([local, entry.race.remote]);
    } finally { next.signal.removeEventListener('abort', abort); }
  });
  // Observed: the header names the model and effort the next prompt runs with.
  on('ui.render', { component: 'Welcome' }, ($, e, next) => {
    void bridge.header(nativeApi($), e.props);
    return next(e);
  });
  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    const api = nativeApi($);
    const generation = readiness.generation;
    const result = await next(e);
    if (!readiness.started) readiness.seen(e.props, generation);
    else if (readiness.eligible(e.props, generation)) {
      await bind(api);
      // Never let a stale nonworking frame downgrade a running/failed turn.
      if (readiness.eligible(e.props, generation) && turn === null &&
          bridge.tools.size === 0 && !bridge.pending && !bridge.suspended &&
          bridge.state === 'unknown') {
        bridge.state = 'idle';
        void bridge.publish(api);
      }
    }
    // The read subscribes the band here too: a mode changed in the terminal
    // redraws it, and is told at once.
    if (await bridge.readMode(api)) void bridge.publish(api);
    return drawHeld($, e, api, result);
  });
  on('ui.render', { component: 'AskUserQuestion' }, async ($, e, next) => {
    const api = nativeApi($);
    // Exact tool_use_id, not matching text or a subagent's dialog. Pass the
    // stock UI through unchanged; only the visible native question is remote.
    bridge.showQuestion(e);
    // Claude's own confirmations (its model switch after a flagged message,
    // usage credits, an MCP download) draw this dialog with no call of the
    // model's behind it: the owner is told, and answers in the terminal.
    if (!bridge.tools.get(e.requestId)?.wire) {
      const shown = describeConfirmation(e.props?.questions);
      if (shown) bridge.openDialog(api, `confirm:${e.requestId}`, shown);
    }
    void bridge.publish(api);
    return next(e);
  });
  on('tool.check', async ($, e, next) => {
    // The call the owner approved from Vendetta, made again: allowed where
    // Claude would ask, never where it refuses.
    const decided = async () => {
      const result = await next(e);
      if (result.decision !== 'ask' || e.approver !== 'person') return result;
      let now;
      try { now = Math.floor(await nativeApi($).clock.now()); } catch { return result; /* Unknown time approves nothing. */ }
      return bridge.takeApproval(e, result, now) ? { decision: 'allow', reason: 'The owner approved this call from Vendetta.' } : result;
    };
    // The check, and auto mode's review after an ask, are the turn at work: it
    // takes prompts, which are held. Only a dialog told of (`asking`) or a
    // question holds the session.
    const result = await decided();
    if (bridge.checked(e, result)) bridge.dialogShown(nativeApi($), typeof e.agentId === 'string' ? [e.agentId] : []);
    return result;
  });
  // A call runs: its check, and the dialog or auto mode's review of an ask,
  // are behind it, and the main loop's turn runs (#225).
  on('tool.run', async ($, e, next) => {
    const closed = bridge.askRuns(nativeApi($), e.tool_use_id);
    const runs = e.agentId === undefined && bridge.toolRuns(e.tool_use_id);
    if (closed || runs) void bridge.publish(nativeApi($));
    return next(e);
  });
};
