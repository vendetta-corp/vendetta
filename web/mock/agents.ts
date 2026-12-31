// Agents: the `agents` requests, history, overview, commands, teams, and project files.

import { createHash } from "node:crypto";
import { type J, minute, newId, now } from "./base";
import { emit, later, out, setState } from "./engine";
import { placeFor, projectChoices, projectSet, recordById, startsAt, withProjectId } from "./projects";
import { RUN_KIND, freeRun, offWorker, runGoing, runNamed } from "./fleet";
import { manualOrder, syncList } from "./list";
import { todos, startedBy, add, blob, blobs, conversationHash, oldHash, sentPhotos, day, delays, deletedHistory, deletesAt, demoEnded, effortsOf, ephemeral, details, HARNESSES, empty, failures, groups, imageType, kept, keyOf, LAUNCH_OPTIONS, launches, sandboxOf, sandboxRefusal, sandboxes, masterInHistory, messages, projectFiles, providers, resumed, schedulerRunning, schedules, setSchedules, sharing, shownState, stoppedMs, activeMs, tasks, tasksZone, teamChoices, teamChoiceSets, teamUpdates, agentChoices, agentChoiceSets, topics, managerSets, hiddenManagers, deleteRequests, historyPictures } from "./world";
import { timing } from "./schedules";
import { custom } from "./custom";
import { colorList, setColor } from "./colors";
import { drainQueue, turns } from "./chat";
import { groupAction } from "./groups";
import { forgetPin, renamePinned } from "./pins";
import { keptUpload, uploadRefusal } from "./uploads";
import { endStart, firstMessage, playStart, retryStart } from "./start";

/** Why the worker would refuse a provider's model and effort, as it checks a launch's; nothing when it takes them. */
function choiceRefusal(provider: string | undefined, choice: J): string | undefined {
  const launching = LAUNCH_OPTIONS.providers.find((p) => p.provider === (provider ?? LAUNCH_OPTIONS.default_provider));
  if (!launching) return `Unknown provider ${provider}`;
  if (choice.model !== undefined && (typeof choice.model !== "string" || !/^[^\s-]\S{0,255}$/.test(choice.model))) return "model must be one word of at most 256 bytes, not starting with -";
  const efforts = effortsOf(launching.provider);
  if (choice.effort !== undefined && !efforts.includes(choice.effort)) {
    return efforts.length ? `${launching.provider}'s effort is one of ${efforts.join(", ")}` : `${launching.provider} takes no effort at launch`;
  }
  return undefined;
}

/** A history entry's or overview agent's `shared` and `sandbox`, for a received chat. */
const sharedEntry = (t: J): J => {
  const { shared, sandbox } = sharing.topicFields(t);
  return shared ? { shared, sandbox } : {};
};

/** History as the server lists it: live first, running leading, then by activity; one entry per conversation. */
export const historyEntries = (): J[] => {
  const live = Object.values(topics)
    .filter((t) => !t.group_chat && (!t.master || masterInHistory))
    .map((t, i) => ({ id: `history-live-${t.id}`, provider: providers[t.id] ?? ["claude", "codex", "omp"][i % 3], project: groups.find((g) => g.id === t.group)?.name ?? "", title: t.title, state: shownState(t), updated_ms: stoppedMs[t.id] ?? activeMs[t.id] ?? now - i * 7 * minute, conversation_key: resumed[t.id] ?? `k-${t.id}`, topic: t.id, ...sharedEntry(t), ...(t.avatar ? { avatar: t.avatar } : {}) }))
    // A state change since the mock started, such as a turn's end, is the newest activity.
    .sort((a, b) => Number(b.state === "running") - Number(a.state === "running") || (activeMs[b.topic] ?? 0) - (activeMs[a.topic] ?? 0));
  const ended = empty ? [] : process.env.MOCK_DEMO ? demoEnded : [
    // An agent still starting: no activity yet.
    { id: "history-starting", provider: "claude", project: "vendetta", title: "Claude", state: "starting", updated_ms: 0, conversation_key: "k-starting" },
    { id: "history-coach", provider: "claude", project: "peak-coach", title: "Personal coach", state: "exited", updated_ms: now - 26 * 3_600_000, conversation_key: "k-coach" },
    // Auto-delete removes it within the day.
    { id: "history-triage", provider: "codex", project: "vendetta", title: "Flaky test triage", state: "exited", updated_ms: now - 61.5 * 3_600_000, conversation_key: "k-triage" },
    // Auto-delete skips its project. Its harness is one the server no longer lists.
    { id: "history-old", provider: "pi", project: "acme-art.shop", title: "Old pricing experiment", state: "exited", updated_ms: now - 5 * 86_400_000, conversation_key: "k-old" },
    // A project only history knows: none of its conversations has a chat.
    { id: "history-recipes", provider: "claude", project: "recipes", title: "Scale the bread recipe", state: "exited", updated_ms: now - 7 * 86_400_000, conversation_key: "k-recipes" },
    // A received project's exited conversation whose chat is gone.
    ...sharing.history(),
  ];
  return [...live, ...ended.filter((e) => !live.some((l) => l.conversation_key === e.conversation_key))]
    .filter((e) => !deletedHistory.has(e.conversation_key))
    // As the server: an entry without a chat carries the picture drawn for its conversation.
    .map((e) => ({ ...(historyPictures[e.conversation_key] && !e.topic ? { avatar: historyPictures[e.conversation_key] } : {}), ...e, muted: e.muted === true || topics[e.topic]?.muted === true, kept: kept.has(e.conversation_key), ephemeral: ephemeral.has(e.conversation_key), ...deletesAt(e.conversation_key, e.state, e.project, e.topic ? stoppedMs[e.topic] : e.updated_ms), ...sandboxOf(e.topic) }));
};

/** What `agent_info` reads from each fixture agent's own records, as of `at`. */
/** The login each agent the mock started runs on, as its launch picked it. */
export const loginsOf: Record<string, { provider: string; source: string }> = {};

export function runsOn(topic: string, provider: string, source: string) {
  loginsOf[topic] = { provider, source };
}
/** This worker's name, as the server names the `host` place in a refusal. */
const HOST_WORKER = "arch";
const LOGIN_LABELS: Record<string, string> = { claude: "Claude", codex: "Codex", google: "Google" };
/** A denied login as the server's refusal names it: "omp's own Claude login", "omp's coordinator Codex login", "omp's own login". */
const loginWords = (harness: string, login: J): string =>
  login.provider === "native" ? `${harness}'s own login` : `${harness}'s ${login.source === "own" ? "own" : "coordinator"} ${LOGIN_LABELS[login.provider] ?? login.provider} login`;

/** A Claude model's name by its id, as the agent's records show it. */
export const modelName = (id: string): string => LAUNCH_OPTIONS.providers.flatMap((p) => p.models).find((m) => m.id === id)?.name ?? id;

/** Tells every client that a chat's model or effort changed, as the server does once its agent's records say so. */
export function choiceChanged(topic: string) {
  const last = topics[topic].choice_ms ?? 0;
  topics[topic] = { ...topics[topic], choice_ms: Math.max(Date.now(), last + 1) };
  emit({ type: "topic", topic: topics[topic] });
}

function agentInfo(topic: string, at: number): J {
  const info = recordedInfo(topic, at);
  const moved = agentChoices[topic];
  if (!moved || !info.model) return info;
  return { ...info, model: { ...info.model, ...(moved.id ? { id: moved.id } : {}), ...(moved.name ? { name: moved.name } : {}), ...(moved.effort ? { effort: moved.effort } : {}) } };
}

/** What each fixture agent's own records say, before any `set_choice`. */
function recordedInfo(topic: string, at: number): J {
  const world = custom.agentInfo?.(topic, at);
  if (world) return world;
  const provider = providers[topic] ?? "claude";
  const nothing = { provider, supported: true, as_of_ms: null, model: null, context: null, session: null, limits: [], plan: null, credits: null };
  switch (topic) {
    case "master":
    case "t1":
      // Claude: the model and effort from its settings, plan limits from its status line.
      return {
        provider,
        supported: true,
        as_of_ms: at - 2 * minute,
        model: { id: "claude-opus-5-5", name: "Opus 5.5", provider: null, effort: "xhigh", detail: "thinking summarized" },
        context: { used: 713_695, window: 1_000_000 },
        session: { input: 12_000, output: 340_000, cache_read: 51_000_000, cache_write: 900_000, reasoning: 120_000, cost_usd: null, responses: 3848 },
        limits: [
          { name: "5-hour", scope: null, used_percent: 5, window_minutes: 300, resets_at_ms: at + (2 * 60 + 14) * minute + 30_000, as_of_ms: at - 5 * minute },
          { name: "Weekly", scope: "Opus", used_percent: 61, window_minutes: 10_080, resets_at_ms: at + (3 * 24 + 4) * 60 * minute + 30_000, as_of_ms: at - 5 * minute },
        ],
        plan: "max 20x",
        credits: null,
      };
    case "t2":
      // Codex: its own rate-limit records, plan, and credits.
      return {
        provider,
        supported: true,
        as_of_ms: at - 1 * minute,
        model: { id: "gpt-5.5-codex", name: "GPT-5.5 Codex", provider: null, effort: "high", detail: "summaries auto" },
        context: { used: 182_340, window: 272_000 },
        session: { input: 2_140_000, output: 84_200, cache_read: 9_800_000, cache_write: 0, reasoning: 41_000, cost_usd: null, responses: 212 },
        limits: [
          { name: "5-hour", scope: null, used_percent: 37, window_minutes: 300, resets_at_ms: at + (1 * 60 + 5) * minute + 30_000, as_of_ms: at - 1 * minute },
          { name: "Weekly", scope: null, used_percent: 88, window_minutes: 10_080, resets_at_ms: at + 2 * 24 * 60 * minute + 30_000, as_of_ms: at - 1 * minute },
        ],
        plan: "pro",
        credits: { balance: "12.40", unlimited: false },
      };
    case "t3":
      // OMP: the model it routes to and the session's cost; no window recorded.
      return {
        provider,
        supported: true,
        as_of_ms: at - 12 * minute,
        model: { id: "claude-sonnet-5", name: "Sonnet 5", provider: "anthropic", effort: "medium", detail: null },
        context: { used: 48_210, window: null },
        session: { input: 310_500, output: 22_800, cache_read: 1_200_000, cache_write: 64_000, reasoning: null, cost_usd: 1.23, responses: 57 },
        limits: [],
        plan: null,
        credits: null,
      };
    case "t4":
      // Claude on a login that had no answer yet: its plan is known, its limits aren't.
      return { ...nothing, plan: "max 20x" };
  }
  return providers[topic] === "opencode" ? { provider, supported: false } : nothing;
}

/** A command as `agent_commands` lists it. */
const cmd = (name: string, description: string, source = "builtin", hint: string | null = null): J => ({ name, description, hint, source });

/** Messaging's own commands that work from the app, which replace the provider's of the same name. */
const vendettaCommands = [
  cmd("mute", "Stop this chat notifying you, but for its alerts", "vendetta"),
  cmd("unmute", "Let this chat notify you again", "vendetta"),
  cmd("keep", "Never auto-delete this conversation", "vendetta"),
  cmd("unkeep", "Let auto-delete remove this conversation once stopped", "vendetta"),
  cmd("progress", "Show this agent's Progress", "vendetta"),
  cmd("photo", "Send an image file from the agent's sandbox to this chat", "vendetta", "<path>"),
  cmd("queue", "Queue a prompt for after the agent's turn", "vendetta", "<prompt>"),
];

/** What `agents commands` answers for each fixture chat: the provider's commands that run from a chat message, then Vendetta's, by name. */
function agentCommands(topic: string): J {
  const provider = providers[topic] ?? "claude";
  const lists: Record<string, { live: boolean; commands: J[] }> = {
    // Claude: its Mod lists built-ins, skills, plugin commands, and MCP prompts itself.
    claude: {
      live: true,
      commands: [
        cmd("add-dir", "Add a new working directory", "builtin", "<path>"),
        cmd("compact", "Clear conversation history but keep a summary in context", "builtin", "<optional custom summarization instructions>"),
        cmd("context", "Visualize current context usage as a colored grid"),
        cmd("init", "Initialize a new CLAUDE.md file with codebase documentation"),
        cmd("pr-comments", "Get comments from a GitHub pull request", "builtin", "<pr number>"),
        cmd("release-notes", "View release notes"),
        cmd("rename", "Rename the current conversation", "builtin", "<name>"),
        cmd("review", "Review a pull request", "builtin", "<pr number>"),
        cmd("security-review", "Complete a security review of the pending changes on the current branch"),
        cmd("todos", "List current todo items"),
        cmd("systematic-debugging", "Use when encountering any bug, test failure, or unexpected behavior, before proposing fixes", "skill"),
        cmd("writing-plans", "Use when you have a spec or requirements for a multi-step task, before touching code", "skill"),
        cmd("marketing-skills:copywriting", "Write, rewrite, or improve marketing copy for any page", "plugin", "<page or brief>"),
        cmd("mcp__github__summarize_pr", "Summarize a pull request's changes and discussion", "mcp", "<repo> <number>"),
      ],
    },
    // Codex: Vendetta's table of its commands, pasted into its pane.
    codex: {
      live: false,
      commands: [
        cmd("compact", "Summarize the conversation to prevent hitting the context limit"),
        cmd("diff", "Show git diff (including untracked files)"),
        cmd("init", "Create an AGENTS.md file with instructions for Codex"),
        cmd("mention", "Mention a file", "builtin", "<path>"),
        cmd("review", "Review my current changes and find issues", "builtin", "<instructions>"),
      ],
    },
    // OMP: its extension lists commands, skills, and prompt templates.
    omp: {
      live: true,
      commands: [
        cmd("compact", "Summarize the session so far", "builtin", "<focus>"),
        cmd("plan", "Plan before editing, then ask to proceed", "extension", "<goal>"),
        cmd("fix-tests", "Run the tests and fix what fails", "prompt"),
        cmd("skill:writing-plans", "Use when you have a spec or requirements for a multi-step task", "skill"),
      ],
    },
    opencode: {
      live: false,
      commands: [
        cmd("init", "Create or update AGENTS.md"),
        cmd("compact", "Compact the session"),
        cmd("changelog", "Write a changelog entry for the last commits", "project"),
      ],
    },
  };
  const list = lists[provider] ?? { live: false, commands: [] };
  return { live: list.live, commands: [...list.commands, ...vendettaCommands].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0)) };
}

/** Markdown as one plain paragraph, a table's cells apart, as the worker shortens a message. */
function excerpt(text: string): string {
  let row = false;
  const lines = text.replace(/\*\*|`/g, "").split("\n").map((line) => {
    const cells = line.trim().startsWith("|") ? line.split("|").map((cell) => cell.trim()).filter(Boolean) : undefined;
    if (cells?.every((cell) => /^[-:]+$/.test(cell))) return "";
    const said = cells ? `${row ? "· " : ""}${cells.join(" · ")}` : line.replace(/^#+ /, "");
    row = !!cells;
    return said;
  });
  return lines.join(" ").replace(/\s+/g, " ").trim().slice(0, 400);
}

/** A live agent's newest prompts and replies, as one plain paragraph each. */
export function peekOf(e: J): J[] {
  const said = messages
    .filter((m) => m.topic === e.topic && m.kind === "text" && (m.from === "owner" || m.from === "agent"))
    .slice(-3)
    // Never the agent's thinking.
    .map((m): J => ({ ...m, text: m.responses ? (m.responses.filter((_: string, i: number) => !m.thinking?.includes(i)).at(-1) ?? "") : m.text }))
    .filter((m) => m.text)
    .map((m) => ({ owner: m.from === "owner", response: false, text: excerpt(String(m.text)), ts_ms: m.ts }));
  if (e.state === "running") said.push({ owner: false, response: true, text: custom.runningLine?.(e.topic) ?? "Wiring the ranking into the overview next.", ts_ms: Date.now() });
  return said.slice(-3);
}

/** Projects with live agents, as the worker gives them their first colours. */
const liveProjects = () => [...new Set(historyEntries().filter((e) => e.state !== "exited").map((e) => e.project))];

/** Newest non-owner completed reply timestamp from an agent's `peek`, matching `vendetta_protocol::overview::reply_ms_from_peek`. */
function replyMsFromPeek(state: string, peek: J[]): number | undefined {
  for (let i = peek.length - 1; i >= 0; i--) {
    const m = peek[i];
    if (!m.owner && !m.response && String(m.text ?? "").trim() && (m.ts_ms ?? 0) > 0) return m.ts_ms;
  }
  if (state === "running" || state === "starting" || state === "team_working") return undefined;
  for (let i = peek.length - 1; i >= 0; i--) {
    const m = peek[i];
    if (!m.owner && String(m.text ?? "").trim() && (m.ts_ms ?? 0) > 0) return m.ts_ms;
  }
  return undefined;
}

/** Sorts an overview lane newest last reply / finished turn first, ties broken by `updated_ms` then key. */
function sortByLastReply(list: J[]): J[] {
  const rank = (a: J): number => {
    const state = String(a.state ?? "");
    const reply = typeof a.last_reply_ms === "number" && a.last_reply_ms > 0 ? a.last_reply_ms : undefined;
    const updated = Number(a.updated_ms ?? 0);
    if (state === "question" || state === "approval") return Math.max(reply ?? 0, updated);
    if (state === "exited") return reply ?? updated;
    if (state === "running" || state === "starting" || state === "team_working") return reply ?? 0;
    return reply !== undefined ? reply : a.peek?.length ? 0 : updated;
  };
  return list.sort((a, b) => {
    const dReply = rank(b) - rank(a);
    if (dReply !== 0) return dReply;
    const dUpd = Number(b.updated_ms ?? 0) - Number(a.updated_ms ?? 0);
    if (dUpd !== 0) return dUpd;
    const ka = String(a.conversation_key || a.id || "");
    const kb = String(b.conversation_key || b.id || "");
    return ka < kb ? -1 : ka > kb ? 1 : 0;
  });
}

/** The overview as the server derives it from the same agents, schedules, and tasks. */
export function overview(): J {
  const entries = historyEntries();
  const agent = (e: J, peek: J[]) => {
    const last_reply_ms = replyMsFromPeek(e.state, peek);
    return {
      id: e.id,
      title: e.title,
      provider: e.provider,
      project: e.project,
      state: e.state,
      detail: topics[e.topic]?.detail ?? details[e.state] ?? "",
      updated_ms: e.updated_ms,
      ...(last_reply_ms !== undefined ? { last_reply_ms } : {}),
      ...(e.muted === true ? { muted: true } : {}),
      topic: e.topic,
      conversation_key: e.conversation_key,
      kept: kept.has(e.conversation_key),
      ephemeral: ephemeral.has(e.conversation_key),
      ...sandboxOf(e.topic),
      ...(e.shared ? { shared: e.shared, sandbox: e.sandbox } : {}),
      ...(e.state !== "exited" && todos[e.topic] ? { todo: todos[e.topic] } : {}),
      ...(e.state !== "exited" && startedBy[e.topic] ? { schedule: startedBy[e.topic] } : {}),
    };
  };
  const live = entries.filter((e) => e.state !== "exited");
  const pick = (states: string[]) =>
    sortByLastReply(
      live
        .filter((e) => states.includes(e.state))
        .map((e) => {
          const peek = peekOf(e);
          return { ...agent(e, peek), peek };
        }),
    );
  const today = day(0);
  const items = tasks
    .filter((t) => t.status !== "done" && t.status !== "canceled" && !(t.snoozed_until && Date.parse(t.snoozed_until) > Date.now()))
    .map((t) => {
      const time = t.deadline ?? t.scheduled;
      const date = time?.date ?? (time?.instant ? new Date(time.instant).toLocaleDateString("en-CA", { timeZone: tasksZone }) : undefined);
      return { t, time, date };
    })
    .filter(({ date }) => date && date <= today)
    .map(({ t, time, date }) => ({ id: t.id, title: t.title, project: t.project_ids?.[0], due_ms: time.instant ? Date.parse(time.instant) : Date.parse(`${date}T23:59:00Z`), all_day: !!time.date, deadline: !!t.deadline, overdue: !!t.deadline && date! < today }))
    .sort((a, b) => Number(b.overdue) - Number(a.overdue) || a.due_ms - b.due_ms);
  const schedule = (r: J) => ({ id: r.schedule.id, provider: r.schedule.provider ?? "codex", project: r.schedule.tmux_session, prompt: r.schedule.prompt, reminder: false, ...(r.schedule.source ? { file: true, name: r.schedule.source.id } : {}) });
  return {
    as_of_ms: Date.now(),
    attention: pick(["question", "approval"]),
    running: pick(["running", "starting", "team_working"]),
    ready: pick(["limited", "idle", "unknown"]),
    // Those that exited in the last day: the fixtures' few, and any chat's agent that exited since.
    ended: sortByLastReply(
      entries
        .filter((e) => e.id === "history-coach" || e.id === "history-seed" || e.topic === "t10" || (e.state === "exited" && e.topic && stoppedMs[e.topic] > now))
        .map((e) => {
          const updated_ms = e.topic && stoppedMs[e.topic] > now ? stoppedMs[e.topic] : now - 3 * 3_600_000;
          return { ...agent({ ...e, updated_ms }, peekOf(e)), updated_ms };
        }),
    ),
    schedules: {
      available: true,
      worker_running: schedulerRunning,
      paused: schedules.filter((r) => !r.schedule.enabled).length,
      next: schedules.filter((r) => timing(r).next_run).map((r) => ({ ...schedule(r), next_ms: Date.parse(timing(r).next_run) })),
      problems: schedules
        .filter((r) => r.recovery_needed || ["failed", "uncertain"].includes(r.last_outcome?.status))
        .map((r) => ({ ...schedule(r), problem: r.recovery_needed ? "recovery" : r.last_outcome.status, at_ms: r.last_outcome?.at_ms })),
    },
    tasks: { available: true, timezone: tasksZone, pending: 0, items },
    project_files: fileOverview(),
  };
}

/** The overview's project files: those waiting for trust, invalid, missing, or with items awaiting approval. */
const fileOverview = () => projectFiles.filter((f) => f.state !== "trusted" || f.pending?.length).map(({ folder, project, state, error, pending }) => ({ folder, project, state, error, pending: pending ?? [] }));

/** A declared agent's chat changes with its file's state: paused, failed, or started again. */
function declaredTopic(folder: string, id: string): J | undefined {
  return Object.values(topics).find((t) => t.declared?.folder === folder && t.declared.id === id);
}

/** Mutes or unmutes a chat's agent; every device gets its topic event. */
export function mute(topic: string, muted: boolean) {
  topics[topic].muted = muted;
  emit({ type: "topic", topic: topics[topic] });
}

/** Sets a manager's own Manager updates value, or the global one with no topic; every device gets the topic events. */
export function setTeamUpdates(topic: string | undefined, on: boolean) {
  if (topic) {
    teamUpdates.overrides.add(topic);
    topics[topic].team_updates = on;
    emit({ type: "topic", topic: topics[topic] });
    return;
  }
  teamUpdates.global = on;
  for (const t of Object.values(topics)) {
    if (!t.manager || teamUpdates.overrides.has(t.id)) continue;
    t.team_updates = on;
    emit({ type: "topic", topic: t });
  }
}

/** Keeps a conversation from auto-delete, or no longer; its chat's devices get its topic event. */
export function keep(key: string, value: boolean) {
  if (value) kept.add(key);
  else kept.delete(key);
  // Keeping ends ephemeral.
  if (value) ephemeral.delete(key);
  const topic = Object.keys(topics).find((id) => !topics[id].master && keyOf(id) === key);
  if (topic) emit({ type: "topic", topic: topics[topic] });
}

// MARK: Teams, as the worker keeps them: on each chat, `manager` and its `managers`, oldest first.

/** A chat's managers that have chats. */
export const managersOf = (t: J | undefined): string[] => ((t?.managers as string[] | undefined) ?? []).filter((id) => !!topics[id]);

/** Every manager above `id` at any depth, server-only links included, which no client sees. */
function aboveAll(id: string): Set<string> {
  const found = new Set<string>();
  const stack = [id];
  while (stack.length) {
    const at = stack.pop()!;
    for (const m of [...managersOf(topics[at]), ...(hiddenManagers[at] ?? [])]) if (!found.has(m)) found.add(m), stack.push(m);
  }
  return found;
}

/** Why the worker refuses this team change, nothing changed; none when it goes ahead. */
function teamRefusal(manager: J | undefined, members: J[]): string | undefined {
  if (manager?.master) return "The Master never manages a team";
  // The manager's own managers, at any depth: none of them may join its team.
  const above = manager ? aboveAll(manager.id) : new Set<string>();
  for (const member of members) {
    if (member.master) return "The Master is never in a team";
    if (manager && member.id === manager.id) return "An agent cannot manage itself";
    if (above.has(member.id)) return "An agent cannot join the team of a manager in its own team, at any depth";
  }
  return undefined;
}

/** The chats these topic IDs name, or none when one names no chat. */
function chatsOf(ids: unknown): J[] | undefined {
  if (!Array.isArray(ids)) return undefined;
  const found = ids.map((id) => topics[id]);
  return found.every(Boolean) ? found : undefined;
}

/** Makes `manager` one and adds it to `members`' managers, which keep the others; each chat that changed is sent again. */
function join(manager: J, members: J[]): J[] {
  if (!manager.manager) {
    manager.manager = true;
    emit({ type: "topic", topic: manager });
  }
  const joined = members.filter((m) => !managersOf(m).includes(manager.id));
  for (const member of joined) {
    member.managers = [...managersOf(member), manager.id];
    emit({ type: "topic", topic: member });
  }
  return joined;
}

/** Takes `member` out of `manager`'s team; it keeps its other managers. */
function leave(member: J, manager: string) {
  member.managers = managersOf(member).filter((m) => m !== manager);
  if (!member.managers.length) delete member.managers;
  emit({ type: "topic", topic: member });
}

/** What the worker tells a manager whose team changed, unless a notice is set to fail. */
function notice(manager: J, text: string): J {
  if (failures.notice) return { notified: false, notice_error: failures.notice.message };
  emit({ type: "message", message: add({ topic: manager.id, from: "owner", ts: Date.now(), text, format: "plain", outcome: "accepted" }) });
  return { notified: true };
}

const conversationKey = (t: J) => resumed[t.id] ?? `k-${t.id}`;


export function handleAgents(ws: any, frame: J) {
  const ok = (value: J) => setTimeout(() => out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: true, value })), 400);
  const fail = (message: string) => setTimeout(() => out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: false, uncertain: false, message })), 400);
  // A received chat takes only what its share's role allows.
  const shareRefused = sharing.agentsRefusal(frame);
  if (shareRefused) return void setTimeout(() => out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: false, uncertain: false, ...shareRefused })), 400);
  const inGroup = groupAction(frame.action, frame.args ?? {});
  if (inGroup) return void ("error" in inGroup ? fail(inGroup.error) : ok(inGroup.value));
  switch (frame.action) {
    case "delete": {
      // The worker's delete_agent: by chat, or a history entry's conversation key; refused, changing nothing.
      const args = frame.args ?? {};
      // A starting chat goes at once, and its first message never goes.
      if (typeof args.topic === "string" && topics[args.topic]?.start) {
        deleteRequests.push(structuredClone(args));
        endStart(args.topic);
        delete topics[args.topic];
        emit({ type: "topic_deleted", topic: args.topic });
        return ok({ conversation_key: keyOf(args.topic) });
      }
      const entry = historyEntries().find((e) => (args.topic ? e.topic === args.topic : e.conversation_key === args.conversation_key));
      if (!entry) return fail(args.topic ? "That chat has no agent conversation. Nothing was deleted." : "No conversation has that key. Nothing was deleted.");
      const topic = entry.topic ? topics[entry.topic] : undefined;
      if (topic?.master) return fail("The Master is never deleted; stop it instead. Nothing was deleted.");
      // Its computer is off: only that computer knows whether it is kept or at work, so the deletion waits for it.
      const off = offWorker(topic);
      if (topic && off) {
        if (args.waits !== true) return fail("Its computer is off or can't be reached; it is deleted once that is back.");
        topic.deletion = { state: "waits", computer: off };
        emit({ type: "topic", topic });
        return ok({ conversation_key: entry.conversation_key, waits: true, computer: off });
      }
      if (kept.has(entry.conversation_key)) return fail("It is kept; stop keeping it first. Nothing was deleted.");
      if (topic?.manager && Object.values(topics).some((m) => managersOf(m).includes(topic.id))) return fail("It manages a team that still has members; delete or release them first. Nothing was deleted.");
      if (["running", "starting", "question", "approval"].includes(entry.state)) return fail("It is working, asking, or waiting on an approval; wait for it, or interrupt it first. Nothing was deleted.");
      deleteRequests.push(structuredClone(args));
      // A live idle agent is stopped first, which takes a moment.
      const live = !!topic && topic.state !== "exited";
      return later(() => {
        deletedHistory.add(entry.conversation_key);
        ephemeral.delete(entry.conversation_key);
        if (entry.topic && topics[entry.topic]) {
          delete topics[entry.topic];
          emit({ type: "topic_deleted", topic: entry.topic });
          forgetPin(entry.topic);
        }
        out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: true, value: { conversation_key: entry.conversation_key } }));
      }, live ? 1500 : 400);
    }
    case "take_back_deletion": {
      const topic = topics[frame.args?.topic];
      if (topic?.deletion?.state === "sent") return fail("Its computer is deleting it now.");
      if (topic?.deletion) {
        delete topic.deletion;
        emit({ type: "topic", topic });
      }
      return ok({ conversation_key: keyOf(frame.args?.topic) });
    }
    case "projects":
      // Every record, Chats first, then most recently used first: never alphabetical.
      return ok(tagged(frame.args, projectChoices(empty)));
    case "project_set": {
      const set = projectSet(frame.args ?? {});
      if (set.error) return fail(set.error);
      ok({});
      emit({ type: "projects" });
      if (set.renamed) {
        renamePinned(set.renamed.from, set.renamed.to);
        const group = groups.find((g) => g.name === set.renamed!.from && !g.shared_by);
        if (group) {
          group.name = set.renamed.to;
          emit({ type: "group", group: withProjectId(group) });
        }
      }
      return;
    }
    case "options":
      return ok(LAUNCH_OPTIONS);
    case "history":
      return ok(tagged(frame.args, { entries: historyEntries() }));
    case "conversation": {
      // The chat a link's hash opens, else why none, as the server finds it.
      const hash = frame.args?.hash;
      const topic = Object.keys(topics).find((id) => [conversationHash(keyOf(id)), oldHash(id)].includes(hash));
      if (topic) return ok({ topic });
      const listed = historyEntries().some((e) => conversationHash(e.conversation_key) === hash);
      const gone = [...deletedHistory].some((key) => conversationHash(key) === hash);
      return ok({ reason: listed ? "That conversation has no chat in the app" : gone ? "That conversation was deleted" : "Vendetta can't find that conversation" });
    }
    case "rename": {
      const topic = topics[frame.args?.topic];
      if (!topic) return out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: false, message: "That chat has no conversation to name" }));
      if (topic.declared) return fail("named_in_file: its project's vendetta.toml names it; rename it there");
      const name = String(frame.args?.name ?? "").trim();
      topic.original ??= topic.title;
      topic.title = name || topic.original;
      emit({ type: "topic", topic });
      return ok({ conversation_key: `conv-${topic.id}`, name });
    }
    case "stop": {
      // The guarded shutdown: the agent exits and its chat says so; nothing is added to it.
      const topic = topics[frame.args?.topic];
      if (!topic) return fail("That chat has no agent to stop");
      if (topic.start) return fail("It is still starting; delete the chat to end its start. Nothing was stopped.");
      if (topic.state === "exited") return fail("No live agent has this conversation. Nothing was stopped.");
      if (topic.state === "question" || topic.state === "approval") return fail("The agent is waiting for a question or an approval in its terminal; resolve it there first. Nothing was stopped.");
      // An agent that outlives the SIGTERM is stopping, until Force stop ends it.
      if (topic.ignoresStop)
        return later(() => {
          if (!topics[topic.id]) return;
          topics[topic.id].stopping_ms ??= Date.now();
          emit({ type: "topic", topic: topics[topic.id] });
          ok({ stopping: true });
        }, 300);
      return later(() => {
        if (!topics[topic.id]) return;
        // The owner's stop of a declared agent pauses it: its file's state says so too.
        if (topic.declared) {
          topics[topic.id].declared = { ...topic.declared, paused: true };
          const agent = projectFiles.find((f) => f.folder === topic.declared.folder)?.agents.find((a: J) => a.id === topic.declared.id);
          if (agent) agent.state = "paused";
          emit({ type: "project_files", files: projectFiles });
        }
        setState(topic.id, "exited");
        ok({});
      }, 300);
    }
    case "force_stop": {
      // SIGKILL to the process the Stop reached: refused for any other run.
      const topic = topics[frame.args?.topic];
      if (!topic) return fail("That chat has no agent to stop");
      if (topic.state === "exited" || topic.stopping_ms === undefined) return fail("This chat's agent isn't the one the Stop reached. Nothing was stopped.");
      return later(() => {
        if (!topics[topic.id]) return;
        setState(topic.id, "exited");
        ok({});
      }, 300);
    }
    case "restart": {
      // Stops the agent and resumes its conversation on the build a launch starts now; refused as busy while it works or asks.
      const topic = topics[frame.args?.topic];
      if (!topic) return fail("That chat has no agent to restart");
      if (topic.start) return fail("It is still starting. Nothing was restarted.");
      if (topic.state === "exited") return fail("No live agent has this conversation. Nothing was restarted.");
      if (!frame.args?.force && (topic.state === "running" || topic.state === "question" || topic.state === "approval")) return fail("busy: It is working or waiting on a question. Nothing was restarted.");
      return later(() => {
        if (!topics[topic.id]) return;
        delete topics[topic.id].stale_build;
        if (typeof frame.args?.headless === "boolean") {
          if (frame.args.headless) topics[topic.id].headless = true;
          else delete topics[topic.id].headless;
        }
        if (frame.args?.login) loginsOf[topic.id] = frame.args.login;
        setState(topic.id, "idle");
        ok({ resending: 0 });
      }, 300);
    }
    case "interrupt": {
      // Escape in the agent's terminal: the turn ends and the agent waits for the next prompt, then the chat says so; nothing is added to it, its newest message is marked.
      const topic = topics[frame.args?.topic];
      if (!topic) return fail("That chat has no agent to interrupt");
      if (topic.start) return fail("It is still starting. Nothing was interrupted.");
      if (topic.state === "question") return fail("A question is waiting; answer or cancel it first. Nothing was interrupted.");
      if (topic.state === "approval") return fail("An approval is waiting in the agent's terminal; resolve it there first. Nothing was interrupted.");
      if (topic.state !== "running") return fail("The agent isn't working on a turn. Nothing was interrupted.");
      turns[topic.id] = (turns[topic.id] ?? 0) + 1;
      // As the plugin: the chat's newest message keeps where the turn was cut short.
      const newest = messages.filter((m) => m.topic === topic.id).at(-1);
      if (newest && !newest.interrupted) {
        newest.interrupted = true;
        emit({ type: "edit", message: newest });
      }
      ok({});
      return later(() => {
        if (topics[topic.id]?.state !== "running") return;
        setState(topic.id, "idle");
        // Its queue goes on as after any turn.
        drainQueue(topic.id);
      }, 500);
    }
    case "avatar": {
      // As the server: an emoji, a JPEG, PNG, or WebP in strict base64, or nothing to remove it.
      const args = frame.args ?? {};
      const topic = topics[args.topic];
      if (!topic) return fail("Only agent chats have a picture");
      if (typeof args.emoji === "string" && args.image === undefined) {
        const emoji = args.emoji.trim();
        if (!emoji || Buffer.byteLength(emoji) > 32 || /[\s\p{Cc}]/u.test(emoji)) return fail("A chat picture's emoji must be 1 to 32 bytes without spaces");
        topic.avatar = { emoji };
      } else if (typeof args.image === "string" && args.emoji === undefined) {
        const bytes = Buffer.from(args.image, "base64");
        if (bytes.toString("base64") !== args.image) return fail("Invalid picture encoding");
        if (bytes.length > 512 * 1024) return fail("A chat picture must be at most 512 KiB");
        const mime = imageType(bytes);
        if (!mime) return fail("A chat picture must be a JPEG, PNG, or WebP image");
        if (mime !== args.mime) return fail("The picture's type does not match its contents");
        const id = "avatar-" + createHash("sha256").update(bytes).digest("hex");
        blobs[id] = { mime, data: args.image };
        topic.avatar = { image: id };
      } else if (args.emoji === undefined && args.image === undefined) {
        delete topic.avatar;
      } else return fail("A chat picture is an emoji or an image");
      emit({ type: "topic", topic });
      return ok({});
    }
    case "info": {
      // As the server: a chat with no conversation behind it is refused before anything runs.
      const topic = frame.args?.topic;
      if (typeof topic !== "string" || !topics[topic] || topics[topic].start) {
        return out(ws, JSON.stringify({ type: "error", code: "request", request: "agents", id: frame.request ?? null, message: "That chat has no conversation" }));
      }
      return ok({ id: null, conversation_key: resumed[topic] ?? `k-${topic}`, ...agentInfo(topic, Date.now()), ...(loginsOf[topic] ? { login: loginsOf[topic], logins: [loginsOf[topic]] } : {}) });
    }
    case "keep": {
      // As the server: by a chat, or a history entry without one by its conversation key.
      const topic = frame.args?.topic;
      const byKey = frame.args?.conversation_key;
      if (typeof frame.args?.kept !== "boolean") return fail("Missing kept");
      if (typeof topic === "string") {
        if (!topics[topic]) return fail("Unknown chat");
        if (topics[topic].master) return fail("The Master is never auto-deleted");
        keep(keyOf(topic), frame.args.kept);
        return ok({ conversation_key: keyOf(topic), kept: frame.args.kept });
      }
      if (typeof byKey !== "string" || !historyEntries().some((e) => e.conversation_key === byKey)) return fail("Unknown conversation");
      keep(byKey, frame.args.kept);
      return ok({ conversation_key: byKey, kept: frame.args.kept });
    }
    case "ephemeral": {
      // As the server: by a chat, or a history entry by its key; it stops keeping.
      const topic = frame.args?.topic;
      const byKey = frame.args?.conversation_key;
      const on = frame.args?.ephemeral;
      if (typeof on !== "boolean") return fail("Missing ephemeral");
      const key = typeof topic === "string" ? (topics[topic] && !topics[topic].master ? keyOf(topic) : undefined) : typeof byKey === "string" && historyEntries().some((e) => e.conversation_key === byKey) ? byKey : undefined;
      if (!key) return fail(typeof topic === "string" && topics[topic]?.master ? "The Master is never ephemeral" : "Unknown conversation");
      if (on) {
        ephemeral.add(key);
        kept.delete(key);
      } else ephemeral.delete(key);
      const chat = Object.keys(topics).find((id) => !topics[id].master && keyOf(id) === key);
      if (chat) emit({ type: "topic", topic: topics[chat] });
      return ok({ conversation_key: key, ephemeral: on });
    }
    case "project_files":
      return ok({ files: projectFiles });
    case "trust_project": {
      // As the server: the owner trusts a folder once; its agents start.
      const file = projectFiles.find((f) => f.folder === frame.args?.folder);
      if (!file || typeof frame.args?.trusted !== "boolean") return fail("Unknown project folder");
      if (frame.args.trusted && file.error) return fail(`${file.folder}'s vendetta.toml does not check, so nothing in it can be trusted or approved: ${file.error}`);
      if (frame.args.trusted && frame.args?.hash !== file.hash) return fail("changed: the file changed since it was shown");
      file.state = frame.args.trusted ? "trusted" : "untrusted";
      file.trusted = Boolean(frame.args.trusted);
      file.pending = [];
      for (const agent of file.agents) agent.state = frame.args.trusted ? "running" : "untrusted";
      // Untrusted, its agents run on as ordinary agents and its schedules are removed.
      if (!frame.args.trusted) {
        for (const t of Object.values(topics)) {
          if (t.declared?.folder !== file.folder) continue;
          delete t.declared;
          emit({ type: "topic", topic: t });
        }
        setSchedules(schedules.filter((r) => r.schedule.source?.folder !== file.folder));
      }
      emit({ type: "project_files", files: projectFiles });
      return ok({ folder: file.folder, trusted: frame.args.trusted });
    }
    case "approve_project_item": {
      // As the server: an id a trusted file added runs once approved.
      const file = projectFiles.find((f) => f.folder === frame.args?.folder);
      if (file?.state === "invalid") return fail(`${file.folder}'s vendetta.toml does not check, so nothing in it can be trusted or approved: ${file.error}`);
      if (!file || file.state !== "trusted") return fail("That folder is not trusted");
      if (frame.args?.hash !== file.hash) return fail("changed: the file changed since it was shown");
      file.pending = (file.pending ?? []).filter((p: J) => !(p.kind === frame.args?.kind && p.id === frame.args?.id));
      for (const agent of file.agents) if (frame.args?.kind === "agent" && agent.id === frame.args?.id) agent.state = "running";
      emit({ type: "project_files", files: projectFiles });
      return ok({ folder: file.folder, kind: frame.args.kind, id: frame.args.id, approved: true });
    }
    case "start_declared": {
      const file = projectFiles.find((f) => f.folder === frame.args?.folder);
      const agent = file?.agents.find((a: J) => a.id === frame.args?.id);
      if (!file || !agent) return fail("No such declared agent");
      if (agent.state !== "paused" && agent.state !== "failed") return fail("It is neither paused nor failed");
      agent.state = "running";
      delete agent.reason;
      const chat = declaredTopic(file.folder, agent.id);
      if (chat) {
        chat.declared = { folder: file.folder, id: agent.id, paused: false, idle_stopped: false };
        later(() => setState(chat.id, "idle"), 400);
      }
      emit({ type: "project_files", files: projectFiles });
      return ok({ folder: file.folder, id: agent.id, started: true });
    }
    case "mute": {
      const topic = frame.args?.topic;
      if (typeof topic !== "string" || !topics[topic]) return fail("Unknown chat");
      if (typeof frame.args?.muted !== "boolean") return fail("Missing muted");
      mute(topic, frame.args.muted);
      return ok({ conversation_key: keyOf(topic), muted: frame.args.muted });
    }
    case "team_updates":
      return ok({ on: teamUpdates.global });
    case "set_team_updates": {
      const topic = frame.args?.topic;
      if (typeof frame.args?.on !== "boolean") return fail("Missing on");
      if (topic !== undefined && (typeof topic !== "string" || !topics[topic])) return fail("Unknown chat");
      if (topic !== undefined && !topics[topic].manager) return fail("That agent manages no team");
      setTeamUpdates(topic, frame.args.on);
      return ok({ on: frame.args.on });
    }
    case "snooze":
    case "unsnooze":
    case "settle":
    case "unsettle": {
      const topic = frame.args?.topic;
      if (typeof topic !== "string" || !topics[topic]) return fail("Unknown chat");
      if (topics[topic].master) return fail("The Master stays in view");
      const chat = topics[topic] as Record<string, unknown>;
      // As the server: a chat is never both snoozed and settled.
      if (frame.action === "snooze") {
        const until = frame.args?.until_ms;
        if (typeof until !== "number" || until <= Date.now()) return fail("Pick a time ahead");
        chat.snoozed_until_ms = until;
        delete chat.settled;
        // As the server's sweep: awake again at its time.
        if (until - Date.now() < 2 ** 31)
          setTimeout(() => {
            if (chat.snoozed_until_ms !== until || topics[topic] !== chat) return;
            delete chat.snoozed_until_ms;
            emit({ type: "topic", topic: topics[topic] });
          }, until - Date.now()).unref?.();
      } else if (frame.action === "unsnooze") {
        delete chat.snoozed_until_ms;
      } else if (frame.action === "settle") {
        chat.settled = { at_ms: Date.now(), why: "manual" };
        delete chat.snoozed_until_ms;
      } else {
        delete chat.settled;
      }
      emit({ type: "topic", topic: topics[topic] });
      return ok({});
    }
    case "reorder": {
      const list = Array.isArray(frame.args?.topics) ? frame.args.topics.filter((t: unknown): t is string => typeof t === "string") : [];
      if (!list.length) return fail("Missing topics");
      const set = new Set(list);
      const first = manualOrder.findIndex((id) => set.has(id));
      const rest = manualOrder.filter((id) => !set.has(id));
      const at = first < 0 ? rest.length : Math.min(first, rest.length);
      manualOrder.splice(0, manualOrder.length, ...rest.slice(0, at), ...list, ...rest.slice(at));
      // As the server: the list the move caused goes out before the reply.
      syncList();
      return ok({});
    }
    case "commands": {
      // As the server: a chat with no conversation is refused; a list takes a moment to gather.
      const topic = frame.args?.topic;
      if (typeof topic !== "string" || !topics[topic] || topics[topic].start) {
        return out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: frame.action, ok: false, uncertain: false, message: "That chat has no conversation" }));
      }
      return later(() => ok(agentCommands(topic)), 500);
    }
    case "project_colors":
      return ok({ colors: colorList(liveProjects()) });
    case "canvas_color": {
      // As the worker: any project's color, live or not, kept from then on.
      const { project, color, person } = frame.args ?? {};
      if (typeof project !== "string" || !Number.isInteger(color) || color < 0 || color > 11) return fail("canvas_color needs a project and a color from 0 to 11");
      if (project) setColor(project, color, typeof person === "string" ? person : undefined);
      return ok({});
    }
    case "create": {
      const args = frame.args ?? {};
      const managing = args.manager === true;
      if (!managing && (args.members !== undefined || args.task !== undefined || args.team !== undefined)) return fail("Only a manager takes members, a request, and its team's model and effort");
      // As the worker: a first message, sent once the agent takes input; a manager's is its task.
      const prompt = typeof args.prompt === "string" ? args.prompt : undefined;
      if (managing && prompt !== undefined) return fail("A manager's first message is its request (task)");
      if (prompt !== undefined && !prompt.trim()) return fail("A first message is 1 to 32768 bytes of text");
      const words = managing ? (typeof args.task === "string" && args.task.trim() ? args.task : undefined) : prompt;
      // As the server: photos and documents, or one voice note alone, with the first message, a manager's request; checked before anything starts.
      const atts: J[] = Array.isArray(args.attachments) ? args.attachments : [];
      if (atts.some((a) => !["photo", "voice", "document", "video"].includes(a.kind) || typeof a.mime !== "string" || (a.upload === undefined ? typeof a.data !== "string" || a.kind === "video" : typeof a.upload !== "string"))) return fail("An attachment is not a photo, voice note, document, or video");
      for (const a of atts) {
        const why = a.upload !== undefined ? uploadRefusal(a) : undefined;
        if (why) return fail(why);
      }
      if (atts.some((a) => a.kind === "voice") && (atts.length > 1 || words !== undefined)) return fail("A voice note goes alone");
      // As the worker checks a launch's model and effort, and its team's.
      const refusedChoice = choiceRefusal(args.provider, { model: args.model, effort: args.effort });
      if (refusedChoice) return fail(refusedChoice);
      for (const [name, choice] of Object.entries((args.team ?? {}) as Record<string, J>)) {
        const refusedTeam = choiceRefusal(name, choice);
        if (refusedTeam) return fail(refusedTeam);
      }
      const team = managing ? chatsOf(args.members ?? []) : [];
      if (!team) return fail("A chosen chat has no agent conversation");
      const refused = teamRefusal(undefined, team);
      if (refused) return fail(refused);
      // As the server: `in_team` names a manager's chat, whose team it joins, muted, from its start.
      const lead = args.in_team === undefined ? undefined : topics[args.in_team];
      if (args.in_team !== undefined && (!lead || lead.master)) return fail("A chosen chat has no agent conversation");
      // A record by its id, on its default place or the one named; Chats is its own record.
      const record = args.project_id === undefined ? undefined : recordById(args.project_id);
      if (args.project_id !== undefined && !record) return fail("project_unknown: no project has that id");
      // Chats with no place is this worker's own.
      const where = record && (!record.chats || args.place !== undefined) ? placeFor(record, args.place) : undefined;
      if (where?.refusal) return fail(where.refusal);
      // As the worker: one login the harness runs on, and its place's rules allow; absent, the place's default, else the harness's.
      const harness = String(args.provider ?? LAUNCH_OPTIONS.default_provider);
      const offeredBy = LAUNCH_OPTIONS.providers.find((p) => p.provider === harness);
      const rules = (LAUNCH_OPTIONS.placement as Record<string, Record<string, J>>)[String(args.place ?? "host")]?.[harness];
      // As the server names a place: by its worker's name, this one's for `host`.
      const at = args.place === undefined || args.place === "host" ? HOST_WORKER : String(args.place);
      if (rules?.reason) return fail(`harness_denied: ${harness} may not run on ${at}: ${rules.reason}`);
      const sameAs = (a: J) => (b: J) => a.provider === b.provider && a.source === b.source;
      if (args.login !== undefined && !offeredBy?.logins.some(sameAs(args.login))) return fail(`${harness} runs on no ${args.login?.provider} login from ${args.login?.source}`);
      const deniedLogin = args.login && (rules?.logins ?? []).find(sameAs(args.login));
      if (deniedLogin) return fail(`login_denied: ${loginWords(harness, deniedLogin)} may not be used on ${at}: ${deniedLogin.reason}`);
      const startLogin: J | undefined = args.login ?? rules?.default_login ?? offeredBy?.default_login;
      launches.push(structuredClone(args));
      // `group` names a received shared project's group: the agent starts there, at its sharer's.
      const sharedGroup = typeof args.group === "string" ? groups.find((x) => x.id === args.group && x.shared_by) : undefined;
      // As the worker: neither a project nor a folder is a chat, in Chats.
      const project = sharedGroup?.name ?? record?.name ?? (args.project || "Chats");
      const g = sharedGroup ?? groups.find((x) => x.name === project && !x.shared_by) ?? { id: "g-" + newId(), name: project };
      if (!groups.includes(g)) {
        groups.push(g);
        emit({ type: "group", group: g });
      }
      const topicId = "t" + newId();
      if (args.ephemeral === true) ephemeral.add(keyOf(topicId));
      if (startLogin) loginsOf[topicId] = { provider: startLogin.provider, source: startLogin.source };
      // As the server: the chat is made and Create replies with it at once; the agent starts after, its start on the chat.
      const title = managing ? `New ${args.provider ? `${args.provider} ` : ""}manager` : `New ${args.provider ?? "agent"}`;
      topics[topicId] = { id: topicId, title, state: "starting", group: g.id, master: false, read: "0", created_ms: Date.now(), ...(managing ? { manager: true } : {}), ...(lead ? { managers: [lead.id], muted: true } : {}) };
      if (lead && !lead.manager) join(lead, []);
      if (sharedGroup) sharing.adopt(topicId, sharedGroup.id);
      if (managing && args.team) teamChoices[topicId] = structuredClone(args.team);
      if (managing) join(topics[topicId], team.filter((m) => topics[m.id]));
      const sent = atts.map((a) => (a.upload !== undefined ? keptUpload(a) : blob(a.mime, a.data, { file_name: a.file_name, duration: a.duration })));
      for (const a of atts) if (a.kind === "photo") sentPhotos.push({ topic: topicId, mime: a.mime, size: Buffer.from(a.data, "base64").length, file_name: a.file_name, text: words ?? "" });
      const kind = atts.length === 0 ? "text" : atts.length > 1 ? "album" : atts[0].kind === "photo" ? "image" : atts[0].kind;
      const first = (managing ? atts.length : prompt !== undefined || atts.length) ? firstMessage(topicId, words, sent, kind) : undefined;
      ok({ topic: topicId });
      // What a manager's request carries shows at once, read once briefed: its scenario has no first message.
      if (managing && first) emit({ type: "message", message: add({ ...first, receipt: "read", outcome: "accepted" }) });
      const onRun = where?.place?.kind === "run";
      // As the server: a run named after its project has its name once its job begins.
      const run = onRun ? (where.run ?? freeRun(project)) : undefined;
      // The kind goes only with a run made for the agent, never with one going that it joins.
      const goes = run ? { place: run, ...(runGoing(run) ? {} : { run: RUN_KIND }), later: !where?.run } : where?.place && startsAt(where.place);
      playStart(topicId, managing ? undefined : first, managing, () => {
        if (onRun) emit({ type: "topic", topic: (topics[topicId] = { ...topics[topicId], worker: runNamed(run!) }) });
        if (managing) {
          // Briefed: the owner's request with its team, as the brief the manager took.
          const names = team.map((m) => m.title).join(", ") || "none yet";
          const brief = `You manage agents in ${project}. Your team: ${names}.${typeof args.task === "string" && args.task.trim() ? `\n\nThe owner asks:\n${args.task.trim()}` : ""}`;
          emit({ type: "message", message: add({ topic: topicId, from: "owner", ts: Date.now(), text: brief, format: "plain", outcome: "accepted" }) });
        } else if (first) later(() => topics[topicId] && emit({ type: "message", message: add({ topic: topicId, from: "agent", ts: Date.now(), text: "On it." }) }), 600);
        // Its first turn over, the queue goes on.
        later(() => {
          if (!topics[topicId]) return;
          if (topics[topicId].state !== "idle") setState(topicId, "idle");
          drainQueue(topicId);
        }, first ? 1200 : 300);
      }, goes);
      return;
    }
    case "retry": {
      const why = retryStart(frame.args?.topic);
      return why ? fail(why) : ok({ topic: frame.args.topic });
    }
    case "assign": {
      const manager = topics[frame.args?.manager];
      const members = chatsOf(frame.args?.members);
      if (!manager || !members?.length) return fail("A chosen chat has no agent conversation");
      const refused = teamRefusal(manager, members);
      if (refused) return fail(refused);
      const joined = join(manager, members);
      const told = joined.length ? notice(manager, `These agents joined your team: ${joined.map((m) => m.title).join(", ")}.`) : { notified: true };
      return ok({ manager: conversationKey(manager), members: joined.map(conversationKey), ...told });
    }
    case "set_choice": {
      // As the worker: only a running agent here, of a provider that changes live, never into a question or approval.
      const args = frame.args ?? {};
      const topic = topics[args.topic];
      if (!topic) return fail("That chat has no conversation");
      if (topic.state === "exited") return fail("The agent isn't running.");
      const provider = providers[topic.id] ?? "claude";
      if (!HARNESSES.find((h) => h.id === provider)?.capabilities.includes("changes_model_live")) return fail(`${provider} cannot change a running agent's model or effort`);
      const choice: J = { ...(args.model !== undefined ? { model: args.model } : {}), ...(args.effort !== undefined ? { effort: args.effort } : {}) };
      if (!Object.keys(choice).length) return fail("Give a model, an effort, or both");
      const refused = choiceRefusal(provider, choice);
      if (refused) return fail(refused);
      if (topic.state === "question") return fail("A pending question must be answered through its native dialog.");
      if (topic.state === "approval") return fail("A provider approval requires human interaction in the agent terminal.");
      const queued = topic.state === "running";
      if (queued && provider !== "claude") return fail("The agent is working on a turn; try again once it is idle.");
      agentChoiceSets.push(structuredClone(args));
      // One whose hooks take longer than the worker waits.
      if (choice.model === "slow-switch") return ok({ ...choice, queued: false, saved: false, switching: true });
      const moved = (agentChoices[topic.id] ??= {});
      if (choice.model) (moved.id = choice.model), (moved.name = modelName(choice.model));
      if (choice.effort) moved.effort = choice.effort;
      if (!queued) choiceChanged(topic.id);
      return ok({ ...choice, queued, saved: true });
    }
    case "team_choices": {
      const manager = topics[frame.args?.topic];
      if (!manager) return fail("That chat has no agent conversation");
      if (!manager.manager) return fail("That agent manages no team");
      return ok({ choices: teamChoices[manager.id] ?? {} });
    }
    case "set_team_choice": {
      const args = frame.args ?? {};
      const manager = topics[args.topic];
      if (!manager) return fail("That chat has no agent conversation");
      if (typeof args.provider !== "string") return fail("Missing provider");
      const choice: J = { ...(args.model !== undefined ? { model: args.model } : {}), ...(args.effort !== undefined ? { effort: args.effort } : {}) };
      const refused = choiceRefusal(args.provider, choice);
      if (refused) return fail(refused);
      if (!manager.manager) return fail("That agent manages no team");
      teamChoiceSets.push(structuredClone(args));
      const choices = (teamChoices[manager.id] ??= {});
      if (Object.keys(choice).length) choices[args.provider] = choice;
      else delete choices[args.provider];
      return ok({ choices });
    }
    case "release": {
      const chosen = chatsOf(frame.args?.topics);
      if (!chosen?.length) return fail("A chosen chat has no agent conversation");
      const only = frame.args?.manager as string | undefined;
      if (only !== undefined && !topics[only]) return fail("That manager has no agent conversation");
      const released: string[] = [];
      const dismissed: string[] = [];
      const told = new Map<string, string[]>();
      for (const t of chosen) {
        if (only !== undefined) {
          // Out of that manager's team alone.
          if (!managersOf(t).includes(only)) continue;
          leave(t, only);
          released.push(conversationKey(t));
          told.set(only, [...(told.get(only) ?? []), t.title]);
        } else if (t.manager && !managersOf(t).length) {
          // A manager in no team stops managing; its members keep their other managers.
          for (const member of Object.values(topics).filter((m) => managersOf(m).includes(t.id))) {
            leave(member, t.id);
            released.push(conversationKey(member));
          }
          t.manager = false;
          delete teamChoices[t.id];
          emit({ type: "topic", topic: t });
          dismissed.push(conversationKey(t));
          told.set(t.id, []);
        } else if (managersOf(t).length) {
          // Out of every team; a sub-manager keeps its own.
          for (const manager of managersOf(t)) told.set(manager, [...(told.get(manager) ?? []), t.title]);
          delete t.managers;
          emit({ type: "topic", topic: t });
          released.push(conversationKey(t));
        }
      }
      let result: J = { notified: true };
      for (const [manager, left] of told) {
        const one = notice(topics[manager], left.length ? `These agents left your team: ${left.join(", ")}.` : "You no longer manage a team.");
        if (!one.notified) result = one;
      }
      return ok({ released, dismissed, ...result });
    }
    case "managers": {
      const agent = topics[frame.args?.topic];
      const wanted = chatsOf(frame.args?.managers);
      if (!agent || !wanted) return fail("A chosen chat has no agent conversation");
      managerSets.push(structuredClone(frame.args));
      for (const manager of wanted) {
        const refused = teamRefusal(manager, [agent]);
        if (refused) return fail(refused);
      }
      const before = managersOf(agent);
      const ids = [...new Set(wanted.map((m) => m.id as string))];
      const added = ids.filter((id) => !before.includes(id));
      const removed = before.filter((id) => !ids.includes(id));
      for (const id of added) join(topics[id], [agent]);
      for (const id of removed) leave(agent, id);
      // Kept in the order asked.
      if (ids.length) agent.managers = ids;
      else delete agent.managers;
      if (added.length || removed.length) emit({ type: "topic", topic: agent });
      let result: J = { notified: true };
      for (const id of added) {
        const one = notice(topics[id], `These agents joined your team: ${agent.title}.`);
        if (!one.notified) result = one;
      }
      for (const id of removed) {
        const one = notice(topics[id], `These agents left your team: ${agent.title}.`);
        if (!one.notified) result = one;
      }
      return ok({ agent: conversationKey(agent), managers: ids.map((id) => conversationKey(topics[id])), added: added.map((id) => conversationKey(topics[id])), removed: removed.map((id) => conversationKey(topics[id])), ...result });
    }
    case "resume": {
      const entry = historyEntries().find((e) => e.id === frame.args?.id);
      if (!entry || entry.state !== "exited") {
        return out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: "resume", ok: false, uncertain: false, message: "Conversation is already running" }));
      }
      const g = groups.find((x) => x.name === entry.project)!;
      // A conversation with a chat resumes in it; one without gets a new chat.
      const existing = entry.topic && topics[entry.topic] ? entry.topic : undefined;
      const topicId = existing ?? "t" + newId();
      // Resuming a stopped sandbox's conversation starts the sandbox; one out of reach refuses.
      const refused = sandboxRefusal(existing);
      if (refused && refused.reason !== "sandbox_stopped") return out(ws, JSON.stringify({ type: "agents_result", request: frame.request, action: "resume", ok: false, uncertain: false, ...refused }));
      if (existing && sandboxes[existing]) sandboxes[existing] = { ...sandboxes[existing], state: "running" };
      later(() => {
        if (existing && !topics[existing]) return;
        topics[topicId] = existing ? { ...topics[existing], state: "starting" } : { id: topicId, title: entry.title, state: "starting", group: g.id, master: false, read: "0", created_ms: Date.now() };
        resumed[topicId] = entry.conversation_key;
        emit({ type: "topic", topic: topics[topicId] });
        if (!existing) {
          const day = Date.now() - 86_400_000;
          emit({ type: "message", message: add({ topic: topicId, from: "owner", ts: day - 60_000, text: "Plan my week", format: "plain", history: true }) });
          emit({ type: "message", message: add({ topic: topicId, from: "agent", ts: day, text: "Last time we planned three training sessions this week.", history: true }) });
        }
        later(() => topics[topicId] && setState(topicId, "idle"), 1500);
      }, delays.launch ?? 1200);
      return ok({ target: "%100", next: "Call list_agents after startup" });
    }
  }
  return;
}

/** A read's answer as the server tags it when the request names an `etag`: `{etag, value}`, or `{etag, unchanged: true}`. */
function tagged(args: { etag?: unknown } | undefined, value: J): J {
  if (typeof args?.etag !== "string") return value;
  const etag = createHash("sha256").update(JSON.stringify(value)).digest("hex").slice(0, 16);
  return etag === args.etag ? { etag, unchanged: true } : { etag, value };
}
