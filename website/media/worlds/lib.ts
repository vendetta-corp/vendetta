// What every world shares: the mock's modules as MOCK_WORLD's loader passes them
// (web/mock/custom.ts in the product), and helpers to clear and fill a world.

export type J = Record<string, any>;
export interface Mock {
  custom: J;
  world: J;
  engine: J;
  questions: J;
  media: J;
  subs: J;
  diff: J;
  base: J;
  /** The mock's module NAME (web/mock/NAME.ts), for its test hooks. */
  load: (name: string) => Promise<J>;
}

export const minute = 60_000;
export const hour = 3_600_000;

/** Empties the mock's world but for the Master. */
export function clear(m: Mock) {
  const w = m.world;
  w.groups.length = 0;
  for (const k of Object.keys(w.topics)) if (k !== "master") delete w.topics[k];
  w.messages.length = 0;
  for (const bag of [w.drafts, w.todos, w.startedBy, w.providers, w.queues, w.machines, w.sandboxes]) for (const k of Object.keys(bag ?? {})) delete bag[k];
  w.demoEnded.length = 0;
  w.projectFiles.length = 0;
  w.setTasks([]);
  w.setSchedules([]);
  w.providers.master = "claude";
  m.diff.arrangeChanges([]);
}

/** Helpers bound to one mock. */
export function tools(m: Mock) {
  const w = m.world;
  const now: number = m.base.now;
  const ago = (minutes: number) => now - minutes * minute;
  /** A project. */
  const project = (id: string, name: string, extra: J = {}) => w.groups.push({ id, name, ...extra });
  /** An agent's chat. */
  const agent = (id: string, title: string, state: string, group: string, provider: string, extra: J = {}) => {
    w.topics[id] = { id, title, state, group, master: false, read: "0", created_ms: ago(120), ...extra };
    w.providers[id] = provider;
  };
  /** A message from the owner or the agent, `minutes` ago. */
  const said = (topic: string, minutes: number, from: "owner" | "agent", text: string, extra: J = {}) =>
    w.add({ topic, from, ts: ago(minutes), text, format: from === "owner" ? "plain" : "markdown", ...(from === "owner" && { outcome: "accepted" }), ...extra });
  /** The agent's turn so far: responses, tool lines, and its plan. */
  const working = (topic: string, minutes: number, text: string, plan: [string, "pending" | "active" | "done"][], extra: J = {}) => {
    w.todos[topic] = { done: plan.filter(([, s]) => s === "done").length, total: plan.length };
    return w.add({ topic, from: "agent", ts: ago(minutes), format: "progress", text, plan: w.plan(plan), ...extra });
  };
  /** A message now, as a live event. */
  const live = (message: J) => {
    const full = w.add({ ts: Date.now(), ...message });
    m.engine.emit({ type: "message", message: full });
    return full;
  };
  const task = (id: string, title: string, fields: J = {}) => ({ id, hash: `h-${id}`, title, status: "open", priority: "normal", ...fields });
  const hoursFromNow = (hours: number) => new Date(Math.ceil(now / hour) * hour + hours * hour).toISOString();
  const job = (id: string, project: string, prompt: string, fields: J = {}) => ({ id, new: true, provider: "claude", cwd: `/home/me/projects/${project}`, tmux_session: project, prompt, enabled: true, timezone: w.tasksZone, ...fields });
  /** The next time a five-field cron of the simple kinds used here runs: "M H * * D". */
  const nextRun = (cron: string): string => {
    const [mi, h, , , dow] = cron.split(" ");
    const days = dow === "*" ? [0, 1, 2, 3, 4, 5, 6] : dow.includes("-") ? range(dow) : dow.split(",").map(Number);
    const at = new Date(now);
    for (let i = 0; i < 8; i++) {
      const d = new Date(at.getFullYear(), at.getMonth(), at.getDate() + i, Number(h), Number(mi));
      if (d.getTime() > now && days.includes(d.getDay())) return d.toISOString();
    }
    return new Date(now + hour).toISOString();
  };
  const range = (text: string) => {
    const [a, b] = text.split("-").map(Number);
    return Array.from({ length: b - a + 1 }, (_, i) => a + i);
  };
  const pad = (n: number) => String(n).padStart(2, "0");
  const DAYS = ["Sundays", "Mondays", "Tuesdays", "Wednesdays", "Thursdays", "Fridays", "Saturdays"];
  /** A cron of those kinds in words, as the scheduler says it. */
  const cronWords = (cron: string): string => {
    const [mi, h, , , dow] = cron.split(" ");
    const time = `${pad(Number(h))}:${pad(Number(mi))}`;
    return dow === "*" ? `Every day at ${time}` : dow === "1-5" ? `Weekdays at ${time}` : `${DAYS[Number(dow)]} at ${time}`;
  };
  /** The scheduler's words and next runs for this world's schedules. */
  const realTiming = () => {
    m.custom.timing = (record: J) => {
      const s = record.schedule;
      if (!s.cron) return undefined;
      return { next_run: s.enabled && !record.recovery_needed ? nextRun(s.cron) : null, description: cronWords(s.cron) };
    };
  };
  return { now, ago, project, agent, said, working, live, task, hoursFromNow, job, nextRun, cronWords, realTiming };
}

/** The connections Settings lists, the same in every world. */
export function connections(m: Mock, account: string) {
  m.custom.device = "Chrome on Linux";
  m.world.connections.arrange([
    { plugin: "acme", page: "acme", name: "GitHub", description: "Your repositories, as a source for new projects", icon: { symbol: "code" }, origin: "own", state: { status: "connected", account }, actions: ["disconnect"] },
  ], "Skills and MCP servers");
}

/**
 * What each agent's own records say about its model, context, and limits:
 * `context` is [tokens used, window, responses] by chat.
 */
export function usage(m: Mock, context: Record<string, [number, number, number]>, claude: [number, number] = [41, 63], codex: [number, number] = [18, 34]) {
  const limits = ([five, week]: [number, number], at: number, reset: [number, number]) => [
    { name: "5-hour", scope: null, used_percent: five, window_minutes: 300, resets_at_ms: at + reset[0] * minute + 30_000, as_of_ms: at - 2 * minute },
    { name: "Weekly", scope: null, used_percent: week, window_minutes: 10_080, resets_at_ms: at + reset[1] * hour + 30_000, as_of_ms: at - 2 * minute },
  ];
  m.custom.agentInfo = (topic: string, at: number) => {
    const provider = m.world.providers[topic] ?? "claude";
    const [used, window, responses] = context[topic] ?? [46_300, 1_000_000, 38];
    const session = { input: used * 9, output: Math.round(used * 0.31), cache_read: used * 46, cache_write: Math.round(used * 1.4), reasoning: Math.round(used * 0.12), cost_usd: null as number | null, responses };
    if (provider === "claude") return { provider, supported: true, as_of_ms: at - 2 * minute, model: { id: "claude-opus-5-5", name: "Opus 5.5", provider: null, effort: "high", detail: null }, context: { used, window }, session, limits: limits(claude, at, [134, 76]), plan: "max 5x", credits: null };
    if (provider === "codex") return { provider, supported: true, as_of_ms: at - 1 * minute, model: { id: "gpt-5.5-codex", name: "GPT-5.5 Codex", provider: null, effort: "high", detail: null }, context: { used, window }, session, limits: limits(codex, at, [220, 120]), plan: "pro", credits: null };
    return { provider, supported: true, as_of_ms: at - 4 * minute, model: { id: "claude-sonnet-5", name: "Sonnet 5", provider: "anthropic", effort: "medium", detail: null }, context: { used, window }, session: { ...session, cost_usd: Math.round(used / 900) / 100 }, limits: [], plan: null, credits: null };
  };
}

/**
 * The People and Sharing screens with the world's people: the mock's fixture (fixtures/kit/people_overview.json)
 * with its names swapped by `words` (whole words, quoted values, and their parts in ids and addresses), and the
 * people in `drop` gone.
 */
export function peopleAs(m: Mock, words: Record<string, string>, drop: string[] = []) {
  m.custom.people = (fixture: J) => {
    const f = swapWords(fixture, words);
    const gone = (name: string) => drop.includes(name);
    f.entries = f.entries.filter((e: J) => !drop.some((d) => e.to === `person:${d}` || e.to.startsWith(`project:${d}/`)));
    f.overview.people = f.overview.people.filter((p: J) => !gone(p.name));
    f.overview.jobs = f.overview.jobs.filter((j: J) => !gone(j.target));
    for (const d of drop) delete f.connect[d];
    return f;
  };
}

/** Rewrites the words of a built plugin page, as `peopleAs` does the people. */
export function swapWords<T>(value: T, words: Record<string, string>): T {
  let text = JSON.stringify(value);
  for (const [from, to] of Object.entries(words)) text = text.replace(new RegExp(`(?<![A-Za-z])${from.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}(?![A-Za-z])`, "g"), to);
  return JSON.parse(text);
}
