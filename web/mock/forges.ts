// The mock's `forges` plugin: issues and pull requests as plugins/forges builds
// them (docs/dev/forges.md, "Page `forges`"): the Issues page from sample items
// on git.example.dev, and each item's page on request, with New agent, Send to
// agent, Copy link, and Open, then its description and latest comments.

import { type J, now } from "./base";

const HOST = "git.example.dev";
const ACCOUNT = "me";
const hour = 3_600_000;
const day = 24 * hour;

type Kind = "issue" | "pull";
type State = "open" | "closed" | "merged";

interface Item {
  path: string;
  number: number;
  kind: Kind;
  state: State;
  title: string;
  author: string;
  assignees: string[];
  labels: string[];
  ago: number;
  draft?: boolean;
}

/** Each repo's project, as its folder's remote names it; `me/notes` is read from `repos` alone. */
const PROJECTS: Record<string, string> = { "me/vendetta": "vendetta", "me/peak-coach": "peak-coach", "me/homelab": "homelab" };

const ITEMS: Item[] = [
  { path: "me/vendetta", number: 412, kind: "issue", state: "open", title: "Composer loses the draft when the link drops mid-send", author: "ana", assignees: ["me"], labels: ["bug", "web"], ago: 0.4 * hour },
  { path: "me/vendetta", number: 415, kind: "pull", state: "open", title: "Retry uploads on a dropped link", author: "me", assignees: [], labels: ["media"], ago: 1.2 * hour },
  { path: "me/peak-coach", number: 38, kind: "issue", state: "open", title: "Rest timer keeps running after the training ends", author: "bo", assignees: [], labels: ["bug"], ago: 3 * hour },
  { path: "me/homelab", number: 97, kind: "pull", state: "open", title: "Move backups to the new NAS", author: "me", assignees: [], labels: [], ago: 5 * hour, draft: true },
  { path: "me/vendetta", number: 409, kind: "issue", state: "open", title: "Dark mode colours in the sidebar", author: "cy", assignees: [], labels: ["design"], ago: 9 * hour },
  { path: "me/notes", number: 7, kind: "issue", state: "open", title: "Index the kernel notes by subsystem", author: "me", assignees: [], labels: [], ago: 26 * hour },
  { path: "me/peak-coach", number: 41, kind: "pull", state: "open", title: "Log sets with a single tap", author: "ana", assignees: ["me"], labels: ["ux"], ago: 2 * day },
  { path: "me/vendetta", number: 401, kind: "pull", state: "merged", title: "Faster startup when many chats are kept", author: "me", assignees: [], labels: ["perf"], ago: 3 * day },
  { path: "me/homelab", number: 92, kind: "issue", state: "closed", title: "Grafana loses its datasource after a reboot", author: "bo", assignees: ["me"], labels: [], ago: 6 * day },
  { path: "me/peak-coach", number: 35, kind: "issue", state: "closed", title: "Typo in the README", author: "cy", assignees: [], labels: ["docs"], ago: 12 * day },
];

/** Items' descriptions and comments ("Item detail"); an item without one has neither. */
const DETAILS: Record<string, { body: string; comments: { author: string; ago: number; text: string }[]; count?: number }> = {
  "me/vendetta#412": {
    body: "When the link drops while a message is sending, the composer comes back empty.\n\nSteps:\n1. Type a long message\n2. Turn on airplane mode and press Send\n3. Turn it off again\n\nThe log shows:\n```\nsend failed: connection reset\n```",
    comments: [
      { author: "bo", ago: 0.3 * hour, text: "Same on the iPhone app. The draft is gone after the reconnect." },
      { author: "me", ago: 0.1 * hour, text: "Keeping the draft until the server acks it.\nWill open a PR today." },
    ],
    count: 5,
  },
  "me/vendetta#415": { body: "Uploads now retry three times with a backoff.\n\nCloses #398.", comments: [] },
};

/** What tests switch: a host that failed, shown as a notice. */
export const forgesWorld = { problem: false };

export function resetForges() {
  forgesWorld.problem = false;
}

// A Forgejo host: pulls are "PR #N", as issues are "#N".
const reference = (i: Item) => `#${i.number}`;
const kindWord = (i: Item) => (i.kind === "issue" ? "Issue" : "PR");
const key = (i: Item) => `${HOST}/${i.path}:${i.kind}:${i.number}`;
const url = (i: Item) => `https://${HOST}/${i.path}/${i.kind === "issue" ? "issues" : "pulls"}/${i.number}`;
const stateLabel = (s: State) => ({ open: "Open", closed: "Closed", merged: "Merged" })[s];
const draftOf = (i: Item) => `${kindWord(i)} ${reference(i)} in ${i.path}: ${i.title}\n${url(i)}\n\n`;
const mine = (i: Item) => [...(i.assignees.includes(ACCOUNT) ? ["assigned"] : []), ...(i.author === ACCOUNT ? ["authored"] : [])];

/** An item's page id: `item-` and a hash of its key (FNV-1a, 32 bits here). */
export function itemPage(i: Item): string {
  let hash = 0x811c9dc5;
  for (const c of key(i)) hash = Math.imul(hash ^ c.charCodeAt(0), 0x01000193) >>> 0;
  return `item-${hash.toString(16).padStart(8, "0")}`;
}

function row(i: Item): J {
  const project = PROJECTS[i.path];
  const spans: J[] = [{ text: kindWord(i), tone: "accent" }];
  if (i.draft) spans.push({ text: "Draft", faint: true });
  if (i.state !== "open") spans.push({ text: stateLabel(i.state), tone: "muted" });
  spans.push({ text: i.author, faint: true }, { time: now - i.ago, style: "age" });
  return {
    kind: "row",
    kicker: `${i.path} ${reference(i)}`,
    title: i.title,
    spans,
    search: [i.title, i.path, reference(i), i.author],
    on: { page: itemPage(i) },
    facets: { kind: [i.kind], state: [i.state], mine: mine(i), ...(project ? { project: [project] } : {}) },
    ...(project ? { project: { name: project } } : {}),
    ...(i.state !== "open" ? { tone: "muted" } : {}),
    actions: [
      { label: "New agent", icon: { symbol: "plus" }, on: newAgentOn(i), aria: `New agent for ${kindWord(i)} ${reference(i)}` },
      { label: "Send to agent", on: { navigate: { forward: { draft: draftOf(i) } } }, aria: `Send ${kindWord(i)} ${reference(i)} to an agent` },
      { label: "Copy link", on: { copy: url(i) }, aria: `Copy the link to ${kindWord(i)} ${reference(i)}` },
    ],
  };
}

const newAgentOn = (i: Item): J => {
  const project = PROJECTS[i.path];
  return { navigate: { new_agent: { draft: draftOf(i), ...(project ? { project } : {}) } } };
};

/** The open items that are the owner's: the nav's badge. */
export function forgesBadge(): number {
  return ITEMS.filter((i) => i.state === "open" && mine(i).length).length;
}

export function forgesContributions(): J[] {
  return [{ plugin: "forges", id: "forges", slot: "nav", label: "Issues", icon: { symbol: "list" }, badge: forgesBadge(), order: 20, on: { page: "forges" } }];
}

function listPage(): { title: string; root: string; nodes: Record<string, J> } {
  const nodes: Record<string, J> = {};
  const items = [...ITEMS].sort((a, b) => a.ago - b.ago);
  const open: string[] = [];
  const closed: string[] = [];
  for (const i of items) {
    const k = `item:${key(i)}`;
    nodes[k] = row(i);
    (i.state === "open" ? open : closed).push(k);
  }
  const projects = [...new Set(items.map((i) => PROJECTS[i.path]).filter(Boolean))].sort();
  const yours = forgesBadge();
  nodes.top = { kind: "stack", axis: "column", children: ["head", "filters", "notices", "open", "closed"] };
  nodes.head = { kind: "header", title: "Issues and pull requests", subtitle: open.length ? `${open.length} open${yours ? ` · ${yours} yours` : ""}` : "Nothing open", search: true, search_label: "Search issues and pull requests", trailing: ["refresh"] };
  nodes.refresh = { kind: "button", label: "Refresh", style: "ghost", on: { action: "refresh" } };
  nodes.filters = {
    kind: "filter_bar",
    facets: [
      { id: "project", label: "Project", style: "chips", options: projects.map((p) => ({ value: p, label: p, project: { name: p } })) },
      { id: "kind", label: "Kind", style: "chips", options: [{ value: "issue", label: "Issues" }, { value: "pull", label: "Pull requests" }] },
      { id: "state", label: "State", style: "chips", options: [{ value: "open", label: "Open" }, { value: "closed", label: "Closed" }, { value: "merged", label: "Merged" }] },
      { id: "mine", label: "Role", style: "chips", options: [{ value: "assigned", label: "Assigned to me" }, { value: "authored", label: "Opened by me" }] },
    ],
  };
  const notices: string[] = [];
  if (forgesWorld.problem) {
    nodes["notice:0"] = { kind: "notice", kicker: "gitlab.com", text: "The token was refused; check it in the forges config", tone: "alarm", on: { navigate: { settings: {} } } };
    notices.push("notice:0");
  }
  nodes.notices = { kind: "list", style: "notices", children: notices };
  nodes.open = { kind: "list", title: "Open", empty: "Nothing open in your projects' repositories", children: open };
  nodes.closed = { kind: "list", title: "Closed in the last 30 days", children: closed };
  return { title: "Issues", root: "top", nodes };
}

function itemPageOf(i: Item): { title: string; root: string; nodes: Record<string, J> } {
  const project = PROJECTS[i.path];
  const meta = [`Opened by ${i.author}`, ...(i.assignees.length ? [`assigned to ${i.assignees.join(", ")}`] : []), ...(i.labels.length ? [i.labels.join(", ")] : [])];
  const draft = draftOf(i);
  return {
    title: `${kindWord(i)} ${reference(i)}`,
    root: "top",
    nodes: {
      top: { kind: "stack", axis: "column", children: ["head", "meta", "actions", "body", "comments"] },
      head: { kind: "header", title: i.title, subtitle: `${kindWord(i)} ${reference(i)} in ${i.path} · ${stateLabel(i.state)}` },
      meta: { kind: "text", style: "caption", text: meta.join(" · ") },
      actions: { kind: "stack", axis: "row", children: ["new", "forward", "copy", "open"] },
      new: { kind: "button", label: "New agent", icon: { symbol: "plus" }, style: "primary", on: newAgentOn(i) },
      forward: { kind: "button", label: "Send to agent", style: "secondary", on: { navigate: { forward: { draft } } } },
      copy: { kind: "button", label: "Copy link", style: "ghost", on: { copy: url(i) } },
      open: { kind: "button", label: "Open", style: "ghost", on: { url: url(i) } },
      ...detailNodes(i),
    },
  };
}

/** One `text` node a line, blank lines dropped, a code fence's lines `mono`, as the plugin's `lines`. */
function lines(nodes: Record<string, J>, prefix: string, text: string): string[] {
  const keys: string[] = [];
  let fenced = false;
  for (const line of text.split("\n")) {
    if (line.trimStart().startsWith("```")) {
      fenced = !fenced;
      continue;
    }
    if (!line.trim()) continue;
    const k = `${prefix}:${keys.length}`;
    nodes[k] = { kind: "text", style: fenced ? "mono" : "body", text: line };
    keys.push(k);
  }
  return keys;
}

/** The description and comments sections, appended to `top`'s children by `itemPageOf`. */
function detailNodes(i: Item): Record<string, J> {
  const detail = DETAILS[`${i.path}${reference(i)}`] ?? { body: "", comments: [] };
  const nodes: Record<string, J> = {};
  let body = lines(nodes, "body", detail.body);
  if (!body.length) {
    nodes["body:none"] = { kind: "text", style: "caption", text: "No description" };
    body = ["body:none"];
  }
  nodes.body = { kind: "section", title: "Description", children: body };
  const children: string[] = [];
  const count = detail.count ?? detail.comments.length;
  if (!detail.comments.length) {
    nodes["comments:none"] = { kind: "text", style: "caption", text: "No comments" };
    children.push("comments:none");
  } else if (count > detail.comments.length) {
    nodes["comments:more"] = { kind: "text", style: "caption", text: `The latest ${detail.comments.length} of ${count}` };
    children.push("comments:more");
  }
  detail.comments.forEach((c, n) => {
    const k = `c:${n}`;
    nodes[`${k}:by`] = { kind: "row", title: c.author, spans: [{ time: now - c.ago, style: "age" }] };
    nodes[k] = { kind: "stack", axis: "column", children: [`${k}:by`, ...lines(nodes, k, c.text)] };
    children.push(k);
  });
  nodes.comments = { kind: "section", title: "Comments", children };
  return nodes;
}

/** A page of the plugin's: the list, or an item's, built on request. */
export function forgesPage(page: string): { title: string; root: string; nodes: Record<string, J> } | undefined {
  if (page === "forges") return listPage();
  const item = ITEMS.find((i) => itemPage(i) === page);
  return item ? itemPageOf(item) : undefined;
}

/** `ui_action`: Refresh. */
export function forgesAction(frame: J): J {
  if (frame.page === "forges" && frame.node === "refresh") return { ok: true, notice: "Refreshing" };
  return { ok: false, message: "No such action" };
}

/** `/forges?problem=1|0` shows or clears a failed host's notice. */
export function forgesRoute(url: URL): boolean {
  if (url.pathname !== "/forges") return false;
  const problem = url.searchParams.get("problem");
  if (problem !== null) forgesWorld.problem = problem === "1";
  return true;
}
