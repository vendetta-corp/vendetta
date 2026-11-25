// The mock's `apps` plugin: marketplace apps as plugins/apps publishes them
// (docs/dev/plans/marketplace.md): the Apps page (In use, Marketplace, Sources),
// each app's page on request, and two instances whose pages sit in the pages
// folder with their state. An instance opens with `page_view`; Preview opens
// the app's assembled page with sending and saving off.

import { type J, minute, now } from "./base";
import { pageBlob, pageBlobId, pageStates } from "./world";

const hour = 60 * minute;
const day = 24 * hour;

interface App {
  source: string;
  id: string;
  name: string;
  version: string;
  summary: string;
  icon: string;
  tags: string[];
  /** What its agent notes say it does, a paragraph a line. */
  does: string[];
  files: [string, number][];
  /** An added source's app the owner has not installed. */
  installable?: boolean;
}

const APPS: App[] = [
  {
    source: "vendetta",
    id: "gym-log",
    name: "Gym log",
    version: "1.2.0",
    summary: "Log a session set by set; rest timers and the session sent to your trainer.",
    icon: "list",
    tags: ["fitness"],
    does: ["Draws today's plan from its state: each exercise with its sets, reps, and weight.", "Each tapped set is saved at once, and the rest timer starts.", "Send session sends the sets done, with what changed, to the agent that set the plan."],
    files: [["index.html", 18211], ["app.js", 9120], ["AGENT.md", 1630], ["state.json", 412]],
  },
  {
    source: "vendetta",
    id: "habits",
    name: "Habits",
    version: "1.0.3",
    summary: "A week of daily habits to tick off; the agent sees streaks and misses.",
    icon: "bell",
    tags: ["health"],
    does: ["Shows this week's habits as a row of days to tick.", "The agent reads streaks from the state and adjusts the list."],
    files: [["index.html", 9804], ["AGENT.md", 1210], ["state.json", 198]],
  },
  {
    source: "vendetta",
    id: "reading-list",
    name: "Reading list",
    version: "1.1.0",
    summary: "Articles and books to read, with notes the agent turns into a summary.",
    icon: "box",
    tags: ["notes"],
    does: ["Keeps a list of things to read, newest first.", "Notes you add are sent to the agent for a summary."],
    files: [["index.html", 11320], ["AGENT.md", 980], ["state.json", 120]],
  },
  {
    source: "vendetta",
    id: "release-checklist",
    name: "Release checklist",
    version: "2.0.0",
    summary: "The steps of a release as a checklist the agent fills in as it works.",
    icon: "code",
    tags: ["work"],
    does: ["The agent writes the steps and ticks them as it goes.", "You sign off the last step from the page."],
    files: [["index.html", 14002], ["AGENT.md", 1530], ["state.json", 260]],
  },
  {
    source: "vendetta",
    id: "standup",
    name: "Standup notes",
    version: "1.0.0",
    summary: "Yesterday, today, and blockers for a team; the manager agent collects them.",
    icon: "team",
    tags: ["work"],
    does: ["One card per agent of a team with what it did and what it does next.", "Blockers you mark go to the manager."],
    files: [["index.html", 8711], ["AGENT.md", 1102], ["state.json", 150]],
  },
  {
    source: "ana",
    id: "climbing-log",
    name: "Climbing log",
    version: "0.3.0",
    summary: "Routes, grades, and attempts per session, with a weekly volume chart.",
    icon: "sparkles",
    tags: ["fitness"],
    does: ["Lists each session's routes with grade and attempts.", "The agent plans next week's volume from the chart."],
    files: [["index.html", 16540], ["chart.js", 7210], ["AGENT.md", 1440], ["state.json", 300]],
    installable: true,
  },
  {
    source: "ana",
    id: "flashcards",
    name: "Flashcards",
    version: "1.4.1",
    summary: "Cards to learn with spaced repetition; the agent writes new decks.",
    icon: "grid",
    tags: ["learning"],
    does: ["Shows the cards due today, front then back.", "The agent writes decks into the state from your notes."],
    files: [["index.html", 12880], ["AGENT.md", 1205], ["state.json", 2400]],
    installable: true,
  },
];

const SOURCES = [
  { name: "vendetta", label: "Vendetta", note: "Shipped with Vendetta" },
  { name: "ana", label: "ana", url: "https://ana.example/apps/index.json", fetched: 3 * hour },
  { name: "kim", label: "kim", url: "https://kim.example/apps/index.json", error: "The index did not load: 404 Not Found" },
];

interface Instance {
  app: string;
  page: string;
  title: string;
  topic: string;
  agent: string;
  project: string;
  used: number;
  /** Its source has a newer version. */
  update?: string;
}

const INITIAL_INSTANCES: Instance[] = [
  { app: "vendetta/gym-log", page: "gym-log-3f9a1c", title: "Push day", topic: "t7", agent: "Training coach", project: "peak-coach", used: 12 * minute },
  { app: "vendetta/release-checklist", page: "release-checklist-b81d07", title: "Release 0.9", topic: "t3", agent: "Release notes", project: "vendetta", used: 2 * day, update: "2.1.0" },
];
let instances: Instance[] = INITIAL_INSTANCES.map((i) => ({ ...i }));

/** As it started: the instances, and their pages and state in the pages folder. */
export function resetApps() {
  instances = INITIAL_INSTANCES.map((i) => ({ ...i }));
  for (const [page, html] of Object.entries(PAGES)) if (!pageBlobId(page)) pageBlob(html, `${page}.html`);
  for (const [page, state] of Object.entries(STATES)) pageStates[page] = structuredClone(state);
}

/** The chat an instance belongs to, as messaging remembers the chat its page was delivered in. */
export function instanceTopic(page: string): string | undefined {
  return instances.find((i) => i.page === page)?.topic;
}

const full = (a: App) => `${a.source}/${a.id}`;
const appOf = (name: string) => APPS.find((a) => full(a) === name);
const draftOf = (a: App) => `Use the Vendetta app ${full(a)} ("${a.name}") for this: run "vendetta apps use ${full(a)}" and follow its notes.\n\n`;
const size = (bytes: number) => (bytes < 1024 ? `${bytes} B` : `${(bytes / 1024).toFixed(1)} KB`);
const sourceLabel = (name: string) => SOURCES.find((s) => s.name === name)?.label ?? name;

export function appsContributions(): J[] {
  return [{ plugin: "apps", id: "apps", slot: "nav", label: "Apps", icon: { symbol: "grid" }, order: 1, on: { page: "apps" } }];
}

function appsPage(): { title: string; root: string; nodes: Record<string, J> } {
  const nodes: Record<string, J> = {};
  const using = [...instances].sort((a, b) => a.used - b.used);
  const inUse: string[] = [];
  for (const i of using) {
    const app = appOf(i.app)!;
    const k = `use:${i.page}`;
    nodes[k] = {
      kind: "row",
      icon: { symbol: app.icon },
      kicker: app.name,
      title: i.title,
      spans: [{ text: i.agent }, ...(i.update ? [{ text: `${i.update} available`, tone: "accent" }] : []), { time: now - i.used, style: "age" }],
      project: { name: i.project },
      search: [app.name, i.title, i.agent, i.project],
      facets: { source: [app.source] },
      on: { navigate: { page_view: { page: i.page } } },
      actions: [
        { label: "Open chat", on: { navigate: { chat: { topic: i.topic } } }, aria: `Open the chat of ${i.title}` },
        ...(i.update ? [{ label: `Update to ${i.update}`, on: { action: "update", args: { page: i.page } }, aria: `Update ${i.title} to ${i.update}` }] : []),
        { label: "Close", on: { action: "close", args: { page: i.page } }, aria: `Close ${i.title}` },
      ],
    };
    inUse.push(k);
  }
  const market: string[] = [];
  for (const a of APPS) {
    const k = `app:${full(a)}`;
    nodes[k] = {
      kind: "row",
      icon: { symbol: a.icon },
      title: a.name,
      text: a.summary,
      spans: [{ text: a.version, mono: true }, ...(a.source !== "vendetta" ? [{ text: sourceLabel(a.source), faint: true }] : [])],
      search: [a.name, a.summary, ...a.tags],
      facets: { source: [a.source] },
      on: { page: `app/${full(a)}` },
    };
    market.push(k);
  }
  const sources: string[] = [];
  for (const s of SOURCES) {
    const count = APPS.filter((a) => a.source === s.name).length;
    const k = `source:${s.name}`;
    nodes[k] = {
      kind: "row",
      title: s.label,
      ...(s.error ? { text: s.error, tone: "alarm" } : s.url ? { text: s.url } : {}),
      spans: s.error ? [{ text: "Not loaded", tone: "alarm" }] : [{ text: `${count} ${count === 1 ? "app" : "apps"}` }, ...(s.fetched ? [{ time: now - s.fetched, style: "age" }] : [{ text: s.note ?? "", faint: true }])],
      ...(s.url
        ? {
            actions: [
              { label: "Refresh", on: { action: "refresh", args: { source: s.name } }, aria: `Refresh ${s.label}` },
              { label: "Remove", on: { action: "remove", args: { source: s.name } }, aria: `Remove ${s.label}` },
            ],
          }
        : {}),
    };
    sources.push(k);
  }
  nodes.top = { kind: "stack", axis: "column", children: ["head", "filters", "in_use", "market", "sources"] };
  nodes.head = { kind: "header", title: "Apps", subtitle: `${instances.length} in use · ${APPS.length} in the marketplace`, search: true, search_label: "Search apps" };
  nodes.filters = {
    kind: "filter_bar",
    facets: [{ id: "source", label: "Source", style: "chips", options: SOURCES.filter((s) => !s.error).map((s) => ({ value: s.name, label: s.label })) }],
  };
  nodes.in_use = { kind: "list", title: "In use", empty: "No app is in use. Send one to an agent from the marketplace below.", children: inUse };
  nodes.market = { kind: "section", title: "Marketplace", children: ["market:grid"] };
  nodes["market:grid"] = { kind: "grid", min_width: 34, children: market };
  nodes.sources = { kind: "section", title: "Sources", children: [...sources, "sources:add"] };
  nodes["sources:add"] = { kind: "button", label: "Add source", icon: { symbol: "plus" }, style: "ghost", on: { action: "add_source" } };
  return { title: "Apps", root: "top", nodes };
}

function appPage(a: App): { title: string; root: string; nodes: Record<string, J> } {
  const nodes: Record<string, J> = {};
  const draft = draftOf(a);
  const buttons = a.installable ? ["install", "preview"] : ["forward", "new", "preview"];
  nodes.top = { kind: "stack", axis: "column", children: ["head", "meta", "actions", "does", "files"] };
  nodes.head = { kind: "header", title: a.name, subtitle: a.summary };
  nodes.meta = { kind: "text", style: "caption", text: [`Version ${a.version}`, a.source === "vendetta" ? "Vendetta" : `From ${sourceLabel(a.source)}`, ...a.tags].join(" · ") };
  nodes.actions = { kind: "stack", axis: "row", children: buttons };
  nodes.forward = { kind: "button", label: "Send to an agent", style: "primary", on: { navigate: { forward: { draft } } } };
  nodes.new = { kind: "button", label: "New agent with it", icon: { symbol: "plus" }, style: "secondary", on: { navigate: { new_agent: { draft } } } };
  nodes.install = {
    kind: "button",
    label: "Install",
    style: "primary",
    confirm: `Install ${a.name} ${a.version} from ${sourceLabel(a.source)}? Agents may then use these ${a.files.length} files as they are now; a changed file asks you again.`,
    on: { action: "install", args: { app: full(a) } },
  };
  nodes.preview = { kind: "button", label: "Preview", style: "ghost", on: { navigate: { page_view: { page: `${a.id}-preview`, preview: true } } } };
  const does = a.does.map((line, n) => {
    nodes[`does:${n}`] = { kind: "text", style: "body", text: line };
    return `does:${n}`;
  });
  nodes.does = { kind: "section", title: "What it does", children: does };
  const files = a.files.map(([path, bytes]) => {
    nodes[`file:${path}`] = { kind: "row", title: path, spans: [{ text: size(bytes), mono: true }] };
    return `file:${path}`;
  });
  nodes.files = { kind: "section", title: "Files", children: files };
  return { title: a.name, root: "top", nodes };
}

/** A page of the plugin's: Apps, or an app's, built on request. */
export function appsPageOf(page: string): { title: string; root: string; nodes: Record<string, J> } | undefined {
  if (page === "apps") return appsPage();
  const app = page.startsWith("app/") ? appOf(page.slice(4)) : undefined;
  return app ? appPage(app) : undefined;
}

/** `ui_action`: Update, Close, Install, Refresh, Remove, Add source. */
export function appsAction(on: J): J {
  const args = on.args ?? {};
  switch (on.action) {
    case "close": {
      const gone = instances.find((i) => i.page === args.page);
      instances = instances.filter((i) => i.page !== args.page);
      return gone ? { ok: true, notice: `Closed ${gone.title}; its page and state stay in the pages folder` } : { ok: false, message: "That app is no longer in use" };
    }
    case "update": {
      const i = instances.find((x) => x.page === args.page);
      if (!i?.update) return { ok: false, message: "Nothing to update" };
      const version = i.update;
      delete i.update;
      return { ok: true, notice: `${i.title} now runs ${version}; its state is kept` };
    }
    case "install":
      return { ok: true, notice: "Installed" };
    case "refresh":
      return { ok: true, notice: "Refreshing" };
    case "remove":
      return { ok: false, message: "Only you can remove a source, from your own terminal" };
    case "add_source":
      return { ok: true, notice: "Run vendetta apps source add NAME URL in your terminal" };
  }
  return { ok: false, message: "No such action" };
}

// MARK: The pages in the pages folder: two instances and a preview, as `use` assembles them.

const gymLog = (title: string) => `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>${title}</title><style>
:root{color-scheme:light dark;--bg:#fbfbfc;--fg:#151619;--muted:#6e7076;--line:#e4e4e7;--tile:#f0f0f2;--accent:#2f6fde;--on:#fff}
@media (prefers-color-scheme: dark){:root{--bg:#171719;--fg:#eeeeef;--muted:#848486;--line:#2c2c2e;--tile:#242426;--accent:#5b93f0;--on:#0d0d0f}}
*{box-sizing:border-box}body{margin:0;padding:20px;background:var(--bg);color:var(--fg);font:15px/1.45 system-ui,sans-serif;max-width:720px}
h1{font-size:20px;margin:0}p.sub{margin:2px 0 18px;color:var(--muted);font-size:13px}
section{border-top:1px solid var(--line);padding:12px 0}h2{font-size:15px;margin:0 0 2px;display:flex;justify-content:space-between;gap:8px}
h2 span{color:var(--muted);font-weight:400;font-variant-numeric:tabular-nums;font-size:13px}
.sets{display:flex;flex-wrap:wrap;gap:6px;margin-top:8px}
.sets button{font:inherit;font-size:13px;min-width:64px;min-height:36px;padding:0 10px;border-radius:8px;border:1px solid var(--line);background:var(--tile);color:var(--fg);font-variant-numeric:tabular-nums;cursor:pointer}
.sets button[aria-pressed=true]{background:var(--accent);border-color:var(--accent);color:var(--on)}
footer{display:flex;align-items:center;gap:12px;margin-top:8px}
#send{font:inherit;font-weight:600;min-height:40px;padding:0 18px;border-radius:8px;border:0;background:var(--accent);color:var(--on);cursor:pointer}
#status{color:var(--muted);font-size:13px}
</style></head><body>
<h1 id="title"></h1><p class="sub" id="sub"></p><div id="plan"></div>
<footer><button id="send">Send session</button><span id="status" role="status"></span></footer>
<script>
let state = { version: 1, title: "", exercises: [] };
const $ = (id) => document.getElementById(id);
const say = (t) => ($("status").textContent = t);
function render() {
  $("title").textContent = state.title || "Today's session";
  const done = state.exercises.reduce((n, e) => n + e.done.filter(Boolean).length, 0);
  const all = state.exercises.reduce((n, e) => n + e.done.length, 0);
  $("sub").textContent = done + " of " + all + " sets done";
  $("plan").replaceChildren(...state.exercises.map((e, x) => {
    const s = document.createElement("section");
    const h = document.createElement("h2");
    h.append(e.name);
    const meta = document.createElement("span");
    meta.textContent = e.reps + " × " + e.kg + " kg · rest " + e.rest + " s";
    h.append(meta);
    const sets = document.createElement("div");
    sets.className = "sets";
    e.done.forEach((d, n) => {
      const b = document.createElement("button");
      b.textContent = "Set " + (n + 1);
      b.setAttribute("aria-pressed", String(d));
      b.onclick = () => { e.done[n] = !e.done[n]; render(); vendetta.state.save(state).then(() => say("Saved"), (err) => say(err.message)); };
      sets.append(b);
    });
    s.append(h, sets);
    return s;
  }));
}
$("send").onclick = () => {
  const lines = state.exercises.map((e) => e.name + ": " + e.done.filter(Boolean).length + " of " + e.done.length + " sets at " + e.kg + " kg");
  vendetta.send("Session done.\\n" + lines.join("\\n")).then(() => say("Sent"), (err) => say(err.message));
};
vendetta.state.load().then((saved) => { if (saved) state = saved; render(); }, (err) => say(err.message));
render();
</script></body></html>`;

const plan = (title: string, done: boolean) => ({
  version: 1,
  title,
  exercises: [
    { name: "Bench press", reps: 8, kg: 60, rest: 120, done: [done, done, false, false] },
    { name: "Overhead press", reps: 10, kg: 35, rest: 90, done: [done, false, false] },
    { name: "Dips", reps: 12, kg: 0, rest: 60, done: [false, false, false] },
  ],
});

const checklist = `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Release 0.9</title><style>
:root{color-scheme:light dark}body{margin:0;padding:20px;font:15px/1.45 system-ui,sans-serif}h1{font-size:20px;margin:0 0 12px}
label{display:flex;gap:8px;align-items:center;min-height:36px}
</style></head><body><h1>Release 0.9</h1><div id="steps"></div>
<script>
vendetta.state.load().then((s) => { for (const step of (s && s.steps) || []) { const l = document.createElement("label"); const c = document.createElement("input"); c.type = "checkbox"; c.checked = step.done; l.append(c, step.text); document.getElementById("steps").append(l); } });
</script></body></html>`;

const STATES: Record<string, unknown> = {
  "gym-log-3f9a1c": plan("Push day", true),
  "release-checklist-b81d07": { version: 1, steps: [{ text: "Changelog written", done: true }, { text: "Tag pushed", done: false }] },
  "gym-log-preview": plan("Upper body (sample)", false),
};

const PAGES: Record<string, string> = {
  "gym-log-3f9a1c": gymLog("Push day"),
  "release-checklist-b81d07": checklist,
  "gym-log-preview": gymLog("Gym log"),
};
resetApps();
