// The mock's `apps` plugin, publishing what plugins/apps/src/pages.rs publishes
// (docs/dev/plans/marketplace.md): the Apps page (In use, Marketplace with Yours
// first, Sources with Add source's fields), each app's page `app-SOURCE_ID` on
// request, and its actions. The official apps are the repository's own
// (marketplace/), assembled into pages as `use` does; their instances and
// previews sit in the pages folder with their state. As messaging, it fills in
// the topic of a `{chat: {}}` on a node naming its chat.

import { readFileSync } from "node:fs";
import { type J, minute, now } from "./base";
import { pageBlob, pageBlobId, pageStates } from "./world";

const hour = 60 * minute;
const day = 24 * hour;
const MARKET = new URL("../../marketplace/", import.meta.url);
const read = (path: string) => readFileSync(new URL(path, MARKET), "utf8");

interface File {
  path: string;
  sha256: string;
  size: number;
}

interface App {
  source: string;
  id: string;
  name: string;
  version: string;
  summary: string;
  icon?: string;
  tags: string[];
  files: File[];
  /** A state for its preview alone. */
  preview_state?: string;
  /** Its agent notes; "What it does" is their first paragraph of prose. */
  notes: string;
}

/** An app's page, its files assembled into one: stylesheets and scripts inlined. */
function assemble(id: string): string {
  return read(`${id}/index.html`)
    .replace(/<link rel="stylesheet" href="([^"]+)">/g, (_, href: string) => `<style>\n${read(`${id}/${href}`)}</style>`)
    .replace(/<script src="([^"]+)"><\/script>/g, (_, src: string) => `<script>\n${read(`${id}/${src}`)}</script>`);
}

const index = JSON.parse(read("index.json")) as { apps: Omit<App, "source" | "notes">[] };
const OFFICIAL: App[] = index.apps.map((a) => ({ ...a, source: "vendetta", notes: read(`${a.id}/AGENT.md`) }));

const sha = (n: number) => n.toString(16).padStart(8, "0").repeat(8);
const LOCAL: (App & { chat?: string; added?: number })[] = [
  {
    source: "local",
    id: "stretches",
    name: "Cool-down stretches",
    version: "1.1.0",
    summary: "The stretches after a session, each with its hold time, ticked as you go.",
    icon: "check",
    tags: ["fitness"],
    files: [{ path: "index.html", sha256: sha(0x51e7c4), size: 4210 }, { path: "AGENT.md", sha256: sha(0xa6e47), size: 880 }],
    notes: "Lists the stretches the trainer picked for today, each with how long to hold it. Ticking one saves it; Done tells the trainer the cool-down is finished.",
    chat: "k-t7",
    added: 2 * day,
  },
  {
    source: "local",
    id: "copy-review",
    name: "Copy review",
    version: "1.0.0",
    summary: "Each line of a page's copy with Keep, Change, and a note, sent back in one message.",
    icon: "form",
    tags: ["writing"],
    files: [{ path: "index.html", sha256: sha(0xc0b7), size: 6120 }, { path: "AGENT.md", sha256: sha(0x7e57), size: 1020 }],
    notes: "Shows the copy the agent wrote, a line a row. Your picks and notes go back to the agent together.",
    chat: "k-t4",
    added: 5 * hour,
  },
];
const ADDED: App[] = [
  {
    source: "ana",
    id: "climbing-log",
    name: "Climbing log",
    version: "0.3.0",
    summary: "Routes, grades, and attempts per session, with a weekly volume chart.",
    icon: "chart",
    tags: ["fitness"],
    files: [{ path: "index.html", sha256: sha(0xc1b), size: 16540 }, { path: "chart.js", sha256: sha(0xc4a7), size: 7210 }, { path: "AGENT.md", sha256: sha(0xa9e), size: 1440 }],
    notes: "Lists each session's routes with grade and attempts; the agent plans next week's volume from the chart.",
  },
  {
    source: "ana",
    id: "language-cards",
    name: "Language cards",
    version: "1.4.1",
    summary: "Words to learn with spaced repetition, said aloud; the agent writes new decks.",
    icon: "cards",
    tags: ["learning"],
    files: [{ path: "index.html", sha256: sha(0xf1a5), size: 12880 }, { path: "AGENT.md", sha256: sha(0xdec), size: 1205 }],
    notes: "Shows the cards due today, front then back; the agent writes decks into the state from your notes.",
  },
];

interface Source {
  name: string;
  trust: "official" | "local" | "added";
  url?: string;
  fetched?: number;
  error?: string;
  /** Each app waits for the owner's Allow before agents use it. */
  review?: boolean;
  apps: App[];
}

/** With `MOCK_APPS_MANY=N`, a source of N more apps (the official ones again), to measure a big gallery. */
const MANY = Number(process.env.MOCK_APPS_MANY) || 0;
const MANY_APPS: App[] = Array.from({ length: MANY }, (_, i) => {
  const a = OFFICIAL[i % OFFICIAL.length];
  return { ...a, source: "many", id: `${a.id}-${i}`, name: `${a.name} ${i + 1}` };
});

const INITIAL_SOURCES: Source[] = [
  { name: "vendetta", trust: "official", apps: OFFICIAL },
  { name: "local", trust: "local", apps: LOCAL },
  { name: "ana", trust: "added", url: "https://ana.example/apps/index.json", fetched: 3 * hour, review: true, apps: ADDED },
  { name: "kim", trust: "added", url: "https://kim.example/apps/index.json", error: "The index did not load: 404 Not Found", apps: [] },
  ...(MANY ? [{ name: "many", trust: "official" as const, apps: MANY_APPS }] : []),
];
let sources: Source[] = [];
/** What the owner allowed from sources they review. */
let allowed = new Set<string>();

/** A chat as the pages name it, by its conversation; the mock's conversations are `k-TOPIC`. */
const CHATS: Record<string, { topic: string; title: string; project: string }> = {
  "k-t7": { topic: "t7", title: "Training coach", project: "peak-coach" },
  "k-t3": { topic: "t3", title: "Release notes", project: "vendetta" },
  "k-t4": { topic: "t4", title: "Checkout copy", project: "shop" },
};

interface Instance {
  app: string;
  page: string;
  title: string;
  chat: string;
  used: number;
  /** Its source lists a newer version. */
  newer?: boolean;
}

const INITIAL_INSTANCES: Instance[] = [
  { app: "vendetta/gym-log", page: "gym-log-3f9a1c", title: "Gym log", chat: "k-t7", used: 12 * minute },
  { app: "vendetta/checklist", page: "checklist-b81d07", title: "Release 0.9", chat: "k-t3", used: 2 * day, newer: true },
];
let instances: Instance[] = [];

const GYM_STATE = JSON.parse(read("gym-log/state.json"));
const CHECKLIST_STATE = JSON.parse(read("checklist/state.json"));
/** The pages in the pages folder: the two instances; previews are assembled on Preview. */
const PAGES: Record<string, { html: () => string; state: () => unknown }> = {
  // Today's session, the squat's first two sets ticked.
  "gym-log-3f9a1c": { html: () => assemble("gym-log"), state: () => ({ ...GYM_STATE, log: { sets: { "squat-0": { kg: "60", reps: "8", done: true, sent: true }, "squat-1": { kg: "60", reps: "8", done: true } }, warm: { w0: true, w1: true } } }) },
  "checklist-b81d07": { html: () => assemble("checklist"), state: () => ({ ...CHECKLIST_STATE, title: "Release 0.9" }) },
};

/** The chat an app in use is by, for its Home Screen pin. */
export function instanceTopic(page: string): string | undefined {
  const chat = instances.find((i) => i.page === page)?.chat;
  return chat ? CHATS[chat]?.topic : undefined;
}

/** The page with `vendetta-app` and `vendetta-icon` meta tags first in its head, as `use` writes it. */
function withAppMeta(html: string, full: string, icon?: string): string {
  const meta = `<meta name="vendetta-app" content="${full}">` + (icon ? `<meta name="vendetta-icon" content="${icon}">` : "");
  const at = /<head(\s[^>]*)?>/i.exec(html);
  return at ? html.slice(0, at.index + at[0].length) + meta + html.slice(at.index + at[0].length) : meta + html;
}

/** As it started: sources, what was allowed, instances, and their pages and state. */
export function resetApps() {
  sources = INITIAL_SOURCES.map((s) => ({ ...s, apps: [...s.apps] }));
  allowed = new Set();
  instances = INITIAL_INSTANCES.map((i) => ({ ...i }));
  for (const [page, p] of Object.entries(PAGES)) {
    const app = INITIAL_INSTANCES.find((i) => i.page === page)!.app;
    if (!pageBlobId(page)) pageBlob(withAppMeta(p.html(), app, OFFICIAL.find((o) => `vendetta/${o.id}` === app)?.icon), `${page}.html`);
    pageStates[page] = structuredClone(p.state());
  }
  // As the plugin keeps them: a preview of every app that may run.
  previews = new Set();
  for (const s of sources) for (const a of s.apps) if (runs(s, a)) writePreview(s, a);
}

/**
 * A world from outside (mock/custom.ts): its own apps of yours, an added source of its own,
 * its chats, and the apps in use in them (official apps, a page each with its starting state).
 */
export function arrangeApps(next: { local?: (App & { chat?: string })[]; added?: { name: string; url: string; apps: Omit<App, "source">[] }; chats?: typeof CHATS; instances?: Instance[] }) {
  if (next.local) INITIAL_SOURCES.splice(1, 1, { name: "local", trust: "local", apps: next.local.map((a) => ({ ...a, source: "local" })) });
  if (next.added) {
    const { name, url, apps } = next.added;
    INITIAL_SOURCES.splice(2, 2, { name, trust: "added", url, fetched: 3 * hour, review: true, apps: apps.map((a) => ({ ...a, source: name })) });
  }
  if (next.chats) {
    for (const k of Object.keys(CHATS)) delete CHATS[k];
    Object.assign(CHATS, next.chats);
  }
  if (next.instances) {
    INITIAL_INSTANCES.splice(0, INITIAL_INSTANCES.length, ...next.instances);
    for (const page of Object.keys(PAGES)) if (!next.instances.some((i) => i.page === page)) delete PAGES[page];
    for (const i of next.instances) {
      const id = i.app.slice("vendetta/".length);
      PAGES[i.page] ??= { html: () => assemble(id), state: () => JSON.parse(read(`${id}/state.json`)) };
    }
  }
  resetApps();
}

/** The apps whose preview page is written. */
let previews = new Set<string>();
/** The official app a listed app's files are (the many source repeats them). */
const filesOf = (a: App) => OFFICIAL.find((o) => a.id === o.id || a.id.startsWith(`${o.id}-`));

/** A preview page, `preview-SOURCE-ID`: the app assembled with its starting state, as the plugin writes it. */
function writePreview(s: Source, a: App): string {
  const page = `preview-${s.name}-${a.id}`;
  const official = s.trust === "official" ? filesOf(a) : undefined;
  if (!pageBlobId(page)) pageBlob(official ? assemble(official.id) : standIn(a), `${page}.html`);
  // Its preview state when it names one, else its starting state.
  pageStates[page] = official ? JSON.parse(read(`${official.id}/${official.preview_state ?? "state.json"}`)) : null;
  previews.add(full(s, a));
  return page;
}

/** An app with no files here: a page that looks like one. */
function standIn(a: App): string {
  return `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>${a.name}</title><style>:root{--bg:#fafafa;--ink:#1d1d1f;--muted:#6e6e73;--card:#fff;--rule:#e4e4e7;--accent:#0e7490}@media (prefers-color-scheme: dark){:root{--bg:#161618;--ink:#f2f2f4;--muted:#9a9aa1;--card:#202023;--rule:#2e2e33;--accent:#5fc6d8}}body{margin:0;padding:20px;background:var(--bg);color:var(--ink);font:16px/1.45 system-ui,sans-serif}h1{font-size:22px;margin:0 0 4px}p{color:var(--muted);margin:0 0 16px}ul{list-style:none;margin:0;padding:0;background:var(--card);border:1px solid var(--rule);border-radius:12px}li{padding:14px 16px;border-top:1px solid var(--rule);display:flex;justify-content:space-between}li:first-child{border-top:0}b{color:var(--accent);font-weight:600}</style></head><body><h1>${a.name}</h1><p>${a.summary}</p><ul><li>Monday<b>3</b></li><li>Wednesday<b>5</b></li><li>Friday<b>4</b></li><li>Sunday<b>2</b></li></ul></body></html>`;
}

const full = (s: Source, a: App) => `${s.name}/${a.id}`;
const appPage = (name: string) => `app-${name.replace("/", "_")}`;
const sourceTitle = (s: Source) => (s.trust === "official" ? "Vendetta" : s.trust === "local" ? "Yours" : s.name);
const listed = (name: string): [Source, App] | undefined => {
  for (const s of sources) for (const a of s.apps) if (full(s, a) === name) return [s, a];
  return undefined;
};
const runs = (s: Source, a: App) => !s.review || allowed.has(full(s, a));
const iconOf = (a?: App) => ({ symbol: a?.icon ?? "grid" });
const size = (n: number) => (n < 1024 ? `${n} B` : `${(n / 1024).toFixed(1)} KiB`);
const draft = (name: string, title: string) => `Use the Vendetta app ${name} ("${title}") for this: run "vendetta apps use ${name}" and follow its notes.`;

/** As messaging shows it: a `{chat: {}}` on a node naming its chat opens that chat, or is left out. */
function withChat(node: J): J {
  const chat = CHATS[node.chat_key]?.topic;
  const fill = (on: J | undefined) => {
    // A page_view gets the chat as its topic, the page's chat for a page never sent in one.
    if (on?.navigate?.page_view) return { navigate: { page_view: { ...on.navigate.page_view, ...(chat ? { topic: chat } : {}) } } };
    return on?.navigate?.chat && !on.navigate.chat.topic ? (chat ? { navigate: { chat: { topic: chat } } } : undefined) : on;
  };
  const out: J = { ...node, chat: chat ?? null };
  if (node.on) {
    const on = fill(node.on);
    if (on) out.on = on;
    else delete out.on;
  }
  if (Array.isArray(node.actions)) out.actions = node.actions.flatMap((a: J) => (fill(a.on) ? [{ ...a, on: fill(a.on) }] : []));
  return out;
}

export function appsContributions(): J[] {
  return [{ plugin: "apps", id: "apps", slot: "nav", label: "Apps", icon: { symbol: "box" }, order: 5, badge: instances.length, on: { page: "apps" } }];
}

function appsPage(): { title: string; root: string; nodes: Record<string, J> } {
  const nodes: Record<string, J> = {};
  const count = sources.reduce((n, s) => n + s.apps.length, 0);
  nodes.head = { kind: "header", title: "Apps", subtitle: `${instances.length} in use · ${count} in the marketplace`, search: true, search_label: "Search apps" };
  nodes.filters = { kind: "filter_bar", facets: [{ id: "source", label: "Source", style: "chips", options: sources.filter((s) => s.apps.length).map((s) => ({ value: s.name, label: sourceTitle(s) })) }] };

  const used: string[] = [];
  for (const i of [...instances].sort((a, b) => a.used - b.used)) {
    const app = listed(i.app)?.[1];
    const chat = CHATS[i.chat];
    const key = `u:${i.page}`;
    const actions: J[] = [{ label: "Open chat", on: { navigate: { chat: {} } }, aria: `Open ${i.title}'s chat` }];
    if (i.newer) actions.push({ label: "Update", on: { action: "update", args: { page: i.page } }, aria: `Update ${i.title}` });
    actions.push({ label: "Close", on: { action: "close", args: { page: i.page } }, aria: `Close ${i.title}` });
    const name = app?.name ?? i.app;
    // The app's name, and under it the page's title (when it says more), the agent, and its project.
    const under = [...(i.title !== name ? [i.title] : []), ...(chat ? [chat.title, chat.project] : [])].filter(Boolean);
    nodes[key] = withChat({
      kind: "row",
      title: name,
      icon: iconOf(app),
      spans: [{ time: now - i.used, style: "age" }],
      ...(under.length ? { text: under.join(" · ") } : {}),
      chat_key: i.chat,
      on: { navigate: { page_view: { page: i.page } } },
      actions,
      search: [i.title, i.app, chat?.title ?? "", app?.name ?? ""],
      ...(i.newer ? { kicker: "Update available", tone: "accent" } : {}),
    });
    used.push(key);
  }
  nodes.used = { kind: "list", children: used, empty: "No app in use yet: send one to an agent" };
  nodes["in-use"] = { kind: "section", title: "In use", children: ["used"] };

  // By source: Yours, then Vendetta, then each added source by name, each heading going with its grid.
  const rank = { local: 0, official: 1, added: 2 } as const;
  const market: string[] = [];
  for (const s of [...sources].sort((a, b) => rank[a.trust] - rank[b.trust] || (a.name < b.name ? -1 : 1))) {
    if (!s.apps.length) continue;
    const cells = s.apps.map((a) => {
      const name = full(s, a);
      const key = `a:${name}`;
      nodes[key] = {
        kind: "row",
        title: a.name,
        icon: iconOf(a),
        spans: [{ text: a.version, faint: true }, ...(s.review && !allowed.has(name) ? [{ text: "Waiting for you", tone: "muted" }] : [])],
        text: a.summary,
        on: { page: appPage(name) },
        facets: { source: [s.name] },
        search: [a.name, a.summary, name, ...a.tags],
      };
      // An app that may run shows itself above its name; a reviewed source's app waiting for the owner keeps its icon.
      if (runs(s, a) && previews.has(name)) {
        nodes[`p:${name}`] = { kind: "page_preview", page: `preview-${s.name}-${a.id}`, aspect: 4 / 3, label: `${a.name} preview` };
        nodes[key].media = `p:${name}`;
      }
      return key;
    });
    nodes[`title:${s.name}`] = { kind: "text", text: sourceTitle(s), style: "kicker", facets: { source: [s.name] } };
    nodes[`grid:${s.name}`] = { kind: "grid", min_width: 36, children: cells };
    market.push(`title:${s.name}`, `grid:${s.name}`);
  }
  nodes.marketplace = { kind: "section", title: "Marketplace", children: market };

  const rows: string[] = [];
  for (const s of sources) {
    const key = `s:${s.name}`;
    const spans: J[] = [{ text: `${s.apps.length} ${s.apps.length === 1 ? "app" : "apps"}` }];
    if (s.url) spans.push({ text: s.url, faint: true });
    if (s.review) spans.push({ text: "Reviews each app", tone: "accent" });
    if (s.error) spans.push({ text: s.error, tone: "alarm" });
    else if (s.fetched) spans.push({ time: now - s.fetched, style: "age" });
    const row: J = { kind: "row", title: sourceTitle(s), spans, on: { filter: { source: [s.name] } } };
    if (s.trust === "added") {
      row.actions = [
        { label: "Refresh", on: { action: "source_refresh", args: { name: s.name } }, aria: `Refresh ${s.name}` },
        s.review
          ? {
              label: "Stop reviewing",
              on: { action: "source_review", args: { name: s.name, review: false } },
              aria: `Stop reviewing ${s.name}'s apps`,
              ask: { title: `Stop reviewing ${s.name}?`, text: "Agents can use every app of this source at its current version, and its updates at once.", choices: [{ label: "Stop reviewing", style: "primary", on: { action: "source_review", args: { name: s.name, review: false } } }] },
            }
          : {
              label: "Review each app",
              on: { action: "source_review", args: { name: s.name, review: true } },
              aria: `Review each of ${s.name}'s apps`,
              ask: { title: `Review ${s.name}'s apps?`, text: "Each app waits for your Allow before agents use it, and so does each update. Apps in use stay allowed at their current version.", choices: [{ label: "Review each app", style: "primary", on: { action: "source_review", args: { name: s.name, review: true } } }] },
            },
        {
          label: "Remove",
          on: { action: "source_remove", args: { name: s.name } },
          aria: `Remove ${s.name}`,
          ask: { title: `Remove ${s.name}?`, text: "Its apps leave the marketplace and stop running for agents. Pages in use keep their files.", choices: [{ label: "Remove", style: "destructive", on: { action: "source_remove", args: { name: s.name } } }] },
        },
      ];
    }
    nodes[key] = row;
    rows.push(key);
  }
  nodes["source-list"] = { kind: "list", children: rows };
  nodes["add-source"] = {
    kind: "button",
    label: "Add source",
    icon: { symbol: "plus" },
    style: "secondary",
    on: { action: "source_add" },
    ask: {
      title: "Add a source",
      text: "Agents will follow the notes of this source's apps.",
      fields: [
        { id: "name", label: "Name", placeholder: "ana" },
        { id: "url", label: "Index URL", placeholder: "https://example.com/apps/index.json" },
        { id: "review", label: "Review each app before agents use it", kind: "toggle" },
      ],
      choices: [{ label: "Add", style: "primary", on: { action: "source_add" } }],
    },
  };
  nodes.sources = { kind: "section", title: "Sources", children: ["source-list", "add-source"] };
  nodes.body = { kind: "sections", children: ["in-use", "marketplace", "sources"] };
  nodes.top = { kind: "stack", axis: "column", children: ["head", "filters", "body"] };
  return { title: "Apps", root: "top", nodes };
}

/** The agent notes as text nodes `n:I`, as pages.rs's `note_lines`: a paragraph or list item each, a heading a kicker, code mono; at most 80. */
function noteLines(notes: string, nodes: Record<string, J>): string[] {
  const parts: [string, string][] = [];
  let fenced = false;
  let open = false;
  for (const line of notes.split("\n")) {
    const t = line.trim();
    if (t.startsWith("```")) {
      fenced = !fenced;
      open = false;
    } else if (fenced) parts.push(["mono", line]);
    else if (!t) open = false;
    else if (t.startsWith("#")) {
      parts.push(["kicker", t.replace(/^#+/, "").trim()]);
      open = false;
    } else if (open && !t.startsWith("- ")) parts[parts.length - 1][1] += ` ${t}`;
    else {
      parts.push(["body", t]);
      open = true;
    }
  }
  return parts.slice(0, 80).map(([style, text], i) => {
    nodes[`n:${i}`] = { kind: "text", style, text };
    return `n:${i}`;
  });
}

function appPageOf(name: string): { title: string; root: string; nodes: Record<string, J> } | undefined {
  const found = listed(name);
  if (!found) return undefined;
  const [s, a] = found;
  const nodes: Record<string, J> = {};
  const top = ["head", "facts"];
  nodes.head = { kind: "header", title: a.name };
  nodes.facts = { kind: "row", title: name, icon: iconOf(a), spans: [{ text: `Version ${a.version}` }, { text: sourceTitle(s), faint: true }, ...a.tags.map((t) => ({ text: t, tone: "muted" }))] };
  if (s.review) {
    nodes.trust = allowed.has(name)
      ? { kind: "notice", kicker: "Allowed", text: `Version ${a.version} from ${s.name}.`, tone: "ok" }
      : { kind: "notice", kicker: "Waiting for you", text: `From ${s.name}, a source whose apps you review. Agents can use it once you allow it.`, tone: "ask" };
    top.push("trust");
  }
  const local = LOCAL.find((l) => `local/${l.id}` === name);
  if (local?.chat && local.added) {
    nodes.added = withChat({ kind: "row", title: `Added by ${CHATS[local.chat]?.title ?? "an ended chat"}`, spans: [{ time: now - local.added, style: "age" }], chat_key: local.chat, on: { navigate: { chat: {} } } });
    top.push("added");
  }
  const buttons: string[] = [];
  const text = draft(name, a.name);
  nodes.send = { kind: "button", label: "Send to an agent", style: "primary", on: { navigate: { forward: { draft: text } } } };
  nodes.new = { kind: "button", label: "New agent with it", icon: { symbol: "plus" }, style: "secondary", on: { navigate: { new_agent: { draft: text } } } };
  if (runs(s, a)) buttons.push("send", "new");
  if (s.review && !allowed.has(name)) {
    nodes.allow = {
      kind: "button",
      label: "Allow",
      style: "primary",
      on: { action: "allow", args: { app: name } },
      confirm: `Let agents use ${a.name} ${a.version} from ${s.name} (${s.url}) and follow its notes? Its files: ${a.files.map((f) => `${f.path} ${f.sha256.slice(0, 12)}`).join(", ")}.`,
    };
    buttons.push("allow");
  }
  // Opening a reviewed source's app waiting for the owner fetches its files and writes its preview.
  const shot = previews.has(name) || s.trust === "added" ? writePreview(s, a) : undefined;
  if (shot) {
    nodes.preview = { kind: "button", label: "Preview", style: "ghost", on: { action: "preview", args: { app: name } } };
    buttons.push("preview");
  }
  if (local) {
    nodes.remove = { kind: "button", label: "Remove", style: "ghost", on: { action: "local_remove", args: { id: a.id } }, confirm: `Remove ${a.name} from your apps? Pages in use keep working; agents can no longer start it.` };
    buttons.push("remove");
  }
  nodes.buttons = { kind: "stack", axis: "row", children: buttons };
  top.push("buttons");
  // The owner reads the summary; the notes speak to the agent, so they wait, closed.
  nodes["about-text"] = { kind: "text", text: a.summary, style: "body" };
  nodes.about = { kind: "section", title: "What it does", children: ["about-text"] };
  if (shot) {
    // The app itself, phone-shaped: beside the summary on wide, above it on a phone.
    nodes.shot = { kind: "page_preview", page: shot, label: `${a.name} preview` };
    nodes.overview = { kind: "stack", axis: "row", style: "media", children: ["shot", "about"] };
    top.push("overview");
  } else top.push("about");
  const lines = noteLines(a.notes, nodes);
  if (lines.length) {
    nodes.notes = { kind: "section", title: "Notes for the agent", collapsed: true, children: lines };
    top.push("notes");
  }
  const files = a.files.map((f, i) => {
    nodes[`f:${i}`] = { kind: "row", title: f.path, spans: [{ text: size(f.size), faint: true }, { text: f.sha256.slice(0, 12), mono: true, faint: true }] };
    return `f:${i}`;
  });
  nodes["file-list"] = { kind: "list", children: files };
  nodes.files = { kind: "section", title: "Files", collapsed: true, children: ["file-list"] };
  top.push("files");
  nodes.top = { kind: "stack", axis: "column", children: top };
  return { title: a.name, root: "top", nodes };
}

/** A page of the plugin's: Apps, or an app's, built on request. */
export function appsPageOf(page: string): { title: string; root: string; nodes: Record<string, J> } | undefined {
  if (page === "apps") return appsPage();
  const rest = page.startsWith("app-") ? page.slice(4) : undefined;
  const at = rest?.indexOf("_") ?? -1;
  return rest && at > 0 ? appPageOf(`${rest.slice(0, at)}/${rest.slice(at + 1)}`) : undefined;
}

/** Preview: the app's preview page, opened full size with sending and saving off. */
function preview(name: string): J {
  const found = listed(name);
  if (!found || !previews.has(name)) return { ok: false, message: "That app has no preview here" };
  const [s, a] = found;
  return { ok: true, on: { navigate: { page_view: { page: `preview-${s.name}-${a.id}`, preview: true } } } };
}

/** `ui_action`: the action the node published, with its args and, from an ask's fields, `context.fields`. */
export function appsAction(on: J, context: J = {}): J {
  const args = on.args ?? {};
  switch (on.action) {
    case "preview":
      return preview(args.app);
    case "close": {
      const gone = instances.find((i) => i.page === args.page);
      instances = instances.filter((i) => i.page !== args.page);
      return gone ? { ok: true, notice: `Closed ${gone.title}; its page and state stay in the pages folder` } : { ok: false, message: "That app is no longer in use" };
    }
    case "update": {
      const i = instances.find((x) => x.page === args.page);
      if (!i?.newer) return { ok: false, message: "Nothing to update" };
      delete i.newer;
      return { ok: true, notice: `Updated ${i.title}; its state is kept` };
    }
    case "allow": {
      allowed.add(args.app);
      const found = listed(args.app);
      if (found) writePreview(...found);
      return { ok: true, notice: "Allowed" };
    }
    case "source_review": {
      const source = sources.find((s) => s.name === args.name && s.trust === "added");
      if (!source) return { ok: false, message: `No source ${args.name}` };
      source.review = args.review === true;
      // Off forgets what was allowed; on keeps what is in use allowed.
      const own = (app: string) => app.startsWith(`${source.name}/`);
      allowed = new Set([...allowed].filter((app) => !own(app)));
      if (source.review) for (const i of instances) if (own(i.app)) allowed.add(i.app);
      for (const a of source.apps) if (runs(source, a)) writePreview(source, a);
      return { ok: true, notice: source.review ? "Each app now waits for your Allow" : "Agents can use every app of it" };
    }
    case "local_remove": {
      const local = sources.find((s) => s.trust === "local")!;
      const app = local.apps.find((a) => a.id === args.id);
      if (!app) return { ok: false, message: "That app is not yours" };
      local.apps = local.apps.filter((a) => a !== app);
      return { ok: true, notice: `Removed ${app.name}`, on: { page: "apps" } };
    }
    case "source_add": {
      const name = String(context.fields?.name ?? "").trim();
      const url = String(context.fields?.url ?? "").trim();
      if (!/^[a-z0-9-]{1,19}$/.test(name)) return { ok: false, message: "A source's name is a lowercase word" };
      if (!url.startsWith("https://")) return { ok: false, message: "A source's index is an https URL" };
      if (sources.some((s) => s.name === name)) return { ok: false, message: `There is already a source named ${name}` };
      sources.push({ name, trust: "added", url, fetched: now, review: context.fields?.review === "true", apps: [] });
      return { ok: true, notice: `Added ${name}` };
    }
    case "source_refresh":
      return { ok: true, notice: "Refreshing" };
    case "source_remove":
      sources = sources.filter((s) => s.name !== args.name);
      return { ok: true, notice: `Removed ${args.name}` };
  }
  return { ok: false, message: "No such action" };
}

resetApps();
