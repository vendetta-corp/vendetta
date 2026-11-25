// The mock's `apps` plugin: marketplace apps as plugins/apps publishes them
// (docs/dev/plans/marketplace.md): the Apps page (In use, Marketplace, Sources),
// each app's page (`app_SOURCE_ID`) on request, and two instances whose pages sit in the pages
// folder with their state. An instance opens with `page_view`; Preview opens
// the app's assembled page with sending and saving off.

import { readFileSync } from "node:fs";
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
  /** One of the owner's own (`local`): the chat that added it, and when. */
  added?: { topic: string; agent: string; ago: number };
}

// The official gym log, as the repository holds it (marketplace/gym-log), assembled as `use` does.
const GYM_DIR = new URL("../../marketplace/gym-log/", import.meta.url);
const read = (dir: URL, file: string) => readFileSync(new URL(file, dir), "utf8");
const size = (dir: URL, file: string) => Buffer.byteLength(read(dir, file));
const GYM = JSON.parse(read(GYM_DIR, "app.json")) as { name: string; version: string; summary: string; icon: string; tags: string[] };
const GYM_FILES = ["index.html", "style.css", "app.js", "AGENT.md", "state.json"];
const GYM_PAGE = read(GYM_DIR, "index.html")
  .replace('<link rel="stylesheet" href="style.css">', () => `<style>\n${read(GYM_DIR, "style.css")}</style>`)
  .replace('<script src="app.js"></script>', () => `<script>\n${read(GYM_DIR, "app.js")}</script>`);
const GYM_STATE = JSON.parse(read(GYM_DIR, "state.json"));

const APPS: App[] = [
  {
    source: "local",
    id: "stretches",
    name: "Cool-down stretches",
    version: "1.1.0",
    summary: "The stretches after a session, each with its hold time, ticked as you go.",
    icon: "list",
    tags: ["fitness"],
    does: ["Lists the stretches the trainer picked for today, each with how long to hold it.", "Ticking one saves it; Done tells the trainer the cool-down is finished."],
    files: [["index.html", 4210], ["AGENT.md", 880], ["state.json", 240]],
    added: { topic: "t7", agent: "Training coach", ago: 2 * day },
  },
  {
    source: "local",
    id: "copy-review",
    name: "Copy review",
    version: "1.0.0",
    summary: "Each line of a page's copy with Keep, Change, and a note, sent back in one message.",
    icon: "sparkles",
    tags: ["writing"],
    does: ["Shows the copy the agent wrote, a line a row.", "Your picks and notes go back to the agent together."],
    files: [["index.html", 6120], ["AGENT.md", 1020], ["state.json", 310]],
    added: { topic: "t4", agent: "Checkout copy", ago: 5 * hour },
  },
  {
    source: "vendetta",
    id: "gym-log",
    name: GYM.name,
    version: GYM.version,
    summary: GYM.summary,
    icon: GYM.icon,
    tags: GYM.tags,
    does: ["Draws the session its state holds: each exercise with its sets, target reps, weight, rest, and form cues.", "Each ticked set is saved at once, starts the rest countdown, and carries the weight to the next set.", "Send puts the new sets, and your note, in one message to the trainer agent."],
    files: GYM_FILES.map((f) => [f, size(GYM_DIR, f)]),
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
const INITIAL_APPS = [...APPS];

const SOURCES = [
  { name: "local", label: "Yours", note: "Added by your agents" },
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
  { app: "vendetta/gym-log", page: "gym-log-3f9a1c", title: "Gym log", topic: "t7", agent: "Training coach", project: "peak-coach", used: 12 * minute },
  { app: "vendetta/release-checklist", page: "release-checklist-b81d07", title: "Release 0.9", topic: "t3", agent: "Release notes", project: "vendetta", used: 2 * day, update: "2.1.0" },
];
let instances: Instance[] = INITIAL_INSTANCES.map((i) => ({ ...i }));

/** As it started: the instances, and their pages and state in the pages folder. */
export function resetApps() {
  APPS.splice(0, APPS.length, ...INITIAL_APPS);
  instances = INITIAL_INSTANCES.map((i) => ({ ...i }));
  for (const [page, html] of Object.entries(PAGES)) if (!pageBlobId(page)) pageBlob(html, `${page}.html`);
  for (const [page, state] of Object.entries(STATES)) pageStates[page] = structuredClone(state);
}

/** The chat an instance belongs to, as messaging remembers the chat its page was delivered in. */
export function instanceTopic(page: string): string | undefined {
  return instances.find((i) => i.page === page)?.topic;
}

const full = (a: App) => `${a.source}/${a.id}`;
/** An app's page id: the worker takes a lowercase word, so `app_SOURCE_ID`; ids hold no `_`. */
const pageOf = (a: App) => `app_${a.source}_${a.id}`;
const appOf = (name: string) => APPS.find((a) => full(a) === name);
const draftOf = (a: App) => `Use the Vendetta app ${full(a)} ("${a.name}") for this: run "vendetta apps use ${full(a)}" and follow its notes.\n\n`;
const bytes = (n: number) => (n < 1024 ? `${n} B` : `${(n / 1024).toFixed(1)} KB`);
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
      // The app's name, over the instance's title when that says something else.
      ...(i.title !== app.name ? { kicker: app.name } : {}),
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
  const yours: string[] = [];
  for (const a of APPS) {
    const k = `app:${full(a)}`;
    nodes[k] = {
      kind: "row",
      icon: { symbol: a.icon },
      title: a.name,
      text: a.summary,
      spans: [{ text: a.version, mono: true }, ...(a.source !== "vendetta" && a.source !== "local" ? [{ text: sourceLabel(a.source), faint: true }] : [])],
      search: [a.name, a.summary, ...a.tags],
      facets: { source: [a.source] },
      on: { page: pageOf(a) },
    };
    (a.source === "local" ? yours : market).push(k);
  }
  const sources: string[] = [];
  for (const s of SOURCES) {
    if (s.name === "local") continue;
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
  // The owner's own apps lead, under Yours; then the official and added sources'.
  nodes.market = { kind: "section", title: "Marketplace", children: ["market:yours", "market:sources"] };
  nodes["market:yours"] = { kind: "section", title: "Yours", children: ["market:yours:grid"] };
  nodes["market:yours:grid"] = { kind: "grid", min_width: 34, children: yours };
  nodes["market:sources"] = { kind: "section", title: "From Vendetta and your sources", children: ["market:grid"] };
  nodes["market:grid"] = { kind: "grid", min_width: 34, children: market };
  nodes.sources = { kind: "section", title: "Sources", children: [...sources, "sources:add"] };
  nodes["sources:add"] = { kind: "button", label: "Add source", icon: { symbol: "plus" }, style: "ghost", on: { action: "add_source" } };
  return { title: "Apps", root: "top", nodes };
}

function appPage(a: App): { title: string; root: string; nodes: Record<string, J> } {
  const nodes: Record<string, J> = {};
  const draft = draftOf(a);
  const buttons = a.installable ? ["install", "preview"] : ["forward", "new", "preview", ...(a.added ? ["remove"] : [])];
  nodes.top = { kind: "stack", axis: "column", children: ["head", "meta", ...(a.added ? ["added"] : []), "actions", "does", "files"] };
  if (a.added) {
    nodes.added = { kind: "row", kicker: "Added by", title: a.added.agent, spans: [{ time: now - a.added.ago, style: "age" }], on: { navigate: { chat: { topic: a.added.topic } } } };
    nodes.remove = {
      kind: "button",
      label: "Remove",
      style: "ghost",
      confirm: `Remove ${a.name} from your apps? Pages already using it keep working; agents can no longer start it.`,
      on: { action: "remove_app", args: { app: full(a) } },
    };
  }
  nodes.head = { kind: "header", title: a.name, subtitle: a.summary };
  nodes.meta = { kind: "text", style: "caption", text: [`Version ${a.version}`, a.source === "vendetta" ? "Vendetta" : a.source === "local" ? "Yours" : `From ${sourceLabel(a.source)}`, ...a.tags].join(" · ") };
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
  const files = a.files.map(([path, n]) => {
    nodes[`file:${path}`] = { kind: "row", title: path, spans: [{ text: bytes(n), mono: true }] };
    return `file:${path}`;
  });
  nodes.files = { kind: "section", title: "Files", children: files };
  return { title: a.name, root: "top", nodes };
}

/** A page of the plugin's: Apps, or an app's, built on request. */
export function appsPageOf(page: string): { title: string; root: string; nodes: Record<string, J> } | undefined {
  if (page === "apps") return appsPage();
  const app = APPS.find((a) => pageOf(a) === page);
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
    case "remove_app": {
      const at = APPS.findIndex((a) => full(a) === args.app && a.source === "local");
      if (at < 0) return { ok: false, message: "Only your own apps can be removed" };
      const [gone] = APPS.splice(at, 1);
      return { ok: true, notice: `Removed ${gone.name}`, on: { page: "apps" } };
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

const checklist = `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Release 0.9</title><style>
:root{color-scheme:light dark}body{margin:0;padding:20px;font:15px/1.45 system-ui,sans-serif}h1{font-size:20px;margin:0 0 12px}
label{display:flex;gap:8px;align-items:center;min-height:36px}
</style></head><body><h1>Release 0.9</h1><div id="steps"></div>
<script>
vendetta.state.load().then((s) => { for (const step of (s && s.steps) || []) { const l = document.createElement("label"); const c = document.createElement("input"); c.type = "checkbox"; c.checked = step.done; l.append(c, step.text); document.getElementById("steps").append(l); } });
</script></body></html>`;

const STATES: Record<string, unknown> = {
  // Today's session with the squat's first two sets ticked.
  "gym-log-3f9a1c": { ...GYM_STATE, log: { sets: { "squat-0": { kg: "60", reps: "8", done: true, sent: true }, "squat-1": { kg: "60", reps: "8", done: true } }, warm: { w0: true, w1: true } } },
  "release-checklist-b81d07": { version: 1, steps: [{ text: "Changelog written", done: true }, { text: "Tag pushed", done: false }] },
  "gym-log-preview": GYM_STATE,
};

const PAGES: Record<string, string> = {
  "gym-log-3f9a1c": GYM_PAGE,
  "release-checklist-b81d07": checklist,
  "gym-log-preview": GYM_PAGE,
};
resetApps();
