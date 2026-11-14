// The mock's `diff` plugin: agents' changes as plugin pages built on request
// (docs/dev/plugin-ui.md), the Changes nav and chat menu items, and the owner's
// page marks sent to a change's chat, echoed as the server does and drawn back
// on the page as threads.
import { type J, minute, now } from "./base";
import { emit, later, out } from "./engine";
import { add, topics } from "./world";

type Line = [" " | "+" | "-", string];
interface Hunk {
  header?: string;
  old_start: number;
  new_start: number;
  lines: Line[];
}
interface File {
  path: string;
  old_path?: string;
  status: "added" | "modified" | "deleted" | "renamed" | "binary";
  reason?: "lockfile" | "generated" | "large" | "binary";
  hunks: Hunk[];
  /** A binary's stats, as git counts them. */
  stats?: [number, number];
}
interface Thread {
  file: number;
  /** A hunk node's key, or none for the file itself. */
  node?: string;
  line?: number;
  number?: number;
  state: "open" | "addressed" | "outdated";
  kicker?: string;
  items: { who: "owner" | "agent"; text: string; time?: number }[];
}
interface Change {
  id: string;
  title: string;
  project: string;
  branch: string;
  base: string;
  topic: string;
  state: "open" | "merged" | "closed";
  updated: number;
  remote: string;
  pr?: number;
  revisions: { n: number; commits: { sha: string; subject: string; time: number }[]; files: File[] }[];
  threads: Thread[];
}

const h = (header: string | undefined, old_start: number, new_start: number, text: string): Hunk => ({
  ...(header ? { header } : {}),
  old_start,
  new_start,
  lines: text
    .replace(/^\n/, "")
    .replace(/\n$/, "")
    .split("\n")
    .map((l) => [(l[0] === "+" || l[0] === "-" ? l[0] : " ") as Line[0], l.slice(1)]),
});

const LINK_RS_1 = h(
  "@@ -40,12 +40,21 @@ impl Link {",
  40,
  40,
  `
 impl Link {
     /// Connects, and on a drop connects again after a pause.
-    pub async fn run(&mut self) -> Result<()> {
-        let wait = Duration::from_millis(250);
+    pub async fn run(&mut self, retry: &Retry) -> Result<()> {
+        let mut backoff = retry.backoff();
         loop {
             match self.connect().await {
-                Ok(conn) => self.serve(conn).await?,
-                Err(err) => warn!("link: {err}"),
+                Ok(conn) => {
+                    backoff.reset();
+                    self.serve(conn).await?;
+                }
+                Err(err) => warn!("link: {err}; retrying in {:?}", backoff.peek()),
             }
-            sleep(wait).await;
+            sleep(backoff.next()).await;
         }
     }
`,
);
// The same hunk's rest, as a plugin splits a long one: no header, numbers on from the part before.
const LINK_RS_1B = h(
  undefined,
  0,
  0,
  `

+    /// The longest pause between attempts, from \`[app] retry_max_ms\`.
+    pub fn retry_cap(config: &Config) -> Duration {
+        Duration::from_millis(config.app.retry_max_ms.unwrap_or(30_000))
+    }
+
     fn connect(&self) -> impl Future<Output = Result<Conn>> + '_ {
`,
);
const LINK_RS_2 = h(
  "@@ -118,7 +134,9 @@ mod tests {",
  118,
  134,
  `
     #[tokio::test]
     async fn reconnects_after_a_drop() {
         let (link, server) = fixture().await;
-        server.drop_next(1);
+        server.drop_next(3);
+        let retry = Retry::fast();
+        tokio::spawn(async move { link.run(&retry).await });
         assert!(server.connected_within(Duration::from_secs(2)).await);
     }
 }
`,
);
const SESSION_TS = h(
  "@@ -88,12 +88,16 @@ export class Session {",
  88,
  88,
  `
   private reconnect() {
     if (this.closed) return;
-    setTimeout(() => this.open(), 1000);
+    const wait = this.backoff.next();
+    this.emit({ kind: "waiting", until: Date.now() + wait });
+    this.timer = setTimeout(() => this.open(), wait);
   }

   private opened() {
-    this.attempts = 0;
+    this.backoff.reset();
+    clearTimeout(this.timer);
     this.emit({ kind: "online" });
   }
`,
);
const BACKOFF_TS = h(
  "@@ -1,15 +1,16 @@",
  1,
  1,
  `
-// Retries with a fixed pause.
-export class Retry {
+// Exponential backoff with full jitter, capped.
+export class Backoff {
   private attempt = 0;
-  constructor(private readonly pause = 1000) {}
+  constructor(private readonly base = 250, private readonly cap = 30_000) {}

   next(): number {
-    return this.pause;
+    const ceiling = Math.min(this.cap, this.base * 2 ** this.attempt++);
+    return Math.round(Math.random() * ceiling);
   }

   reset() {
     this.attempt = 0;
   }
 }
`,
);
const CARGO_LOCK = h(
  "@@ -88,6 +88,15 @@ dependencies = [",
  88,
  88,
  `
  "tokio",
 ]

+[[package]]
+name = "backon"
+version = "1.6.0"
+source = "registry+https://github.com/rust-lang/crates.io-index"
+checksum = "592277618714fbcecda9a02ba7a8781f319d26532a88553bbacc77ba5d2b3a8d"
+dependencies = [
+ "fastrand",
+]
+
 [[package]]
 name = "base64"
 version = "0.22.1"
`,
);
const PROTOCOL_MD = h(
  "@@ -31,6 +31,9 @@ The app keeps one WebSocket open.",
  31,
  31,
  `
 A dropped connection is opened again by the client, never by the server.
+It waits between attempts: 250 ms, doubling each time up to
+\`[app] retry_max_ms\` (30 s), each wait a random share of that, so
+devices that dropped together do not return together.

 ## Authentication

`,
);

const SHA = (s: string) => s.padEnd(40, "0");

function changes(): Change[] {
  return [
    {
      id: "c7f3a",
      title: "Reconnect the app link with backoff",
      project: "muxscope",
      branch: "link-backoff",
      base: "main",
      topic: "t1",
      state: "open",
      updated: now - 12 * minute,
      remote: "https://forge.example/acme/muxscope",
      pr: 412,
      revisions: [
        {
          n: 1,
          commits: [{ sha: SHA("9e14b07"), subject: "Link: retry with a growing pause", time: now - 190 * minute }],
          files: [{ path: "plugins/messaging/src/link.rs", status: "modified", hunks: [LINK_RS_1] }],
        },
        {
          n: 2,
          commits: [
            { sha: SHA("3f2a1c9"), subject: "Link: retry with exponential backoff and jitter", time: now - 95 * minute },
            { sha: SHA("8b0d442"), subject: "Web: the session waits as the link does", time: now - 40 * minute },
            { sha: SHA("c51e7a0"), subject: "Docs: the retry cap", time: now - 12 * minute },
          ],
          files: [
            { path: "plugins/messaging/src/link.rs", status: "modified", hunks: [LINK_RS_1, LINK_RS_1B, LINK_RS_2] },
            { path: "web/src/model/session.ts", status: "modified", hunks: [SESSION_TS] },
            { path: "web/src/model/backoff.ts", old_path: "web/src/model/retry.ts", status: "renamed", hunks: [BACKOFF_TS] },
            { path: "Cargo.lock", status: "modified", reason: "lockfile", hunks: [CARGO_LOCK] },
            { path: "web/public/offline.png", status: "binary", reason: "binary", hunks: [], stats: [0, 0] },
            { path: "docs/app-protocol.md", status: "modified", hunks: [PROTOCOL_MD] },
          ],
        },
      ],
      threads: [
        {
          file: 0,
          node: "h:0:0",
          line: 5,
          number: 1,
          state: "open",
          items: [
            { who: "owner", text: "Take the cap from the config instead of a constant.", time: now - 30 * minute },
            { who: "agent", text: "Moving it to [app] retry_max_ms, default 30 s, in the next commit.", time: now - 25 * minute },
          ],
        },
        {
          file: 1,
          node: "h:1:0",
          line: 2,
          number: 2,
          state: "outdated",
          kicker: "on r1",
          items: [
            { who: "owner", text: "Why a fixed second here?", time: now - 150 * minute },
            { who: "agent", text: "It matched the old poll; r2 uses the backoff.", time: now - 140 * minute },
          ],
        },
      ],
    },
    {
      id: "c91be",
      title: "Keep the HUD card on screen after a resize",
      project: "muxscope",
      branch: "hud-resize",
      base: "main",
      topic: "t2",
      state: "open",
      updated: now - 55 * minute,
      remote: "https://forge.example/acme/muxscope",
      revisions: [
        {
          n: 1,
          commits: [{ sha: SHA("51c0d2e"), subject: "HUD: clamp the card to the monitor after a resize", time: now - 55 * minute }],
          files: [
            {
              path: "plugins/hud/src/layout.rs",
              status: "modified",
              hunks: [
                h(
                  "@@ -61,7 +61,9 @@ pub fn place(card: Size, monitor: Rect) -> Point {",
                  61,
                  61,
                  `
     let x = monitor.right() - card.w - MARGIN;
     let y = monitor.top() + MARGIN;
-    Point { x, y }
+    let x = x.clamp(monitor.left(), monitor.right() - card.w);
+    let y = y.clamp(monitor.top(), monitor.bottom() - card.h);
+    Point { x, y }
 }
`,
                ),
              ],
            },
          ],
        },
      ],
      threads: [],
    },
    {
      id: "c4d20",
      title: "Shorter shipping note at checkout",
      project: "acme-art.shop",
      branch: "checkout-copy",
      base: "main",
      topic: "t4",
      state: "merged",
      updated: now - 26 * 60 * minute,
      remote: "https://forge.example/acme/shop",
      revisions: [
        {
          n: 1,
          commits: [{ sha: SHA("e0a7731"), subject: "Checkout: one line for shipping", time: now - 27 * 60 * minute }],
          files: [
            {
              path: "src/components/Checkout.tsx",
              status: "modified",
              hunks: [
                h(
                  "@@ -24,6 +24,4 @@ export function Checkout() {",
                  24,
                  24,
                  `
       <h2>Shipping</h2>
-      <p>Orders ship within two business days from our studio in Leipzig.</p>
-      <p>You will get a tracking number by email once your order leaves us.</p>
+      <p>Ships in 2 business days, tracked.</p>
       <Total />
`,
                ),
              ],
            },
          ],
        },
      ],
      threads: [],
    },
    {
      id: "cb812",
      title: "Invoice totals in minor units",
      project: "billing",
      branch: "minor-units",
      base: "main",
      topic: "t17",
      state: "closed",
      updated: now - 3 * 24 * 60 * minute,
      remote: "https://forge.example/acme/billing",
      revisions: [
        {
          n: 1,
          commits: [
            { sha: SHA("7d3e9f1"), subject: "Invoice: store totals as cents", time: now - 4 * 24 * 60 * minute },
            { sha: SHA("a40be66"), subject: "Invoice: migrate stored totals", time: now - 3 * 24 * 60 * minute },
          ],
          files: [
            {
              path: "src/invoice.rs",
              status: "modified",
              hunks: [
                h(
                  "@@ -12,7 +12,7 @@ pub struct Invoice {",
                  12,
                  12,
                  `
     pub id: InvoiceId,
     pub customer: CustomerId,
-    pub total: f64,
+    pub total_minor: i64,
     pub currency: Currency,
 }
`,
                ),
              ],
            },
          ],
        },
      ],
      threads: [],
    },
    {
      id: "c0e55",
      title: "Ledger test fixtures from one builder",
      project: "billing",
      branch: "ledger-fixtures",
      base: "main",
      topic: "t18",
      state: "open",
      updated: now - 5 * 60 * minute,
      remote: "https://forge.example/acme/billing",
      revisions: [
        {
          n: 1,
          commits: [
            { sha: SHA("f2c8a10"), subject: "Tests: a ledger builder", time: now - 6 * 60 * minute },
            { sha: SHA("0b91d47"), subject: "Tests: the ledger tests use the builder", time: now - 5 * 60 * minute },
          ],
          files: [
            {
              path: "tests/support/ledger.rs",
              status: "added",
              hunks: [
                h(
                  "@@ -0,0 +1,8 @@",
                  0,
                  1,
                  `
+pub struct LedgerBuilder {
+    entries: Vec<Entry>,
+}
+
+impl LedgerBuilder {
+    pub fn new() -> Self { Self { entries: Vec::new() } }
+    pub fn credit(mut self, cents: i64) -> Self { self.entries.push(Entry::credit(cents)); self }
+}
`,
                ),
              ],
            },
          ],
        },
      ],
      threads: [
        {
          file: 0,
          node: "h:0:0",
          line: 5,
          number: 1,
          state: "open",
          items: [{ who: "owner", text: "Add debit() too, so the tests can say both sides.", time: now - 4 * 60 * minute }],
        },
      ],
    },
  ];
}

/** What tests switch and read: the changes, and every page-mark send the mock took. */
let world = changes();
export const pageMarkSends: J[] = [];
/** Called when a page changed, so open pages get their patches: set by ui.ts. */
export const diffHooks = { changed: () => {} };

export function resetDiff() {
  world = changes();
  pageMarkSends.length = 0;
}

const AGE = (ms: number) => ({ time: ms, style: "age" });
const STATE_TONE = { open: "ok", merged: "ok", closed: "muted" } as const;
const openComments = (c: Change) => c.threads.filter((t) => t.state === "open").length;
const titleOf = (topic: string) => topics[topic]?.title ?? topic;
const plural = (n: number, one: string, many = `${one}s`) => `${n} ${n === 1 ? one : many}`;
const latest = (c: Change) => c.revisions.at(-1)!;
const counts = (f: File): [number, number] => f.stats ?? [f.hunks.flatMap((x) => x.lines).filter(([op]) => op === "+").length, f.hunks.flatMap((x) => x.lines).filter(([op]) => op === "-").length];

/** The nav badge: changes with open comments. */
export const changesBadge = () => world.filter((c) => c.state === "open" && openComments(c) > 0).length;

function changeRow(c: Change): J {
  const files = latest(c).files;
  const add = files.reduce((n, f) => n + counts(f)[0], 0);
  const del = files.reduce((n, f) => n + counts(f)[1], 0);
  const open = openComments(c);
  return {
    kind: "row",
    kicker: `${c.project} / ${c.branch}`,
    title: c.title,
    project: { name: c.project },
    spans: [
      { text: c.state, tone: STATE_TONE[c.state] },
      { text: plural(latest(c).commits.length, "commit"), faint: true },
      { text: `+${add}`, mono: true, tone: "ok" },
      { text: `−${del}`, mono: true, tone: "alarm" },
      ...(open ? [{ text: plural(open, "comment"), tone: "ask" }] : []),
      AGE(c.updated),
    ],
    facets: { project: [c.project], agent: [c.topic], state: [c.state] },
    search: [c.title, c.branch, c.project, titleOf(c.topic)],
    on: { page: `change-${c.id}` },
  };
}

function listPage(): J {
  const sorted = [...world].sort((a, b) => b.updated - a.updated);
  const nodes: Record<string, J> = {};
  for (const c of sorted) nodes[`row:${c.id}`] = changeRow(c);
  const projects = [...new Set(sorted.map((c) => c.project))].sort();
  const agents = [...new Set(sorted.map((c) => c.topic))];
  const open = changesBadge();
  nodes.top = { kind: "stack", children: ["head", "filters", "rows"] };
  nodes.head = { kind: "header", title: "Changes", subtitle: `${plural(sorted.length, "change")} · ${open} with open comments`, search: true, search_label: "Search changes" };
  nodes.filters = {
    kind: "filter_bar",
    facets: [
      { id: "project", label: "Project", style: "chips", options: projects.map((p) => ({ value: p, label: p, project: { name: p } })) },
      { id: "agent", label: "Agent", style: "menu", icon: { symbol: "person" }, options: agents.map((t) => ({ value: t, label: titleOf(t) })) },
      { id: "state", label: "State", style: "chips", options: ["open", "merged", "closed"].map((s) => ({ value: s, label: s[0].toUpperCase() + s.slice(1) })) },
    ],
  };
  nodes.rows = { kind: "list", empty: "No changes match", children: sorted.map((c) => `row:${c.id}`) };
  return { title: "Changes", root: "top", nodes };
}

function agentPage(topic: string): J | undefined {
  if (!topics[topic]) return undefined;
  const mine = world.filter((c) => c.topic === topic).sort((a, b) => Number(b.state === "open") - Number(a.state === "open") || b.updated - a.updated);
  const nodes: Record<string, J> = {};
  for (const c of mine) nodes[`row:${c.id}`] = changeRow(c);
  nodes.top = { kind: "stack", children: ["head", "rows"] };
  nodes.head = { kind: "header", title: "Changes", subtitle: titleOf(topic) };
  nodes.rows = mine.length ? { kind: "list", children: mine.map((c) => `row:${c.id}`) } : { kind: "empty", title: "No changes yet", text: "This agent has opened none." };
  return { title: `Changes · ${titleOf(topic)}`, root: "top", nodes };
}

/** Each line's label, as a mark words it: `new N`, or `old N` for a removed line. */
function labels(hunk: Hunk): string[] {
  let old = hunk.old_start;
  let now = hunk.new_start;
  return hunk.lines.map(([op]) => {
    if (op === "-") return `old ${old++}`;
    if (op === " ") old++;
    return `new ${now++}`;
  });
}

function changePage(c: Change, n?: number): J | undefined {
  const rev = n === undefined ? latest(c) : c.revisions.find((r) => r.n === n);
  if (!rev) return undefined;
  const frozen = n !== undefined;
  const page = frozen ? `change-${c.id}-r${rev.n}` : `change-${c.id}`;
  const item = (path: string) => `change ${c.id} r${rev.n} · ${path}`;
  const nodes: Record<string, J> = {};
  const head = rev.commits.at(-1)!;
  nodes.top = { kind: "stack", chat: c.topic, children: ["head", "links", "revs", "commits", "files"] };
  nodes.head = { kind: "header", title: c.title, subtitle: `${c.branch} → ${c.base} · ${c.state}${frozen ? ` · r${rev.n}` : ""}` };
  const links: string[] = [];
  if (c.pr) {
    nodes["link:pr"] = { kind: "button", label: `Pull request #${c.pr}`, icon: { symbol: "git" }, style: "secondary", on: { url: `${c.remote}/pulls/${c.pr}` } };
    links.push("link:pr");
  }
  nodes["link:commit"] = { kind: "button", label: `Commit ${head.sha.slice(0, 7)}`, icon: { symbol: "code" }, style: "ghost", on: { url: `${c.remote}/commit/${head.sha}` } };
  nodes["link:chat"] = { kind: "button", label: "Open chat", icon: { symbol: "list" }, style: "ghost", on: { navigate: { chat: { topic: c.topic } } } };
  links.push("link:commit", "link:chat");
  nodes.links = { kind: "stack", axis: "row", children: links };
  nodes.revs = { kind: "list", title: "Revisions", children: [...c.revisions].reverse().map((r) => `rev:${r.n}`) };
  for (const r of c.revisions) {
    const showing = r.n === rev.n;
    nodes[`rev:${r.n}`] = {
      kind: "row",
      title: `r${r.n} · ${plural(r.commits.length, "commit")}${r.n === latest(c).n ? ", latest" : ""}`,
      spans: [...(showing ? [{ text: "Showing", tone: "accent" }] : []), { text: r.commits.at(-1)!.sha.slice(0, 7), mono: true, faint: true }, AGE(r.commits.at(-1)!.time)],
      ...(showing ? {} : { on: { page: r.n === latest(c).n ? `change-${c.id}` : `change-${c.id}-r${r.n}` } }),
    };
  }
  nodes.commits = { kind: "list", title: plural(rev.commits.length, "commit"), children: rev.commits.map((m) => `commit:${m.sha}`) };
  for (const m of rev.commits)
    nodes[`commit:${m.sha}`] = { kind: "row", title: m.subject, spans: [{ text: m.sha.slice(0, 7), mono: true, faint: true }, AGE(m.time)], on: { url: `${c.remote}/commit/${m.sha}` } };
  const files: string[] = ["tree"];
  nodes.tree = {
    kind: "file_tree",
    label: "Files",
    entries: rev.files.map((f, i) => {
      const [add, del] = counts(f);
      return { path: f.path, status: f.status, add, del, node: `f:${i}` };
    }),
  };
  rev.files.forEach((f, i) => {
    const [add, del] = counts(f);
    const children: string[] = [];
    let next = { old: 0, new: 0 };
    f.hunks.forEach((part, k) => {
      const key = `h:${i}:${k}`;
      // A part without a header goes on from where the one before it ended.
      const hunk = part.header ? part : { ...part, old_start: next.old, new_start: next.new };
      next = { old: hunk.old_start + hunk.lines.filter(([op]) => op !== "+").length, new: hunk.new_start + hunk.lines.filter(([op]) => op !== "-").length };
      nodes[key] = { kind: "diff_hunk", ...hunk, mark: { item: item(f.path), labels: labels(hunk) } };
      children.push(key);
    });
    c.threads.forEach((t, k) => {
      // A thread from a later revision is not on an earlier one; one outdated on the latest shows in place on its own.
      if (t.file !== i || (frozen && rev.n !== latest(c).n && t.state !== "outdated")) return;
      const key = `t:${k}`;
      nodes[key] = {
        kind: "thread",
        anchor: { node: t.node ?? `f:${i}`, ...(t.line !== undefined ? { line: t.line } : {}) },
        ...(t.number ? { number: t.number } : {}),
        state: t.state,
        ...(t.kicker ? { kicker: t.kicker } : {}),
        items: t.items.map((i) => ({ ...i })),
      };
      children.push(key);
    });
    nodes[`f:${i}`] = {
      kind: "diff_file",
      path: f.path,
      ...(f.old_path ? { old_path: f.old_path } : {}),
      status: f.status,
      add,
      del,
      ...(f.reason ? { collapsed: true, reason: f.reason } : {}),
      mark: { item: item(f.path) },
      children,
    };
    files.push(`f:${i}`);
  });
  nodes.files = { kind: "section", title: `${plural(rev.files.length, "file")} changed`, children: files };
  return { title: c.title, root: "top", nodes, page };
}

/** A page of the plugin by id: `changes`, `agent-TOPIC`, `change-ID`, `change-ID-rN`; nothing for any other. */
export function diffPage(page: string): { title: string; root: string; nodes: Record<string, J> } | undefined {
  if (page === "changes") return listPage();
  const agent = /^agent-(.+)$/.exec(page);
  if (agent) return agentPage(agent[1]);
  const match = /^change-([a-z0-9]+)(?:-r(\d+))?$/.exec(page);
  const c = match && world.find((x) => x.id === match[1]);
  if (!c) return undefined;
  const built = changePage(c, match[2] ? Number(match[2]) : undefined);
  if (!built) return undefined;
  const { page: _, ...rest } = built;
  return rest;
}

export function diffContributions(): J[] {
  return [
    { plugin: "diff", id: "changes", slot: "nav", label: "Changes", icon: { symbol: "git" }, order: 5, badge: changesBadge(), on: { page: "changes" } },
    { plugin: "diff", id: "changes", slot: "chat_menu", label: "Changes", icon: { symbol: "git" }, on: { action: "changes" } },
  ];
}

/** The chat menu's Changes: that agent's changes. */
export function diffAction(frame: J): J {
  const topic = frame.context?.topic;
  if (frame.node !== "changes" || typeof topic !== "string" || !topics[topic]) return { ok: false, message: "No such action" };
  return { ok: true, on: { page: `agent-${topic}` } };
}

/** Why the server refuses these page marks, else nothing (docs/app-protocol.md, "Page marks"). */
function problem(frame: J): string | undefined {
  const marks = frame.page_marks;
  if (frame.marks !== undefined || frame.attachments?.length) return "Page marks go alone, without media marks or attachments";
  if (!Array.isArray(marks) || marks.length < 1 || marks.length > 20) return "Send 1 to 20 marks";
  for (const [index, mark] of marks.entries()) {
    if (mark.number !== index + 1) return "Marks are numbered 1 to N in order";
    const note = typeof mark.note === "string" ? [...mark.note] : [];
    if (note.length < 1 || note.length > 1000) return "A mark's note is 1 to 1,000 characters";
    if (mark.plugin !== "diff") return "The page changed; mark it again";
    const node = diffPage(String(mark.page))?.nodes[mark.node];
    if (!node?.mark) return "The page changed; mark it again";
    if (mark.line === undefined) {
      if (mark.end_line !== undefined) return "A range starts with its line";
      continue;
    }
    const end = mark.end_line ?? mark.line;
    const lines = node.lines?.length ?? 0;
    if (!Number.isInteger(mark.line) || !Number.isInteger(end) || mark.line < 0 || end < mark.line || end > mark.line + 50 || end >= lines) return "A mark's lines are not on that node";
  }
  return undefined;
}

/** Each mark as the owner's message shows it: the node's item and its lines' labels. */
function shown(mark: J): J {
  const node = diffPage(mark.page)!.nodes[mark.node];
  const labels: string[] = node.mark.labels ?? [];
  const end = mark.end_line ?? mark.line;
  const where = mark.line === undefined ? undefined : end === mark.line ? labels[mark.line] : `${labels[mark.line]} to ${labels[end]}`;
  return { number: mark.number, plugin: mark.plugin, page: mark.page, item: node.mark.item, ...(where ? { where } : {}), note: mark.note };
}

/** A send with `page_marks`: checked whole, echoed as the owner's message, and drawn on the page as threads. Returns whether it was one. */
export function takePageMarks(ws: any, frame: J): boolean {
  if (frame.page_marks === undefined) return false;
  const refused = problem(frame);
  if (refused) {
    out(ws, JSON.stringify({ type: "send_failed", client_id: frame.client_id, message: refused }));
    return true;
  }
  pageMarkSends.push({ client_id: frame.client_id, topic: frame.topic, text: frame.text, page_marks: frame.page_marks });
  const topic = frame.topic ?? null;
  const owner = add({ topic, from: "owner", ts: Date.now(), kind: "text", text: frame.text ?? "", format: "plain", client_id: frame.client_id, page_marks: frame.page_marks.map(shown) });
  out(ws, JSON.stringify({ type: "sent", client_id: frame.client_id, id: owner.id }));
  emit({ type: "message", message: owner });
  later(() => emit({ type: "delivered", id: owner.id }), 200);
  later(() => emit({ type: "outcome", topic, id: owner.id, outcome: "accepted" }), 400);
  // The plugin reads each mark back and anchors it: a new open thread where it was made.
  const fresh: Thread[] = [];
  for (const mark of frame.page_marks) {
    const id = /^change-([a-z0-9]+)/.exec(mark.page)?.[1];
    const c = world.find((x) => x.id === id);
    const file = /^[fh]:(\d+)/.exec(mark.node)?.[1];
    if (!c || file === undefined) continue;
    const hunk = mark.node.startsWith("h:");
    const thread: Thread = {
      file: Number(file),
      ...(hunk ? { node: mark.node, line: mark.end_line ?? mark.line } : {}),
      number: Math.max(0, ...c.threads.map((t) => t.number ?? 0)) + 1,
      state: "open",
      items: [{ who: "owner", text: mark.note, time: Date.now() }],
    };
    c.threads.push(thread);
    c.updated = Date.now();
    fresh.push(thread);
  }
  diffHooks.changed();
  // The agent answers on the page a moment later.
  later(() => {
    for (const thread of fresh) thread.items.push({ who: "agent", text: "On it: the next revision has this.", time: Date.now() });
    diffHooks.changed();
  }, 900);
  return true;
}

/** `/page-marks` lists the page-mark sends the mock took. */
export function diffRoute(url: URL): Response | undefined {
  if (url.pathname === "/page-marks") return Response.json(pageMarkSends);
  return undefined;
}
