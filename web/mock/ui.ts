// Plugin UI (docs/dev/plugin-ui.md): the mock's plugins. `dashboard` builds the
// Overview page from the mock world's overview, as plugins/dashboard does, and its
// `nav` contribution; `notes` adds "Add note" to chats' menus; the providers'
// plugins (mock/providers.ts) publish Connections, New project's sources, and
// People's pickers. Open pages get patches, diffed by node key, whenever the
// world changes. An action runs the `on` the plugin published for the node, its
// `item`, and its `choice`, as the worker looks it up.

import { type J, sockets } from "./base";
import { emit, emitted, out } from "./engine";
import { overview } from "./agents";
import { connections, features, topics } from "./world";
import { custom } from "./custom";
import { diffAction, diffContributions, diffHooks, diffPage, diffRoute, resetDiff } from "./diff";
import { forgesAction, forgesContributions, forgesPage, forgesRoute, resetForges } from "./forges";
import { backupsPage, resetSecrets, secretsAct, secretsHooks, secretsPage, secretsRoute, settingsContributions } from "./secrets";
import { workflowsAct, workflowsContributions, workflowsPage, workflowsRoute } from "./workflows";
import { pluginsAct, pluginsContributions, pluginsPage, pluginsRoute } from "./plugins";
import { resetTools, toolsAct, toolsContributions, toolsHooks, toolsPage, toolsRoute } from "./tools";
import { appsAction, appsContributions, appsPageOf, resetApps } from "./apps";
import { resetResources, resourcesContributions, resourcesHooks, resourcesOverview, resourcesPage, resourcesRoute } from "./resources";

const PROBLEM: Record<string, string> = { failed: "Last run failed", uncertain: "Last run uncertain", recovery: "Needs recovery" };
const LANES = [
  { key: "lane:needs", id: "needs", list: "attention", title: "Needs you", state: "question", tone: "ask", empty: "Nothing waiting" },
  { key: "lane:working", id: "working", list: "running", title: "Working", state: "running", empty: "Nothing working" },
  { key: "lane:ready", id: "ready", list: "ready", title: "Ready", state: "idle", empty: "Nothing ready" },
  { key: "lane:ended", id: "ended", list: "ended", title: "Ended today", tab_title: "Ended", state: "exited", empty: "Nothing ended today", tab_count: false },
] as const;

/** What tests switch: the dashboard plugin on or off, nodes a newer plugin would add, and a worker an install left on its old build (`MOCK_REPLACED_WORKER` at start). */
export const uiWorld = { dashboard: true, extra: undefined as undefined | { required: boolean }, replaced: !!process.env.MOCK_REPLACED_WORKER };
/** Every `ui_action` the mock took, in order. */
export const uiActions: J[] = [];
/** Every page a device asked for (`ui_open`), as `plugin/page`, in order. */
export const uiOpened: string[] = [];
/** Each `ui_keys` a device sent: the letters its keys bind. */
export const uiKeys: string[][] = [];

export function resetUi() {
  uiWorld.dashboard = true;
  uiWorld.extra = undefined;
  uiWorld.replaced = !!process.env.MOCK_REPLACED_WORKER;
  uiActions.length = 0;
  uiOpened.length = 0;
  uiKeys.length = 0;
  held.clear();
  resetDiff();
  resetForges();
  resetSecrets();
  resetTools();
  resetApps();
  resetResources();
}

const keyOf = (a: J): string => a.conversation_key || a.id;

/** What a project file the overview lists needs from the owner, as the app words it. */
function fileLine(file: J): string {
  const pending = file.pending?.length ?? 0;
  if (file.state === "untrusted" && file.error) return `vendetta.toml does not check; fix it before trusting its folder: ${file.error}`;
  if (file.state === "untrusted") return "vendetta.toml waits for you to trust its folder";
  if (file.state === "invalid") return `vendetta.toml is invalid${file.error ? `: ${file.error}` : ""}`;
  if (file.state === "missing") return "vendetta.toml is missing; what it declared runs on";
  return `${pending} added to vendetta.toml wait${pending === 1 ? "s" : ""} for your approval`;
}

function verdict(o: J): string {
  const needs = o.attention.length;
  const working = o.running.length;
  const parts = [needs ? `${needs} ${needs === 1 ? "agent needs" : "agents need"} you` : "", working ? `${working} working` : ""].filter(Boolean);
  return parts.length ? parts.join(" · ") : "all quiet";
}

/** The dashboard's page, from the overview, as plugins/dashboard builds it. */
export function dashboardPage(o: J): { title: string; root: string; nodes: Record<string, J> } {
  const nodes: Record<string, J> = {};
  // Each chat's conversation, and the managers above each chat at any depth.
  const conversation: Record<string, string> = {};
  for (const list of ["attention", "running", "ready", "ended"]) for (const a of o[list]) if (a.topic) conversation[a.topic] ??= keyOf(a);
  const keyOfChat = (topic: string) => conversation[topic] ?? `k-${topic}`;
  const above = (topic: string): string[] => {
    const seen = new Set<string>();
    const walk = (t: string) => {
      for (const m of topics[t]?.managers ?? []) {
        if (!topics[m] || seen.has(m)) continue;
        seen.add(m);
        walk(m);
      }
    };
    walk(topic);
    return [...seen];
  };
  const leading = new Set(Object.values(topics).flatMap((t: J) => (t.managers ?? []).filter((m: string) => topics[m])));

  const lanes: Record<string, string[]> = {};
  const seen = new Set<string>();
  const managers: { key: string; title: string }[] = [];
  for (const lane of LANES) {
    lanes[lane.key] = [];
    for (const a of o[lane.list]) {
      const key = keyOf(a);
      if (seen.has(key)) continue;
      seen.add(key);
      const node = `agent:${key}`;
      const manages = !!a.topic && (leading.has(a.topic) || topics[a.topic]?.manager === true);
      // Its own conversation and every manager's above it: picking a team shows its manager too.
      const team = [key, ...(a.topic ? above(a.topic).map(keyOfChat) : [])];
      if (manages) managers.push({ key, title: a.title });
      // Top level: no manager, or it needs the owner.
      const top = !(a.topic && (topics[a.topic]?.managers ?? []).some((m: string) => topics[m])) || lane.id === "needs";
      nodes[node] = {
        kind: "agent",
        style: "card",
        agent: a,
        facets: { project: [a.project], provider: [a.provider], team, ...(top ? { level: ["top"] } : {}) },
        search: [a.title, a.detail, a.project, a.provider],
        ...(lane.id === "needs" ? { answers: true } : {}),
        ...(manages ? { actions: [{ label: "Show team", aria: "Show the team of {title}", icon: { symbol: "team" }, on: { filter: { team: [key] } } }] } : {}),
      };
      lanes[lane.key].push(node);
    }
  }

  // Each manager's direct members as `team:MANAGER:MEMBER` nodes, drawn only in Top level; a member with no card is left out.
  const cardOf = new Map<string, string>();
  for (const a of Object.values(lanes).flat()) if (nodes[a].agent.topic) cardOf.set(nodes[a].agent.topic, a);
  const membersOf = (topic: string) => Object.values(topics).filter((t: J) => (t.managers ?? []).includes(topic) && cardOf.has(t.id)).map((t: J) => t.id as string);
  const teamKey = (manager: string, member: string) => `team:${keyOfChat(manager)}:${keyOfChat(member)}`;
  for (const [topic, card] of cardOf) {
    const members = membersOf(topic);
    if (!members.length) continue;
    nodes[card].team = members.map((m) => teamKey(topic, m));
    for (const m of members) {
      const { team: _, ...member } = nodes[cardOf.get(m)!];
      const own = membersOf(m);
      nodes[teamKey(topic, m)] = { ...member, only: { level: ["top"] }, ...(own.length ? { team: own.map((o) => teamKey(m, o)) } : {}) };
    }
  }

  const projects: { name: string; needs: boolean }[] = [];
  const providers: string[] = [];
  for (const lane of LANES) {
    for (const a of o[lane.list]) {
      const found = projects.find((p) => p.name === a.project);
      if (found) found.needs ||= lane.list === "attention";
      else projects.push({ name: a.project, needs: lane.list === "attention" });
      if (!providers.includes(a.provider)) providers.push(a.provider);
    }
  }
  projects.sort((a, b) => Number(b.needs) - Number(a.needs) || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  providers.sort();
  managers.sort((a, b) => (a.title < b.title ? -1 : a.title > b.title ? 1 : 0));

  nodes.top = { kind: "stack", children: ["head", "filters", "notices", "lanes", "strip"] };
  nodes.head = { kind: "header", title: "Overview", subtitle: verdict(o), search: true, search_label: "Search agents", trailing: ["new"] };
  nodes.new = { kind: "button", label: "New agent", icon: { symbol: "plus" }, style: "primary", show: "wide", on: { navigate: { new_agent: {} } } };
  const notices: string[] = [];
  // The resources plugin's warnings lead, as plugins/dashboard puts them (mock/resources.ts).
  const hosts = resourcesOverview();
  for (const [key, node] of hosts.notices) {
    nodes[key] = node;
    notices.push(key);
  }
  if (uiWorld.replaced) {
    nodes["notice:worker"] = { kind: "notice", kicker: "Restart the worker", text: "It still runs the old build", tone: "alarm" };
    notices.push("notice:worker");
  }
  for (const s of o.schedules.problems) {
    const key = `notice:schedule:${s.id}`;
    nodes[key] = { kind: "notice", kicker: PROBLEM[s.problem ?? "failed"], text: s.prompt || s.id, tone: "alarm", ...(s.project ? { project: { name: s.project } } : {}), on: { navigate: { schedule: { id: s.id } } } };
    notices.push(key);
  }
  for (const f of o.project_files ?? []) {
    const key = `notice:file:${f.folder}`;
    nodes[key] = { kind: "notice", kicker: f.project, text: fileLine(f), tone: f.error ? "alarm" : "ask", on: { navigate: { project: { name: f.project } } } };
    notices.push(key);
  }
  nodes.notices = { kind: "list", style: "notices", children: notices };
  nodes.filters = {
    kind: "filter_bar",
    facets: [
      { id: "level", label: "All agents", style: "toggle", options: [{ value: "top", label: "Top level" }] },
      { id: "project", label: "Project", style: "chips", options: projects.filter((p) => p.name).map((p) => ({ value: p.name, label: p.name, project: { name: p.name } })) },
      { id: "provider", label: "Provider", style: "menu", options: providers.map((p) => ({ value: p, label: p, provider: p })) },
      { id: "team", label: "Team", style: "menu", icon: { symbol: "team" }, options: managers.map((m) => ({ value: m.key, label: m.title })) },
    ],
  };
  nodes.lanes = { kind: "lanes", open: lanes["lane:needs"].length ? "lane:needs" : "lane:working", animate: "move", children: LANES.map((l) => l.key) };
  for (const lane of LANES) {
    const { key, list: _, ...fields } = lane;
    nodes[key] = { kind: "lane", count: "visible", ...fields, ...(lane.id === "needs" ? { footer: ["coming"] } : {}), children: lanes[key] };
  }

  const zone = o.tasks.timezone || undefined;
  const next = o.schedules.available ? o.schedules.next.slice(0, 3) : [];
  const tasks = o.tasks.available ? o.tasks.items : [];
  const coming: string[] = [];
  for (const s of next) {
    const key = `run:${s.id}`;
    nodes[key] = { kind: "row", title: s.id, spans: s.next_ms !== undefined ? [{ time: s.next_ms, style: "run", zone }] : [], ...(s.project ? { project: { name: s.project } } : {}), on: { navigate: { schedule: { id: s.id } } } };
    coming.push(key);
  }
  for (const t of tasks) {
    const key = `task:${t.id}`;
    nodes[key] = { kind: "row", title: t.title, ...(t.overdue ? { tone: "alarm" } : {}), spans: [{ time: t.due_ms, style: "due", all_day: t.all_day, zone, ...(t.overdue ? { tone: "alarm" } : {}) }], on: { navigate: { task: { id: t.id } } } };
    coming.push(key);
  }
  nodes.coming = { kind: "list", title: "Coming up", show: "narrow", children: coming };
  nodes.strip = { kind: "stack", axis: "row", style: "strip", show: "wide", title: "Coming up", children: ["strip:next", "strip:today", ...hosts.strip.map(([key]) => key), "usage"] };
  for (const [key, node] of hosts.strip) nodes[key] = node;
  nodes["strip:next"] = {
    kind: "row",
    kicker: "Next",
    label: "Next runs",
    spans: next.length ? next.flatMap((s: J) => [...(s.next_ms !== undefined ? [{ time: s.next_ms, style: "run", zone }] : []), { text: s.id }, ...(s.project ? [{ text: ` · ${s.project}`, faint: true }] : [])]) : [{ text: "Nothing scheduled", faint: true }],
    on: { navigate: { schedules: {} } },
  };
  const overdue = tasks.filter((t: J) => t.overdue).length;
  nodes["strip:today"] = {
    kind: "row",
    kicker: "Today",
    label: "Today's tasks",
    spans: tasks.length
      ? [{ text: String(tasks.length), mono: true }, ...(overdue ? [{ text: `${overdue} overdue`, tone: "alarm" }] : []), ...tasks.slice(0, 2).map((t: J) => ({ text: t.title, ...(t.overdue ? { tone: "alarm" } : {}) }))]
      : [{ text: o.tasks.available ? "Nothing due" : "Tasks are off", faint: true }],
    on: { navigate: { tasks: {} } },
  };
  nodes.usage = { kind: "usage" };

  // What a newer plugin adds: a kind this client does not know, with a child of its own.
  if (uiWorld.extra) {
    nodes.future = { kind: "hologram", ...(uiWorld.extra.required ? { required: true } : {}), children: ["future:text"] };
    nodes["future:text"] = { kind: "text", text: "From the future" };
    nodes.top.children = ["head", "future", ...nodes.top.children.slice(1)];
  }
  return { title: "Overview", root: "top", nodes };
}

/** Every contribution, each with its plugin. */
/** The letters the worker gives these pages with the web's default keys (src/plugins/page_letters.rs). */
const LETTERS: Record<string, string> = { "apps/apps": "j", "diff/changes": "g", "forges/forges": "i", "resources/resources": "f" };

export function contributions(): J[] {
  return listed().map((c) => (LETTERS[`${c.plugin}/${c.id}`] && c.slot === "nav" ? { ...c, letter: LETTERS[`${c.plugin}/${c.id}`] } : c));
}

function listed(): J[] {
  const o = overview();
  return [
    ...(uiWorld.dashboard ? [{ plugin: "dashboard", id: "overview", slot: "nav", label: "Overview", icon: { symbol: "grid" }, home: true, modes: ["advanced"], order: 0, badge: o.attention.length, on: { page: "overview" } }] : []),
    { plugin: "notes", id: "note", slot: "chat_menu", label: "Add note", on: { action: "note" } },
    ...diffContributions(),
    ...forgesContributions(),
    ...appsContributions(),
    ...connections.contributions(),
    ...settingsContributions(),
    ...workflowsContributions(),
    ...pluginsContributions(),
    ...toolsContributions(),
    ...resourcesContributions(),
    ...(custom.contributions?.() ?? []),
  ];
}

export const uiFrame = () => JSON.stringify({ type: "ui", version: 1, contributions: contributions() });

/** Each page as last sent, by `plugin/page`, with its revision. */
const held = new Map<string, { rev: number; title: string; root: string; nodes: Record<string, J> }>();
let lastContributions = "";

function build(plugin: string, page: string) {
  const built = builtPage(plugin, page);
  return built && custom.pageFilter ? custom.pageFilter(plugin, page, built) : built;
}

function builtPage(plugin: string, page: string) {
  // The diff plugin builds its pages on request.
  const world = custom.page?.(plugin, page);
  if (world) return world;
  if (plugin === "diff") return diffPage(page);
  if (plugin === "forges") return forgesPage(page);
  if (plugin === "apps") return appsPageOf(page);
  if (plugin === "resources") return resourcesPage(page);
  // The worker's own Settings page (mock/secrets.ts).
  if (plugin === "vendetta" && page === "secrets") return secretsPage();
  if (plugin === "vendetta" && page === "workflows") return workflowsPage();
  if (plugin === "vendetta" && page === "plugins") return pluginsPage();
  if (plugin === "backup" && page === "backups") return backupsPage();
  // The worker's MCP gateway pages (mock/tools.ts).
  if (plugin === "vendetta" && toolsPage(page)) return toolsPage(page);
  if (connections.owns(plugin)) return connections.page(plugin, page);
  return plugin === "dashboard" && page === "overview" && uiWorld.dashboard ? dashboardPage(overview()) : undefined;
}

const openOn = (ws: any): Set<string> => (ws.data.ui ??= new Set<string>());

/** The page now; when it changed since last sent, the patch to it, sent to every device with it open but `except`. */
function refresh(key: string, except?: any) {
  const [plugin, page] = key.split("/");
  const now = build(plugin, page);
  const before = held.get(key);
  if (!now) {
    if (!before) return undefined;
    held.delete(key);
    for (const ws of sockets) if (ws !== except && ws.data.authed && openOn(ws).has(key)) out(ws, JSON.stringify({ type: "ui_page", plugin, page, gone: true }));
    return undefined;
  }
  if (!before) {
    const fresh = { rev: 1, ...now };
    held.set(key, fresh);
    return fresh;
  }
  const set: J = {};
  for (const [k, node] of Object.entries(now.nodes)) if (JSON.stringify(before.nodes[k]) !== JSON.stringify(node)) set[k] = node;
  for (const k of Object.keys(before.nodes)) if (!(k in now.nodes)) set[k] = null;
  const changed = Object.keys(set).length || before.title !== now.title || before.root !== now.root;
  if (!changed) return before;
  const next = { rev: before.rev + 1, ...now };
  held.set(key, next);
  const patch = JSON.stringify({ type: "ui_patch", plugin, page, rev: next.rev, set, ...(before.root !== now.root ? { root: now.root } : {}), ...(before.title !== now.title ? { title: now.title } : {}) });
  for (const ws of sockets) if (ws !== except && ws.data.authed && openOn(ws).has(key)) out(ws, patch);
  return next;
}

let pending = false;
/** The world changed: open pages get their patches, and devices the contributions when they changed, a moment later as the plugin reads at most every 300 ms. */
export function worldChanged() {
  if (pending) return;
  pending = true;
  // Not `later`: a reset must not leave it pending.
  setTimeout(() => {
    pending = false;
    const open = new Set<string>();
    for (const ws of sockets) for (const key of openOn(ws)) open.add(key);
    for (const key of open) refresh(key);
    const frame = uiFrame();
    if (frame !== lastContributions) {
      lastContributions = frame;
      for (const ws of sockets) if (ws.data.authed) out(ws, frame);
    }
  }, 100);
}
emitted.add(worldChanged);
diffHooks.changed = worldChanged;
connections.hooks.changed = worldChanged;
secretsHooks.changed = worldChanged;
toolsHooks.changed = worldChanged;
resourcesHooks.changed = worldChanged;

/** The `on` a `ui_action` runs: the node's (a page's) or the contribution's, its `actions[item]`, then its `ask.choices[choice]`. */
function publishedOn(frame: J): J | undefined {
  const found = frame.page ? held.get(`${frame.plugin}/${frame.page}`)?.nodes[frame.node] : contributions().find((c) => c.plugin === frame.plugin && c.id === frame.node);
  const picked = typeof frame.item === "number" ? found?.actions?.[frame.item] : found;
  return typeof frame.choice === "number" ? picked?.ask?.choices?.[frame.choice]?.on : picked?.on;
}

/** Sent right after a snapshot or welcome. */
export function sendUi(ws: any) {
  const frame = uiFrame();
  lastContributions = frame;
  out(ws, frame);
}

export function handleUi(ws: any, frame: J): boolean {
  switch (frame.type) {
    case "ui_open": {
      const key = `${frame.plugin}/${frame.page}`;
      uiOpened.push(key);
      openOn(ws).add(key);
      const page = refresh(key, ws);
      out(ws, JSON.stringify(page ? { type: "ui_page", request: frame.request, plugin: frame.plugin, page: frame.page, ...page } : { type: "ui_page", request: frame.request, plugin: frame.plugin, page: frame.page, gone: true }));
      return true;
    }
    case "ui_close":
      openOn(ws).delete(`${frame.plugin}/${frame.page}`);
      return true;
    case "ui_keys":
      uiKeys.push(frame.taken);
      return true;
    case "ui_action": {
      uiActions.push({ plugin: frame.plugin, page: frame.page, node: frame.node, ...(frame.item !== undefined ? { item: frame.item } : {}), ...(frame.choice !== undefined ? { choice: frame.choice } : {}), context: frame.context });
      if (frame.plugin === "diff") {
        out(ws, JSON.stringify({ type: "ui_action_result", request: frame.request, ...diffAction(frame) }));
        return true;
      }
      if (frame.plugin === "forges") {
        out(ws, JSON.stringify({ type: "ui_action_result", request: frame.request, ...forgesAction(frame) }));
        return true;
      }
      if (frame.plugin === "apps") {
        const on = publishedOn(frame);
        const body = typeof on?.action === "string" ? appsAction(on, frame.context ?? {}) : { ok: false, message: "No such action" };
        setTimeout(() => {
          out(ws, JSON.stringify({ type: "ui_action_result", request: frame.request, ...body }));
          worldChanged();
        }, 100);
        return true;
      }
      if (frame.plugin === "vendetta" && toolsPage(frame.page)) {
        const on = publishedOn(frame);
        const reply = (body: J) => out(ws, JSON.stringify({ type: "ui_action_result", request: frame.request, ...body }));
        if (typeof on?.action !== "string") return reply({ ok: false, message: "No such action" }), true;
        const body = toolsAct(frame.page, on.action, on.args ?? {}, frame.context ?? {});
        setTimeout(() => reply(body), 100);
        return true;
      }
      if (frame.plugin === "vendetta" && frame.page === "plugins") {
        const on = publishedOn(frame);
        const reply = (body: J) => out(ws, JSON.stringify({ type: "ui_action_result", request: frame.request, ...body }));
        if (typeof on?.action !== "string") return reply({ ok: false, message: "No such action" }), true;
        const body = pluginsAct(on.action, on.args ?? {}, frame.context ?? {});
        setTimeout(() => reply(body), 100);
        return true;
      }
      if (frame.plugin === "vendetta" && frame.page === "workflows") {
        const on = publishedOn(frame);
        const reply = (body: J) => out(ws, JSON.stringify({ type: "ui_action_result", request: frame.request, ...body }));
        if (typeof on?.action !== "string") return reply({ ok: false, message: "No such action" }), true;
        const body = workflowsAct(on.action, on.args ?? {}, frame.context ?? {});
        setTimeout(() => reply(body), 100);
        return true;
      }
      if (frame.plugin === "vendetta" && frame.page === "secrets") {
        const on = publishedOn(frame);
        const reply = (body: J) => out(ws, JSON.stringify({ type: "ui_action_result", request: frame.request, ...body }));
        if (typeof on?.action !== "string") return reply({ ok: false, message: "No such action" }), true;
        const body = secretsAct(on.action, on.args ?? {});
        setTimeout(() => reply(body), 100);
        return true;
      }
      if (connections.owns(frame.plugin)) {
        const on = publishedOn(frame);
        const reply = (body: J) => out(ws, JSON.stringify({ type: "ui_action_result", request: frame.request, ...body }));
        if (typeof on?.action !== "string") return reply({ ok: false, message: "No such action" }), true;
        void Promise.resolve(connections.act(frame.plugin, frame.page, on.action, on.args ?? {}, frame.context ?? {})).then((body) => setTimeout(() => reply(body), 100));
        return true;
      }
      if (frame.plugin === "backup") {
        out(ws, JSON.stringify({ type: "ui_action_result", request: frame.request, ok: true, notice: "Saved" }));
        return true;
      }
      const known = frame.plugin === "notes" && frame.node === "note";
      if (known && typeof frame.context?.topic === "string" && !topics[frame.context.topic]) {
        out(ws, JSON.stringify({ type: "ui_action_result", request: frame.request, ok: false, message: "That chat is not yours" }));
        return true;
      }
      out(ws, JSON.stringify(known ? { type: "ui_action_result", request: frame.request, ok: true, notice: "Noted" } : { type: "ui_action_result", request: frame.request, ok: false, message: "No such action" }));
      return true;
    }
    default:
      return false;
  }
}

/** Test switches: `/ui?dashboard=off|on`, `/ui?extra=1[&required=1]`, `/ui?replaced=1|0`, `/forges?problem=1|0`, `/resources?on=1&variant=…&move=0` (mock/resources.ts), and `/ui-actions` lists the actions taken. */
export function uiRoute(url: URL): Response | undefined {
  if (url.pathname === "/ui-actions") return Response.json(uiActions);
  if (url.pathname === "/ui-opened") return Response.json(uiOpened);
  if (url.pathname === "/ui-keys") return Response.json(uiKeys);
  const tools = toolsRoute(url);
  if (tools) return tools;
  const secrets = secretsRoute(url);
  if (secrets) return secrets;
  const plugins = pluginsRoute(url);
  if (plugins) {
    worldChanged();
    return plugins;
  }
  const workflows = workflowsRoute(url);
  if (workflows) {
    worldChanged();
    return workflows;
  }
  const diff = diffRoute(url);
  if (diff) return diff;
  if (resourcesRoute(url)) {
    worldChanged();
    return new Response("ok");
  }
  if (forgesRoute(url)) {
    worldChanged();
    return new Response("ok");
  }
  if (url.pathname !== "/ui") return undefined;
  const dashboard = url.searchParams.get("dashboard");
  if (dashboard) uiWorld.dashboard = dashboard !== "off";
  if (url.searchParams.has("extra")) uiWorld.extra = { required: url.searchParams.has("required") };
  const replaced = url.searchParams.get("replaced");
  if (replaced) {
    // The Overview's notice and the banner every screen shows, as the dashboard and the app plugin send them.
    uiWorld.replaced = replaced === "1";
    if (uiWorld.replaced) features.worker_outdated = true;
    else delete features.worker_outdated;
    emit({ type: "features", features });
  }
  worldChanged();
  return new Response("ok");
}
