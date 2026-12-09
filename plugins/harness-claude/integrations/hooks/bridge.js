import { describeQuestion, nativeAnswer, sameNativeAnswer, sameValue, questionRace } from './questions.js';
import { TaskSnapshots } from './tasks.js';
import { executable } from './host.js';
import { generateTitle } from './titles.js';
import { localCommand, answerCommand, refusal } from './answers.js';

const MAX_HELD = 16;
// How often, and how many times, a command Vendetta runs is checked for a
// dialog it opened in Claude's terminal while it has not finished.
const COMMAND_LOOK_MS = 700;
const COMMAND_LOOKS = 10;
// A command still running this long with no dialog (/compact compacting) is
// Claude's: accepted, well before the helper's deadline (SLASH_TIME, 8 s).
const COMMAND_RUNNING_MS = 4500;
// Characters the band above the prompt shows of each held prompt.
const SHOWN_HELD = 500;
// Permission asks awaiting their dialog or their call's end.
const MAX_ASKS = 64;
// Heartbeats (500 ms) without a poll tick, twice as many polls (250 ms)
// without a heartbeat, before the stopped timer is armed again.
const STOPPED_TICKS = 8;
// Heartbeats spent waiting on one still busy before it is left behind.
const STUCK_BEATS = 20;
// Subagents' calls in flight, of which the snapshot shows the newest few.
const MAX_CALLS = 64;
const MAX_SHOWN = 4;
// Where Claude lists a subagent that the session still waits on.
const WORKING = new Set(['pending', 'running', 'waiting']);
// The most background tasks the Mod reports.
const MAX_BACKGROUND = 64;
// Heartbeats a finished subagent keeps the session working while its report
// is on its way to wake it: 10 s.
const ENDING_BEATS = 20;
// Working subagents the snapshot lists for the apps, newest started last.
const MAX_SUBAGENTS = 16;
const RESERVED = new Set(['tool', 'tool_use_id', 'agentId', 'consent', 'requestMeta']);
const INTERRUPTED = 'The owner interrupted this turn from Vendetta.';
// The owner's answer to a permission dialog from Vendetta. An approved call
// ends unrun, so it never runs beside the dialog's own; the same call, made
// again, runs once.
const APPROVED = 'The owner approved this call from Vendetta, but it has not run yet. Make exactly the same call again, unchanged, to run it.';
const DECLINED = 'The owner declined this call from Vendetta.';
// How long an approved call waits to be made again.
const APPROVAL_MS = 120000;
// Tools whose dialog only a person in the terminal settles: a hook's allow
// does not dismiss it.
const PERSON_TOOLS = new Set(['AskUserQuestion', 'ExitPlanMode', 'EnterPlanMode']);
// The fields a permission dialog shows whole, and how many characters of each.
const FULL_KEYS = ['command', 'old_string', 'new_string', 'content'];
const MAX_FULL = 2000;
const steering = text => `The user sent a new message while you were working:\n${text}`;
const MAX_COMMANDS = 512;
const MAX_COMMAND_BYTES = 200000;
const COMMAND_SOURCES = new Set(['builtin', 'plugin', 'user', 'mcp']);
// Heartbeats between rereads of an unchanged session's commands.
const COMMAND_TICKS = 30;
// Heartbeats between reads of what the session has cost.
const USAGE_TICKS = 10;
const MAX_LIMITS = 8;
// Heartbeats between looks for a dialog nothing told of under a quiet turn,
// and how many looks at a known one without it close that one.
const DIALOG_BEATS = 4;
const DIALOG_CLOSED_LOOKS = 2;
// Heartbeats a running turn goes without activity before the Mod looks for a
// dialog nothing told it of (Claude's own, after a flagged message).
const QUIET_TURN_BEATS = 20;
// Dialogs closed lately, by what raised them, never told again.
const MAX_CLOSED_DIALOGS = 32;

/** A dialog's first question as Claude's AskUserQuestion dialog draws it:
 * its header, question, and options, each clipped; null for none. */
export function describeDialog(questions) {
  const first = Array.isArray(questions) ? questions[0] : null;
  if (!first || typeof first !== 'object') return null;
  const options = (Array.isArray(first.options) ? first.options : []).slice(0, 8).flatMap(option => {
    const label = clip(option?.label, 200);
    if (!label) return [];
    const description = clip(option?.description, 500);
    return [{ label, ...(description ? { description } : {}) }];
  });
  const header = clip(first.header, 128);
  const question = clip(first.question, 2000);
  return { ...(header ? { header } : {}), ...(question ? { question } : {}), options };
}

/** Claude's own confirmation as its dialog draws it, with how its terminal
 * takes an answer: a digit picks one of its options. */
export function describeConfirmation(questions) {
  const shown = describeDialog(questions);
  if (!shown) return null;
  const single = Array.isArray(questions) && questions.length === 1 && questions[0]?.multiSelect !== true;
  const all = Array.isArray(questions[0]?.options) ? questions[0].options.length : 0;
  return single && shown.options.length > 0 && shown.options.length === all
    ? { ...shown, answer: { kind: 'pick' } } : shown;
}

/** An MCP server's request as Claude's form draws it, and how its terminal
 * takes an answer: a form of no fields (Accept, Decline), one field of plain
 * string choices (each, Decline), one text field (Decline, or the text), or
 * one checkbox (Accept ticks it, Decline). Any other form, or a link to open,
 * is answered in the terminal alone. */
export function describeElicitation(e) {
  const header = clip(e?.mcp_server_name, 128);
  const message = clip(e?.message, 2000);
  const base = { ...(header ? { header } : {}), ...(message ? { question: message } : {}) };
  const schema = e?.requested_schema;
  const properties = schema && typeof schema === 'object' && schema.properties && typeof schema.properties === 'object'
    ? Object.entries(schema.properties) : null;
  if (e?.mode === 'url' || !properties) return { ...base, options: [] };
  const decline = { label: 'Decline' };
  if (properties.length === 0) return { ...base, options: [{ label: 'Accept' }, decline], answer: { kind: 'confirm' } };
  const [name, field] = properties[0];
  if (properties.length !== 1 || !field || typeof field !== 'object') return { ...base, options: [] };
  const title = clip(field.title || name, 200);
  const question = clip([message, title].filter(Boolean).join(' · '), 2000);
  const asked = { ...base, ...(question ? { question } : {}) };
  // Claude draws the box ticked only for a default of true.
  if (field.type === 'boolean') return { ...asked, options: [{ label: 'Accept' }, decline],
    answer: { kind: 'check', ticked: field.default === true } };
  if (field.type !== 'string' || field.enumNames !== undefined || field.oneOf !== undefined ||
      field.anyOf !== undefined) return { ...base, options: [] };
  if (field.enum === undefined) return field.format === undefined
    ? { ...asked, options: [decline], answer: { kind: 'text' } } : { ...base, options: [] };
  const values = Array.isArray(field.enum) ? field.enum : [];
  const labels = values.map(value => clip(value, 200));
  if (values.length < 1 || values.length > 7 || values.some((value, i) => typeof value !== 'string' || labels[i] !== value) ||
      new Set([...labels, 'Decline']).size !== values.length + 1) return { ...base, options: [] };
  return { ...asked, options: [...labels.map(label => ({ label })), decline], answer: { kind: 'choice', values: values.length } };
}

const clip = (text, limit) => {
  const line = (typeof text === 'string' ? text : '').split(/\s+/).filter(Boolean).join(' ');
  const chars = [...line];
  return chars.length <= limit ? line : chars.slice(0, limit - 1).join('').trimEnd() + '\u2026';
};

/** A subagent as `$.agent.list()` lists it, as the apps show it: its task,
 * type, model, and when it started; null for a row that names none. */
export function listedAgent(agent) {
  if (typeof agent?.id !== 'string' || !agent.id || agent.id.length > 128) return null;
  const text = (value, limit) => clip(value, limit) || null;
  const description = text(agent.description, 300) ?? text(agent.name, 300) ?? 'Subagent';
  const label = text(agent.label, 300);
  return {
    id: agent.id, description, status: agent.status,
    ...(text(agent.type, 64) ? { kind: text(agent.type, 64) } : {}),
    ...(text(agent.name, 64) ? { name: text(agent.name, 64) } : {}),
    ...(text(agent.model, 64) ? { model: text(agent.model, 64) } : {}),
    ...(Number.isSafeInteger(agent.startTime) && agent.startTime > 0 ? { started_ms: agent.startTime } : {}),
    ...(label && label !== description ? { activity: label } : {}),
  };
}

/** What a permission dialog shows of its call in full, for the owner
 * deciding from Vendetta: the command, or an edit's text and its
 * replacement, a write's content, with their lines, each clipped. */
export function approvalText(e) {
  const full = {};
  for (const key of FULL_KEYS) {
    if (typeof e?.[key] !== 'string') continue;
    const text = e[key].replace(/\r\n?/g, '\n').replace(/[^\P{Cc}\n\t]/gu, ' ').replace(/\s+$/, '');
    if (!text.trim()) continue;
    const chars = [...text];
    full[key] = chars.length <= MAX_FULL ? text : chars.slice(0, MAX_FULL - 1).join('') + '\u2026';
  }
  return full;
}

/** What a call shows of its input: each string field's first line, which
 * Vendetta's tool line picks from; the rest never leaves the session. */
export function shownInput(e) {
  const input = {};
  for (const [key, value] of Object.entries(e)) {
    if (RESERVED.has(key) || key.length > 64 || Object.keys(input).length >= 16) continue;
    const text = typeof value === 'string' ? value
      : Array.isArray(value) && value.length && value.every(item => typeof item === 'string') ? value.join(' ') : null;
    if (text === null) continue;
    const line = text.split('\n').map(part => part.trim()).find(Boolean) ?? '';
    input[key] = [...line].slice(0, 200).join('');
  }
  return input;
}

/** The usage limit a StopFailure says the main loop's turn ended on, as the
 * helper takes it: Claude's own words, first line, which name the limit and
 * when it resets. Null for any other error. */
export function limitHit(e) {
  if (e?.error !== 'rate_limit') return null;
  const text = typeof e.last_assistant_message === 'string' ? e.last_assistant_message : '';
  const line = text.split('\n').map(part => part.trim()).find(Boolean) ?? '';
  return { message: [...line].slice(0, 200).join('') };
}

/** Whether a StopFailure says the provider refused the main loop's login:
 * Claude's `authentication_failed`, or its words asking for /login. */
export function authFailed(e) {
  if (e?.error === 'authentication_failed') return true;
  const text = typeof e?.last_assistant_message === 'string' ? e.last_assistant_message : '';
  return /Please run \/login|Login expired|OAuth token revoked/.test(text);
}

/** The rate-limit windows and cost of `$.session.usage()` or a measurement,
 * as the helper takes them. */
export function shownUsage(usage) {
  const limits = (Array.isArray(usage?.rateLimits) ? usage.rateLimits : [])
    .filter(limit => typeof limit?.kind === 'string' && limit.kind && limit.kind.length <= 64 &&
      Number.isFinite(limit.percentUsed) && limit.percentUsed >= 0 && limit.percentUsed <= 1000)
    .slice(0, MAX_LIMITS)
    .map(limit => ({ kind: limit.kind, used_percent: limit.percentUsed,
      resets_at: typeof limit.resetsAt === 'string' && limit.resetsAt.length <= 64 ? limit.resetsAt : null }));
  const usd = usage?.cost?.usd;
  return { limits, cost_usd: Number.isFinite(usd) && usd >= 0 ? usd : null };
}

const MAX_SHARED_SKILLS = 200;

/** A SKILL.md's front-matter `description`, on one line, cut short. */
export function skillDescription(text) {
  const front = /^---\r?\n([\s\S]*?)\r?\n---/.exec(String(text ?? ''));
  const line = front?.[1].split(/\r?\n/).find(line => line.startsWith('description:')) ?? '';
  return clip(line.slice('description:'.length).trim().replace(/^["']|["']$/g, ''), 300);
}

/** The shared plugin folders among Claude's plugin folders: the admin's
 * proxy keeps each at `.../shared/plugin`. */
export function sharedPluginDirs(value) {
  return String(value ?? '').split(':').filter(dir => /\/shared\/plugin\/?$/.test(dir));
}

/** The admin's shared skills as Claude names them, `shared:NAME`, each with
 * its description, read from the shared plugin folder. */
async function sharedSkills(api) {
  const skills = [];
  for (const dir of sharedPluginDirs(await api.pluginDirs())) {
    let entries = [];
    try { entries = await api.fs.list(`${dir}/skills`); } catch { continue; }
    for (const entry of entries) {
      if (skills.length >= MAX_SHARED_SKILLS || entry.name.startsWith('.')) continue;
      try {
        skills.push({ name: `shared:${entry.name}`, description: skillDescription(await api.fs.read(`${dir}/skills/${entry.name}/SKILL.md`)) });
      } catch { /* No SKILL.md: not a skill Claude lists. */ }
    }
  }
  return skills.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

/** The reminder of shared skills that came, changed, or went since `known`;
 * null when none did. */
export function skillsReminder(known, now) {
  const before = new Map((Array.isArray(known) ? known : []).map(skill => [skill.name, skill.description]));
  const after = new Set(now.map(skill => skill.name));
  const added = now.filter(skill => before.get(skill.name) !== skill.description);
  const removed = [...before.keys()].filter(name => !after.has(name)).sort();
  if (!added.length && !removed.length) return null;
  const lines = ['<system-reminder>', 'The skills shared with this session changed; use them with the Skill tool by name.'];
  if (added.length) lines.push('Now available:', ...added.map(skill => `- ${skill.name}: ${skill.description}`));
  if (removed.length) lines.push('No longer available:', ...removed.map(name => `- ${name}`));
  lines.push('</system-reminder>');
  return lines.join('\n');
}

/** A held prompt: the helper's command id, which names its fate, and its text. */
const heldPrompt = prompt => /^[a-f0-9]{32}$/.test(prompt?.id ?? '') && typeof prompt.text === 'string';
/** A slash command's name and arguments, or null for prompt text. */
const slashCommand = text => {
  const slash = /^\/(\S+)(?:\s+([\s\S]*))?$/.exec(text.trim());
  return slash ? { name: slash[1], args: slash[2] ?? '' } : null;
};

/** What the band above the prompt shows of the held prompts, from the moment
 * Vendetta accepted each until it joins the turn or Claude's own queue: each
 * one as a bounded paragraph, and what happens next; null with none. */
export function heldBand(held) {
  const prompts = (Array.isArray(held) ? held : [])
    .filter(prompt => heldPrompt(prompt) && prompt.text.trim()).map(({ text }) => clip(text, SHOWN_HELD));
  if (!prompts.length) return null;
  return { prompts, hint: `Sent from Vendetta · Claude reads ${prompts.length === 1 ? 'it' : 'them'} after its current step` };
}

/** The native command list as the helper takes it: bounded, and only names a
 * message can run (one word, no aliases; the native list has none). */
export function commandList(list) {
  if (!Array.isArray(list)) return null;
  const seen = new Set();
  const commands = [];
  for (const entry of list) {
    if (commands.length >= MAX_COMMANDS) break;
    const name = entry?.name;
    if (typeof name !== 'string' || !name || name.startsWith('/') || /[\s\p{Cc}\p{Z}]/u.test(name) ||
        new TextEncoder().encode(name).length > 128 || seen.has(name) || !COMMAND_SOURCES.has(entry.source)) continue;
    seen.add(name);
    commands.push({ name, description: clip(entry.description, 240), source: entry.source });
  }
  while (commands.length && new TextEncoder().encode(JSON.stringify(commands)).length > MAX_COMMAND_BYTES) commands.pop();
  return commands;
}

// A final reply's `vendetta://` links that open nothing, as the worker finds
// them: the whole check takes at most LINKS_MS, past which the reply passes.
// Claude's refusal of a plugin's fetch while its organization policy loads.
const POLICY_REFUSED = /organization'?s policy/i;
// How often the Mod tells its helper it still waits on the policy, at most.
const POLICY_NOTE_MS = 20000;
const LINKS_MS = 3000;
const MAX_LINKS_OUT = 65536;
export async function brokenLinks(api, text) {
  if (typeof text !== 'string' || !/vendetta:\/\//i.test(text)) return [];
  let child;
  let timer;
  try {
    child = api.process.spawn({ argv: [executable, 'check-links'], input: text });
    let out = '';
    const read = (async () => {
      for await (const chunk of child) {
        if (chunk.stream !== 'stdout') continue;
        out += chunk.text;
        if (out.length > MAX_LINKS_OUT) return null;
      }
      return out;
    })();
    const late = new Promise(resolve => { timer = api.clock.after(LINKS_MS, () => resolve(null)); });
    const answer = await Promise.race([read, late]);
    if (typeof answer !== 'string') return [];
    const unresolved = JSON.parse(answer).unresolved;
    if (!Array.isArray(unresolved)) return [];
    return unresolved.filter(item => typeof item?.link === 'string' && typeof item?.reason === 'string').slice(0, 32);
  } catch { return []; }
  finally {
    timer?.cancel?.();
    void child?.return?.().catch(() => {});
  }
}

// The vendetta.toml a Write or Edit of Claude's just wrote, by its absolute path.
const WRITES = new Set(['Write', 'Edit', 'MultiEdit']);
export function writtenProjectFile(e) {
  const path = e?.tool_input?.file_path;
  if (!WRITES.has(e?.tool_name) || typeof path !== 'string' || !path.startsWith('/')) return null;
  return path.split('/').at(-1) === 'vendetta.toml' ? path : null;
}

// Why a vendetta.toml as written does not check, as the worker checks one
// it reads from the default branch; null when it checks, or the check cannot
// answer within LINKS_MS.
export async function projectFileError(api, path) {
  let child;
  let timer;
  try {
    child = api.process.spawn({ argv: [executable, 'check-project', path] });
    let out = '';
    const read = (async () => {
      for await (const chunk of child) {
        if (chunk.stream !== 'stdout') continue;
        out += chunk.text;
        if (out.length > MAX_LINKS_OUT) return null;
      }
      return out;
    })();
    const late = new Promise(resolve => { timer = api.clock.after(LINKS_MS, () => resolve(null)); });
    const answer = await Promise.race([read, late]);
    if (typeof answer !== 'string') return null;
    const error = JSON.parse(answer).error;
    return typeof error === 'string' && error ? error.slice(0, 4000) : null;
  } catch { return null; }
  finally {
    timer?.cancel?.();
    void child?.return?.().catch(() => {});
  }
}

// The owner's workflows for this session's role and project, as the worker
// composes them (the helper's `workflows`): read at most every WORKFLOWS_MS,
// each read bounded by LINKS_MS; the last text stands while a read fails.
const WORKFLOWS_MS = 30000;
const MAX_WORKFLOWS_OUT = 1 << 20;
export class Workflows {
  constructor() { this.text = ''; this.read = -Infinity; this.pending = null; }

  async current(api) {
    let now;
    try { now = await api.clock.now(); } catch { return this.text; }
    if (now - this.read < WORKFLOWS_MS) return this.text;
    this.pending ??= this.fetch(api, now).finally(() => { this.pending = null; });
    return this.pending;
  }

  async fetch(api, now) {
    let child;
    let timer;
    try {
      child = api.process.spawn({ argv: [executable, 'workflows'] });
      let out = '';
      const read = (async () => {
        for await (const chunk of child) {
          if (chunk.stream !== 'stdout') continue;
          out += chunk.text;
          if (out.length > MAX_WORKFLOWS_OUT) return null;
        }
        return out;
      })();
      const late = new Promise(resolve => { timer = api.clock.after(LINKS_MS, () => resolve(null)); });
      const answer = await Promise.race([read, late]);
      if (typeof answer !== 'string') return this.text;
      // Answered, even with a refusal: no new read before WORKFLOWS_MS,
      // unless none applies, so a session that becomes a manager reads its
      // text on its next turn.
      const text = JSON.parse(answer).text;
      if (typeof text === 'string') this.text = text;
      this.read = this.text ? now : -Infinity;
    } catch { /* not a listed agent, or no worker: the last text stands */ }
    finally {
      timer?.cancel?.();
      void child?.return?.().catch(() => {});
    }
    return this.text;
  }
}

// What the agent is told of it, with the tool's result.
export function projectFileNotice(path, error) {
  return `Vendetta: ${path} does not check: ${error}\n` +
    'Fix it before you commit and push it: Vendetta reads it from the default branch, and an invalid one changes nothing.';
}

// What the agent is told of them, to fix before its turn ends.
export function linksNotice(unresolved) {
  return 'Vendetta: these links in your reply open nothing:\n' +
    unresolved.map(item => `- ${item.link}: ${item.reason}`).join('\n') +
    '\nCopy the right ones from what `vendetta agent list`, `messages`, `team`, or `vendetta diff list` print, ' +
    'or drop them, then end your turn with your whole reply again: only your last message reaches the owner.';
}

export class NativeBridge {
  constructor() {
    this.session = null;
    /** The usage limit the main loop's last turn ended on, until another starts. */
    this.limit = null;
    /** The main loop's last turn ended on a refused login, until another starts. */
    this.authFailed = false;
    /** Shared skills that came or went at a reload, for the next prompt sent. */
    this.reminder = null;
    this.cwd = null;
    this.seq = 0;
    this.epoch = 0;
    this.activity = 0;
    this.activePrompts = 0;
    this.state = 'unknown';
    this.tools = new Map();
    this.asks = new Map();
    // A call the owner approved from Vendetta, awaiting being made again.
    this.approved = null;
    // The model switch Vendetta runs for the owner, and the command whose
    // dialog waits for an answer in Claude's terminal.
    this.switching = null;
    this.terminalPrompt = null;
    // A command Vendetta ran that Claude still runs, past its acceptance.
    this.commandRun = null;
    // A dialog open in Claude's terminal that the Mod did not raise and
    // cannot answer: Claude's own confirmations, an MCP server's request.
    this.dialog = null;
    this.closedDialogs = [];
    this.dialogBeats = 0;
    this.quietSince = { activity: 0, beats: 0 };
    // Subagents Claude lists as working, and their calls in flight.
    this.working = new Set();
    // The same subagents' rows as the apps show them, by id, and each one's
    // last call that ended.
    this.agents = new Map();
    this.calls = new Map();
    this.lastCall = null;
    // The background tasks the main loop's last turn left running, as its
    // Stop named them.
    this.left = [];
    // Subagents that stopped working while the main loop was idle, by the
    // heartbeats left until the report they wake it with starts a turn, so
    // the gap between reads no turn end.
    this.seenWorking = new Set();
    this.ending = new Map();
    this.lastCalls = new Map();
    this.tasks = new TaskSnapshots();
    this.socket = null;
    this.child = null;
    // The Claude process this Mod runs in, as its helper names it: `pid:start`.
    this.root = null;
    // The main loop's last settled state as kept in the session, and whether
    // this instance has looked for it yet.
    this.loopSaved = null;
    this.loopRestored = false;
    this.enabled = false;
    this.suspended = false;
    // Reading the session failed when an event bound it: the heartbeat binds it.
    this.unbound = false;
    this.heartbeatBusy = false;
    // Ticks of each timer since the other last ticked, and of the heartbeat
    // while one is still busy: Claude ends an interval without a word when it
    // refuses one of its periods, and a native call can stay unsettled.
    this.pollsSinceBeat = 0;
    this.beatsSincePoll = 0;
    this.busyBeats = 0;
    this.beatRun = 0;
    this.pollBusy = false;
    this.refreshing = null;
    this.pending = null;
    this.currentTurn = null;
    this.cancellation = null;
    this.interruption = null;
    // The session Claude was started with a name for; it is never retitled.
    this.named = null;
    // A /clear goes on under a new id with the ended conversation's name: a
    // launch name passes to the new id, any other is replaced from its first
    // prompt.
    this.namedNext = false;
    this.retitle = false;
    // A fresh session is being named before its first prompt runs, and the
    // session last named so, once.
    this.naming = false;
    this.firstNamed = null;
    // The session someone renamed in the terminal: no request renames it.
    this.renamed = null;
    // The command list last delivered, and to which helper and session.
    this.commandsKey = null;
    this.commandsFor = null;
    this.commandTicks = 0;
    this.commandsStale = true;
    // The account's limits as the last reading had them, as of when it was
    // the newest, and the session's cost; null before the first reading.
    this.usage = null;
    this.usageTicks = 0;
    // When the session last had a response: its limits are as of then.
    this.respondedAt = null;
    // Escape in the terminal ended a turn: Claude drops prompts from Mods,
    // Vendetta's too, until the person sends input there. Told, never worked
    // around; the turn Vendetta itself aborted is not one.
    this.stopped = false;
    this.aborting = null;
    // The turn Vendetta interrupts keeps its held prompts out of the refused
    // tools' results: they run as the next turn, right after it ends.
    this.keepHeld = null;
  }
  cleared(id) {
    if (this.named === id) this.namedNext = true;
    else this.retitle = true;
  }
  invalidate() {
    this.epoch++;
    this.currentTurn = null;
    this.cancellation?.timer?.cancel();
    this.cancellation = null;
    this.interruption?.ended(false);
    this.interruption = null;
    this.state = 'unknown';
    for (const entry of this.tools.values()) entry.race?.claim('stale');
    this.tools.clear();
    this.asks.clear();
    this.approved = null;
    this.working.clear();
    this.agents.clear();
    this.calls.clear();
    this.lastCall = null;
    this.left = [];
    this.seenWorking.clear();
    this.ending.clear();
    this.lastCalls.clear();
    this.tasks.reset();
    this.pending = null;
  }
  async refresh(api) {
    if (this.refreshing) {
      await this.refreshing;
      return;
    }
    const epoch = this.epoch;
    const refreshing = (async () => {
      const [id, cwd] = await Promise.all([api.session.id(), api.session.cwd()]);
      if (epoch !== this.epoch) throw new Error('Native session changed');
      if (typeof id !== 'string' || !id || typeof cwd !== 'string' || !cwd.startsWith('/')) throw new Error('Invalid native session');
      if (id !== this.session) {
        this.invalidate();
        this.session = id;
        if (this.namedNext) { this.named = id; this.namedNext = false; }
      }
      this.cwd = cwd;
    })();
    this.refreshing = refreshing;
    try { await refreshing; } finally { if (this.refreshing === refreshing) this.refreshing = null; }
  }
  // A prompt submitted during a turn is queued natively, never typed into a dialog,
  // so ordinary running tools allow it; questions and permission checks do not.
  canSubmit() {
    const blocking = [...this.tools.values()].some(t => t.tool === 'AskUserQuestion' || t.checking);
    return !this.suspended && !this.pending && !this.terminalPrompt && !this.dialog && this.activePrompts === 0 && !blocking && !this.asking() && (this.state === 'idle' || this.state === 'running');
  }
  // A permission dialog, the main loop's or a subagent's, holds the session
  // until the owner answers it in the terminal. Claude tells only when one
  // opens, after an ask for a person; the call it asks about ending, or its
  // loop's turn, closes it. An allowed call so reads as an approval until it
  // ends.
  checked(e, result) {
    if (typeof e.tool_use_id !== 'string' || result?.decision !== 'ask' || e.approver !== 'person' ||
        e.tool === 'AskUserQuestion') return;
    if (this.asks.size >= MAX_ASKS) this.asks.delete(this.asks.keys().next().value);
    // Only the main loop's own call can be answered from Vendetta: a
    // subagent's runs in its own loop, maybe its own folder, and a tool that
    // needs the person, or a ceiling, stays the terminal's.
    const remote = e.agentId === undefined && !PERSON_TOOLS.has(e.tool) && e.ceiling === undefined &&
      e.input !== null && typeof e.input === 'object';
    this.asks.set(e.tool_use_id, {
      agent: e.agentId ?? null, tool: e.tool, input: JSON.stringify(e.input ?? null), shown: false,
      remote, id: remote ? crypto.randomUUID().replaceAll('-', '') : null,
      shownInput: remote ? shownInput(e.input) : null, full: remote ? approvalText(e.input) : null, reason: clip(result.reason ?? '', 300) || null,
    });
  }
  // The one permission dialog the owner can answer from Vendetta: the main
  // loop's, open now, alone.
  approval() {
    const open = [...this.asks].filter(([, ask]) => ask.shown);
    if (open.length !== 1) return null;
    const [toolUseId, ask] = open[0];
    if (!ask.remote || !this.tools.get(toolUseId)?.interrupt) return null;
    return { id: ask.id, tool: ask.tool, input: ask.shownInput, full: ask.full, reason: ask.reason };
  }
  // A call the owner approved from Vendetta, made again unchanged and soon,
  // is allowed once, where Claude would have asked; never past a deny.
  takeApproval(e, now) {
    const approved = this.approved;
    if (!approved || e.agentId !== undefined || approved.session !== this.session) return false;
    if (!(now <= approved.until)) { this.approved = null; return false; }
    if (approved.tool !== e.tool || approved.input !== JSON.stringify(e.input ?? null)) return false;
    this.approved = null;
    return true;
  }
  // The dialog follows the ask just made, told apart by its input where it
  // can be; a settings hook's decision opens none.
  permissionShown(e, result) {
    const agent = e.agent_id ?? null;
    const input = JSON.stringify(e.tool_input ?? null);
    const waiting = [...this.asks].filter(([, ask]) => !ask.shown && ask.agent === agent && ask.tool === e.tool_name);
    const [id, ask] = waiting.findLast(([, ask]) => ask.input === input) ?? waiting.at(-1) ?? [];
    if (!ask) return false;
    if (result?.decision !== undefined) {
      this.asks.delete(id);
      return false;
    }
    ask.shown = true;
    return true;
  }
  // A subagent's call ending closes its ask; true when what is shown changed.
  callEnded(id) {
    const shown = this.asks.get(id)?.shown === true;
    this.asks.delete(id);
    const call = this.calls.get(id);
    if (call) {
      this.lastCall = call;
      this.lastCalls.delete(call.agent);
      if (this.lastCalls.size >= MAX_CALLS) this.lastCalls.delete(this.lastCalls.keys().next().value);
      this.lastCalls.set(call.agent, call);
    }
    return this.calls.delete(id) || shown;
  }
  callStarted(e) {
    if (typeof e.tool_use_id !== 'string' || typeof e.agentId !== 'string') return;
    if (this.calls.size >= MAX_CALLS) this.calls.delete(this.calls.keys().next().value);
    this.calls.set(e.tool_use_id, { agent: e.agentId, tool: e.tool, input: shownInput(e) });
  }
  // The subagents Claude lists as working, whose calls join a running turn's
  // as a shown line. Claude's own forks (compaction, memory) are in no list
  // and never count. True when it changed.
  async refreshAgents(api) {
    const epoch = this.epoch;
    let list;
    try { list = await api.agent.list(); } catch { return false; }
    if (epoch !== this.epoch || !Array.isArray(list)) return false;
    const listed = list.filter(agent => typeof agent?.id === 'string' && WORKING.has(agent.status)).slice(0, 256);
    const working = new Set(listed.map(agent => agent.id));
    const agents = new Map(listed.map(listedAgent).filter(Boolean).map(agent => [agent.id, agent]));
    const changed = working.size !== this.working.size || [...working].some(id => !this.working.has(id))
      || JSON.stringify([...agents.values()]) !== JSON.stringify([...this.agents.values()]);
    this.working = working;
    this.agents = agents;
    for (const id of this.lastCalls.keys()) if (!working.has(id)) this.lastCalls.delete(id);
    return changed;
  }
  async agentsChanged(api) {
    if (!(await this.refreshAgents(api))) return;
    this.agentsSettled(false);
    await this.publish(api);
  }
  // Once a heartbeat: a subagent that stopped working while the main loop is
  // idle counts until its report starts a turn, for at most ENDING_BEATS.
  agentsSettled(beat) {
    for (const [id, beats] of this.ending) {
      if (this.working.has(id) || (beat && beats <= 1)) this.ending.delete(id);
      else if (beat) this.ending.set(id, beats - 1);
    }
    if (this.state === 'idle') {
      for (const id of this.seenWorking) if (!this.working.has(id) && this.ending.size < MAX_BACKGROUND) this.ending.set(id, ENDING_BEATS);
    }
    this.seenWorking = new Set(this.working);
  }
  // The main loop's turn started: whatever woke it is its own now.
  loopStarted() {
    this.ending.clear();
  }
  // What Claude's Stop names in flight as the main loop's turn ends. Agents
  // are read live from Claude's list instead.
  turnLeft(tasks) {
    if (!Array.isArray(tasks)) return;
    this.left = tasks.filter(task => typeof task?.id === 'string' && task.id && typeof task.type === 'string' &&
      !/agent|teammate/i.test(task.type)).slice(0, MAX_BACKGROUND).map(task => ({ id: task.id.slice(0, 128), type: task.type }));
  }
  // The work the session's turn left running in the background, for the worker
  // to judge (vendetta_harness::status::Background): subagents Claude lists as
  // working, and the tasks the last turn's end named.
  background() {
    const agents = new Set([...this.working, ...this.ending.keys()]);
    const work = [...agents].map(id => ({ id: id.slice(0, 128), kind: 'subagent' }));
    for (const { id, type } of this.left) {
      const kind = type === 'shell' || type === 'monitor' ? type : 'task';
      work.push({ id, kind });
    }
    return work.slice(0, MAX_BACKGROUND);
  }
  // The working subagents' calls in flight, oldest first, or with none open
  // the newest one, done, as the main loop's own are shown; only while a turn runs.
  subagentTools() {
    const open = [...this.calls.values()].filter(call => this.working.has(call.agent));
    if (open.length) return open.slice(-MAX_SHOWN).map(({ tool, input }) => ({ tool, input, done: false }));
    const last = this.lastCall;
    return last && this.working.has(last.agent) ? [{ tool: last.tool, input: last.input, done: true }] : [];
  }
  // The working subagents as the apps list them, whatever the main loop's
  // state: each with its calls in flight, oldest first, or with none open its
  // newest, done. Display only: the session's state never reads them.
  subagents() {
    return [...this.agents.values()]
      .sort((a, b) => (a.started_ms ?? 0) - (b.started_ms ?? 0))
      .slice(-MAX_SUBAGENTS)
      .map(agent => {
        const open = [...this.calls.values()].filter(call => call.agent === agent.id).slice(-MAX_SHOWN)
          .map(({ tool, input }) => ({ tool, input, done: false }));
        const last = this.lastCalls.get(agent.id);
        return { ...agent, tools: open.length ? open : last ? [{ tool: last.tool, input: last.input, done: true }] : [] };
      });
  }
  // Claude reads the limits from each response, and keeps a window a response
  // leaves out. Each window is as of when its value last changed; one the Mod
  // first sees after a response or a measurement, or after its first read, is
  // as of now; one Claude had before the Mod loaded is of an unknown time until
  // it changes. True when the reading changed.
  async measured(api, usage, fresh) {
    const { limits: read, cost_usd } = shownUsage(usage);
    const before = this.usage;
    const seen = new Map((before?.limits ?? []).map(limit => [limit.kind, limit]));
    let now;
    const clock = async () => {
      if (now === undefined) {
        try { now = Math.floor(await api.clock.now()); } catch { now = null; }
        if (!(Number.isFinite(now) && now >= 0)) now = null;
      }
      return now;
    };
    const limits = [];
    for (const limit of read) {
      const prior = seen.get(limit.kind);
      let at;
      if (prior && prior.used_percent === limit.used_percent && prior.resets_at === limit.resets_at) at = prior.at_ms;
      else if (prior || before || fresh || this.respondedAt !== null) at = await clock();
      else at = null;
      limits.push({ ...limit, at_ms: at });
    }
    this.usage = { limits, cost_usd };
    return JSON.stringify(limits) !== JSON.stringify(before?.limits ?? []) || cost_usd !== (before?.cost_usd ?? null);
  }
  // A response arrived: its limits are the newest, read at once.
  async responded(api) {
    try { this.respondedAt = Math.floor(await api.clock.now()); } catch { return; }
    this.usageTicks = 0;
    try { if (await this.measured(api, await api.session.usage(), false)) await this.publish(api); } catch {}
  }
  async readUsage(api) {
    if (++this.usageTicks < USAGE_TICKS && this.usage) return;
    this.usageTicks = 0;
    try { await this.measured(api, await api.session.usage(), false); } catch {}
  }
  turnEnded(e) {
    if (e.reason === 'aborted' && this.aborting !== e.turnId) this.stopped = true;
    if (this.aborting === e.turnId) this.aborting = null;
    if (this.keepHeld === e.turnId) this.keepHeld = null;
  }
  // The shared skills the model has been listed are kept in the session
  // (across reloads). At start, a fresh session's are what Claude lists it;
  // after a plugin reload, what changed waits as a reminder for the next
  // Vendetta prompt, unless Claude lists them itself first (a typed prompt).
  async skillsAtStart(api) {
    this.reminder = null;
    try {
      const { value, version } = await api.skills.get();
      const now = await sharedSkills(api);
      if (value === undefined) { await api.skills.set(now, version); return; }
      const text = skillsReminder(value, now);
      if (text) this.reminder = { text, now };
    } catch { /* Unknown leaves what was kept, and tells nothing. */ }
  }
  async skillsListed(api) {
    this.reminder = null;
    try {
      const { version } = await api.skills.get();
      await api.skills.set(await sharedSkills(api), version);
    } catch { /* Unknown leaves what was kept. */ }
  }
  // Tells the model once, as a row it reads, never as the owner's input.
  async remind(api) {
    const reminder = this.reminder;
    this.reminder = null;
    try {
      const { version } = await api.skills.get();
      if (!(await api.skills.set(reminder.now, version)).isSet) return;
      await api.session.append({ message: { type: 'user', content: [{ type: 'text', text: reminder.text }] } });
    } catch { /* Not told: Claude's own listing comes with a typed prompt. */ }
  }
  inputEntered(e, result) {
    if (result?.drop === undefined && e.origin === undefined) this.stopped = false;
  }
  shownState() {
    if (this.suspended) return 'unknown';
    if (this.question()) return 'input';
    if (this.asking()) return 'approval';
    // Waiting on the person in the terminal.
    if (this.dialog) return 'input';
    // The main loop's own state: the worker reads a turn that ended while
    // background work it waits on runs as working (`background`). One of them
    // waking it later starts an ordinary new turn.
    return this.state;
  }
  loopEnded(agentId) {
    let shown = false;
    for (const [id, ask] of this.asks) {
      if (ask.agent !== (agentId ?? null)) continue;
      shown ||= ask.shown;
      this.asks.delete(id);
    }
    return shown;
  }
  asking() {
    return [...this.asks.values()].some(ask => ask.shown);
  }
  question() {
    const entries = [...this.tools.values()].filter(t => t.wire && t.visible && t.race.winner === null);
    return entries.length === 1 ? entries[0].wire : null;
  }
  snapshot() {
    const question = this.question();
    const approval = this.suspended ? null : this.approval();
    return { v: 1, seq: ++this.seq, session_id: this.session, cwd: this.cwd, state: this.shownState(),
      can_submit: this.canSubmit(), question, todos: this.tasks.snapshot(), todos_supported: true,
      tools: this.suspended || !(this.state === 'running' || (this.state === 'idle' && this.working.size)) ? [] : this.subagentTools(), 
      subagents: this.suspended ? [] : this.subagents(), usage: this.usage, stopped: this.stopped,
      ...(approval ? { approval } : {}), ...(this.terminalPrompt ? { terminal_prompt: this.terminalPrompt } : {}),
      ...(this.dialog ? { dialog: { id: this.dialog.id, ...this.dialog.shown } } : {}),
      background: this.suspended ? [] : this.background(),
      ...(this.limit && !this.suspended ? { limit: this.limit } : {}),
      ...(this.authFailed && !this.suspended ? { auth_failed: true } : {}) };
  }
  async post(api, socket, path, body) {
    let response;
    try {
      response = await api.http.fetch(`http://localhost/${path}`, {
        socketPath: socket, method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
      });
    } catch (error) {
      if (POLICY_REFUSED.test(String(error?.message ?? error))) void this.notePolicy(api);
      throw error;
    }
    if (!response.ok || response.text.length > 262144) throw new Error('Bridge unavailable');
    const data = JSON.parse(response.text);
    if (data.v !== 1) throw new Error('Bridge version mismatch');
    return data;
  }
  // Claude refuses these posts until its organization policy loads: the
  // helper hears of it from a process, which the policy does not gate, and
  // shows the agent waiting on it rather than unknown (#255).
  async notePolicy(api) {
    if (!this.session || this.noting) return;
    let now;
    try { now = Math.floor(await api.clock.now()); } catch { return; }
    if (this.notedPolicyAt && now - this.notedPolicyAt < POLICY_NOTE_MS) return;
    this.noting = true;
    this.notedPolicyAt = now;
    let child;
    try {
      child = api.process.spawn({ argv: [executable, 'bridge-note'], cwd: '/', input: JSON.stringify({ v: 1, session_id: this.session }) + '\n' });
      for await (const _ of child) { /* Its output says nothing the Mod needs. */ }
    } catch { /* Unknown stays unknown. */ }
    finally {
      this.noting = false;
      void child?.return?.().catch(() => {});
    }
  }
  publish(api) {
    if (!this.socket || !this.session || !this.cwd) return Promise.resolve();
    return this.post(api, this.socket, 'state', this.snapshot()).catch(() => {});
  }
  settle(api, command, status, socket = this.socket, delivery = undefined, output = undefined) {
    if (!socket) return Promise.resolve();
    // Never retry even if the transport loses a settlement reply.
    return this.post(api, socket, 'settle', { v: 1, id: command.id, session_id: command.session_id, status,
      ...(delivery ? { delivery } : {}), ...(output ? { output } : {}) }).catch(() => {});
  }
  // What became of accepted prompts after their settlement: read once in
  // Claude's input, dropped when Claude refused them. Told once, never retried.
  delivered(api, ids, state) {
    const socket = this.socket;
    if (!socket || !this.session || !ids.length) return Promise.resolve();
    return Promise.all(ids.map(id => this.post(api, socket, 'delivery', { v: 1, session_id: this.session, id, state })
      .catch(() => {}))).then(() => {});
  }
  start(api) {
    if (this.enabled) return;
    this.enabled = true;
    this.armHeartbeat(api);
    this.armPoll(api);
    void this.heartbeat(api);
  }
  // Each timer arms the other again once it has stopped ticking. At a hot
  // reload Claude stops both, and the new copy's session.start binds anew.
  armHeartbeat(api) {
    this.timer?.cancel();
    this.pollsSinceBeat = 0;
    this.timer = api.clock.every(500, () => {
      this.pollsSinceBeat = 0;
      if (this.enabled && ++this.beatsSincePoll > STOPPED_TICKS) this.armPoll(api);
      void this.heartbeat(api);
    });
  }
  armPoll(api) {
    this.pollTimer?.cancel();
    this.beatsSincePoll = 0;
    this.pollTimer = api.clock.every(250, () => {
      this.beatsSincePoll = 0;
      if (this.enabled && ++this.pollsSinceBeat > 2 * STOPPED_TICKS) this.armHeartbeat(api);
      void this.poll(api);
    });
  }
  async heartbeat(api) {
    if (!this.enabled) return;
    // A heartbeat whose native call never settles is left behind.
    if (this.heartbeatBusy && ++this.busyBeats <= STUCK_BEATS) return;
    const run = ++this.beatRun;
    if (this.heartbeatBusy) this.refreshing = null;
    this.heartbeatBusy = true;
    this.busyBeats = 0;
    try {
      if (this.unbound) {
        await this.refresh(api);
        this.unbound = false;
        this.suspended = false;
      }
      if (!this.suspended) {
        await this.refresh(api);
        await this.refreshAgents(api);
        this.agentsSettled(true);
        await this.readUsage(api);
      }
      if (!this.child && this.session && !this.suspended) this.spawn(api);
      await this.restoreLoop(api);
      await this.watchDialog(api);
      await this.publish(api);
      await this.rememberLoop(api);
      await this.syncCommands(api);
    } catch { this.state = 'unknown'; }
    finally { if (run === this.beatRun) this.heartbeatBusy = false; }
  }
  // Claude reloads a changed Mod only between turns, and a reloaded one starts
  // knowing nothing: the main loop's settled state, idle or running, is kept in
  // the session, so the next instance in the same Claude process takes it up
  // without waiting for the prompt to be drawn, which it never is while the
  // terminal shows another view. Never at startup or a resume: another process.
  async rememberLoop(api) {
    const state = this.shownState();
    if ((state !== 'idle' && state !== 'running') || !this.session || !this.root) return;
    const key = `${this.root}\n${this.session}\n${state}`;
    if (key === this.loopSaved) return;
    this.loopSaved = key;
    try {
      const turns = await api.session.turns();
      const { version } = await api.loop.get();
      await api.loop.set({ session: this.session, root: this.root, state, turns }, version);
    } catch { this.loopSaved = null; }
  }
  // Once, as soon as this instance knows its session and process: what the one
  // before it settled, unless anything has happened since.
  async restoreLoop(api) {
    if (this.loopRestored || !this.session || !this.root) return;
    this.loopRestored = true;
    const quiet = () => this.state === 'unknown' && this.activity === 0 && this.currentTurn === null &&
      this.tools.size === 0 && !this.pending && !this.suspended;
    if (!quiet()) return;
    try {
      const { value } = await api.loop.get();
      if (!value || value.session !== this.session || value.root !== this.root || value.state !== 'idle') return;
      if (await api.session.turns() !== value.turns || !quiet()) return;
      this.state = 'idle';
    } catch { /* Unknown stays unknown until the prompt is drawn. */ }
  }
  // The helper keeps the session's command list for Vendetta to read: sent to
  // each new helper or session, then again only when it changes. Reading it
  // never runs anything.
  async syncCommands(api) {
    const socket = this.socket;
    const session = this.session;
    if (!socket || !session || this.suspended) return;
    const target = `${socket}\n${session}`;
    if (target === this.commandsFor && !this.commandsStale && ++this.commandTicks < COMMAND_TICKS) return;
    // A failed read or delivery waits for the next reread.
    this.commandTicks = 0;
    this.commandsStale = false;
    this.commandsFor = target;
    let commands;
    try { commands = commandList(await api.command.list()); } catch { return; }
    if (!commands || socket !== this.socket || session !== this.session) return;
    const key = `${target}\n${JSON.stringify(commands)}`;
    if (key === this.commandsKey) return;
    try {
      await this.post(api, socket, 'commands', { v: 1, session_id: session, commands });
      this.commandsKey = key;
    } catch { /* Delivered at the next reread. */ }
  }
  spawn(api) {
    const bootstrapSession = this.session;
    // Started from /, never the session's folder: a session outlives its
    // folder being deleted, and a child cannot start in a deleted one.
    const child = api.process.spawn({ argv: [executable, 'bridge'], cwd: '/', input: JSON.stringify({ v: 1, session_id: this.session, cwd: this.cwd }) + '\n' });
    this.child = child;
    void (async () => {
      let line = '';
      let ready = false;
      try {
        for await (const chunk of child) {
          if (chunk.stream !== 'stdout' || ready) continue;
          line += chunk.text;
          if (line.length > 8192) break;
          const end = line.indexOf('\n');
          if (end < 0) continue;
          const hello = JSON.parse(line.slice(0, end));
          if (hello.v !== 1 || typeof hello.control_socket !== 'string' || !hello.control_socket.startsWith('/') || hello.control_socket.includes('\0') || hello.identity?.provider !== 'claude' || hello.identity.session_id !== bootstrapSession || !Number.isSafeInteger(hello.identity.pid) || hello.identity.pid <= 0 || typeof hello.identity.process_start !== 'string') break;
          ready = true;
          line = '';
          this.socket = hello.control_socket;
          this.root = `${hello.identity.pid}:${hello.identity.process_start}`;
          if (hello.named === true) this.named = bootstrapSession;
          await this.publish(api);
        }
      } catch { /* Integration failures never break native input. */ }
      finally {
        if (this.child === child) { this.child = null; this.socket = null; }
        // A lost command is never replayed into a replacement helper.
      }
    })();
  }
  async poll(api) {
    if (this.pollBusy || !this.socket || this.suspended || !this.enabled) return;
    this.pollBusy = true;
    const socket = this.socket;
    try {
      await this.refresh(api);
      const session = this.session;
      const response = await this.post(api, socket, 'poll', { v: 1, session_id: session });
      await this.refresh(api);
      if (response.command) await this.dispatch(api, response.command, socket);
    } catch { /* Host freshness expires if communication stops. */ }
    finally { this.pollBusy = false; }
  }
  async dispatch(api, command, socket) {
    if (!/^[a-f0-9]{32}$/.test(command.id ?? '')) return;
    if (this.pending || command.session_id !== this.session || this.suspended || socket !== this.socket) return this.settle(api, command, 'rejected', socket);
    if (command.op === 'interrupt') return this.interrupt(api, command, socket);
    if (command.op === 'approve') return this.approve(api, command, socket);
    if (command.op === 'withdraw') return this.withdraw(api, command, socket);
    if (command.op === 'answer') {
      const wire = this.question();
      const entry = [...this.tools.values()].find(t => t.wire === wire && wire !== null);
      if (command.cancel === true) {
        if (!entry || wire.id !== command.question_id || !this.currentTurn ||
            entry.turnId !== this.currentTurn || !entry.race.claim('cancel')) return this.settle(api, command, 'rejected', socket);
        this.cancelQuestion(api, command, entry, socket);
        return;
      }
      if (!entry) return this.settle(api, command, 'rejected', socket);
      const result = nativeAnswer(entry.input, wire, command);
      // The question stays open for another answer.
      if (!result) return this.settle(api, command, 'invalid', socket);
      if (!entry.race.claim('remote', { result })) return this.settle(api, command, 'rejected', socket);
      entry.remote = { command, result, socket };
      this.pending = command;
      void this.publish(api);
      return;
    }
    if (command.op !== 'submit' || !this.canSubmit() || (command.require_idle && this.shownState() !== 'idle') || typeof command.text !== 'string' || !command.text.trim() || new TextEncoder().encode(command.text).length > 65536) return this.settle(api, command, 'rejected', socket);
    // Conversation reset is local-only; never turn reset commands into model text.
    if (/^\/(?:new|clear)(?:\s|$)/.test(command.text.trim())) return this.settle(api, command, 'rejected', socket);
    // A panel in Claude's terminal would hold its keys: an info-only one is
    // answered here, from what the Mod reads, and the rest refused unrun.
    const named = slashCommand(command.text);
    const local = named && localCommand(named.name, named.args);
    if (local === 'refuse') return this.settle(api, command, 'rejected', socket, undefined, refusal(named.name));
    if (local === 'answer') return this.answerLocally(api, command, socket, named.name);
    // A command Vendetta ran still runs (/compact compacting): prompts and
    // commands wait held, in order, and go once it has run.
    if (this.commandRun) return this.hold(api, command, socket, false);
    // A panel or dialog someone opened in Claude's terminal holds its keys,
    // and Claude would keep the prompt queued behind it: told as a dialog,
    // the prompt refused, so the worker can close a panel or the owner answer.
    if (this.currentTurn === null) {
      this.pending = command;
      const covered = await this.covered(api);
      if (this.pending === command) this.pending = null;
      if (command.session_id !== this.session || this.suspended || socket !== this.socket || !this.canSubmit()) return this.settle(api, command, 'rejected', socket);
      if (covered) {
        this.openDialog(api, `covered:${command.id}`, { options: [] });
        return this.settle(api, command, 'terminal', socket);
      }
    }
    const slash = slashCommand(command.text);
    if (slash) return this.runCommand(api, command, socket, slash.name, slash.args);
    // A manager's brief or team update never names it; the owner's request
    // does, whenever it comes, unless the session has a name someone gave.
    const unnamed = command.naming === 'none';
    const from = typeof command.naming?.from === 'string' && command.naming.from.trim() &&
      this.named !== this.session && this.renamed !== this.session ? command.naming.from : null;
    // Prompts sent while a fresh session is named wait with its first.
    if (this.naming) return this.hold(api, command, socket, false);
    if (this.currentTurn !== null && this.state === 'running')
      return from ? this.holdNamed(api, command, socket, from) : this.hold(api, command, socket);
    if (!unnamed && this.named !== this.session && (from || this.firstNamed !== this.session)) {
      this.pending = command;
      let turns = null;
      try { turns = await api.session.turns(); } catch { /* Unknown is not fresh. */ }
      if (this.pending === command) this.pending = null;
      // The guards above, again after the wait.
      if (command.session_id !== this.session || this.suspended || socket !== this.socket || !this.canSubmit() || (command.require_idle && this.shownState() !== 'idle')) return this.settle(api, command, 'rejected', socket);
      if (this.currentTurn !== null && this.state === 'running')
        return from ? this.holdNamed(api, command, socket, from) : this.hold(api, command, socket);
      if (turns === 0 || (from && Number.isSafeInteger(turns))) return this.nameFirst(api, command, socket, from ?? command.text, turns);
    }
    // Claude lists skills it has not listed yet only with typed prompts: this
    // prompt is preceded, once, by a reminder of the shared skills that came
    // or went since the model was last told; a row the model reads, never the
    // owner's input. The guards again after it.
    if (this.reminder) {
      this.pending = command;
      await this.remind(api);
      if (this.pending === command) this.pending = null;
      if (command.session_id !== this.session || this.suspended || socket !== this.socket || !this.canSubmit() || (command.require_idle && this.shownState() !== 'idle')) return this.settle(api, command, 'rejected', socket);
      if (this.currentTurn !== null && this.state === 'running') return this.hold(api, command, socket);
    }
    const before = { state: this.state, epoch: this.epoch, activity: this.activity };
    // No await between the final identity/readiness guard and native dispatch.
    this.pending = command;
    this.state = 'running';
    void this.publish(api);
    let status = 'uncertain';
    let submitted = null;
    try {
      const result = await api.prompt.submit({ text: command.text, asUser: true });
      status = typeof result?.drop === 'string' ? 'rejected' : typeof result?.text === 'string' ? 'accepted' : 'uncertain';
      // Past the helper's deadline its settlement is lost and Claude's own queue
      // held it, accepted as waiting: its fate follows.
      submitted = status === 'accepted' ? 'read' : status === 'rejected' ? 'dropped' : null;
      if (status === 'accepted') this.stopped = false;
      if (status === 'rejected' && before.epoch === this.epoch && before.activity === this.activity &&
          this.activePrompts === 0 && this.tools.size === 0 && !this.suspended) this.state = before.state;
    } catch { this.state = 'unknown'; }
    if (this.pending === command) this.pending = null;
    await this.settle(api, command, status, socket, status === 'accepted' ? 'read' : undefined);
    if (submitted) await this.delivered(api, [command.id], submitted);
    void this.publish(api);
  }
  // The owner's interrupt, as local Escape, of the main loop's running turn;
  // never while a question, permission check, or permission dialog is open. Aborting the turn
  // would move a running shell command to the background, so running tools
  // are refused instead, which stops them as Escape does. The interrupt holds
  // until the turn ends: a call Claude queued behind them, or one the model
  // still streams, is refused before it starts, and the turn ends at its next
  // step. Acceptance is that turn's completion; a turn still streaming when
  // no tool runs any more is aborted, as one without a running tool is at once.
  async interrupt(api, command, socket) {
    const turnId = this.currentTurn;
    const blocking = [...this.tools.values()].some(t => t.tool === 'AskUserQuestion' || t.checking);
    if (turnId === null || this.state !== 'running' || blocking || this.asking() || this.cancellation) return this.settle(api, command, 'rejected', socket);
    this.pending = command;
    this.keepHeld = turnId;
    const running = [...this.tools.values()].filter(entry => entry.interrupt);
    let status = 'uncertain';
    try {
      const ended = new Promise(resolve => { this.interruption = { turnId, ended: resolve }; });
      let done = false;
      if (running.length) {
        let timer;
        const waited = new Promise(resolve => { timer = api.clock.after(2000, () => resolve(false)); });
        for (const entry of running) entry.interrupt({ deny: INTERRUPTED });
        done = await Promise.race([ended, waited]);
        timer.cancel();
      }
      if (!done && this.currentTurn === turnId && ![...this.tools.values()].some(entry => entry.interrupt)) {
        this.aborting = turnId;
        await api.turn.abort({ turnId });
        done = true;
      }
      status = done ? 'accepted' : 'uncertain';
    } catch {
      // Claude refuses a turn that is no longer running, which aborts nothing.
      if (this.currentTurn !== turnId) status = running.length ? 'accepted' : 'rejected';
    }
    if (this.pending === command) this.pending = null;
    await this.settle(api, command, status, socket);
    void this.publish(api);
  }
  // The owner's answer to the open permission dialog from Vendetta: the call
  // ends, which closes the dialog. Declined, it is refused; approved, it ends
  // unrun and the same call, made again soon, runs once. Settled when the
  // call has ended.
  async approve(api, command, socket) {
    const approval = this.approval();
    const toolUseId = [...this.asks].find(([, ask]) => ask.shown && ask.id === approval?.id)?.[0];
    const entry = toolUseId && this.tools.get(toolUseId);
    if (!approval || approval.id !== command.approval_id || typeof command.allow !== 'boolean' ||
        !entry?.interrupt || entry.approval) return this.settle(api, command, 'rejected', socket);
    if (command.allow) {
      let now;
      try { now = Math.floor(await api.clock.now()); } catch { return this.settle(api, command, 'rejected', socket); }
      // The guards above, again after the wait.
      if (this.approval()?.id !== command.approval_id || this.tools.get(toolUseId) !== entry || entry.approval) {
        return this.settle(api, command, 'rejected', socket);
      }
      const ask = this.asks.get(toolUseId);
      this.approved = { session: this.session, tool: ask.tool, input: ask.input, until: now + APPROVAL_MS };
    }
    this.pending = command;
    entry.approval = { command, socket };
    entry.interrupt({ deny: command.allow ? APPROVED : DECLINED });
  }
  // A step of the turn being interrupted ends it without a model request.
  interruptsStep(e) {
    return e.agentId === undefined && this.interruption?.turnId === e.turnId;
  }
  // A main-loop call of the turn being interrupted is refused before it runs.
  refusesCall(e) {
    return e.agentId === undefined && this.interruption !== null && this.interruption.turnId === this.currentTurn
      ? { deny: INTERRUPTED } : null;
  }
  // An info-only panel's answer, read while the session stays as it was:
  // accepted with the answer as its output, never run in Claude.
  async answerLocally(api, command, socket, name) {
    this.pending = command;
    const output = await answerCommand(api, this, name);
    if (this.pending === command) this.pending = null;
    if (command.session_id !== this.session || socket !== this.socket) return this.settle(api, command, 'rejected', socket);
    await this.settle(api, command, 'accepted', socket, undefined, output);
  }
  // A slash command runs as if typed, never folded into a turn as text.
  // Claude refuses mod prompts that start with a slash, so a name it doesn't
  // know is rejected before dispatch. Sent mid-turn, it is held with the
  // held prompts, never joining a tool result, and runs once the turn ends:
  // Claude's run of a command queued behind a turn settles only when it runs,
  // and the session would take nothing from Vendetta meanwhile.
  async runCommand(api, command, socket, name, args) {
    this.pending = command;
    let status = 'rejected';
    let run = null;
    try {
      // Claude leaves /reload-plugins out of the list mods read, yet runs it:
      // Vendetta reloads the plugin of what the admin shares.
      const known = name === 'reload-plugins' || (await api.command.list()).some(entry => entry.name === name);
      if (known && this.pending === command && command.session_id === this.session && !this.suspended &&
          this.currentTurn !== null && this.state === 'running') {
        this.pending = null;
        await this.hold(api, command, socket);
        return;
      }
      if (known && this.pending === command && command.session_id === this.session && !this.suspended) {
        status = 'uncertain';
        // The owner picked this model in an app: Claude's warning that the
        // switch re-reads the conversation is answered (switchChosen).
        if (name === 'model') this.switching = { command: command.id, model: args.trim().toLowerCase() };
        run = api.command.run({ command: name, args }).then(result => !!result && typeof result === 'object', () => false);
        status = await this.awaitCommand(api, run, command);
        if (status === 'running') {
          // Claude runs it: accepted. What Vendetta sends meanwhile is held
          // and goes once it has run, so nothing waits on Claude's queue.
          status = 'accepted';
          const running = run;
          this.commandRun = running;
          void running.then(() => {
            if (this.commandRun !== running) return;
            this.commandRun = null;
            if (this.currentTurn === null) void this.flushHeld(api).catch(() => {});
            void this.publish(api);
          });
        }
      }
    } catch { /* A failed run is never retried. */ }
    if (status === 'terminal') {
      // A dialog the command opened holds Claude's keys: told, and the session
      // takes nothing from Vendetta until someone answers it in the terminal.
      this.terminalPrompt = name;
      const key = `command:${command.id}`;
      if (!this.dialog) this.openDialog(api, key, { header: `/${name}`, options: [] });
      await this.settle(api, command, status, socket);
      void this.publish(api);
      await run;
      if (this.terminalPrompt === name) this.terminalPrompt = null;
      this.closeDialog(api, key);
    }
    if (this.switching?.command === command.id) this.switching = null;
    if (this.pending === command) this.pending = null;
    if (status !== 'terminal') await this.settle(api, command, status, socket);
    void this.publish(api);
  }
  // A command's run, 'terminal' once a dialog it opened holds Claude's keys,
  // or 'running' once it has run COMMAND_RUNNING_MS without one: Claude took it.
  // With no clock, the run alone decides past its looks.
  async awaitCommand(api, run, command) {
    let start = null;
    try { start = await api.clock.now(); } catch { /* No clock: the looks alone. */ }
    for (let look = 0; ; look++) {
      let timer = null;
      const tick = new Promise(resolve => {
        // Past its looks, or with no timer, the run alone decides.
        try { if (look < COMMAND_LOOKS) timer = api.clock.after(COMMAND_LOOK_MS, () => resolve(null)); } catch { /* Awaited alone. */ }
      });
      const ran = await Promise.race([run, tick]);
      timer?.cancel();
      if (ran !== null) return ran ? 'accepted' : 'uncertain';
      if (this.pending !== command) return 'uncertain';
      let probe = null;
      // An empty append changes nothing; Claude refuses it while a dialog
      // holds the keys.
      try { probe = await api.prompt.fill({ text: '', mode: 'append' }); } catch { /* Unknown is no dialog. */ }
      if (probe?.refusal === 'dialog') return 'terminal';
      let now = null;
      try { if (start !== null) now = await api.clock.now(); } catch { /* Unknown: keep looking. */ }
      if (typeof now === 'number' && typeof start === 'number' && now - start >= COMMAND_RUNNING_MS) return 'running';
    }
  }
  // Whether a dialog holds Claude's keys: an empty append at the caret
  // changes nothing, and Claude refuses it under one. Unknown is none.
  async covered(api) {
    try {
      const box = await api.prompt.read();
      const probe = await api.prompt.fill({ text: '', mode: 'append', cursor: box.cursor });
      return probe?.refusal === 'dialog';
    } catch { return false; }
  }
  // A dialog Claude opened that the Mod did not raise, keyed by what raised
  // it, told once: one closed is never opened again.
  openDialog(api, key, shown) {
    if (this.dialog?.key === key || this.closedDialogs.includes(key)) return;
    if (this.dialog) this.forget(this.dialog.key);
    this.dialog = { key, id: crypto.randomUUID().replaceAll('-', ''), shown, quiet: 0 };
    this.dialogBeats = 0;
    void this.publish(api);
  }
  closeDialog(api, key = this.dialog?.key) {
    if (!this.dialog || this.dialog.key !== key) return;
    this.forget(key);
    this.dialog = null;
    void this.publish(api);
  }
  forget(key) {
    this.closedDialogs.push(key);
    if (this.closedDialogs.length > MAX_CLOSED_DIALOGS) this.closedDialogs.shift();
  }
  // While such a dialog is open, a look now and then at whether it still holds
  // Claude's keys: an empty append at the caret changes nothing, and Claude
  // refuses it under a dialog. An MCP server's request closes with its result.
  async watchDialog(api) {
    if (this.quietSince.activity !== this.activity) this.quietSince = { activity: this.activity, beats: 0 };
    else this.quietSince.beats++;
    const dialog = this.dialog;
    // A running turn gone quiet may wait on a dialog nothing told of: looked
    // for then alone, never while the person works in an idle session.
    const stalled = !dialog && this.state === 'running' && this.quietSince.beats >= QUIET_TURN_BEATS &&
      !this.pending && !this.question() && !this.asking() && !this.suspended;
    // A known one is looked at every beat, so an answer from an app is seen
    // closed at once; a quiet turn's only now and then.
    if ((!dialog && !stalled) || (!dialog && ++this.dialogBeats % DIALOG_BEATS)) return;
    let covered = null;
    try {
      const box = await api.prompt.read();
      const probe = await api.prompt.fill({ text: '', mode: 'append', cursor: box.cursor });
      covered = probe?.refusal === 'dialog';
    } catch { /* Unknown keeps it open. */ }
    if (!dialog) {
      if (covered && !this.dialog && this.activity === this.quietSince.activity) {
        this.openDialog(api, `covered:${this.activity}:${this.epoch}`, { options: [] });
      }
      return;
    }
    if (this.dialog !== dialog || covered === null) return;
    dialog.quiet = covered ? 0 : dialog.quiet + 1;
    if (dialog.quiet >= DIALOG_CLOSED_LOOKS) this.closeDialog(api, dialog.key);
  }
  // Whether Claude's check of a model switch is the one Vendetta ran for the
  // owner, who chose it in an app.
  switchChosen(e) {
    const asked = typeof e.requested_model === 'string' ? e.requested_model.toLowerCase() : 'default';
    return this.switching !== null && e.source === 'command' && asked === this.switching.model;
  }
  // Claude runs a mod's prompt only once idle, but folds typed prompts into the
  // running turn at the next tool result. Held prompts live in native session
  // state, so a mod reload keeps them; acceptance is that native write, and
  // the band above the prompt shows them from then until they join.
  async hold(api, command, socket, flush = true) {
    this.pending = command;
    let status = 'rejected';
    try {
      const { value = [], version } = await api.held.get();
      if (value.length < MAX_HELD) {
        status = 'uncertain';
        status = (await api.held.set([...value, { id: command.id, text: command.text }], version)).isSet ? 'accepted' : 'rejected';
      }
    } catch { /* A failed write is never retried. */ }
    if (this.pending === command) this.pending = null;
    await this.settle(api, command, status, socket, status === 'accepted' ? 'waiting' : undefined);
    // The turn may have ended, and flushed, while this prompt was being held.
    if (flush && status === 'accepted' && this.currentTurn === null) await this.flushHeld(api);
    void this.publish(api);
    return status;
  }
  // The owner withdraws a held prompt or command by its command id, only while
  // it is still held: one already joined, flushed to Claude's queue, or run is
  // refused. Taking it out is the versioned write a join or flush races with,
  // so exactly one of them has it. Its fate is cancelled; never sent again.
  async withdraw(api, command, socket) {
    this.pending = command;
    let status = 'rejected';
    let taken = [];
    if (/^[a-f0-9]{32}$/.test(command.prompt ?? '')) {
      try {
        taken = await this.takeHeld(api, prompt => prompt.id === command.prompt);
        status = taken.length ? 'accepted' : 'rejected';
      } catch { status = 'uncertain'; }
    }
    if (this.pending === command) this.pending = null;
    await this.settle(api, command, status, socket);
    if (status === 'accepted') await this.delivered(api, [command.prompt], 'cancelled');
    void this.publish(api);
  }
  // The held prompts `take` picks, removed from the session's; the rest,
  // invalid ones aside, stay held.
  async takeHeld(api, take = () => true) {
    for (let attempt = 0; attempt < 4; attempt++) {
      const { value = [], version } = await api.held.get();
      const taken = value.filter(prompt => heldPrompt(prompt) && take(prompt));
      const kept = value.filter(prompt => heldPrompt(prompt) && !take(prompt));
      if (kept.length === value.length) return [];
      if ((await api.held.set(kept, version)).isSet) return taken;
    }
    return [];
  }
  // A held prompt joins the next main-loop tool result, as a typed one does,
  // and is read once the row is stored.
  async deliverHeld(api, e, next) {
    if (e.agentId !== undefined || (this.keepHeld !== null && this.keepHeld === this.currentTurn)) return next(e);
    // A held command never joins as text: it runs once the turn ends.
    const held = await this.takeHeld(api, prompt => !slashCommand(prompt.text)).catch(() => []);
    if (!held.length) return next(e);
    const result = await next({ ...e, message: { ...e.message, content: [...e.message.content, ...held.map(({ text }) => ({ type: 'text', text: steering(text) }))] } });
    void this.delivered(api, held.map(({ id }) => id), 'read');
    return result;
  }
  // Prompts still held when no tool result came (the turn ended, or the mod
  // reloaded) take Claude's own queue, which runs them once idle: read when
  // that submission enters, dropped when Claude refuses it, as after Escape.
  // In the order they came, prompts between commands go as one, and each
  // command runs on its own: read once it has run, dropped when refused.
  async flushHeld(api) {
    const held = await this.takeHeld(api).catch(() => []);
    let prompts = [];
    const submit = () => {
      if (!prompts.length) return;
      const ids = prompts.map(({ id }) => id);
      void api.prompt.submit({ text: prompts.map(({ text }) => text).join('\n\n'), asUser: true }).then(result => {
        const state = typeof result?.text === 'string' ? 'read' : typeof result?.drop === 'string' ? 'dropped' : null;
        if (state) return this.delivered(api, ids, state);
      }, () => {});
      prompts = [];
    };
    for (const prompt of held) {
      const slash = slashCommand(prompt.text);
      if (!slash) { prompts.push(prompt); continue; }
      submit();
      // The owner picked this model in an app (switchChosen).
      const switching = slash.name === 'model' ? { command: prompt.id, model: slash.args.trim().toLowerCase() } : null;
      if (switching) this.switching = switching;
      let run;
      try { run = Promise.resolve(api.command.run({ command: slash.name, args: slash.args })); } catch (error) { run = Promise.reject(error); }
      void run.then(result => result && typeof result === 'object' ? 'read' : null, () => 'dropped').then(state => {
        if (switching && this.switching === switching) this.switching = null;
        if (state) return this.delivered(api, [prompt.id], state);
      }).catch(() => {});
    }
    submit();
  }
  // A fresh session's first prompt is held, which accepts it, while the session
  // is named from it: idle, Claude runs the rename at once and then the prompt.
  // Sent after the prompt, the rename would wait for its whole first turn.
  // Launch-named sessions keep their names, and a prompt typed meanwhile
  // leaves the name to Claude.
  // A manager's session is named so from its owner's request instead, the
  // brief's turns before it left alone.
  async nameFirst(api, command, socket, source = command.text, turns = 0) {
    const epoch = this.epoch;
    this.naming = true;
    try {
      if (await this.hold(api, command, socket, false) !== 'accepted') return;
      this.firstNamed = command.session_id;
      try {
        const title = await generateTitle(api, source);
        if (title && epoch === this.epoch && this.renamed !== this.session && await api.session.turns() === turns)
          await api.command.run({ command: 'rename', args: title });
      } catch { /* Integration failures never break native input. */ }
      // A turn typed meanwhile takes the held prompts, as it does any.
      if (this.currentTurn === null) await this.flushHeld(api);
    } finally { this.naming = false; }
  }
  // The owner's request reaching a manager mid-turn waits with the held
  // prompts; Claude runs the rename once the turn ends.
  async holdNamed(api, command, socket, from) {
    const epoch = this.epoch;
    if (await this.hold(api, command, socket) !== 'accepted') return;
    this.firstNamed = command.session_id;
    try {
      const title = await generateTitle(api, from);
      if (title && epoch === this.epoch && this.renamed !== this.session)
        await api.command.run({ command: 'rename', args: title });
    } catch { /* Integration failures never break native input. */ }
  }
  // Claude titles a session from its first ordinary prompt, but never from
  // /goal, nor after a /clear, which keeps the ended conversation's name. A
  // session whose first model prompt is a goal is named from it, and so is one
  // whose first prompt follows a /clear; Vendetta's own prompts are named
  // before they run instead.
  async goalTitle(api, e, epoch) {
    if (e.command?.name === 'rename' && e.origin?.kind !== 'plugin' && epoch === this.epoch) this.renamed = this.session;
    if (e.isMeta || (e.command && e.command.name !== 'goal')) return;
    try {
      const id = await api.session.id();
      if (id === this.named) return;
      const { value, version } = await api.titled.get();
      if (value === id || !(await api.titled.set(id, version)).isSet) return;
      const retitle = this.retitle;
      this.retitle = false;
      const text = e.command ? e.command.args.trim()
        : retitle && e.origin?.kind !== 'plugin' ? e.text.trim() : '';
      if (!text) return;
      const title = await generateTitle(api, text);
      if (title && epoch === this.epoch) await api.command.run({ command: 'rename', args: title });
    } catch { /* Integration failures never break native input. */ }
  }
  // A session that already has prompts when the mod starts keeps its name.
  async markTitled(api) {
    try {
      if (await api.session.turns() === 0) return;
      const { value, version } = await api.titled.get();
      const id = await api.session.id();
      if (value !== id) await api.titled.set(id, version);
    } catch { /* Integration failures never break native input. */ }
  }
  cancelQuestion(api, command, entry, socket) {
    const cancellation = { command, socket, turnId: this.currentTurn, toolId: entry.input.tool_use_id,
      epoch: this.epoch, abortReturned: false, completed: false, timer: null };
    this.cancellation = cancellation;
    this.pending = command;
    void this.publish(api);
    // This is the documented native whole-turn interrupt, matching local Escape.
    // Its queued receipt is insufficient: both native completion and tool unwind
    // must also be observed before an accepted settlement.
    void (async () => {
      try {
        const aborted = api.turn.abort({ turnId: cancellation.turnId });
        cancellation.timer = api.clock.after(2000, () => { void this.endCancellation(api, cancellation, 'uncertain'); });
        await aborted;
        cancellation.abortReturned = true;
        await this.finishCancellation(api);
      } catch {
        await this.endCancellation(api, cancellation, 'uncertain');
      }
    })();
  }
  async endCancellation(api, cancellation, status) {
    if (this.cancellation !== cancellation) return;
    this.cancellation = null;
    cancellation.timer?.cancel();
    if (this.pending === cancellation.command) this.pending = null;
    await this.settle(api, cancellation.command, status, cancellation.socket);
    void this.publish(api);
  }
  finishCancellation(api) {
    const cancellation = this.cancellation;
    if (!cancellation || cancellation.epoch !== this.epoch || !cancellation.abortReturned ||
        !cancellation.completed || this.tools.has(cancellation.toolId)) return Promise.resolve();
    if (this.currentTurn === null && this.tools.size === 0 && this.activePrompts === 0 &&
        this.activity === cancellation.completedActivity) this.state = 'idle';
    return this.endCancellation(api, cancellation, 'accepted');
  }
  completeTurn(api, e, epoch) {
    if (e.agentId !== undefined || epoch !== this.epoch) return Promise.resolve();
    if (this.currentTurn === e.turnId) this.currentTurn = null;
    if (this.interruption?.turnId === e.turnId) {
      this.interruption.ended(true);
      this.interruption = null;
    }
    const cancellation = this.cancellation;
    if (!cancellation || cancellation.turnId !== e.turnId) return Promise.resolve();
    if (e.reason !== 'aborted' || e.isAborted !== true) return this.endCancellation(api, cancellation, 'uncertain');
    cancellation.completed = true;
    cancellation.completedActivity = this.activity;
    return this.finishCancellation(api);
  }
  openQuestion(e) {
    const entry = this.tools.get(e.tool_use_id);
    if (!entry) return null;
    entry.input = e;
    entry.tool = e.tool;
    entry.turnId = this.currentTurn;
    entry.wire = describeQuestion(e, crypto.randomUUID().replaceAll('-', ''));
    entry.race = questionRace();
    return entry;
  }
  showQuestion(e) {
    const entry = this.tools.get(e.requestId);
    if (entry?.wire) entry.visible = sameValue(e.props.questions, entry.input.questions);
  }
  // A main-loop call Claude runs, past its permission check and whatever an
  // ask led to (a dialog, auto mode's review): its turn runs, and it takes
  // queued prompts again unless a dialog stays shown. True when that changed.
  toolRuns(id) {
    const entry = this.tools.get(id);
    if (!entry) return false;
    const changed = entry.checking === true || (this.state === 'unknown' && this.currentTurn !== null);
    entry.checking = false;
    if (this.state === 'unknown' && this.currentTurn !== null) this.state = 'running';
    return changed;
  }
  async finishTool(api, e, result, failed, epoch) {
    this.asks.delete(e.tool_use_id);
    if (epoch !== this.epoch) return;
    const entry = this.tools.get(e.tool_use_id);
    this.tools.delete(e.tool_use_id);
    if (failed) this.state = 'unknown';
    else {
      this.tasks.observe(e, result);
      // A call that ran to its end leaves its turn running, whatever its
      // permission check left (a dialog answered in the terminal).
      if (this.state === 'unknown' && this.currentTurn !== null) this.state = 'running';
    }
    if (entry?.remote) {
      const { command, result: expected, socket } = entry.remote;
      if (this.pending === command) this.pending = null;
      await this.settle(api, command, !failed && sameNativeAnswer(result, expected) ? 'accepted' : 'uncertain', socket);
    }
    // The dialog closed as the call ended with the owner's answer, and the
    // turn goes on: Claude tells the model how it ended.
    if (entry?.approval) {
      const { command, socket } = entry.approval;
      if (!failed) this.state = 'running';
      if (this.pending === command) this.pending = null;
      await this.settle(api, command, failed ? 'uncertain' : 'accepted', socket);
    }
    await this.finishCancellation(api);
    void this.publish(api);
  }
}

// A render is readiness evidence only in the initial/cleared session window.
// Root activity closes that window synchronously, before any awaited native API.
// Claude draws the band above its prompt before the session's start settles,
// and again only when the band's props change: that frame counts once the
// start settles, unless anything happened since.
export class ComposerReadiness {
  constructor() { this.generation = 0; this.started = false; this.interactive = false; this.waiting = true; this.drawn = null; }
  start(interactive) { this.started = true; this.interactive = interactive === true; }
  activity() { this.waiting = false; this.generation++; }
  clear() { this.waiting = true; this.started = false; this.drawn = null; this.generation++; }
  // A root composer frame drawn before the start settled, at this generation.
  seen(props, generation) {
    this.drawn = generation === this.generation && idleFrame(props) ? generation : null;
  }
  drawnBeforeStart() {
    return this.started && this.interactive && this.waiting && this.drawn === this.generation;
  }
  rejected(generation, waiting) {
    if (generation !== this.generation) return false;
    this.waiting = waiting;
    this.generation++;
    return true;
  }
  eligible(props, generation) {
    return this.started && this.interactive && this.waiting && generation === this.generation && idleFrame(props);
  }
}

function idleFrame(props) {
  return props.view !== undefined && props.view.agentId === undefined &&
    props.isWorking === false && props.hasSurvey === false;
}
