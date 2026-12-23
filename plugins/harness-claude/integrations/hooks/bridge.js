import { describeQuestion, nativeAnswer, sameNativeAnswer, sameValue, questionRace } from './questions.js';
import { TaskSnapshots } from './tasks.js';
import { executable } from './host.js';
import { generateTitle } from './titles.js';
import { localCommand, answerCommand, refusal } from './answers.js';

const MAX_HELD = 16;
// A command still running this long with no dialog (/compact compacting) is
// Claude's: accepted, well before the helper's deadline (SLASH_TIME, 8 s).
const COMMAND_RUNNING_MS = 4500;
// What `/model` prints once a switch took; refused, it prints something else.
const MODEL_SET = /^\s*Set model to /;
// How long a switch that ended waits for the row of what it printed.
const PRINTED_MS = 2000;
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
// How long an approved call waits to be made again, from the end of Claude's
// first response that knows of it: the calls beside it have ended by then.
const APPROVAL_MS = 120000;
// The longest it waits in all, from the owner's answer.
const APPROVAL_BOUND_MS = 3600000;
// What a response that Claude ended itself stopped for: not one refused or out
// of room.
const ANSWERED = new Set(['tool_use', 'end_turn', 'stop_sequence']);
// Tools whose dialog only a person in the terminal settles: a hook's allow
// does not dismiss it.
const PERSON_TOOLS = new Set(['AskUserQuestion', 'ExitPlanMode', 'EnterPlanMode']);
// The most arguments of a call its permission dialog says elsewhere, the bytes
// their names and texts take together, and the characters of a name.
const MAX_ARGUMENTS = 32;
const MAX_ARGUMENT_BYTES = 16384;
const MAX_ARGUMENT_NAME = 64;
// What changes nothing of what Claude's own tools do, and its dialog leaves
// out as well: how long a command may take, and a flag that is off.
const unsaid = (tool, name, value) => (tool === 'Bash' && name === 'timeout') ||
  ((tool === 'Bash' || tool === 'Edit') && value === false);
const steering = text => `The user sent a new message while you were working:\n${text}`;
const MAX_COMMANDS = 512;
const MAX_COMMAND_BYTES = 200000;
const COMMAND_SOURCES = new Set(['builtin', 'plugin', 'user', 'mcp']);
// Heartbeats between rereads of an unchanged session's commands.
const COMMAND_TICKS = 30;
// Heartbeats between reads of what the session has cost.
const USAGE_TICKS = 10;
const MAX_LIMITS = 8;
// Heartbeats in a row a command's dialog covers the prompt before it is told.
const COMMAND_ASKS_LOOKS = 2;
// How the dialog Claude asks before a model switch with starts.
const SWITCH_QUESTION = 'Switch model?';
// Looks at a known dialog without it that close it.
const DIALOG_CLOSED_LOOKS = 2;
// Heartbeats Claude waits on the person in a running turn, with nothing told
// of what it asks, before that is told: 2 s, for what describes itself.
const WAITING_BEATS = 4;
// What Claude's state says it waits on while a permission dialog is open.
const PERMISSION_PROMPT = 'permission prompt';
// Dialogs closed lately, by what raised them, never told again.
const MAX_CLOSED_DIALOGS = 32;

/** Passes a turn.step's stream on as it is, telling `heard` why the model
 * stopped once the response is whole. One cut off never says so, though its
 * result can read as if it had ended. */
export async function* watchStop(stream, heard) {
  let over = false;
  try {
    for (;;) {
      const { done, value } = await stream.next();
      if (done) { over = true; return value; }
      if (value?.kind === 'stop') heard(value.stopReason);
      yield value;
    }
  } finally { if (!over) await stream.return?.(); }
}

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

const dialogId = () => crypto.randomUUID().replaceAll('-', '');
const commandDialog = command => ({ asks: true, header: `/${command.name}`, options: [] });

const clip = (text, limit) => {
  const line = (typeof text === 'string' ? text : '').split(/\s+/).filter(Boolean).join(' ');
  const chars = [...line];
  return chars.length <= limit ? line : chars.slice(0, limit - 1).join('').trimEnd() + '\u2026';
};

/** `text` with no control character but its line breaks and tabs. */
const plain = text => (typeof text === 'string' ? text : '').replace(/[^\P{Cc}\n\t]/gu, ' ');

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

/** An argument as the owner reads it: a text with its lines, anything else as
 * JSON, a control character by its code. Null for what neither can say. */
function argumentText(value) {
  let text = value;
  if (typeof value !== 'string') {
    try {
      text = JSON.stringify(value);
      if (text?.length > 80) text = JSON.stringify(value, null, 2);
    } catch { return null; }
  }
  return text?.toWellFormed().replace(/\r\n/g, '\n')
    .replace(/[^\P{Cc}\n\t]/gu, c => `\\x${c.charCodeAt(0).toString(16).padStart(2, '0')}`) ?? null;
}

/** What a call does, for the owner deciding from Vendetta: `full` holds its
 * arguments, all but what `unsaid` leaves out, and `whole` says none of them
 * is missing or cut. What doesn't fit is cut from the longest. */
export function approvalText(tool, input) {
  const said = [];
  let whole = true;
  for (const [name, value] of Object.entries(input ?? {})) {
    if (unsaid(tool, name, value)) continue;
    const text = argumentText(value);
    if (text !== null && name && name.length <= MAX_ARGUMENT_NAME && name.isWellFormed() && !/\p{Cc}/u.test(name)) said.push([name, text]);
    else whole = false;
  }
  said.sort(([, a], [, b]) => a.length - b.length);
  const full = [];
  const encoder = new TextEncoder();
  let left = MAX_ARGUMENT_BYTES;
  for (const [name, text] of said) {
    left -= encoder.encode(name).length;
    const size = encoder.encode(text).length;
    if (size <= left && full.length < MAX_ARGUMENTS) {
      full.push([name, text]);
      left -= size;
      continue;
    }
    whole = false;
    if (left <= 3 || full.length >= MAX_ARGUMENTS) break;
    // Room for the mark of the cut, three bytes.
    const { read } = encoder.encodeInto(text, new Uint8Array(left - 3));
    full.push([name, `${text.slice(0, read)}\u2026`]);
    break;
  }
  // Not by assigning: an argument may be named `__proto__`.
  return { full: Object.fromEntries(full), whole };
}

/** What a call shows of its input: each string field's first line, which
 * Vendetta's tool line picks from; the rest never leaves the session. */
export function shownInput(e) {
  const input = {};
  for (const [key, value] of Object.entries(e)) {
    if (RESERVED.has(key) || !key || key.length > 64 || !key.isWellFormed() || /\p{Cc}/u.test(key) || Object.keys(input).length >= 16) continue;
    const text = typeof value === 'string' ? value
      : Array.isArray(value) && value.length && value.every(item => typeof item === 'string') ? value.join(' ') : null;
    if (text === null) continue;
    const line = text.split('\n').map(part => part.trim()).find(Boolean) ?? '';
    input[key] = [...line.toWellFormed()].slice(0, 200).join('').replace(/\p{Cc}/gu, ' ');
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

/** The shared plugin folders among Claude's plugin folders: the tools plugin
 * delivers each as `.../vendetta-tools/shared`. */
export function sharedPluginDirs(value) {
  return String(value ?? '').split(':').filter(dir => /\/vendetta-tools\/shared\/?$/.test(dir));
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
    // The main loop's calls the owner approved from Vendetta this turn, each
    // awaiting being made again, and when Claude's newest response, while any
    // wait, was in whole: null while it streams.
    this.approved = [];
    this.answeredAt = null;
    this.steps = 0;
    this.approvalsLeft = null;
    // The model a `/model` row named, until the row of what it printed (commandRow).
    this.rowOf = null;
    // The one command of Vendetta's that Claude has now (startCommand).
    this.command = null;
    // The newest model switch it was, by its command id, whether it runs, and
    // the last one that took, by the name chosen, while Claude runs on its
    // model: what the worker saves, whatever was refused since.
    this.switched = null;
    // Held prompts given to Claude with a command held behind them, until
    // their turn starts, and whether Claude read them yet (flushPrompts).
    this.flushing = null;
    // A dialog open in Claude's terminal that the Mod did not raise and
    // cannot answer: Claude's own confirmations, an MCP server's request.
    this.dialog = null;
    this.closedDialogs = [];
    // What Claude says it waits on the person for ('dialog open'), null when
    // it does not, whether it reads busy instead, how often the waiting began,
    // and the heartbeats it went untold.
    this.waitingOn = null;
    // Whether dialogs are known by Claude's state alone (register.js).
    this.dialogsByState = false;
    this.busy = false;
    this.waits = 0;
    this.waitingBeats = 0;
    // The turn whose end is being told: Claude's own is over.
    this.turnOver = null;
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
    // A held prompt's join into a tool result, while its write is in flight.
    this.joining = null;
    // The turn a held prompt last joined: Send now never stops it.
    this.joinedTurn = null;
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
    this.approved = [];
    this.approvalsLeft = null;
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
    this.command = null;
    this.switched = null;
    this.flushing = null;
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
    return !this.suspended && !this.pending && !this.dialog && this.activePrompts === 0 && !blocking && !this.asking() && (this.state === 'idle' || this.state === 'running');
  }
  // A permission dialog, the main loop's or a subagent's, holds the session
  // until the owner answers it in the terminal. Claude tells only when one
  // opens, after an ask for a person; the call it asks about running or ending,
  // or its loop's turn ending, closes it. True when a dialog is known open for
  // it at once.
  checked(e, result) {
    if (typeof e.tool_use_id !== 'string' || result?.decision !== 'ask' || e.approver !== 'person' ||
        e.tool === 'AskUserQuestion') return false;
    if (this.asks.size >= MAX_ASKS) this.asks.delete(this.asks.keys().next().value);
    // Only the main loop's own call can be answered from Vendetta: a
    // subagent's runs in its own loop, maybe its own folder, and a tool that
    // needs the person, or a ceiling, stays the terminal's.
    const named = e.input !== null && typeof e.input === 'object';
    const remote = e.agentId === undefined && !PERSON_TOOLS.has(e.tool) && e.ceiling === undefined && named;
    const shown = this.dialogsByState && this.waitingOn === PERMISSION_PROMPT;
    this.asks.set(e.tool_use_id, {
      agent: e.agentId ?? null, tool: e.tool, input: JSON.stringify(e.input ?? null), shown,
      remote, id: dialogId(), shownInput: named ? shownInput(e.input) : {},
      ...(named ? approvalText(e.tool, e.input) : { full: {}, whole: false }),
      reason: clip(plain(result.reason), 300) || null,
    });
    return shown;
  }
  // Tells of the dialogs `agents` opened; one not listed yet has no task to name.
  dialogShown(api, agents) {
    const named = agents.every(agent => this.agents.has(agent));
    void (named ? Promise.resolve() : this.refreshAgents(api)).then(() => this.publish(api));
  }
  // The permission dialog open longest, as the owner's apps show it. They can
  // answer only the main loop's, open alone; any other is `terminal`, told
  // with the subagent that asks.
  approval() {
    const open = [...this.asks].filter(([, ask]) => ask.shown);
    if (!open.length) return null;
    const [toolUseId, ask] = open[0];
    const here = open.length === 1 && ask.remote && !!this.tools.get(toolUseId)?.interrupt;
    return { id: ask.id, tool: ask.tool, input: ask.shownInput, full: ask.full, whole: ask.whole, reason: ask.reason,
      ...(ask.agent === null ? {} : { agent: clip(plain(this.agents.get(ask.agent)?.description), 300) || 'Subagent' }),
      ...(here ? {} : { terminal: true }) };
  }
  // A call the owner approved from Vendetta, made again unchanged and soon,
  // is allowed once, where Claude would have asked; never past a deny. It was
  // made when its response came, however long the calls before it then ran.
  takeApproval(e, now) {
    if (e.agentId !== undefined) return false;
    const input = JSON.stringify(e.input ?? null);
    const made = Math.min(now, this.answeredAt ?? now);
    const at = this.approved.findIndex(approved => approved.session === this.session && approved.tool === e.tool &&
      approved.input === input && now <= approved.bound && (approved.until === null || made <= approved.until));
    if (at < 0) return false;
    this.approved.splice(at, 1);
    return true;
  }
  // The main loop's next request goes out: every call of the step before has
  // ended, so its answer is the first Claude gives knowing what was approved.
  // True while an approval waits, whose response is to be watched.
  stepStarted() {
    this.steps++;
    this.answeredAt = null;
    for (const approved of this.approved) approved.told = true;
    return this.approved.length > 0;
  }
  // Its response is in whole: the two minutes of the approvals it is the first
  // to know of start, and only expired ones are dropped. One cut off (null) or
  // refused starts nothing.
  async stepAnswered(api, stopReason) {
    if (!this.approved.length || !ANSWERED.has(stopReason)) return;
    const step = this.steps;
    let now;
    // Unread, they keep waiting, within their bound.
    try { now = Math.floor(await api.clock.now()); } catch { return; }
    if (step !== this.steps) return;
    this.answeredAt = now;
    this.approved = this.approved.filter(approved => now <= Math.min(approved.bound, approved.until ?? now));
    for (const approved of this.approved) if (approved.told) approved.until ??= now + APPROVAL_MS;
  }
  // What the owner approved is for its turn, and for the one Vendetta itself
  // continues it with after an API error (Continuation), with no other prompt,
  // command or turn between. `approvalsLeft` tells that wait: 'error' until
  // Vendetta sends that prompt, 'continued' until its row joins, 'entered'
  // until its turn starts. Claude alone names a row's origin, so no message
  // passes for it, whatever it says.
  approvalsTurnEnded(reason) {
    if (reason !== 'error') this.approved = [];
    this.approvalsLeft = this.approved.length ? 'error' : null;
  }
  approvalsContinued() {
    if (this.approvalsLeft === 'error') this.approvalsLeft = 'continued';
  }
  approvalsRow(continuation) {
    if (continuation && this.approvalsLeft === 'continued') this.approvalsLeft = 'entered';
    else this.approvalsLeftOver();
  }
  approvalsTurnStarted(continuation) {
    if (this.approvalsLeft !== 'entered' || !continuation) this.approved = [];
    this.approvalsLeft = null;
  }
  // Nothing continues the turn they were left by, or something else came. What
  // the Mod itself submits never reaches its prompt.submit hook: each says so.
  approvalsLeftOver() {
    if (this.approvalsLeft === null) return;
    this.approved = [];
    this.approvalsLeft = null;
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
  // A call that runs is past its dialog, or auto mode let it run with none.
  // True when its dialog was shown.
  askRuns(id) {
    const shown = this.asks.get(id)?.shown === true;
    this.asks.delete(id);
    return shown;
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
    // A turn over before a heartbeat saw it run: the loop is kept again.
    this.loopSaved = null;
    if (this.flushing?.read) this.flushing = null;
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
    const state = this.shownState();
    // A root question open too shows first: the helper takes an approval only as one.
    const approval = state === 'approval' ? this.approval() : null;
    return { v: 1, seq: ++this.seq, session_id: this.session, cwd: this.cwd, state,
      can_submit: this.canSubmit(), question, todos: this.tasks.snapshot(), todos_supported: true,
      tools: this.suspended || !(this.state === 'running' || (this.state === 'idle' && this.working.size)) ? [] : this.subagentTools(), 
      subagents: this.suspended ? [] : this.subagents(), usage: this.usage, stopped: this.stopped,
      ...(approval ? { approval } : {}),
      ...(this.dialog ? { dialog: { id: this.dialog.id, ...this.dialog.shown } } : {}),
      // What a model switch may ask with no hook of the Mod's called: the worker reads whether it does off the screen.
      // It opens none while a turn runs.
      ...(this.command && this.command.model !== null && !this.dialog && !this.suspended && this.currentTurn === null
        ? { unseen: { ...commandDialog(this.command), id: this.command.dialog, question: SWITCH_QUESTION } } : {}),
      ...(this.switched && !this.suspended ? { switch: { id: this.switched.id, running: this.switched.running, took: this.switched.last?.name } } : {}),
      background: this.suspended ? [] : this.background(),
      ...(this.limit && !this.suspended ? { limit: this.limit } : {}),
      ...(this.authFailed && !this.suspended ? { auth_failed: true } : {}),
      // The permission mode and the turn's id, which changes as each turn starts: tokens only.
      ...(typeof this.permissionMode === 'string' ? { permission_mode: this.permissionMode } : {}),
      ...(typeof this.currentTurn === 'string' && this.state === 'running' ? { turn: this.currentTurn } : {}) };
  }
  // Claude's permission mode, for the composer's plain-text settings.
  async readMode(api) {
    try {
      const mode = (await api.engine.mode())?.value;
      this.permissionMode = typeof mode === 'string' && mode.length <= 64 ? mode : undefined;
    } catch { /* Unknown stays absent. */ }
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
        await this.readMode(api);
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
  // terminal shows another view. So is a dialog open while idle, whatever
  // raised it, which the next one could not tell from a panel. Never at startup
  // or a resume: another process.
  async rememberLoop(api) {
    const dialog = this.state === 'idle' ? this.dialog : null;
    const state = dialog ? 'idle' : this.shownState();
    if ((state !== 'idle' && state !== 'running') || !this.session || !this.root) return;
    const key = `${this.root}\n${this.session}\n${state}\n${dialog?.id}`;
    if (key === this.loopSaved) return;
    this.loopSaved = key;
    try {
      const turns = await api.session.turns();
      const { version } = await api.loop.get();
      await api.loop.set({ session: this.session, root: this.root, state, turns,
        // Never what it asks: the screen says that.
        ...(dialog ? { dialog: { id: dialog.id, asks: dialog.shown.asks === true, header: dialog.shown.header ?? null } } : {}) }, version);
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
      // Still there if something covers the prompt; watchDialog closes it once nothing does.
      if (value.dialog && await this.covered(api) && this.state === 'idle' && !this.dialog) {
        const { id, ...shown } = value.dialog;
        this.openDialog(api, `covered:${id}`, { ...shown, options: [] }, id);
      }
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
    if (this.command || this.flushing) return this.hold(api, command, socket);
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
      this.approvalsLeftOver();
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
    // Send now stops the turn only for prompts still held, and never a turn
    // that took one: stopping it would leave that prompt unanswered, so the
    // turn goes on with it, and what is still held goes once it ends.
    const refused = command.held === true ? await this.sendNowRefused(api, turnId, command.prompt) : null;
    if (refused) {
      if (this.keepHeld === turnId) this.keepHeld = null;
      if (this.pending === command) this.pending = null;
      return this.settle(api, command, refused, socket);
    }
    const running = [...this.tools.values()].filter(entry => entry.interrupt);
    let status = 'uncertain';
    try {
      const ended = new Promise(resolve => { this.interruption = { turnId, ended: resolve }; });
      this.approved = [];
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
  // Why Send now stops nothing, once a join already taking some has written:
  // `taken` when its prompt (by command id; else any) is held no more,
  // `after_turn` when it is but `turnId` took an earlier one; else null.
  async sendNowRefused(api, turnId, prompt) {
    await this.joining;
    let value = null;
    try { ({ value = [] } = await api.held.get()); } catch {}
    if (typeof prompt === 'string') {
      if (value && !value.some(held => held?.id === prompt)) return 'taken';
    } else if (this.joinedTurn === turnId || (value && !value.some(heldPrompt))) return 'taken';
    return this.joinedTurn === turnId ? 'after_turn' : null;
  }
  // The owner's answer to the open permission dialog from Vendetta: the call
  // ends, which closes the dialog. Declined, it is refused; approved, it ends
  // unrun and the same call, made again soon, runs once. Settled when the
  // call has ended.
  async approve(api, command, socket) {
    const approval = this.approval();
    const toolUseId = [...this.asks].find(([, ask]) => ask.shown && ask.id === approval?.id)?.[0];
    const entry = toolUseId && this.tools.get(toolUseId);
    if (!approval || approval.terminal || approval.id !== command.approval_id || typeof command.allow !== 'boolean' ||
        !entry?.interrupt || entry.approval) return this.settle(api, command, 'rejected', socket);
    if (command.allow) {
      let now;
      try { now = Math.floor(await api.clock.now()); } catch { return this.settle(api, command, 'rejected', socket); }
      // The guards above, again after the wait.
      const still = this.approval();
      if (still?.id !== command.approval_id || still.terminal || this.tools.get(toolUseId) !== entry || entry.approval) {
        return this.settle(api, command, 'rejected', socket);
      }
      const ask = this.asks.get(toolUseId);
      this.approved.push({ session: this.session, tool: ask.tool, input: ask.input, told: false, until: null, bound: now + APPROVAL_BOUND_MS });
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
  // know is rejected before dispatch. Sent mid-turn or during another command,
  // it is held with the held prompts, never joining a tool result.
  async runCommand(api, command, socket, name, args) {
    this.pending = command;
    let status = 'rejected';
    try {
      // Claude leaves /reload-plugins out of the list mods read, yet runs it:
      // Vendetta reloads the plugin of what the admin shares.
      const known = name === 'reload-plugins' || (await api.command.list()).some(entry => entry.name === name);
      if (known && this.pending === command && command.session_id === this.session && !this.suspended) {
        if (this.command || (this.currentTurn !== null && this.state === 'running')) {
          this.pending = null;
          await this.hold(api, command, socket);
          return;
        }
        const started = this.startCommand(api, command.id, name, args);
        let timer = null;
        const running = new Promise(resolve => {
          // With no timer, the run and its dialog alone decide.
          try { timer = api.clock.after(COMMAND_RUNNING_MS, () => resolve('running')); } catch { /* Awaited alone. */ }
        });
        const came = await Promise.race([started.ran, started.told, running]);
        timer?.cancel();
        status = came === 'read' || (came === 'running' && this.command === started) ? 'accepted'
          : came === 'terminal' ? came : 'uncertain';
      }
    } catch { /* A failed run is never retried. */ }
    if (this.pending === command) this.pending = null;
    // The state goes first: a caller told the command settled sends its next
    // prompt at once, and the state it reads must already take it.
    await this.publish(api);
    await this.settle(api, command, status, socket);
  }
  // Runs a command, sent now or held until now, as the one Claude has until
  // its run settles. What each state of it does to the next message, and tells:
  //
  //   state                                      next message        told
  //   sent now, not settled yet (4.5 s at most)  refused             nothing
  //   queued behind a turn                       held                nothing
  //   runs, whatever covers the prompt           held                nothing
  //   runs, a question or approval open          refused             that one
  //   asks (commandAsks, or a switch's question
  //   the worker reads off the screen)           refused             its dialog
  //   its dialog closed, still runs              held                nothing
  //   over, or its conversation is               goes after the held nothing
  startCommand(api, id, name, args) {
    this.approvalsLeftOver();
    const command = { id, name, model: name === 'model' ? args.trim().toLowerCase() : null, asks: false, looks: 0, dialog: dialogId() };
    this.command = command;
    command.told = new Promise(resolve => { command.tell = () => resolve('terminal'); });
    const model = async () => { try { return await api.session.model(); } catch { return null; } };
    const before = command.model === null ? null : model();
    // What took before is told on only once Claude is seen still to run on it.
    const earlier = this.switched?.last;
    if (before) {
      this.switched = { id, running: true };
      void before.then(was => {
        if (!earlier || earlier.on !== was || this.switched?.id !== id || !this.switched.running) return;
        this.switched = { ...this.switched, last: earlier };
        void this.publish(api);
      });
    }
    let run;
    try { run = Promise.resolve(api.command.run({ command: name, args })); } catch (error) { run = Promise.reject(error); }
    const printed = new Promise(resolve => { command.prints = resolve; });
    command.ran = run.then(result => result && typeof result === 'object' ? 'read' : null, () => 'dropped');
    // Refused by a hook or the person, a switch settles as one that took does:
    // the model Claude runs on, changed, tells which. Two names may run on one
    // (`sonnet` and `opusplan`): then the line Claude prints does, whose row
    // follows the run's end (commandRow). Neither, it took nothing.
    if (before) command.ran = command.ran.then(async state => {
      const [was, now] = [await before, await model()];
      let took = was !== null && now !== null && now !== was;
      if (!took && state === 'read') took = MODEL_SET.test(await this.within(api, printed, PRINTED_MS) ?? '');
      if (this.switched?.id === id) {
        const last = took ? { name: args.trim(), on: now } : earlier;
        this.switched = { id, running: false, ...(last && last.on === now ? { last } : {}) };
      }
      return state;
    });
    void command.ran.then(() => {
      if (this.dialog?.key.startsWith(`command:${id}:`)) this.closeDialog(api);
      if (this.command !== command) return;
      this.command = null;
      void this.publish(api);
      if (this.currentTurn === null) return this.flushHeld(api);
    }).catch(() => {});
    return command;
  }
  // What `promise` gives within `ms`, else null; with no timer, null at once.
  async within(api, promise, ms) {
    let timer;
    const late = new Promise(resolve => {
      try { timer = api.clock.after(ms, () => resolve(null)); } catch { resolve(null); }
    });
    const first = await Promise.race([promise, late]);
    timer?.cancel();
    return first;
  }
  // The rows a slash command leaves in the conversation: its name and
  // arguments, then what it printed. The model switch Claude has now is told
  // its own; no other command's text is looked at.
  commandRow(e) {
    if (e.agentId !== undefined) return;
    const text = e.message.content.map(block => block.type === 'text' ? block.text : '').join('');
    const name = /<command-name>([^<]*)<\/command-name>/.exec(text)?.[1].trim();
    if (name !== undefined) {
      this.rowOf = name === '/model' ? /<command-args>([^]*)<\/command-args>/.exec(text)?.[1].trim().toLowerCase() : null;
      return;
    }
    const printed = /<local-command-stdout>([^]*)<\/local-command-stdout>/.exec(text)?.[1];
    if (printed === undefined) return;
    if (this.command?.model && this.command.model === this.rowOf) this.command.prints(printed);
    this.rowOf = null;
  }
  // Whether the command asks the person, looked at each heartbeat: Claude says
  // it waits, and something covers the prompt at two looks in a row. The one
  // exception is a model switch, over whose dialog a background subagent keeps
  // Claude busy. A switch's hooks cover the prompt too, asking nothing, so it
  // asks here only once one of them did (checkSwitch). Claude leaves the Mod's
  // out where an organization has its own: `unseen` is for that.
  async commandAsks(api, command) {
    const may = () => this.currentTurn === null && !this.suspended && !this.question() && !this.asking() &&
      (command.model === null ? this.waitingOn !== null : command.asks && (this.waitingOn !== null || this.busy));
    command.looks = may() && await this.covered(api) && may() ? command.looks + 1 : 0;
    return command.looks >= COMMAND_ASKS_LOOKS && this.command === command && !this.dialog;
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
  openDialog(api, key, shown, id = dialogId()) {
    if (this.dialog?.key === key || this.closedDialogs.includes(key)) return;
    if (this.dialog) this.forget(this.dialog.key);
    this.dialog = { key, id, shown, quiet: 0 };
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
  // Claude's own word on whether it waits on the person. In a running turn a
  // panel someone opened reads busy, and only what holds the turn reads
  // waiting; in an idle session any panel does.
  sessionState(api, e) {
    this.busy = e.status === 'busy';
    const waitingOn = e.status === 'waiting' ? clip(e.waitingFor, 128) || 'input needed' : null;
    if (waitingOn === this.waitingOn) return;
    this.waitingOn = waitingOn;
    this.waits++;
    this.waitingBeats = 0;
    if (this.dialog?.key.startsWith('waiting:')) this.closeDialog(api);
    if (!this.dialogsByState) return;
    // Which call it waits on Claude does not say: each asked about that has
    // not run may be it. One that auto mode still reviews is told with it, at
    // the longest until Claude waits on nobody.
    if (waitingOn === PERMISSION_PROMPT) {
      const opened = [...this.asks.values()].filter(ask => !ask.shown);
      for (const ask of opened) ask.shown = true;
      if (opened.length) this.dialogShown(api, opened.map(ask => ask.agent).filter(agent => agent !== null));
    } else if (waitingOn === null && this.asking()) {
      for (const ask of this.asks.values()) ask.shown = false;
      void this.publish(api);
    }
  }
  // Tells of a dialog nothing described that a running turn waits on (Claude's
  // own, after a flagged message), and looks whether a known one still holds
  // Claude's keys: an empty append at the caret changes nothing, and Claude
  // refuses it under a dialog. That refusal alone never tells of one: a panel
  // the person opened gives it too.
  async watchDialog(api) {
    const dialog = this.dialog;
    if (!dialog) {
      const untold = this.waitingOn !== null && this.state === 'running' && this.currentTurn !== null &&
        this.turnOver !== this.currentTurn && !this.pending && !this.question() && !this.asking() && !this.suspended;
      this.waitingBeats = untold ? this.waitingBeats + 1 : 0;
      if (this.waitingBeats >= WAITING_BEATS) {
        const generic = this.waitingOn === 'dialog open' || this.waitingOn === 'input needed';
        this.openDialog(api, `waiting:${this.waits}`, { asks: true, ...(generic ? {} : { header: this.waitingOn }), options: [] });
      }
      const command = this.command;
      if (command && await this.commandAsks(api, command)) {
        command.looks = 0;
        this.openDialog(api, `command:${command.id}:${command.dialog}`, commandDialog(command), command.dialog);
        command.dialog = dialogId();
        command.tell();
      }
      return;
    }
    // Closed by Claude's word, or with its turn.
    if (dialog.key.startsWith('waiting:')) {
      if (this.state === 'idle') this.closeDialog(api);
      return;
    }
    // A panel a message met, with a turn since at work under it, asks nothing.
    if (dialog.key.startsWith('covered:') && this.currentTurn !== null && this.waitingOn === null) {
      this.closeDialog(api);
      return;
    }
    let covered = null;
    try {
      const box = await api.prompt.read();
      const probe = await api.prompt.fill({ text: '', mode: 'append', cursor: box.cursor });
      covered = probe?.refusal === 'dialog';
    } catch { /* Unknown keeps it open. */ }
    if (this.dialog !== dialog || covered === null) return;
    dialog.quiet = covered ? 0 : dialog.quiet + 1;
    if (dialog.quiet >= DIALOG_CLOSED_LOOKS) this.closeDialog(api, dialog.key);
  }
  // Runs the hooks of a model switch Claude is about to make. The switch the
  // owner chose in an app, its cost weighed there, is allowed, so Claude does
  // not ask again in the terminal; another hook's ask or block stands.
  async checkSwitch(e, run) {
    const asked = typeof e.requested_model === 'string' ? e.requested_model.toLowerCase() : 'default';
    const command = e.source === 'command' && this.command?.model === asked ? this.command : null;
    if (!command) return run();
    command.asks = false;
    const result = await run();
    const stands = result.block !== undefined || result.permissionDecision !== undefined;
    command.asks = result.permissionDecision === 'ask';
    return stands ? result : { ...result, permissionDecision: 'allow' };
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
      const valid = value.filter(prompt => heldPrompt(prompt));
      const taken = valid.filter(take);
      const kept = valid.filter(prompt => !taken.includes(prompt));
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
    const turnId = this.currentTurn;
    const joining = this.takeHeld(api, prompt => !slashCommand(prompt.text)).catch(() => [])
      .then(held => { if (held.length) this.joinedTurn = turnId; return held; });
    this.joining = joining;
    const held = await joining;
    if (this.joining === joining) this.joining = null;
    if (!held.length) return next(e);
    const result = await next({ ...e, message: { ...e.message, content: [...e.message.content, ...held.map(({ text }) => ({ type: 'text', text: steering(text) }))] } });
    void this.delivered(api, held.map(({ id }) => id), 'read');
    return result;
  }
  // Prompts still held when no tool result came (the turn ended, or the mod
  // reloaded) take Claude's own queue, which runs them once idle: read when
  // that submission enters, dropped when Claude refuses it, as after Escape.
  // In the order they came: the prompts before a command go as one, and it
  // stays held until their turn ends; then it runs, and what is behind it stays
  // held until it is over (startCommand).
  async flushHeld(api) {
    if (this.command || this.flushing || this.currentTurn !== null) return;
    let behind = false;
    const first = (prompt, i, all) => {
      const at = all.findIndex(({ text }) => slashCommand(text));
      behind = at > 0;
      return at < 0 || (at === 0 ? i === 0 : i < at);
    };
    const prompts = await this.takeHeld(api, first).catch(() => []);
    if (!prompts.length) return;
    const slash = slashCommand(prompts[0].text);
    if (!slash) return this.flushPrompts(api, prompts, behind);
    void (async () => {
      // One started while this was taken goes first.
      while (this.command) await this.command.ran;
      const state = await this.startCommand(api, prompts[0].id, slash.name, slash.args).ran;
      if (state) await this.delivered(api, [prompts[0].id], state);
    })().catch(() => {});
  }
  // With a command behind them, whatever comes is held from now until their
  // turn starts, whose end runs it; it runs at once where Claude takes none.
  flushPrompts(api, prompts, behind) {
    const flushing = behind ? { read: false } : null;
    this.flushing = flushing;
    this.approvalsLeftOver();
    void api.prompt.submit({ text: prompts.map(({ text }) => text).join('\n\n'), asUser: true }).then(
      result => typeof result?.text === 'string' ? 'read' : typeof result?.drop === 'string' ? 'dropped' : null, () => null)
      .then(async state => {
        if (flushing && this.flushing === flushing) {
          flushing.read = state === 'read';
          // Their turn started before this was told, or is still to.
          if (!flushing.read || (this.currentTurn !== null && this.currentTurn !== this.turnOver)) this.flushing = null;
          if (!flushing.read) await this.flushHeld(api);
        }
        if (state) await this.delivered(api, prompts.map(({ id }) => id), state);
      }).catch(() => {});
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
