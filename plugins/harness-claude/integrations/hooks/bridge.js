import { describeQuestion, nativeAnswer, sameNativeAnswer, sameValue, questionRace } from './questions.js';
import { Approved } from './approvals.js';
import { answersPlan, awaitPlan, PLAN_CHANGED, planOf, tookAnswer } from './plans.js';
import { TaskSnapshots } from './tasks.js';
import { executable, version as modVersion } from './host.js';
import { generateTitle } from './titles.js';
import { localCommand, answerCommand, refusal } from './answers.js';
import { LiveReply } from './live.js';
import { continues, isContinuation } from './continuation.js';
import { PLAIN, Rows, Turn, joinedParts, same, steering } from './rows.js';

const MAX_HELD = 16;
// A command still running this long with no dialog (/compact compacting) is
// Claude's: accepted, and that at least SETTLED_MS before the helper gives up
// on it, `left_ms` after it handed the command over.
const COMMAND_RUNNING_MS = 4500;
const SETTLED_MS = 2000;
// What `/model` prints once a switch took; refused, it prints something else.
const MODEL_SET = /^\s*Set model to /;
// How long a switch that ended waits for the row of what it printed.
const PRINTED_MS = 2000;
// Characters the band above the prompt shows of each held prompt.
const SHOWN_HELD = 500;
// Permission asks awaiting their dialog or their call's end.
const MAX_ASKS = 64;
// The heartbeat, and that of a session with nothing going on since QUIET_AFTER
// of it: a beat's native calls wake each of Claude's threads. What starts or
// changes something in a quiet session is an event, which stirs it; a quiet
// beat, QUIET_BEATS long, only looks after what none told of.
const BEAT_MS = 500;
const QUIET_AFTER = 4;
const QUIET_BEATS = 60;
const QUIET_MS = BEAT_MS * QUIET_BEATS;
// How often the heartbeat is looked after, longer than it takes, and the ticks
// after which the heartbeat arms that timer again.
const WATCH_MS = 2000;
const QUIET_WATCH_MS = 75000;
const UNWATCHED_TICKS = 8;
// The longest a poll may take, above what the helper holds an idle session's (QUIET_HOLD).
const POLL_MS = 75000;
// The longest any other answer of the helper's may take: Claude's own limit of a request.
const ANSWER_MS = 30000;
const LINE_LIMIT = 262144;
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
// What stands for the task of a subagent that has none.
const NAMELESS = 'Subagent';
const RESERVED = new Set(['tool', 'tool_use_id', 'agentId', 'consent', 'requestMeta']);
const INTERRUPTED = 'The owner interrupted this turn from Vendetta.';
// The owner's answer to a permission dialog from Vendetta. An approved call
// ends unrun, so it never runs beside the dialog's own; the same call, made
// again, runs once.
const APPROVED = 'The owner approved this call from Vendetta, but it has not run yet. Make exactly the same call again, unchanged, to run it.';
const DECLINED = 'The owner declined this call from Vendetta.';
// Tools whose dialog only a person settles: a hook's allow of the call does not
// dismiss it. A plan's takes the owner's answer its own way (plans.js).
const PERSON_TOOLS = new Set(['AskUserQuestion', 'ExitPlanMode', 'EnterPlanMode']);
// The open dialogs told at once, oldest first, and the characters they take
// together at most: the rest follow as these are answered.
const MAX_APPROVALS = 16;
const MAX_APPROVALS_TEXT = 65536;
// The most arguments of a call its permission dialog says elsewhere, the bytes
// their names and texts take together, and the characters of a name.
const MAX_ARGUMENTS = 32;
const MAX_ARGUMENT_BYTES = 16384;
const MAX_ARGUMENT_NAME = 64;
// What changes nothing of what Claude's own tools do, and its dialog leaves
// out as well: how long a command may take, and a flag that is off.
const unsaid = (tool, name, value) => (tool === 'Bash' && name === 'timeout') ||
  ((tool === 'Bash' || tool === 'Edit') && value === false);
// How long the owner's message may stand in Claude's prompt before the draft
// it took the place of is put back: past any terminal's time for a key.
const TYPING_MS = 30000;
// How long after the owner's last edit of the box it is still theirs alone.
const EDITING_MS = 5000;
// What a pasted image or text leaves in a draft.
const ATTACHED = /\[[^\]\n]+ #\d+[^\]\n]*\]/;
// Text as told apart in the prompt, which drops what a terminal draws as nothing.
const drawn = text => (typeof text === 'string' ? text : '').normalize('NFC')
  .replace(/\s+/g, ' ').replace(/[\p{C}\p{Variation_Selector}]/gu, '').trim();
// What a box that holds the message put there holds beside it, which goes in
// front of it: the cursor stands there. Null when it no longer holds it.
const beside = (text, { drawn: message, placed }) => {
  if (drawn(text) === message) return '';
  const at = text.endsWith(placed) ? text.length - placed.length : text.indexOf(placed);
  return at < 0 ? null : text.slice(0, at) + text.slice(at + placed.length);
};
// Rows told that the next helper hears again.
const MAX_ROWS = 16;
// The prompts a session was given last, kept to know one that comes again.
const MAX_TAKEN = 64;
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
// How many heartbeats the main loop's state stays unknown before Claude is asked for it.
const UNKNOWN_BEATS = 4;
// What Claude's state says it waits on while a permission dialog is open.
const PERMISSION_PROMPT = 'permission prompt';
// Dialogs closed lately, by what raised them, never told again.
const MAX_CLOSED_DIALOGS = 32;

/** Passes a turn.step's stream on as it is, showing `piece` each and telling `heard` why the
 * model stopped once the response is whole. One cut off never says so, though its
 * result can read as if it had ended. */
export async function* watchStop(stream, heard, piece = () => {}) {
  let over = false;
  try {
    for (;;) {
      const { done, value } = await stream.next();
      if (done) { over = true; return value; }
      if (value?.kind === 'stop') heard(value.stopReason);
      piece(value);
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
  const description = text(agent.description, 300) ?? text(agent.name, 300) ?? NAMELESS;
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

const EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'];

/** What Claude's header line says its next prompt runs with, as the helper
 * takes it. It names the level wherever one was chosen, lowered as Claude does
 * (`Sonnet 5.6 with high effort`). It names none at the model's own default,
 * or where the environment asks for one (`wanted`), which Claude lowers unsaid:
 * the helper knows what each model takes. `unknown` where the
 * level cannot be known: the environment has Claude send none, or a model has
 * a cap of its own. */
export async function headerEffort(api, model) {
  const named = /^(.+) with (\S+) effort$/.exec(model);
  if (named) return EFFORTS.includes(named[2]) ? { model: named[1], level: named[2] } : { model: named[1], unknown: true };
  const forced = String(await api.effortLevel() ?? '').trim().toLowerCase();
  if (forced && !EFFORTS.includes(forced)) return { model, unknown: true };
  const settings = await api.settings.read();
  if (Object.values(settings?.modelSettings ?? {}).some(own => own?.maxEffortLevel !== undefined)) return { model, unknown: true };
  const cap = settings?.maxEffortLevel;
  return { model, ...(forced ? { wanted: forced } : {}), ...(EFFORTS.includes(cap) ? { cap } : {}) };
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
// Shown in Claude's terminal.
const OUTLIVED = 'Not run: Vendetta sent it to the conversation before this one.';
/** Text as Claude takes it from a mod, which it refuses with a slash first: a
 * sign nobody sees stands before it, left out where history is read (`unmarked`). */
const asText = text => text.trimStart().startsWith('/') ? `${PLAIN}${text.trimStart()}` : text;
/** The command a prompt is; none for text whose slash Claude knows no command by. */
const commandOf = prompt => prompt.plain === true ? null : slashCommand(prompt.text);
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
    /** No one sits at it, as in `claude -p`, which ends only once no request of ours is open. */
    this.headless = false;
    /** Shared skills that came or went at a reload, for the next prompt sent. */
    this.reminder = null;
    this.cwd = null;
    this.seq = 0;
    this.epoch = 0;
    this.activity = 0;
    this.activePrompts = 0;
    /** Held prompts being taken from the session's, to go to Claude. */
    this.taking = null;
    /** Held prompts sent to Claude and not in yet: it may raise no hook of the Mod's for them. */
    this.sending = new Set();
    /** Counts the conversations this process left, by `/clear` or `/resume`. */
    this.conversation = 0;
    /** The session the helper was last told of. */
    this.told = null;
    /** What Claude's queue was given and has not begun, each with the conversation it is for. */
    this.queued = new Set();
    this.rows = new Rows();
    this.reply = new LiveReply();
    this.state = 'unknown';
    this.tools = new Map();
    this.asks = new Map();
    // What the owner approved from Vendetta, in the main loop and in each
    // subagent with such a call waiting; and how each subagent's running call
    // is ended with their answer, by its id.
    this.approved = new Approved();
    this.agentApproved = new Map();
    this.agentCalls = new Map();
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
    // Claude's last permission mode other than planning, once known.
    this.workMode = undefined;
    // Compactions of the main conversation under way.
    this.compactions = 0;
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
    // When the last Stop that named all it left was, and the ids it named.
    this.leftAt = null;
    this.leftRestored = false;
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
    // How long the loop's state is lost, and what Claude then says of it.
    this.unknownBeats = 0;
    this.told = null;
    // Ticks of the heartbeat, in all, since it was last looked after, while one
    // is still busy, and since a quiet session was last looked at whole: Claude
    // ends an interval without a word when it refuses one of its periods, and a
    // native call can stay unsettled.
    this.ticks = 0;
    this.unwatched = 0;
    this.busyBeats = 0;
    this.quietBeats = 0;
    this.slow = false;
    this.beatRun = 0;
    // Whether a poll is under way, and whether its request is with the helper,
    // which holds it until there is a command; and the state last sent there.
    this.pollBusy = false;
    this.polling = false;
    this.sent = null;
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
    // The model and effort Claude's header last named; null when unknown.
    this.effort = null;
    this.headerRun = 0;
    // The person pressed Escape in the terminal over a turn or a command: Claude
    // refuses prompts and commands from Mods, Vendetta's too, until they send
    // input there. Told as why it refused one; only the owner's own message
    // goes on from there (type). Kept in the session across a reload.
    this.stopped = false;
    this.stopSaved = false;
    this.stopRestored = false;
    // The owner's message standing in Claude's prompt for the worker to press
    // Enter over, and the draft it took the place of, still to be put back.
    this.typing = null;
    this.draft = null;
    // The prompts this Mod itself was given, whose fates it tells.
    this.live = new Set();
    // The owner's edits of the box, counted, and when the last was.
    this.edits = 0;
    this.editedAt = null;
    // The turn Vendetta interrupts keeps its held prompts out of the refused
    // tools' results: they run as the next turn, right after it ends.
    this.keepHeld = null;
    // A held prompt's join into a tool result, while its write is in flight.
    this.joining = null;
    // The turn a held prompt last joined.
    this.joinedTurn = null;
    // What the turn that runs was told.
    this.turn = new Turn();
  }
  cleared(id) {
    if (this.named === id) this.namedNext = true;
    else this.retitle = true;
  }
  // The process goes on in another conversation: what is still held was for this one.
  async leaves(api) {
    this.conversation++;
    const held = await this.takeHeld(api).catch(() => []);
    void this.delivered(api, held.map(({ id }) => id), 'dropped');
  }
  // Claude queues what a mod gives it behind a `/clear` typed before, and runs it in the
  // conversation after: the hook it comes out through refuses it there (`outlived`).
  async enqueue(give, input) {
    const queued = { conversation: this.conversation, ...input };
    this.queued.add(queued);
    try {
      const result = await give(input);
      return queued.refused ? { drop: OUTLIVED } : result;
    } finally { this.queued.delete(queued); }
  }
  submit(api, text) { return this.enqueue(input => api.prompt.submit(input), { text: asText(text), asUser: true }); }
  run(api, command, args) { return this.enqueue(input => api.command.run(input), { command, args }); }
  // Why this prompt or command, coming out of Claude's queue, is not to run: null unless
  // it is Vendetta's own, for a conversation left since.
  outlived(e) {
    if (e.origin?.kind !== 'plugin' || e.origin.name !== 'vendetta') return null;
    const queued = [...this.queued].find(({ refused, command, args, text }) => !refused && (typeof e.command === 'string'
      ? command === e.command && args.trim() === (e.args ?? '').trim()
      : same(text, e.text)));
    if (!queued) return null;
    if (queued.conversation === this.conversation) { this.queued.delete(queued); return null; }
    queued.refused = true;
    return OUTLIVED;
  }
  invalidate() {
    this.epoch++;
    this.currentTurn = null;
    this.turn = new Turn();
    this.taking = null;
    this.sending = new Set();
    this.cancellation?.timer?.cancel();
    this.cancellation = null;
    this.interruption?.ended(false);
    this.interruption = null;
    this.state = 'unknown';
    for (const entry of this.tools.values()) entry.race?.claim('stale');
    this.tools.clear();
    this.asks.clear();
    this.approved.clear();
    this.agentApproved.clear();
    this.agentCalls.clear();
    this.working.clear();
    this.agents.clear();
    this.calls.clear();
    this.lastCall = null;
    this.left = [];
    this.seenWorking.clear();
    this.ending.clear();
    this.lastCalls.clear();
    this.tasks.reset();
    this.reply.clear();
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
  // A prompt submitted during a turn is held, never typed into a dialog, so a
  // running tool and a permission check allow it; a question or dialog does not.
  canSubmit() {
    const blocking = [...this.tools.values()].some(t => t.tool === 'AskUserQuestion');
    return !this.suspended && !this.pending && !this.dialog && !blocking && !this.asking() && (this.state === 'idle' || this.state === 'running');
  }
  // A prompt is on its way into Claude: another's, or held ones.
  enters() { return this.activePrompts > 0 || this.sending.size > 0; }
  // What is sent now is held: a turn runs, or another prompt (a background
  // task's end, one typed) is entering Claude and may start one.
  holds() {
    return this.enters() || (this.currentTurn !== null && this.state === 'running');
  }
  // A permission dialog, the main loop's or a subagent's, holds the session
  // until the owner answers it, there or from Vendetta. Claude tells only when one
  // opens, after an ask for a person; the call it asks about running or ending,
  // or its loop's turn ending, closes it. True when a dialog is known open for
  // it at once.
  checked(e, result) {
    if (typeof e.tool_use_id !== 'string' || result?.decision !== 'ask' || e.approver !== 'person' ||
        e.tool === 'AskUserQuestion') return false;
    if (this.asks.size >= MAX_ASKS) this.asks.delete(this.asks.keys().next().value);
    // A tool that needs the person, or a ceiling, stays the terminal's.
    const named = e.input !== null && typeof e.input === 'object';
    const remote = !PERSON_TOOLS.has(e.tool) && e.ceiling === undefined && result.ceiling === undefined && named;
    const shown = this.dialogsByState && (this.waitingOn === PERMISSION_PROMPT || this.tools.get(e.tool_use_id)?.approved === null);
    this.asks.set(e.tool_use_id, {
      agent: e.agentId ?? null, tool: e.tool, input: JSON.stringify(e.input ?? null), shown,
      remote, plans: e.tool === 'ExitPlanMode' && e.agentId === undefined && e.ceiling === undefined && result.ceiling === undefined,
      id: dialogId(), shownInput: named ? shownInput(e.input) : {},
      ...(named ? approvalText(e.tool, e.input) : { full: {}, whole: false }),
      reason: clip(plain(result.reason), 300) || null,
    });
    return shown;
  }
  // Tells of the dialogs `agents` opened; one not listed yet has no task to name.
  dialogShown(api, agents) {
    if (this.dialogsByState) this.plansShown(api);
    const named = agents.every(agent => this.agents.has(agent));
    void (named ? Promise.resolve() : this.refreshAgents(api)).then(() => this.publish(api));
  }
  // The open permission dialogs, oldest first, as the owner's apps show them.
  // Each is answered on its own, whichever the terminal shows; one that can't
  // be from Vendetta is `terminal`.
  approvals() {
    const told = [];
    let left = MAX_APPROVALS_TEXT;
    for (const [toolUseId, ask] of this.asks) {
      if (!ask.shown || ask.answer || this.askedCall(toolUseId)?.approval || this.askedCall(toolUseId)?.planned) continue;
      const approval = ask.plan?.shown ? { id: ask.id, tool: ask.tool, input: {}, full: {}, whole: false, plan: ask.plan.shown, reason: null,
        ...(this.dialogsByState ? { typed: this.workMode ?? 'default' } : {}) } : { id: ask.id, tool: ask.tool, input: ask.shownInput, full: ask.full, whole: ask.whole, reason: ask.reason,
        ...(ask.agent === null ? {} : { agent: this.maker(ask.agent) }),
        ...(ask.remote && this.askedCall(toolUseId)?.interrupt ? {} : { terminal: true }) };
      approval.call = toolUseId;
      left -= JSON.stringify(approval).length;
      if (told.length && left < 0) break;
      told.push(approval);
      if (told.length >= MAX_APPROVALS) break;
    }
    return told;
  }
  // The subagent whose call asks, by its task, after the word "Subagent".
  maker(agent) {
    const task = clip(plain(this.agents.get(agent)?.description), 300);
    return task && task !== NAMELESS ? task : 'unnamed';
  }
  // The running call an ask is of, in either loop.
  askedCall(toolUseId) {
    return this.tools.get(toolUseId) ?? this.agentCalls.get(toolUseId);
  }
  approvedIn(agentId) {
    return agentId === undefined || agentId === null ? this.approved : this.agentApproved.get(agentId);
  }
  // A call the owner approved from Vendetta, made again by the loop they
  // approved it for; under a ceiling it is the terminal's to ask.
  takeApproval(e, result, now) {
    if (e.ceiling !== undefined || result.ceiling !== undefined) return false;
    return this.approvedIn(e.agentId)?.take(this.session, e.tool, JSON.stringify(e.input ?? null), now) === true;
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
  // The plan whose dialog just opened, held for the owner's answer from
  // Vendetta: the decision Claude takes, or undefined for none.
  async planAnswered(api, e) {
    if (e.tool_name !== 'ExitPlanMode' || typeof e.agent_id === 'string') return undefined;
    const input = JSON.stringify(e.tool_input ?? null);
    const [id, ask] = [...this.asks].findLast(([, ask]) => ask.shown && ask.plans && ask.input === input) ?? [];
    return id === undefined ? undefined : this.holdPlan(api, id, ask, e.tool_input);
  }
  // With no handler for its dialog, a plan is held beside it: a rejection ends
  // the call, as for any other tool, and only the dialog's own keys approve it,
  // which the worker types.
  plansShown(api) {
    for (const [id, ask] of this.asks) {
      if (!ask.shown || !ask.plans || ask.plan !== undefined) continue;
      const entry = this.tools.get(id);
      void this.holdPlan(api, id, ask, JSON.parse(ask.input)).then(decision => {
        if (decision) entry.interrupt({ deny: decision.message });
      });
    }
  }
  async holdPlan(api, id, ask, input) {
    const entry = this.tools.get(id);
    const plan = entry && planOf(input, argumentText);
    ask.plan = plan ?? null;
    if (!plan) return undefined;
    const held = {
      open: () => !ask.left && this.asks.get(id) === ask && this.tools.get(id) === entry,
      refuse: answer => this.settlePlan(api, answer, 'rejected'),
      changed: () => {
        ask.id = dialogId();
        Object.assign(ask, approvalText(ask.tool, { plan: plan.text ?? '' }));
        void this.publish(api);
      },
      given: answer => {
        ask.answer = null;
        entry.planned = { answer, plan: plan.text };
        if (answer.command.allow) entry.approved = plan.text;
      },
      ...(this.dialogsByState ? { typed: answer => {
        entry.approved = plan.text;
        return this.settlePlan(api, answer, 'terminal');
      } } : {}),
    };
    try { return await awaitPlan(api, ask, held, argumentText); } catch {
      // Claude can't be held: the terminal's alone, as without Vendetta.
      ask.plan = null;
      if (ask.answer) await held.refuse(ask.answer);
      return undefined;
    }
  }
  // Whether a call ended with another plan than the one the owner approved from
  // Vendetta (`approved`; null once looked at): Claude reads the plan's file
  // again once it is approved, and says here which text it goes on with.
  planDiffers(api, id, entry, result) {
    const { approved } = entry;
    if (typeof approved !== 'string') return false;
    entry.approved = null;
    if (result?.deny !== undefined || result?.isError) return false;
    if (result?.result?.plan === approved) {
      this.askRuns(api, id);
      return false;
    }
    if (entry.planned) void this.settlePlan(api, entry.planned.answer, 'rejected');
    entry.planned = undefined;
    // The one before takes no answer until the call asks anew. Its key's sender
    // would read it gone as approved.
    const ask = this.asks.get(id);
    if (ask && this.dialogsByState) ask.left = true;
    else this.asks.delete(id);
    return true;
  }
  // Plans on, for the call to ask about its plan as it is now: Claude left plan
  // mode as it was approved, and is back in it when the call ends other than approved.
  // Where it can't be, the turn ends here.
  async plansOn(api) {
    const turnId = this.currentTurn;
    try {
      const { result, isError } = await api.tool.call({ tool: 'EnterPlanMode' });
      if (result && !isError) return null;
    } catch { /* As refused. */ }
    if (turnId !== null) void api.turn.abort({ turnId }).catch(() => {});
    return { deny: PLAN_CHANGED };
  }
  answerPlan(api, command, socket, ask) {
    if (ask.answer || !answersPlan(command)) return this.settle(api, command, 'rejected', socket);
    this.pending = command;
    ask.answer = { command, socket };
  }
  settlePlan(api, { command, socket }, status) {
    if (this.pending === command) this.pending = null;
    return this.settle(api, command, status, socket);
  }
  // A call that runs was allowed in the terminal: an answer from Vendetta now
  // would end it midway. True when its dialog was shown. A plan approved from
  // Vendetta stays open until Claude says which one it took.
  askRuns(api, id) {
    if (typeof this.tools.get(id)?.approved === 'string') return false;
    const ask = this.asks.get(id);
    this.asks.delete(id);
    if (ask?.shown) void this.tellDecision(api, id, ask, true);
    return ask?.shown === true;
  }
  // A subagent's call ended with its dialog open: how the owner answered, where
  // that is known. The main loop's transcript says how its own did.
  async askEnds(api, id, entry, result) {
    const ask = this.asks.get(id);
    if (!ask?.shown) return;
    if (entry.approval) await this.tellDecision(api, id, ask, entry.approval.command.allow, true);
    else if (result?.isError === true) await this.tellDecision(api, id, ask, false);
  }
  // For the message log: Claude's transcript has no word of a call allowed, nor
  // of a subagent's. Never what the call was given. With dialogs known by
  // Claude's state alone, auto mode may have decided this one beside another's.
  async tellDecision(api, call, ask, allowed, owner = !this.dialogsByState) {
    const { socket, session } = this;
    try {
      if (socket) await this.post(api, socket, 'decision', { v: 1, session_id: session, call, tool: ask.tool, allowed, subagent: ask.agent !== null, owner });
    } catch { /* Said nowhere, the log has no row of it. */ }
  }
  // A subagent's call ending closes its ask; true when what is shown changed.
  callEnded(id) {
    const shown = this.asks.get(id)?.shown === true;
    this.asks.delete(id);
    this.agentCalls.delete(id);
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
    const entry = {};
    // Settles with the owner's answer, which ends the call as it is returned.
    const ended = new Promise(resolve => { entry.interrupt = resolve; });
    if (typeof e.tool_use_id !== 'string' || typeof e.agentId !== 'string') return { entry, ended };
    if (this.agentCalls.size >= MAX_CALLS) this.agentCalls.delete(this.agentCalls.keys().next().value);
    this.agentCalls.set(e.tool_use_id, entry);
    if (this.calls.size >= MAX_CALLS) this.calls.delete(this.calls.keys().next().value);
    this.calls.set(e.tool_use_id, { agent: e.agentId, tool: e.tool, input: shownInput(e) });
    return { entry, ended };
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
  // are read live from Claude's list instead. A watcher begun before and not
  // named is over, whether or not Claude said so: the helper closes it. Kept
  // for this process, as a reloaded Mod's helper reads its start again; a list
  // that can't name everything closes nothing.
  async turnLeft(api, tasks) {
    if (!Array.isArray(tasks)) return;
    const named = tasks.filter(task => typeof task?.id === 'string' && task.id && typeof task.type === 'string');
    const left = named.filter(task => !/agent|teammate/i.test(task.type)).map(task => ({ id: task.id.slice(0, 128), type: task.type }));
    this.left = left.slice(0, MAX_BACKGROUND);
    if (named.length < tasks.length || left.length > MAX_BACKGROUND) return;
    try {
      const leftAt = { at: Math.floor(await api.clock.now()), named: left.map(({ id }) => id) };
      this.leftAt = leftAt;
      if (!this.root) return;
      const { version } = await api.left.get();
      await api.left.set({ root: this.root, ...leftAt }, version);
    } catch { /* Closed by the next turn's end. */ }
  }
  // Once, what the Mod before this one kept in the same process.
  async restoreLeft(api) {
    if (this.leftRestored || !this.root) return;
    this.leftRestored = true;
    try {
      const { value } = await api.left.get();
      if (value?.root === this.root) this.leftAt ??= { at: value.at, named: value.named };
    } catch { /* As with none kept. */ }
  }
  // The work the session has running in the background, for the worker to judge
  // (vendetta_harness::status::Background): subagents Claude lists as working,
  // and the tasks the last turn's end named. What a turn starts and what ends
  // since, the helper reads in the transcript.
  background() {
    const agents = new Set([...this.working, ...this.ending.keys()]);
    const work = [...agents].map(id => ({ id: id.slice(0, 128), kind: 'subagent' }));
    for (const { id, type } of this.left) {
      if (work.some(known => known.id === id)) continue;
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
      else if (prior || before || fresh) at = await clock();
      else at = null;
      limits.push({ ...limit, at_ms: at });
    }
    this.usage = { limits, cost_usd };
    return JSON.stringify(limits) !== JSON.stringify(before?.limits ?? []) || cost_usd !== (before?.cost_usd ?? null);
  }
  // Claude draws its header anew at every model or effort change, scrolled out
  // of view too: what the next prompt runs with, before any reply tells it.
  async header(api, { model, isLive }) {
    if (!isLive || typeof model !== 'string' || !model || model.length > 128) return;
    const run = ++this.headerRun;
    const effort = await headerEffort(api, model).catch(() => ({ model, unknown: true }));
    if (run !== this.headerRun) return;
    this.effort = effort;
    await this.publish(api);
  }
  async readUsage(api) {
    if (++this.usageTicks < USAGE_TICKS && this.usage) return;
    this.usageTicks = 0;
    try { await this.measured(api, await api.session.usage(), false); } catch {}
  }
  turnEnded(e) {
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
    if (result?.drop !== undefined) return;
    this.typed(e);
    // Typed over a turn, it joins that; any other's row tells.
    if (this.currentTurn !== null && e.origin?.kind !== 'plugin' && e.origin?.kind !== 'task-notification') this.turn.took([null]);
  }
  // A prompt or command of the person's lifts a stop, typed at the prompt or
  // sent from Claude's own apps; a task's notification or a schedule does not.
  typed(e) {
    if (e.origin === undefined || ['composer', 'bridge'].includes(e.origin.kind)) this.stopped = false;
  }
  shownState() {
    if (this.suspended) return 'unknown';
    if (this.question()) return 'input';
    if (this.asking()) return 'approval';
    // Waiting on the person in the terminal.
    if (this.dialog) return 'input';
    // Not seen by this instance: Claude's own word, which lets nothing in.
    if (this.lost() && this.told) return this.told;
    // The main loop's own state: the worker reads a turn that ended while
    // background work it waits on runs as working (`background`). One of them
    // waking it later starts an ordinary new turn. A prompt still entering as
    // the turn before it ends may start one: not idle. The Mod's own (`pending`)
    // takes nothing until it settles.
    return this.state === 'idle' && this.enters() && !this.pending ? 'running' : this.state;
  }
  loopEnded(agentId) {
    if (agentId !== undefined) this.agentApproved.delete(agentId);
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
    return this.asked()?.[1].wire ?? null;
  }
  // The one question shown, with its call's id.
  asked() {
    const entries = [...this.tools].filter(([, t]) => t.wire && t.visible && t.race.winner === null);
    return entries.length === 1 ? entries[0] : null;
  }
  snapshot() {
    const question = this.question();
    const state = this.shownState();
    // A root question open too shows first: the helper takes an approval only as one.
    const approvals = state === 'approval' ? this.approvals() : [];
    return { v: 1, seq: ++this.seq, session_id: this.session, cwd: this.cwd, state,
      can_submit: this.canSubmit(), mod: modVersion, keeps_ids: true, live: true, question, ...(question ? { question_call: this.asked()[0] } : {}), todos: this.tasks.snapshot(), todos_supported: true,
      tools: this.suspended || !(this.state === 'running' || (this.state === 'idle' && this.working.size)) ? [] : this.subagentTools(), 
      subagents: this.suspended ? [] : this.subagents(), usage: this.usage,
      ...(this.effort ? { effort: this.effort } : {}),
      ...(approvals.length ? { approvals } : {}),
      ...(this.dialog ? { dialog: { id: this.dialog.id, ...this.dialog.shown } } : {}),
      // What a model switch may ask with no hook of the Mod's called: the worker reads whether it does off the screen.
      // It opens none while a turn runs.
      ...(this.command && this.command.model !== null && !this.dialog && !this.suspended && this.currentTurn === null
        ? { unseen: { ...commandDialog(this.command), id: this.command.dialog, question: SWITCH_QUESTION } } : {}),
      ...(this.switched && !this.suspended ? { switch: { id: this.switched.id, running: this.switched.running, took: this.switched.last?.name } } : {}),
      background: this.suspended ? [] : this.background(),
      ...(this.leftAt ? { left: this.leftAt } : {}),
      ...(this.compactions && !this.suspended ? { compacting: true } : {}),
      ...(this.limit && !this.suspended ? { limit: this.limit } : {}),
      ...(this.authFailed && !this.suspended ? { auth_failed: true } : {}),
      // The permission mode and the turn's id, which changes as each turn starts: tokens only.
      ...(typeof this.permissionMode === 'string' ? { permission_mode: this.permissionMode } : {}),
      ...(typeof this.currentTurn === 'string' && this.state === 'running' ? { turn: this.currentTurn } : {}) };
  }
  // Claude's permission mode, for the composer's plain-text settings. True
  // when it changed.
  async readMode(api) {
    const before = this.permissionMode;
    try {
      const mode = (await api.engine.mode())?.value;
      this.permissionMode = typeof mode === 'string' && mode.length <= 64 ? mode : undefined;
      // The mode an approved plan goes on in: the one before it was planned.
      if (this.permissionMode !== undefined && this.permissionMode !== 'plan') this.workMode = this.permissionMode;
    } catch { /* Unknown stays absent. */ }
    return this.permissionMode !== before;
  }
  // Tells the helper something, and gives its answer: a line of its pipe each, or a
  // request where the helper is of the release before and knows none.
  async post(api, socket, path, body) {
    if (this.child?.pipe && this.child.socket === socket) return this.ask(api, this.child, path, body);
    let response;
    try {
      response = await api.http.fetch(`http://localhost/${path}`, {
        socketPath: socket, method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
        ...(path === 'poll' ? { timeoutMs: POLL_MS } : {}),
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
  // One event on the helper's pipe: a JSON object on a line, its answer the line whose `re` is
  // its `n`. An event without `n` gets none. Claude writes lines whole, in the order sent, and
  // refuses one while too much waits: sends need no waiting on each other.
  ask(api, child, path, body) {
    const n = ++child.asked;
    const line = JSON.stringify({ ...body, n, event: path });
    if (line.length > LINE_LIMIT) return Promise.reject(new Error('Bridge unavailable'));
    return new Promise((resolve, reject) => {
      child.waiting.set(n, { resolve, reject, ms: path === 'poll' ? POLL_MS : ANSWER_MS, looked: false });
      api.process.send({ token: child.token, text: `${line}\n` }).catch(error => { child.waiting.delete(n); reject(error); });
    });
  }
  // What the reply being written says, for the helper to hand to whoever reads along (live.js).
  tellReply(api, child, pieces) {
    return api.process.send({ token: child.token, text: `${JSON.stringify({ v: 1, event: 'text', session_id: this.session, pieces })}\n` });
  }
  // The helper says with a poll's answer whether anyone does.
  watchReply(api, on) {
    const { child } = this;
    this.reply.watch(on && child?.pipe === true, pieces => this.tellReply(api, child, pieces), (ms, run) => api.clock.after(ms, run));
  }
  // A line from the helper: the answer to an event. What else a newer one says is passed over.
  heard(child, line) {
    const { re, failed, ...reply } = JSON.parse(line);
    const asked = child.waiting.get(re);
    if (!asked) return;
    child.waiting.delete(re);
    if (failed || reply.v !== 1) asked.reject(new Error('Bridge unavailable'));
    else asked.resolve(reply);
  }
  // Gives up on what a helper that hangs has not answered in its time, `ms` later than last looked.
  // What was asked since then waits from now: a quiet session looks as seldom as an answer may take.
  overdue(ms) {
    for (const [n, asked] of this.child?.waiting ?? []) {
      if (!asked.looked) { asked.looked = true; continue; }
      asked.ms -= ms;
      if (asked.ms > 0) continue;
      this.child.waiting.delete(n);
      asked.reject(new Error('Bridge unavailable'));
    }
  }
  endHelper(api) {
    const { child } = this;
    if (!child) return;
    child.over = true;
    if (child.token) void api.process.close({ token: child.token }).catch(() => {});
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
  // Sends the state once: Claude reads the file of every session in its folder
  // for each request, so one the helper has goes again only as `again` asks.
  publish(api, again = false) {
    const socket = this.socket;
    if (!socket || !this.session || !this.cwd) return Promise.resolve();
    const snapshot = this.snapshot();
    const key = `${socket}\n${JSON.stringify({ ...snapshot, seq: 0 })}`;
    if (!again && this.sent?.key === key) return this.sent.done;
    this.stir(api);
    const sent = { key };
    this.sent = sent;
    sent.done = this.post(api, socket, 'state', snapshot).then(() => { this.told = snapshot.session_id; }, () => { if (this.sent === sent) { this.sent = null; this.stir(api); } });
    return sent.done;
  }
  // The state goes first: whoever is told a command settled sends its next one at
  // once, and the state the helper holds must already take it. Not a new session's:
  // the helper drops the old one's command on it, its fate unknown.
  async settle(api, command, status, socket = this.socket, delivery = undefined, output = undefined) {
    if (command.took && !command.ran) {
      if (status === 'accepted') { if (delivery === 'read') void this.fated(api, [command.id], 'read'); }
      else if (status !== 'uncertain') await this.forgetTaken(api, command.id);
    }
    if (!socket) return;
    if (command.session_id === this.session) await this.publish(api);
    // Never retry even if the transport loses a settlement reply.
    return this.post(api, socket, 'settle', { v: 1, id: command.id, session_id: command.session_id, status,
      ...(delivery ? { delivery } : {}), ...(output ? { output } : {}) }).catch(() => {});
  }
  // What became of accepted prompts after their settlement: read once in
  // Claude's input, dropped when Claude refused them. Told once, never retried.
  async delivered(api, ids, state) {
    void this.fated(api, ids, state);
    if (!this.socket || !this.session || !ids.length) return;
    // The helper takes it only of the session it was last told of.
    if (this.told !== this.session) await this.publish(api);
    const { socket, session } = this;
    if (socket) await Promise.all(ids.map(id => this.post(api, socket, 'delivery', { v: 1, session_id: session, id, state }).catch(() => {})));
  }
  // Changes what the session keeps of the prompts it was given; whether it did.
  async keepTaken(api, change) {
    for (let tries = 0; tries < 5; tries++) {
      const { value = [], version } = await api.taken.get();
      const next = change(value);
      if (!next) return false;
      if ((await api.taken.set(next.slice(-MAX_TAKEN), version)).isSet) return true;
    }
    throw new Error('what was given could not be kept');
  }
  async fated(api, ids, fate) {
    try {
      await this.keepTaken(api, value => value.some(({ id }) => ids.includes(id)) ? value.map(one => ids.includes(one.id) ? { id: one.id, fate } : one) : null);
    } catch { /* One that comes again is not known to have gone, and does nothing. */ }
  }
  async forgetTaken(api, id) {
    this.live.delete(id);
    try { await this.keepTaken(api, value => value.some(one => one.id === id) ? value.filter(one => one.id !== id) : null); } catch { /* As above. */ }
  }
  // Notes a prompt before anything is done with it. One that comes again, as
  // the worker asks after a crash or a lost answer, is only told how it stands.
  // Whether it is new.
  async takes(api, command, socket) {
    this.pending = command;
    let had = null;
    let failed = false;
    let held = [];
    try {
      const isNew = await this.keepTaken(api, value => {
        had = value.find(({ id }) => id === command.id) ?? null;
        return had ? null : [...value, { id: command.id }];
      });
      if (!isNew) ({ value: held = [] } = await api.held.get());
    } catch { failed = true; }
    if (this.pending === command) this.pending = null;
    if (!had) {
      if (failed) {
        await this.settle(api, command, 'rejected', socket);
        return false;
      }
      command.took = true;
      this.live.add(command.id);
      if (this.live.size > MAX_TAKEN) this.live.delete(this.live.values().next().value);
      return true;
    }
    const { fate } = had;
    // Given by a Mod that was replaced before it heard what came of it, only the transcript tells.
    const known = fate || this.live.has(command.id) || held.some(prompt => prompt?.id === command.id);
    await this.settle(api, command, known ? 'accepted' : 'uncertain', socket, known ? (fate === 'read' ? 'read' : 'waiting') : undefined);
    if (fate) await this.delivered(api, [command.id], fate);
    return false;
  }
  // Claude stored these messages as this row, each its `part`. Kept for the next
  // helper too: one a reload replaces may not have been asked yet.
  tellRow(api, row, prompts) {
    if (!this.session || typeof row !== 'string' || !prompts.length) return;
    const told = { session: this.session, row, prompts };
    void this.postRow(api, this.socket, told);
    void this.keepRow(api, told);
  }
  async postRow(api, socket, { session, row, prompts }) {
    try { if (socket) await this.post(api, socket, 'row', { v: 1, session_id: session, row, prompts }); } catch { /* The next helper hears it. */ }
  }
  async keepRow(api, told) {
    try {
      for (let tries = 0; tries < 5; tries++) {
        const { value = [], version } = await api.rows.get();
        if ((await api.rows.set([...value, told].slice(-MAX_ROWS), version)).isSet) return;
      }
    } catch { /* Told once. */ }
  }
  // The helper takes one it has already for the same.
  async tellRows(api) {
    const { socket, session } = this;
    try {
      const { value = [] } = await api.rows.get();
      for (const told of value.filter(told => told.session === session)) await this.postRow(api, socket, told);
    } catch { /* None is kept. */ }
  }
  rowStored(api, e, row) {
    const ids = this.rows.stored(e);
    if (e.agentId === undefined) {
      const own = isContinuation(e.origin);
      if (own ? continues(e.message.content[0]?.text) : e.origin?.kind === 'task-notification') this.turn.wakes();
      // A reminder of a rename starts no turn.
      else if (!own) this.turn.took(ids ?? [null]);
    }
    if (ids) this.tellRow(api, row, ids.map((id, part) => ({ id, part })));
  }
  start(api) {
    if (this.enabled) return;
    this.enabled = true;
    this.armHeartbeat(api);
    this.armWatch(api);
    void this.heartbeat(api);
  }
  // The heartbeat starts a poll whenever none is under way. It and a slow timer
  // arm each other again once one has stopped ticking. At a hot reload Claude
  // stops both, and the new copy's session.start binds anew.
  armHeartbeat(api) {
    this.timer?.cancel();
    this.timer = api.clock.every(this.slow ? QUIET_MS : BEAT_MS, () => {
      this.ticks++;
      this.overdue(this.slow ? QUIET_MS : BEAT_MS);
      if (this.enabled && ++this.unwatched > UNWATCHED_TICKS) this.armWatch(api);
      void this.heartbeat(api);
      void this.poll(api);
    });
  }
  armWatch(api) {
    this.watchTimer?.cancel();
    this.unwatched = 0;
    let seen = this.ticks;
    this.watchTimer = api.clock.every(this.slow ? QUIET_WATCH_MS : WATCH_MS, () => {
      this.unwatched = 0;
      if (this.enabled && this.ticks === seen) this.armHeartbeat(api);
      seen = this.ticks;
    });
  }
  // The heartbeat of a quiet session, or of one where something goes on.
  pace(api, slow) {
    if (!slow) this.quietBeats = 0;
    if (this.slow === slow || !this.enabled) return;
    this.slow = slow;
    this.quietBeats = 0;
    this.watchTimer?.cancel();
    this.armHeartbeat(api);
    this.armWatch(api);
  }
  // Something started: the heartbeat looks for the rest of it from now on.
  stir(api) { if (this.slow && !this.quiet()) this.pace(api, false); }
  // Something ran that may leave behind what no event tells, as a command that
  // starts a subagent: the heartbeat looks until it is quiet again.
  rouse(api) { this.pace(api, false); }
  // Nothing goes on that a heartbeat looks for: the session is idle, its state
  // is told, and the helper holds a poll. What starts something is an event.
  quiet() {
    return this.polling && this.sent !== null && this.state === 'idle' && this.shownState() === 'idle' &&
      this.currentTurn === null && this.waitingOn === null && this.activePrompts === 0 &&
      !this.unbound && !this.pending && !this.command && !this.flushing && !this.naming &&
      this.tools.size === 0 && this.asks.size === 0 && this.calls.size === 0 &&
      this.working.size === 0 && this.ending.size === 0 && this.child !== null &&
      this.loopSaved !== null && this.loopSaved === this.loopKey('idle', null) &&
      this.draft === null && this.stopSaved === this.stopped &&
      !this.commandsStale && this.commandsFor === `${this.socket}\n${this.session}`;
  }
  async heartbeat(api) {
    if (!this.enabled) return;
    // A heartbeat whose native call never settles is left behind, soon also in
    // a quiet session: with one overdue, the next come at the usual pace.
    if (this.heartbeatBusy && ++this.busyBeats <= STUCK_BEATS) { this.rouse(api); return; }
    const run = ++this.beatRun;
    if (this.heartbeatBusy) this.refreshing = null;
    this.heartbeatBusy = true;
    this.busyBeats = 0;
    try {
      if (!this.quiet()) {
        this.quietBeats = 0;
        this.pace(api, false);
      } else if (this.slow) {
        this.usageTicks += QUIET_BEATS - 1;
        this.commandTicks += QUIET_BEATS - 1;
      } else {
        this.usageTicks++;
        this.commandTicks++;
        // The last before it slows looks as well, after what came just before.
        if (++this.quietBeats < QUIET_AFTER) return;
        this.pace(api, true);
      }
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
      await this.restoreLeft(api);
      await this.restoreLoop(api);
      await this.restoreStop(api);
      await this.restoreDraft(api);
      await this.askState(api);
      await this.watchDialog(api);
      // With no poll held, this is what tells the helper the Mod is there.
      await this.publish(api, !this.polling);
      await this.rememberLoop(api);
      await this.syncCommands(api);
    } catch { this.state = 'unknown'; this.stir(api); }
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
    const key = this.loopKey(state, dialog);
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
  loopKey(state, dialog) {
    return `${this.root}\n${this.session}\n${state}\n${dialog?.id}`;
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
  // Escape's stop outlives a reload of the Mod, as Claude's own does: kept for
  // this session in this process. Never lifted by a write that failed.
  async rememberStop(api) {
    if (this.stopSaved === this.stopped || !this.session || !this.root) return;
    const stopped = this.stopSaved = this.stopped;
    try {
      const { version } = await api.stop.get();
      const value = stopped ? { session: this.session, root: this.root } : { session: '', root: '' };
      if (!(await api.stop.set(value, version)).isSet) throw new Error('Raced');
    } catch { this.stopSaved = null; this.stir(api); }
  }
  // Once, unless something was sent or typed since this instance started.
  async restoreStop(api) {
    if (!this.stopRestored && this.session && this.root) {
      this.stopRestored = true;
      const activity = this.activity;
      try {
        const { value } = await api.stop.get();
        if (value?.session === this.session && value.root === this.root) {
          this.stopSaved = true;
          if (activity === 0 && this.activity === 0) this.stopped = true;
        }
      } catch { /* Unknown is told as any refusal. */ }
    }
    await this.rememberStop(api);
  }
  // Nothing this instance saw says what the main loop does: a Mod reloaded
  // with nothing kept, or an error since.
  lost() {
    return this.state === 'unknown' && this.currentTurn === null && this.tools.size === 0 &&
      !this.pending && !this.suspended;
  }
  // Lost for a while, it asks Claude: idle is taken up, and takes prompts; at
  // work or waiting on the person shows as such until it is over. What stays
  // unknown is what Claude does not say, which the worker restarts.
  async askState(api) {
    this.unknownBeats = this.lost() ? this.unknownBeats + 1 : 0;
    if (this.unknownBeats < UNKNOWN_BEATS) { this.told = null; return; }
    const activity = this.activity;
    let status;
    try { status = (await api.session.info())?.state?.status; } catch { /* It does not say. */ }
    if (!this.lost() || this.activity !== activity) return;
    this.told = { busy: 'running', waiting: 'input' }[status] ?? null;
    if (status === 'idle') this.state = 'idle';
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
    const child = { token: null, socket: null, pipe: false, asked: 0, waiting: new Map(), over: false };
    this.child = child;
    void this.runHelper(api, child, this.session);
  }
  async runHelper(api, child, bootstrapSession) {
    let rest = '';
    try {
      // Started from /, never the session's folder: a session outlives its
      // folder being deleted, and a child cannot start in a deleted one.
      const bootstrap = JSON.stringify({ v: 1, session_id: bootstrapSession, cwd: this.cwd }) + '\n';
      ({ token: child.token } = await api.process.open({ argv: [executable, 'bridge'], cwd: '/' }));
      if (child.over) return;
      await api.process.send({ token: child.token, text: bootstrap });
      for (;;) {
        const piece = await api.process.read({ token: child.token });
        if (piece.exit) return;
        if (piece.stream !== 'stdout') continue;
        if (typeof piece.text !== 'string') return;
        rest += piece.text;
        for (let end; (end = rest.indexOf('\n')) >= 0;) {
          const line = rest.slice(0, end);
          rest = rest.slice(end + 1);
          if (child.socket) this.heard(child, line);
          else if (!this.greeted(api, child, JSON.parse(line), bootstrapSession)) return;
        }
        if (rest.length > LINE_LIMIT) return;
      }
    } catch { /* Integration failures never break native input. */ }
    finally {
      if (this.child === child) { this.child = null; this.socket = null; this.watchReply(api, false); this.stir(api); }
      // A lost command is never replayed into a replacement helper.
      for (const asked of child.waiting.values()) asked.reject(new Error('Bridge unavailable'));
      child.waiting.clear();
      if (child.token) void api.process.close({ token: child.token }).catch(() => {});
    }
  }
  // The helper's first line; whether it is this session's helper.
  greeted(api, child, hello, bootstrapSession) {
    if (hello.v !== 1 || typeof hello.control_socket !== 'string' || !hello.control_socket.startsWith('/') || hello.control_socket.includes('\0') || hello.identity?.provider !== 'claude' || hello.identity.session_id !== bootstrapSession || !Number.isSafeInteger(hello.identity.pid) || hello.identity.pid <= 0 || typeof hello.identity.process_start !== 'string') return false;
    child.socket = hello.control_socket;
    child.pipe = hello.pipe === true;
    this.socket = hello.control_socket;
    this.root = `${hello.identity.pid}:${hello.identity.process_start}`;
    if (hello.named === true) this.named = bootstrapSession;
    // Not awaited: the answers come through the loop that called this.
    void (async () => {
      await this.publish(api);
      void this.tellRows(api);
      void this.poll(api);
    })();
    return true;
  }
  // Asks for a command. The helper leaves the request open until one comes, 60 s
  // at most, 20 s while something goes on, and has the Mod ask again for it. One answered with nothing,
  // or not at all, is asked again at the next heartbeat, the state sent first:
  // the helper may have none. In a headless session a request is open only while a turn is at
  // work, as Claude ends once none is; the pipe holds up no end.
  async poll(api) {
    if (this.pollBusy || !this.socket || this.suspended || !this.enabled) return;
    this.pollBusy = true;
    const socket = this.socket;
    let next = false;
    try {
      await this.refresh(api);
      // The helper takes polls of the session it was last told of.
      await this.publish(api);
      let response;
      this.polling = true;
      try { response = await this.post(api, socket, 'poll', { v: 1, session_id: this.session, wait: true, long: true, turn: this.headless && !this.child?.pipe }); }
      finally { this.polling = false; }
      if (!this.enabled) return;
      this.watchReply(api, response.live === true);
      await this.refresh(api);
      if (response.command) await this.dispatch(api, response.command, socket);
      next = Boolean(response.command || response.again);
      if (!next) this.sent = null;
    } catch { /* Host freshness expires if communication stops. */ }
    finally { this.pollBusy = false; }
    if (next) void this.poll(api);
    else this.stir(api);
  }
  async dispatch(api, command, socket) {
    if (!/^[a-f0-9]{32}$/.test(command.id ?? '')) return;
    if (this.pending || command.session_id !== this.session || this.suspended || socket !== this.socket) return this.settle(api, command, 'rejected', socket);
    if ((command.op === 'submit' || command.op === 'type') && !command.took) {
      if (!await this.takes(api, command, socket)) return;
      return this.dispatch(api, command, socket);
    }
    if (command.op === 'interrupt') return this.interrupt(api, command, socket);
    if (command.op === 'approve') return this.approve(api, command, socket);
    if (command.op === 'type') return this.type(api, command, socket);
    if (command.op === 'alone') return this.alone(api, command, socket);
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
    const named = commandOf(command);
    const local = named && localCommand(named.name, named.args);
    if (local === 'refuse') return this.settle(api, command, 'rejected', socket, undefined, refusal(named.name));
    if (local === 'answer') return this.answerLocally(api, command, socket, named.name);
    // Held prompts on their way to Claude go first; every guard again after them.
    if (this.taking) {
      this.pending = command;
      await this.taking;
      if (this.pending === command) this.pending = null;
      return this.dispatch(api, command, socket);
    }
    if (this.command || this.flushing) return this.hold(api, command, socket);
    // A panel or dialog someone opened in Claude's terminal holds its keys,
    // and Claude would keep the prompt queued behind it: told as a dialog,
    // the prompt refused, so the worker can close a panel or the owner answer.
    if (this.currentTurn === null && !this.holds()) {
      this.pending = command;
      const covered = await this.covered(api);
      if (this.pending === command) this.pending = null;
      if (command.session_id !== this.session || this.suspended || socket !== this.socket || !this.canSubmit() || (command.require_idle && this.shownState() !== 'idle')) return this.settle(api, command, 'rejected', socket);
      if (covered) {
        this.openDialog(api, `covered:${command.id}`, { options: [] });
        return this.settle(api, command, 'terminal', socket);
      }
    }
    const slash = commandOf(command);
    if (slash) return this.runCommand(api, command, socket, slash.name, slash.args);
    // A manager's brief or team update never names it; the owner's request
    // does, whenever it comes, unless the session has a name someone gave.
    const unnamed = command.naming === 'none';
    const from = typeof command.naming?.from === 'string' && command.naming.from.trim() &&
      this.named !== this.session && this.renamed !== this.session ? command.naming.from : null;
    // Prompts sent while a fresh session is named wait with its first.
    if (this.naming) return this.hold(api, command, socket, false);
    if (this.holds())
      return from ? this.holdNamed(api, command, socket, from) : this.hold(api, command, socket);
    if (!unnamed && this.named !== this.session && (from || this.firstNamed !== this.session)) {
      this.pending = command;
      let turns = null;
      try { turns = await api.session.turns(); } catch { /* Unknown is not fresh. */ }
      if (this.pending === command) this.pending = null;
      // The guards above, again after the wait.
      if (command.session_id !== this.session || this.suspended || socket !== this.socket || !this.canSubmit() || (command.require_idle && this.shownState() !== 'idle')) return this.settle(api, command, 'rejected', socket);
      if (this.holds())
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
      if (this.holds()) return this.hold(api, command, socket);
    }
    const before = { state: this.state, epoch: this.epoch, activity: this.activity };
    // No await between the final identity/readiness guard and native dispatch.
    this.pending = command;
    this.state = 'running';
    void this.publish(api);
    let status = 'uncertain';
    let submitted = null;
    const given = this.rows.give([command], command.text);
    try {
      this.approved.leftOver();
      const result = await this.submit(api, command.text);
      if (typeof result?.drop === 'string') this.rows.forget(given);
      status = typeof result?.drop === 'string' ? 'rejected' : typeof result?.text === 'string' ? 'accepted' : 'uncertain';
      // Past the helper's deadline its settlement is lost and Claude's own queue
      // held it, accepted as waiting: its fate follows.
      submitted = status === 'accepted' ? 'read' : status === 'rejected' ? 'dropped' : null;
      if (status === 'accepted') this.stopped = false;
      if (status === 'rejected' && before.epoch === this.epoch && before.activity === this.activity &&
          this.activePrompts === 0 && this.tools.size === 0 && !this.suspended) this.state = before.state;
    } catch { this.rows.forget(given); this.state = 'unknown'; }
    if (this.pending === command) this.pending = null;
    if (status === 'rejected' && this.stopped) status = 'stopped';
    await this.settle(api, command, status, socket, status === 'accepted' ? 'read' : undefined);
    if (submitted) await this.delivered(api, [command.id], submitted);
  }
  // After Escape, Claude goes on only for what is entered at its prompt: the
  // owner's own message is put there, for the worker to press Enter over in the
  // terminal. Accepted once it stands in the box alone; its fate follows from
  // Claude's own word that it came from the prompt. What was in the box goes
  // back once it is empty again. Never for anyone but the owner: the worker's
  // to know (`send_message`).
  async type(api, command, socket) {
    const text = typeof command.text === 'string' ? command.text.trim() : '';
    const slash = slashCommand(text);
    const may = () => command.session_id === this.session && !this.suspended && socket === this.socket &&
      this.stopped && !this.typing && !this.draft && this.canSubmit() && this.shownState() === 'idle' &&
      !this.holds() && !this.command && !this.flushing && !this.taking && !this.naming;
    if (!text || new TextEncoder().encode(text).length > 65536 || !may() ||
        (slash && (slash.name === 'clear' || slash.name === 'new' || localCommand(slash.name, slash.args))))
      return this.settle(api, command, 'rejected', socket);
    // Typed, these run a shell line or leave the session; a model switch asks there.
    if (/^[!&]/.test(text) || slash?.name === 'model') return this.settle(api, command, 'stopped', socket);
    this.pending = command;
    let status = 'stopped';
    let placing = false;
    try {
      const { edits } = this;
      const editing = await this.editing(api);
      const { text: draft, cursor } = await api.prompt.read();
      if (this.pending === command) this.pending = null;
      if (editing || edits !== this.edits) status = 'busy';
      // One with an attachment in it would come back without it.
      else if (may() && !ATTACHED.test(draft)) {
        this.pending = command;
        const typing = this.typing = { id: command.id, slash, drawn: drawn(text), placed: text, at: 0, box: text, draft: { text: draft, cursor }, timer: null };
        // Whatever becomes of the worker, no message of ours is left there.
        typing.timer = api.clock.after(TYPING_MS, () => void this.untype(api, typing, true)
          .then(back => back && this.delivered(api, [typing.id], 'dropped')).catch(() => {}));
        // From its start, a long one shows Claude's `❯`, which the worker looks for, and no
        // list under the prompt opens for Enter to pick from.
        placing = true;
        const box = await api.prompt.fill({ text, mode: 'replace', ...(slash ? {} : { cursor: 0 }) });
        if (box?.isFilled) {
          if (typing.box === typing.placed) typing.box = box.text;
          typing.placed = box.text;
        }
        if (box?.refusal === 'dialog') {
          this.forgetTyping(typing);
          status = 'terminal';
        // Entered already, its fate follows; not whole there, it is taken back out.
        } else if (this.typing !== typing || (box?.isFilled && drawn(box.text) === typing.drawn) ||
          !await this.untype(api, typing, true)) status = 'accepted';
      }
    // The timer takes back what may stand there.
    } catch { if (placing) status = 'uncertain'; }
    if (this.pending === command) this.pending = null;
    await this.settle(api, command, status, socket, status === 'accepted' ? 'waiting' : undefined);
  }
  // The owner edited the box: `e` as Claude tells it, `text` what it holds since.
  // With the message in it, where that stands follows from the edit, until one
  // reaches into it or the box changed some other way.
  async edited(api, e, text) {
    this.edits++;
    const { typing } = this;
    if (typing && typing.at !== null) {
      if (e.text !== typing.box || (e.end > typing.at && e.start < typing.at + typing.placed.length)) typing.at = null;
      else {
        if (e.end <= typing.at) typing.at += e.inputText.length - (e.end - e.start);
        typing.box = text;
        if (!text.startsWith(typing.placed, typing.at)) typing.at = null;
      }
    }
    try { this.editedAt = await api.clock.now(); } catch { /* The count tells of it. */ }
  }
  async editing(api) {
    if (this.editedAt === null) return false;
    try { return Math.abs(await api.clock.now() - this.editedAt) < EDITING_MS; } catch { return false; }
  }
  forgetTyping(typing) {
    typing.timer?.cancel();
    if (this.typing === typing) this.typing = null;
  }
  // Just before Enter: whether the box holds the message and nothing the owner
  // typed since. Once the box no longer holds it, sent by them or cleared, it
  // is forgotten: their next prompt is not it.
  async alone(api, command, socket) {
    this.pending = command;
    const { typing } = this;
    let status = 'rejected';
    try {
      const box = await api.prompt.read();
      if (typing && typing.id === command.prompt && this.typing === typing) {
        const rest = beside(box.text, typing);
        if (rest === '') { typing.due = true; status = 'accepted'; }
        else if (rest === null) {
          this.forgetTyping(typing);
          await this.typedOver(api, typing, null);
        }
      }
    } catch { status = 'uncertain'; }
    if (this.pending === command) this.pending = null;
    await this.settle(api, command, status, socket);
  }
  // The owner's message entered at the prompt, with whatever they typed around
  // it, as their edits show or once Enter was due: Claude has it now.
  takeTyped(e) {
    const { typing } = this;
    if (!typing || e.origin?.kind !== 'composer') return null;
    // A command is told by its name, which an alias is not.
    if (typeof e.command === 'string' ? !typing.slash
      : drawn(e.text) !== typing.drawn && !(typing.at !== null && drawn(e.text) === drawn(typing.box)) &&
        !(typing.due && drawn(e.text).includes(typing.drawn))) return null;
    this.forgetTyping(typing);
    typing.entered = typeof e.command === 'string' ? typing.drawn : drawn(e.text);
    if (typeof e.command !== 'string') typing.given = this.rows.give([typing], e.text, 'composer');
    return typing;
  }
  async typedOver(api, typing, state) {
    // Refused, or not known to be in: the same words typed again are no message of ours.
    if (state !== 'read' && typing.given) this.rows.forget(typing.given);
    // Escape puts back the prompt it stopped: sent again, it is no draft.
    this.draft = typing.draft.text && drawn(typing.draft.text) !== typing.drawn ? { ...typing.draft, over: typing.entered ?? typing.drawn } : null;
    if (state) void this.delivered(api, [typing.id], state);
    await this.restoreDraft(api);
    this.stir(api);
  }
  // Takes the message out of the box again, the draft back in its place, with
  // what the owner typed there meanwhile where they were in it. True only once
  // it is out: gone from the box, Claude may have it. `over` gives up on it all
  // the same.
  async untype(api, typing, over = false) {
    const box = await api.prompt.read();
    if (this.typing !== typing) return false;
    const { draft } = typing;
    const rest = beside(box.text, typing);
    // An attachment pasted beside it would come back without itself.
    if (rest !== null && !ATTACHED.test(rest)) {
      const at = Math.min(draft.cursor ?? draft.text.length, draft.text.length);
      const put = await api.prompt.fill({ text: draft.text.slice(0, at) + rest + draft.text.slice(at), mode: 'replace',
        cursor: at + Math.min(box.cursor, rest.length) });
      // Entered in between, its fate is told by `takeTyped`.
      if (this.typing !== typing) return false;
      if (put?.isFilled) { this.forgetTyping(typing); return true; }
    }
    if (over) {
      this.forgetTyping(typing);
      await this.typedOver(api, typing, null);
    }
    return false;
  }
  // The draft goes back once the message has left the box, after whatever was
  // typed there since; each heartbeat tries again.
  async restoreDraft(api) {
    const { draft } = this;
    if (!draft) return;
    try {
      const box = await api.prompt.read();
      if (this.draft !== draft || drawn(box.text) === draft.over) return;
      this.draft = null;
      // Put back already, as the message was entered.
      if (box.text === draft.text) return;
      const put = await api.prompt.fill(box.text ? { text: `\n${draft.text}`, mode: 'append', cursor: box.cursor }
        : { text: draft.text, mode: 'replace', cursor: draft.cursor });
      if (put?.refusal === 'dialog') this.draft = draft;
    } catch { /* Tried again while it is kept. */ }
  }
  // The owner's interrupt, as local Escape, of the main loop's running turn;
  // never while a question is open. Aborting the turn
  // would move a running shell command to the background, so running tools
  // are refused instead, which stops them as Escape does. The interrupt holds
  // until the turn ends: a call Claude queued behind them, or one the model
  // still streams, is refused before it starts, and the turn ends at its next
  // step. Acceptance is that turn's completion; a turn still streaming when
  // no tool runs any more is aborted, as one without a running tool is at once.
  // A call whose permission dialog is open ends so too, unanswered, which closes
  // the dialog: a subagent's as well, with or without a main turn. Only for a
  // command that says so (`approval`): any other may have met a dialog on its way.
  // One that names its turn, by the message that began it, ends no other.
  async interrupt(api, command, socket) {
    if (command.turn !== undefined) {
      await this.joining;
      if (!this.turn.is(command.turn)) return this.settle(api, command, 'other_turn', socket);
    }
    const turnId = this.currentTurn;
    const blocking = [...this.tools.values()].some(t => t.tool === 'AskUserQuestion');
    const asking = this.asking();
    const running = turnId !== null && this.state === 'running';
    const overApproval = command.approval === true && command.held !== true;
    if (!(running || asking) || blocking || (asking && !overApproval) || this.cancellation) return this.settle(api, command, 'rejected', socket);
    const asked = [...this.asks].filter(([, ask]) => ask.shown && ask.agent !== null).map(([id]) => this.agentCalls.get(id)).filter(Boolean);
    for (const entry of asked) entry.interrupt({ deny: INTERRUPTED });
    if (!running) return this.settle(api, command, asked.length ? 'accepted' : 'rejected', socket);
    this.pending = command;
    this.keepHeld = turnId;
    // Send now stops the turn only for a prompt still held: one the turn took
    // goes on with it.
    const refused = command.held === true ? await this.sendNowRefused(api, turnId, command.prompt) ?? (this.asking() ? 'rejected' : null) : null;
    if (refused) {
      if (this.keepHeld === turnId) this.keepHeld = null;
      if (this.pending === command) this.pending = null;
      return this.settle(api, command, refused, socket);
    }
    const calls = [...this.tools.values()].filter(entry => entry.interrupt);
    let status = 'uncertain';
    try {
      const ended = new Promise(resolve => { this.interruption = { turnId, ended: resolve }; });
      this.approved.calls = [];
      let done = false;
      if (calls.length) {
        let timer;
        const waited = new Promise(resolve => { timer = api.clock.after(2000, () => resolve(false)); });
        for (const entry of calls) entry.interrupt({ deny: INTERRUPTED });
        done = await Promise.race([ended, waited]);
        timer.cancel();
      }
      if (!done && this.currentTurn === turnId && ![...this.tools.values()].some(entry => entry.interrupt)) {
        await api.turn.abort({ turnId });
        done = true;
      }
      status = done ? 'accepted' : 'uncertain';
    } catch {
      // Claude refuses a turn that is no longer running, which aborts nothing.
      if (this.currentTurn !== turnId) status = calls.length || asked.length ? 'accepted' : 'rejected';
    }
    if (this.pending === command) this.pending = null;
    await this.settle(api, command, status, socket);
  }
  // Why Send now stops nothing, once a join already taking some has written:
  // `taken` when its prompt (by command id) is held no more; else null. Where
  // that cannot be told, for one not named or an unreadable store, also when
  // `turnId` took any, which may have been it.
  async sendNowRefused(api, turnId, prompt) {
    await this.joining;
    let value = null;
    try { ({ value = [] } = await api.held.get()); } catch {}
    const named = typeof prompt === 'string';
    if ((!named || !value) && this.joinedTurn === turnId) return 'taken';
    return value && !value.some(named ? held => held?.id === prompt : heldPrompt) ? 'taken' : null;
  }
  // The owner's answer to an open permission dialog from Vendetta: the call
  // ends, which closes the dialog. Declined, it is refused; approved, it ends
  // unrun and the same call, made again soon by the same loop, runs once.
  // Settled when the call has ended (`answered`).
  async approve(api, command, socket) {
    const plan = [...this.asks.values()].find(ask => ask.shown && !ask.left && ask.plan?.shown && ask.id === command.approval_id);
    if (plan) return this.answerPlan(api, command, socket, plan);
    if (command.words !== undefined) return this.settle(api, command, 'rejected', socket);
    const found = () => {
      const [toolUseId, ask] = [...this.asks].find(([, ask]) => ask.shown && ask.remote && ask.id === command.approval_id) ?? [];
      const entry = toolUseId && this.askedCall(toolUseId);
      return entry?.interrupt && !entry.approval ? { ask, entry } : null;
    };
    const { ask, entry } = found() ?? {};
    if (!entry || typeof command.allow !== 'boolean') return this.settle(api, command, 'rejected', socket);
    if (command.allow) {
      let now;
      try { now = Math.floor(await api.clock.now()); } catch { return this.settle(api, command, 'rejected', socket); }
      // The guards above, again after the wait.
      if (found()?.entry !== entry) return this.settle(api, command, 'rejected', socket);
      if (ask.agent !== null && !this.agentApproved.has(ask.agent)) this.agentApproved.set(ask.agent, new Approved());
      this.approvedIn(ask.agent).add(this.session, ask.tool, ask.input, now);
    }
    this.pending = command;
    entry.approval = { command, socket };
    entry.interrupt({ deny: command.allow ? APPROVED : DECLINED });
  }
  // The dialog closed as the call ended with the owner's answer; Claude tells
  // the model how it ended.
  async answered(api, entry, failed) {
    if (!entry?.approval) return;
    const { command, socket } = entry.approval;
    if (this.pending === command) this.pending = null;
    await this.settle(api, command, failed ? 'uncertain' : 'accepted', socket);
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
  // A name Claude doesn't know, as of a path, makes it text. Sent mid-turn or during another command,
  // it is held with the held prompts, never joining a tool result.
  async runCommand(api, command, socket, name, args) {
    this.pending = command;
    let status = 'rejected';
    // Counted from here: Claude may take its time over the list as well.
    const limit = Math.min(COMMAND_RUNNING_MS, Math.max(0, (command.left_ms ?? Infinity) - SETTLED_MS));
    let timer = null;
    const running = new Promise(resolve => {
      // With no timer, the run and its dialog alone decide.
      try { timer = api.clock.after(limit, () => resolve('running')); } catch { /* Awaited alone. */ }
    });
    try {
      const known = await this.knows(api, name);
      if (this.taking) await this.taking;
      if (!known && this.pending === command) {
        this.pending = null;
        command.plain = true;
        return this.dispatch(api, command, socket);
      }
      if (known && this.pending === command && command.session_id === this.session && !this.suspended) {
        if (this.command || this.flushing || this.holds()) {
          this.pending = null;
          if (command.require_idle) return this.settle(api, command, 'rejected', socket);
          await this.hold(api, command, socket);
          return;
        }
        const { stopped } = this;
        const started = this.startCommand(api, command.id, name, args);
        // However it is settled now, how it ends is told: what waits behind it goes on by that.
        command.ran = true;
        void started.ran.then(state => this.delivered(api, [command.id], state ?? 'read')).catch(() => {});
        const came = await Promise.race([started.ran, started.told, running]);
        status = came === 'read' || (came === 'running' && this.command === started) ? 'accepted'
          : came === 'terminal' ? came : came === 'dropped' && stopped ? 'stopped' : 'uncertain';
      }
    } catch { /* A failed run is never retried. */ }
    finally { timer?.cancel(); }
    if (this.pending === command) this.pending = null;
    // Of its own dialog it is told that it ran: closed, it is not to run again.
    await this.settle(api, command, status, socket, status === 'terminal' ? 'waiting' : undefined);
  }
  // Whether Claude has a command by that name. It leaves /reload-plugins out of
  // the list mods read, yet runs it: Vendetta reloads the plugin of what the
  // admin shares.
  async knows(api, name) {
    return name === 'reload-plugins' || (await api.command.list()).some(entry => entry.name === name);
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
    this.approved.leftOver();
    const command = { id, name, model: name === 'model' ? args.trim().toLowerCase() : null, asks: false, looks: 0, dialog: dialogId() };
    this.command = command;
    this.stir(api);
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
    const printed = new Promise(resolve => { command.prints = resolve; });
    const run = this.run(api, name, args);
    command.ran = run.then(result => typeof result?.drop === 'string' ? 'dropped' : result && typeof result === 'object' ? 'read' : null, () => 'dropped');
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
    if (e.agentId !== undefined || !Array.isArray(e.message?.content)) return;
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
    this.rouse(api);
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
      for (const [id, ask] of this.asks) {
        // A plan approved here is told until its call says which one it took, and takes no more answers.
        const approved = this.tools.get(id)?.approved;
        if (typeof approved === 'string') ask.left = true;
        ask.shown = approved !== undefined;
      }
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
      // Again when others were taken meanwhile: a write not set changed nothing.
      // Never once a new conversation took over, whose store this would be.
      for (let attempt = 0; attempt < 4 && status === 'rejected' && this.pending === command; attempt++) {
        const { value = [], version } = await api.held.get();
        if (value.length >= MAX_HELD || this.pending !== command) break;
        status = 'uncertain';
        status = (await api.held.set([...value, { id: command.id, text: command.text, ...(command.plain ? { plain: true } : {}) }], version)).isSet ? 'accepted' : 'rejected';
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
    if (this.typing && this.typing.id === command.prompt) {
      try { status = await this.untype(api, this.typing) ? 'accepted' : 'rejected'; } catch { status = 'uncertain'; }
    } else if (/^[a-f0-9]{32}$/.test(command.prompt ?? '')) {
      try {
        taken = await this.takeHeld(api, prompt => prompt.id === command.prompt);
        status = taken.length ? 'accepted' : 'rejected';
      } catch { status = 'uncertain'; }
    }
    if (this.pending === command) this.pending = null;
    await this.settle(api, command, status, socket);
    if (status === 'accepted') await this.delivered(api, [command.prompt], 'cancelled');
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
    const joining = this.takeHeld(api, prompt => !commandOf(prompt)).catch(() => [])
      .then(held => {
        if (held.length) { this.joinedTurn = turnId; this.turn.took(held.map(({ id }) => id)); }
        return held;
      });
    this.joining = joining;
    const held = await joining;
    if (this.joining === joining) this.joining = null;
    if (!held.length) return next(e);
    const result = await next({ ...e, message: { ...e.message, content: [...e.message.content, ...held.map(({ text }) => ({ type: 'text', text: steering(text) }))] } });
    void this.delivered(api, held.map(({ id }) => id), 'read');
    this.tellRow(api, result?.uuid, joinedParts(e.message.content, held));
    return result;
  }
  // Prompts still held when no tool result came (the turn ended, or the mod
  // reloaded) take Claude's own queue, which runs them once idle: read when
  // that submission enters, dropped when Claude refuses it, as after Escape.
  // In the order they came: the prompts before a command go as one, and it
  // stays held until their turn ends; then it runs, and what is behind it stays
  // held until it is over (startCommand).
  async flushHeld(api) {
    // A prompt entering flushes them once it is in or refused (register.js, flushPrompts).
    if (this.command || this.flushing || this.currentTurn !== null || this.enters()) return;
    const { conversation } = this;
    // Taken as the conversation was left: it is dropped with what was still held.
    const left = () => conversation !== this.conversation;
    let behind = false;
    const first = (prompt, i, all) => {
      const at = all.findIndex(prompt => commandOf(prompt));
      behind = at > 0;
      return at < 0 || (at === 0 ? i === 0 : i < at);
    };
    const taking = this.takeHeld(api, first).catch(() => []);
    this.taking = taking;
    const prompts = await taking;
    if (this.taking === taking) this.taking = null;
    if (!prompts.length) return;
    let slash = commandOf(prompts[0]);
    // Held before it was looked up; unread, Claude's own answer to it decides.
    if (slash && !await this.knows(api, slash.name).catch(() => true)) slash = null;
    if (left()) return this.delivered(api, prompts.map(({ id }) => id), 'dropped');
    if (!slash) return this.flushPrompts(api, prompts, behind);
    void (async () => {
      // One started while this was taken goes first.
      while (this.command) await this.command.ran;
      const state = left() ? 'dropped' : await this.startCommand(api, prompts[0].id, slash.name, slash.args).ran;
      await this.delivered(api, [prompts[0].id], state ?? 'read');
    })().catch(() => {});
  }
  // With a command behind them, whatever comes is held from now until their
  // turn starts, whose end runs it; it runs at once where Claude takes none.
  // The chat router parts the one turn again at these blank lines.
  flushPrompts(api, prompts, behind) {
    const flushing = behind ? { read: false } : null;
    this.flushing = flushing;
    this.approved.leftOver();
    const { sending, conversation } = this;
    sending.add(prompts);
    const text = prompts.map(prompt => prompt.text).join('\n\n');
    const given = this.rows.give(prompts, text);
    void this.submit(api, text).then(
      result => typeof result?.text === 'string' ? 'read' : typeof result?.drop === 'string' ? 'dropped' : null, () => null)
      .then(async state => {
        sending.delete(prompts);
        if (state !== 'read') this.rows.forget(given);
        // Nothing of the next conversation waits for it.
        if (conversation !== this.conversation) {
          await this.publish(api);
          if (state) await this.delivered(api, prompts.map(({ id }) => id), state);
          return;
        }
        // What came meanwhile: its turn takes it, or it goes now that none comes.
        if (!flushing) await this.flushHeld(api);
        if (flushing && this.flushing === flushing) {
          flushing.read = state === 'read';
          // Their turn started before this was told, or is still to.
          if (!flushing.read || (this.currentTurn !== null && this.currentTurn !== this.turnOver)) this.flushing = null;
          if (!flushing.read) await this.flushHeld(api);
        }
        void this.publish(api);
        if (state) await this.delivered(api, prompts.map(({ id }) => id), state);
      }).catch(() => {});
    void this.publish(api);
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
          await this.run(api, 'rename', title);
      } catch { /* Integration failures never break native input. */ }
      // A turn typed meanwhile takes the held prompts, as it does any; a prompt
      // entering sends them, now that the name is given.
      this.naming = false;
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
        await this.run(api, 'rename', title);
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
      if (title && epoch === this.epoch) await this.run(api, 'rename', title);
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
    const changed = this.state === 'unknown' && this.currentTurn !== null;
    if (changed) this.state = 'running';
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
    if (entry?.approval) {
      if (!failed) this.state = 'running';
      await this.answered(api, entry, failed);
    }
    if (entry?.planned) {
      const { answer, plan } = entry.planned;
      await this.settlePlan(api, answer, failed ? 'uncertain' : tookAnswer(answer, plan, result) ? 'accepted' : 'rejected');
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
