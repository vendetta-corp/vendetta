// The mock's `diff` plugin: agents' changes as plugin pages built on request
// (docs/dev/plugin-ui.md, docs/dev/plugin-ui-diffs.md), the Changes nav and chat
// menu items, and the owner's page marks sent to a change's chat, echoed as the
// server does and drawn back on the page as threads. A change has three views,
// joined by a segmented control: the branch against its base (`change-ID`), its
// commits (`commits-ID`, each `commit-ID-SHA12`), and what is not committed yet
// in its work tree (`work-ID`); a revision picker opens an earlier revision's
// Branch or Commits (`change-ID-rN`, `commits-ID-rN`). Big files come collapsed,
// their hunks on request. Pages read as plugins/diff's do.
import { type J, minute, now } from "./base";
import { type BigCommit, bigChange, shaOf } from "./diffBig";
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
  /** Its hunks come on request, whatever its size. */
  lazy?: boolean;
  /** How the work tree holds it, for the Uncommitted view's tree. */
  tree?: "staged" | "unstaged" | "untracked";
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
interface Commit {
  sha: string;
  subject: string;
  time: number;
  author?: string;
  /** What it changed; a commit without them shows its revision's first file. */
  files?: File[];
  threads?: Thread[];
}
/** The work tree's changes nothing has committed: here, or on a sandbox. */
interface Work {
  path: string;
  read: number;
  sandbox?: string;
  files: File[];
  threads: Thread[];
}
interface Change {
  id: string;
  title: string;
  project: string;
  branch: string;
  base: string;
  /** Commits the base has that the branch has not. */
  behind: number;
  topic: string;
  state: "open" | "merged" | "closed";
  updated: number;
  remote: string;
  pr?: number;
  revisions: { n: number; commits: Commit[]; files: File[] }[];
  threads: Thread[];
  work: Work;
  /** Not in the lists: the performance test's change, opened by its page. */
  hidden?: boolean;
  /** Its chat was deleted: whether its branch is gone too (`/diff?deleted=`). */
  deleted?: "gone" | "there";
}
const h = (header: string | undefined, old_start: number, new_start: number, text: string): Hunk => ({
  ...(header === undefined ? {} : { header }),
  old_start,
  new_start,
  lines: text
    .replace(/^\n/, "")
    .replace(/\n$/, "")
    .split("\n")
    .map((l) => [(l[0] === "+" || l[0] === "-" ? l[0] : " ") as Line[0], l.slice(1)]),
});

const LINK_RS_1 = h(
  "pub struct Link {",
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
  "mod tests {",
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
  "export class Session {",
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
  "",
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
  "dependencies = [",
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
  "The app keeps one WebSocket open.",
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

// What the work tree holds that no commit has yet.
const WORK_LINK = h(
  "impl Link {",
  52,
  52,
  `
                 Err(err) => warn!("link: {err}; retrying in {:?}", backoff.peek()),
             }
-            sleep(backoff.next()).await;
+            let wait = backoff.next().min(Self::retry_cap(&self.config));
+            sleep(wait).await;
         }
     }
`,
);
const WORK_SESSION = h(
  "export class Session {",
  95,
  95,
  `
   private opened() {
     this.backoff.reset();
     clearTimeout(this.timer);
+    if (this.waitingSince) {
+      this.emit({ kind: "back", after: Date.now() - this.waitingSince });
+    }
     this.emit({ kind: "online" });
   }
`,
);
const WORK_TEST = h(
  "",
  0,
  1,
  `
+import { expect, test } from "vitest";
+import { Backoff } from "./backoff";
+
+test("each wait is at most the cap", () => {
+  const backoff = new Backoff(250, 1000);
+  for (let i = 0; i < 20; i++) expect(backoff.next()).toBeLessThanOrEqual(1000);
+});
+
+test("reset starts again from the base", () => {
+  const backoff = new Backoff(250, 1000);
+  backoff.next(); backoff.next(); backoff.reset();
+  expect(backoff.next()).toBeLessThanOrEqual(250);
+});
`,
);

/** A commit id: the short one given, the rest made from it. */
const SHA = (s: string) => (s + shaOf(s)).slice(0, 40);
const LINK = "plugins/messaging/src/link.rs";
const SESSION = "web/src/model/session.ts";

function changes(): Change[] {
  const big = bigChange(now);
  const list: Change[] = [
    {
      id: "c7f3a",
      title: "Reconnect the app link with backoff",
      project: "vendetta",
      branch: "link-backoff",
      base: "main",
      behind: 12,
      topic: "t1",
      state: "open",
      updated: now - 12 * minute,
      remote: "https://forge.example/acme/vendetta",
      pr: 412,
      revisions: [
        {
          n: 1,
          commits: [{ sha: SHA("9e14b07"), subject: "Link: retry with a growing pause", author: "Claude", time: now - 190 * minute, files: [{ path: LINK, status: "modified", hunks: [LINK_RS_1] }] }],
          files: [{ path: LINK, status: "modified", hunks: [LINK_RS_1] }],
        },
        {
          n: 2,
          commits: [
            {
              sha: SHA("3f2a1c9"),
              subject: "Link: retry with exponential backoff and jitter",
              author: "Claude",
              time: now - 95 * minute,
              files: [
                { path: LINK, status: "modified", hunks: [LINK_RS_1, LINK_RS_1B] },
                { path: "Cargo.lock", status: "modified", reason: "lockfile", hunks: [CARGO_LOCK] },
              ],
              threads: [
                {
                  file: 0,
                  node: "h:0:0",
                  line: 9,
                  number: 6,
                  state: "open",
                  items: [
                    { who: "owner", text: "Does reset() also clear the jitter?", time: now - 80 * minute },
                    { who: "agent", text: "Yes: the next wait starts from the base again, jitter and all.", time: now - 78 * minute },
                  ],
                },
              ],
            },
            {
              sha: SHA("8b0d442"),
              subject: "Web: the session waits as the link does",
              author: "Claude",
              time: now - 40 * minute,
              files: [
                { path: SESSION, status: "modified", hunks: [SESSION_TS] },
                { path: "web/src/model/backoff.ts", old_path: "web/src/model/retry.ts", status: "renamed", hunks: [BACKOFF_TS] },
                { path: "web/public/offline.png", status: "binary", reason: "binary", hunks: [], stats: [0, 0] },
              ],
            },
            { sha: SHA("c51e7a0"), subject: "Docs: the retry cap", author: "Claude", time: now - 12 * minute, files: [{ path: "docs/app-protocol.md", status: "modified", hunks: [PROTOCOL_MD] }, { path: LINK, status: "modified", hunks: [LINK_RS_2] }] },
          ],
          files: [
            { path: LINK, status: "modified", hunks: [LINK_RS_1, LINK_RS_1B, LINK_RS_2] },
            { path: SESSION, status: "modified", hunks: [SESSION_TS] },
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
        {
          // Made on the work tree before the agent committed it, and carried here.
          file: 2,
          node: "h:2:0",
          line: 6,
          number: 3,
          state: "addressed",
          kicker: "from uncommitted",
          items: [
            { who: "owner", text: "30 s as the default cap, not 60.", time: now - 60 * minute },
            { who: "agent", text: "Set to 30_000 before committing.", time: now - 55 * minute },
          ],
        },
      ],
      work: {
        path: "/home/owner/projects/vendetta-wt/link-backoff",
        read: now - 3 * minute,
        files: [
          { path: LINK, status: "modified", tree: "staged", hunks: [WORK_LINK] },
          { path: SESSION, status: "modified", tree: "unstaged", hunks: [WORK_SESSION] },
          { path: "web/src/model/backoff.test.ts", status: "added", tree: "untracked", hunks: [WORK_TEST] },
        ],
        threads: [
          {
            file: 1,
            node: "h:1:0",
            line: 5,
            number: 4,
            state: "open",
            items: [
              { who: "owner", text: "Say how long it was offline in the status line too.", time: now - 8 * minute },
              { who: "agent", text: "Adding it to the link's status as “back after 12 s”.", time: now - 6 * minute },
            ],
          },
          {
            file: 0,
            node: "h:0:0",
            line: 3,
            number: 5,
            state: "outdated",
            kicker: "on an earlier read",
            items: [
              { who: "owner", text: "Cap it here rather than in Backoff?", time: now - 20 * minute },
              { who: "agent", text: "Moved: the cap applies where it sleeps.", time: now - 18 * minute },
            ],
          },
        ],
      },
    },
    {
      id: "c91be",
      title: "Keep the HUD card on screen after a resize",
      project: "vendetta",
      branch: "hud-resize",
      base: "main",
      behind: 0,
      topic: "t2",
      state: "open",
      updated: now - 55 * minute,
      remote: "https://forge.example/acme/vendetta",
      revisions: [
        {
          n: 1,
          commits: [{ sha: SHA("51c0d2e"), subject: "HUD: clamp the card to the monitor after a resize", author: "Codex", time: now - 55 * minute }],
          files: [
            {
              path: "plugins/hud/src/layout.rs",
              status: "modified",
              hunks: [
                h(
                  "pub fn place(card: Size, monitor: Rect) -> Point {",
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
      work: { path: "/home/owner/projects/vendetta-wt/hud-resize", read: now - 2 * minute, files: [], threads: [] },
    },
    {
      id: "c4d20",
      title: "Shorter shipping note at checkout",
      project: "acme-art.shop",
      branch: "checkout-copy",
      base: "main",
      behind: 0,
      topic: "t4",
      state: "merged",
      updated: now - 26 * 60 * minute,
      remote: "https://forge.example/acme/shop",
      revisions: [
        {
          n: 1,
          commits: [{ sha: SHA("e0a7731"), subject: "Checkout: one line for shipping", author: "Claude", time: now - 27 * 60 * minute }],
          files: [
            {
              path: "src/components/Checkout.tsx",
              status: "modified",
              hunks: [
                h(
                  "export function Checkout() {",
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
      work: { path: "/home/owner/projects/shop", read: now - 2 * minute, files: [], threads: [] },
    },
    {
      id: "cb812",
      title: "Invoice totals in minor units",
      project: "billing",
      branch: "minor-units",
      base: "main",
      behind: 3,
      topic: "t17",
      state: "closed",
      updated: now - 3 * 24 * 60 * minute,
      remote: "https://forge.example/acme/billing",
      revisions: [
        {
          n: 1,
          commits: [
            { sha: SHA("7d3e9f1"), subject: "Invoice: store totals as cents", author: "Codex", time: now - 4 * 24 * 60 * minute },
            { sha: SHA("a40be66"), subject: "Invoice: migrate stored totals", author: "Codex", time: now - 3 * 24 * 60 * minute },
          ],
          files: [
            {
              path: "src/invoice.rs",
              status: "modified",
              hunks: [
                h(
                  "pub struct Invoice {",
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
            {
              // Written over from blanks to tabs, some after blanks: no word of it moves.
              path: "cmd/migrate/main.go",
              status: "modified",
              hunks: [
                h(
                  "func migrate(row Row) error {",
                  18,
                  18,
                  `
-    cents := round(row.Total)   // up
-      // Its lines go the same way.
-    if err := store(row.ID, cents); err != nil {
-        return fmt.Errorf("invoice %d: %w",
-            row.ID, err)
-    }
-  out:  // both
+\tcents := round(row.Total)\t// up
+\t  // Its lines go the same way.
+\tif err := store(row.ID, cents); err != nil {
+\t\treturn fmt.Errorf("invoice %d: %w",
+  \t \t\trow.ID, err)
+\t}
+  out:\t// both
     return each(row.Lines)
`,
                ),
              ],
            },
          ],
        },
      ],
      threads: [],
      work: { path: "/home/owner/projects/billing", read: now - 2 * minute, files: [], threads: [] },
    },
    {
      id: "c0e55",
      title: "Ledger test fixtures from one builder",
      project: "billing",
      branch: "ledger-fixtures",
      base: "main",
      behind: 1,
      topic: "t18",
      state: "open",
      updated: now - 5 * 60 * minute,
      remote: "https://forge.example/acme/billing",
      revisions: [
        {
          n: 1,
          commits: [
            { sha: SHA("f2c8a10"), subject: "Tests: a ledger builder", author: "Claude", time: now - 6 * 60 * minute },
            { sha: SHA("0b91d47"), subject: "Tests: the ledger tests use the builder", author: "Claude", time: now - 5 * 60 * minute },
          ],
          files: [
            {
              path: "tests/support/ledger.rs",
              status: "added",
              hunks: [
                h(
                  "",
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
      // Its agent works on a sandbox: the work tree is not on this host.
      work: { path: "/work/billing", sandbox: "build", read: now - 2 * minute, files: [], threads: [] },
    },
    {
      id: "cbig1",
      title: "Generated API schema v6",
      project: "acme-api",
      branch: "schema-v6",
      base: "main",
      behind: 40,
      topic: "t1",
      state: "open",
      updated: now - 5 * minute,
      remote: "https://forge.example/acme/api",
      hidden: true,
      revisions: [{ n: 1, commits: [...big.commits].reverse().map(bigCommit), files: big.files }],
      threads: [],
      work: { path: "/home/owner/projects/acme-api", read: now - 2 * minute, files: [], threads: [] },
    },
  ];
  // The link change has three revisions: r2 its first two commits of the latest's three.
  const link = list[0];
  const latest = link.revisions[1];
  latest.n = 3;
  link.revisions.splice(1, 0, {
    n: 2,
    commits: latest.commits.slice(0, 2),
    files: latest.files.filter((f) => f.path !== "docs/app-protocol.md").map((f) => (f.path === LINK ? { ...f, hunks: [LINK_RS_1, LINK_RS_1B] } : f)),
  });
  return list;
}

/** The demo world's changes: one for each chat that writes code, in its own project. */
export function demoChanges(): Change[] {
  const make = (c: { id: string; title: string; project: string; branch: string; topic: string; ago: number; pr?: number; commit: string; files: File[]; work: File[] }): Change => ({
    id: c.id,
    title: c.title,
    project: c.project,
    branch: c.branch,
    base: "main",
    behind: 0,
    topic: c.topic,
    state: "open",
    updated: now - c.ago * minute,
    remote: `https://forge.example/acme/${c.project}`,
    ...(c.pr ? { pr: c.pr } : {}),
    revisions: [{ n: 1, commits: [{ sha: SHA(c.commit), subject: c.title, author: "Claude", time: now - c.ago * minute }], files: c.files }],
    threads: [],
    work: { path: `/home/owner/projects/${c.project}`, read: now - 2 * minute, files: c.work, threads: [] },
  });
  const expiry: File = {
    path: "tests/session_expiry.rs",
    status: "modified",
    hunks: [
      h(
        "async fn session_expires() {",
        40,
        40,
        `
     let lease = Duration::from_millis(50);
     let session = Session::open(&clock, lease);
-    std::thread::sleep(lease);
-    assert!(session.expired());
+    clock.advance(lease + Duration::from_millis(1));
+    assert!(session.expired());
+    clock.advance(Duration::from_secs(1));
+    assert!(session.expired());
     assert!(session.refresh().is_err());
 }
`,
      ),
    ],
  };
  const sessionRs: File = {
    path: "src/auth/session.rs",
    status: "modified",
    hunks: [
      h(
        "impl Session {",
        12,
        12,
        `
     pub fn open(clock: &Clock, lease: Duration) -> Self {
+        let opened = clock.now();
         Self { lease, opened }
     }
`,
      ),
    ],
  };
  const limiter: File = {
    path: "src/limit/bucket.rs",
    status: "added",
    hunks: [h("", 0, 1, "\n+pub struct Bucket {\n+    tokens: f64,\n+    rate: f64,\n+}\n+\n+impl Bucket {\n+    pub fn take(&mut self) -> bool {\n+        self.tokens >= 1.0\n+    }\n+}\n")],
  };
  const checkout: File = {
    path: "src/checkout/Summary.tsx",
    status: "modified",
    hunks: [
      h(
        "export function Summary() {",
        18,
        18,
        `
   return (
-    <Total />
+    <Total />
+    <Shipping />
   );
`,
      ),
    ],
  };
  return [
    make({ id: "c7f3a", title: "Make the session expiry test deterministic", project: "atlas-api", branch: "fix-flaky-auth", topic: "t1", ago: 12, pr: 412, commit: "9e14b07", files: [expiry, sessionRs], work: [{ ...sessionRs, tree: "staged" }, { ...expiry, tree: "unstaged" }, { path: "tests/clock.rs", status: "added", tree: "untracked", hunks: [h("", 0, 1, "\n+mod clock;\n+pub use clock::Clock;\n")] }] }),
    make({ id: "c91be", title: "Rate limit the public API", project: "atlas-api", branch: "rate-limit", topic: "t2", ago: 55, commit: "51c0d2e", files: [limiter], work: [] }),
    make({ id: "c4d20", title: "Checkout redesign behind a flag", project: "atlas-web", branch: "checkout-v2", topic: "t3", ago: 16, commit: "a21cc90", files: [checkout], work: [] }),
  ];
}

const bigCommit = (c: BigCommit): Commit => ({ sha: c.sha, subject: c.subject, author: c.author, time: c.time });

/** What tests switch and read: the changes, the page-mark sends the mock took, hunks loaded on request, and commits shown. */
let world = changes();
export const pageMarkSends: J[] = [];
/** Files whose hunks a device asked for, as `PAGE|NODE`. */
const loaded = new Set<string>();
/** Commits each Commits page lists, after Show more. */
const shownCommits = new Map<string, number>();
/** `inline`: the big change as an older plugin sent it, every hunk on the page and its tree in one node, to measure against. */
export const diffWorld = { inline: false };
/** Called when a page changed, so open pages get their patches: set by ui.ts. */
export const diffHooks = { changed: () => {} };

/** A world from outside (mock/custom.ts) brings its own changes; `hunk` builds their hunks. */
export function arrangeChanges(list: Change[]) {
  world = list;
}
export { h as hunk };

export function resetDiff() {
  world = changes();
  pageMarkSends.length = 0;
  loaded.clear();
  shownCommits.clear();
  diffWorld.inline = false;
}

const AGE = (ms: number) => ({ time: ms, style: "age" });
/** A change's state as its row and header say it, as the plugin words it. */
const STATE = { open: { text: "Open" }, merged: { text: "Merged", tone: "ok" }, closed: { text: "Closed", tone: "muted" } } as const;
const openComments = (c: Change) => c.threads.filter((t) => t.state === "open").length;
const titleOf = (topic: string) => topics[topic]?.title ?? topic;
const plural = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString("en")} ${n === 1 ? one : many}`;
const latest = (c: Change) => c.revisions.at(-1)!;
const counts = (f: File): [number, number] => {
  if (f.stats) return f.stats;
  let add = 0;
  let del = 0;
  for (const hunk of f.hunks) for (const [op] of hunk.lines) op === "+" ? add++ : op === "-" && del++;
  return [add, del];
};
const sum = (files: File[]): [number, number] => files.reduce<[number, number]>(([a, d], f) => [a + counts(f)[0], d + counts(f)[1]], [0, 0]);
/** A revision's commits newest first, as the Commits view lists them; the latest's by default. */
const commitsOf = (c: Change, rev = latest(c)) => [...rev.commits].reverse();
/** A commit of any of the change's revisions, by its first 12 digits. */
const findCommit = (c: Change, sha: string) => c.revisions.flatMap((r) => r.commits).find((m) => sha12(m.sha) === sha);
const sha12 = (sha: string) => sha.slice(0, 12);
/** A commit's files: its own, else its revision's first. */
const commitFiles = (c: Change, m: Commit): File[] => m.files ?? [latest(c).files[1] ?? latest(c).files[0]];
const hhmm = (ms: number) => new Date(ms).toTimeString().slice(0, 5);

/** The nav badge: changes with open comments. */
export const changesBadge = () => world.filter((c) => !c.hidden && c.state === "open" && openComments(c) > 0).length;

/** An open change whose chat was deleted. */
const ofDeleted = (c: Change) => !c.hidden && c.state === "open" && c.deleted !== undefined;

/** The button listing deleted chats' open changes, and the one that closes them, as the plugin publishes them (`pages.rs`, `OfDeleted`). */
function deletedNodes(gone: number, there: number): { list: J; close: J } {
  const all = gone + there;
  const only = { chat: ["gone", "there"] };
  const choice = (label: string, close: string) => ({ label, on: { action: "close_deleted", args: { close } } });
  const text = [...(gone ? [`Branch gone: ${plural(gone, "change")}.`] : []), ...(there ? [`Branch still there, or not known: ${plural(there, "change")}, which may hold work that is not merged.`] : [])];
  return {
    list: { kind: "button", label: `${all} from deleted chats`, style: "secondary", on: { filter: { state: ["open"], ...only, project: [], agent: [] } } },
    close: {
      kind: "button",
      label: `Close ${plural(all, "change")}…`,
      style: "secondary",
      only,
      ask: {
        title: `Close ${plural(all, "change")} from deleted chats?`,
        text: text.join(" "),
        note: "This counts every project. No branch, work tree or commit is deleted. A closed change can't be opened again; it stays listed under Closed.",
        cancel: "Cancel",
        choices: [...(gone && there ? [choice(`Close the ${gone} with no branch`, "gone")] : []), choice(all === 1 ? "Close it" : `Close all ${all}`, "all")],
      },
    },
  };
}

/** A change's row: its title and age over its state, open comments, agent, branch, and counts, as the plugin's. */
function changeRow(c: Change): J {
  const [add, del] = sum(latest(c).files);
  const open = openComments(c);
  return {
    kind: "row",
    title: c.title,
    project: { name: c.project },
    spans: [
      ofDeleted(c) && c.deleted === "gone" ? { text: "Branch gone", tone: "alarm" } : STATE[c.state],
      ...(open ? [{ text: plural(open, "comment"), tone: "ask" }] : []),
      ...(ofDeleted(c) ? [{ text: "Chat deleted", faint: true }] : []),
      ...(titleOf(c.topic) === c.title ? [] : [{ text: titleOf(c.topic), faint: true }]),
      { text: c.branch, faint: true },
      { text: `+${add} −${del}`, mono: true },
      AGE(c.updated),
    ],
    facets: { project: [c.project], agent: [c.topic], state: [c.state], ...(ofDeleted(c) ? { chat: [c.deleted] } : {}) },
    search: [c.title, c.branch, c.project, titleOf(c.topic)],
    on: { page: `change-${c.id}` },
  };
}

function listPage(): J {
  const sorted = world.filter((c) => !c.hidden).sort((a, b) => b.updated - a.updated);
  const nodes: Record<string, J> = {};
  for (const c of sorted) nodes[`row:${c.id}`] = changeRow(c);
  const projects = [...new Set(sorted.map((c) => c.project))].sort();
  const agents = [...new Set(sorted.map((c) => c.topic))];
  const commented = changesBadge();
  nodes.top = { kind: "stack", children: ["head", "filters", "rows"] };
  nodes.head = { kind: "header", title: "Changes", subtitle: `${plural(sorted.filter((c) => c.state === "open").length, "open change")}${commented ? ` · ${commented} with open comments` : ""}`, search: true, search_label: "Search changes" };
  nodes.filters = {
    kind: "filter_bar",
    facets: [
      { id: "state", label: "State", style: "chips", options: ["open", "merged", "closed"].map((s) => ({ value: s, label: s[0].toUpperCase() + s.slice(1) })) },
      { id: "project", label: "Project", style: "menu", options: projects.map((p) => ({ value: p, label: p, project: { name: p } })) },
      { id: "agent", label: "Agent", style: "menu", options: agents.map((t) => ({ value: t, label: titleOf(t) })) },
    ],
  };
  nodes.rows = { kind: "list", empty: "No changes match", children: sorted.map((c) => `row:${c.id}`) };
  const gone = sorted.filter((c) => ofDeleted(c) && c.deleted === "gone").length;
  const there = sorted.filter((c) => ofDeleted(c) && c.deleted === "there").length;
  if (gone + there) {
    const { list, close } = deletedNodes(gone, there);
    const key = `close:${gone}:${there}`;
    nodes.deleted = { kind: "stack", axis: "row", children: ["deleted-list", key] };
    nodes["deleted-list"] = list;
    nodes[key] = close;
    nodes.top.children.splice(2, 0, "deleted");
    nodes.filters.facets.push({ id: "chat", label: "Chat", style: "menu", options: [{ value: "gone", label: "Deleted, branch gone" }, { value: "there", label: "Deleted, branch there or not known" }] });
  }
  return { title: "Changes", root: "top", nodes };
}

function agentPage(topic: string): J | undefined {
  if (!topics[topic]) return undefined;
  const mine = world.filter((c) => !c.hidden && c.topic === topic).sort((a, b) => Number(b.state === "open") - Number(a.state === "open") || b.updated - a.updated);
  const nodes: Record<string, J> = {};
  for (const c of mine) nodes[`row:${c.id}`] = changeRow(c);
  nodes.top = { kind: "stack", children: ["head", "rows"] };
  nodes.head = { kind: "header", title: "Changes", subtitle: titleOf(topic) };
  nodes.rows = mine.length ? { kind: "list", children: mine.map((c) => `row:${c.id}`) } : { kind: "empty", title: "No changes yet", text: "This agent has opened none." };
  return { title: `Changes · ${titleOf(topic)}`, root: "top", nodes };
}

/** A manager's team's changes, member by member, as the plugin's `team-HASH` page (the mock's hash is the topic); its members at any depth. */
function teamPage(topic: string): J | undefined {
  if (!topics[topic]) return undefined;
  const members = new Set<string>();
  const gather = (lead: string) => {
    for (const [id, t] of Object.entries(topics)) {
      if (!members.has(id) && (t as { managers?: string[] }).managers?.includes(lead)) {
        members.add(id);
        gather(id);
      }
    }
  };
  gather(topic);
  const nodes: Record<string, J> = {};
  const sections: string[] = [];
  for (const member of members) {
    const mine = world.filter((c) => !c.hidden && c.topic === member).sort((a, b) => b.updated - a.updated);
    if (!mine.length) continue;
    for (const c of mine) nodes[`row:${c.id}`] = changeRow(c);
    nodes[`member:${member}`] = { kind: "section", title: titleOf(member), children: mine.map((c) => `row:${c.id}`) };
    sections.push(`member:${member}`);
  }
  nodes.top = { kind: "stack", children: ["head", ...(sections.length ? sections : ["none"])] };
  nodes.head = { kind: "header", title: `${titleOf(topic)}'s team changes`, subtitle: plural(sections.length, "member") };
  if (!sections.length) nodes.none = { kind: "empty", title: "No changes yet", text: "The team has opened none." };
  return { title: `${titleOf(topic)}'s team`, root: "top", nodes };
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

type View = "branch" | "commits" | "work" | "turn";

/**
 * The control joining a change's three views; this page's is selected, without a way to open it again.
 * At a revision named (`n`), Branch and Commits open that revision's; `commits` is what the view counts.
 */
function views(c: Change, selected: View, n: number | undefined, commits: number): J {
  const at = n === undefined ? "" : `-r${n}`;
  const option = (view: View, label: string, short: string | undefined, page: string, count?: number) => ({
    label,
    ...(short ? { short } : {}),
    ...(count !== undefined ? { count } : {}),
    ...(view === selected ? { selected: true } : { on: { page } }),
  });
  return {
    kind: "segmented",
    label: "Views",
    options: [
      option("turn", "This turn", undefined, `turn-${c.id}`, c.work.sandbox ? undefined : turnFiles(c).length),
      option("work", "Uncommitted", undefined, `work-${c.id}`, c.work.sandbox ? undefined : c.work.files.length),
      option("branch", `Branch vs ${c.base}`, "Branch", `change-${c.id}${at}`),
      option("commits", "Commits", undefined, `commits-${c.id}${at}`, commits),
    ],
  };
}

/** The revisions to pick from, newest first, the one shown selected; none for a change of one revision. Each opens the same view of its revision. */
function revisionPicker(c: Change, n: number, view: "branch" | "commits"): J | undefined {
  if (c.revisions.length < 2) return undefined;
  const newest = latest(c).n;
  const options = [...c.revisions].reverse().map((r) => {
    const [add, del] = sum(r.files);
    return {
      label: `Revision ${r.n}${r.n === newest ? " · latest" : ""}`,
      spans: [{ text: plural(r.commits.length, "commit"), faint: true }, { text: `+${add} −${del}`, mono: true }, AGE(r.commits.at(-1)!.time)],
      ...(r.n === n ? { selected: true } : { on: { page: `${view === "commits" ? "commits" : "change"}-${c.id}-r${r.n}` } }),
    };
  });
  return { kind: "picker", label: "Revision", options };
}

/** A change's state in its header: `branch → base · State`. */
const where = (c: Change) => `${c.branch} → ${c.base} · ${STATE[c.state].text}`;

/** The most a node may weigh: a tree's entries go on in parts past it. */
const NODE_BUDGET = 15_500;
/** How many files a stack of them holds. */
const FILES_PART = 400;

/**
 * Files as a page draws them: a tree (in parts when long), and each file with its
 * hunks and threads. Big files come collapsed with their hunks on request, until
 * a device asks (`loaded`).
 */
function filesInto(nodes: Record<string, J>, page: string, files: File[], threads: Thread[], item: (path: string) => string): string[] {
  const inline = diffWorld.inline;
  const entries = files.map((f, i) => {
    const [add, del] = counts(f);
    return { path: f.path, status: f.tree ?? f.status, add, del, node: `f:${i}` };
  });
  const parts: J[][] = [[]];
  let weight = 0;
  for (const entry of entries) {
    const size = JSON.stringify(entry).length + 1;
    if (!inline && weight + size > NODE_BUDGET && parts.at(-1)!.length) {
      parts.push([]);
      weight = 0;
    }
    parts.at(-1)!.push(entry);
    weight += size;
  }
  const partKeys = parts.slice(1).map((_, i) => `tree:${i + 1}`);
  nodes.tree = { kind: "file_tree", label: "Files", entries: parts[0], ...(partKeys.length ? { parts: partKeys } : {}) };
  partKeys.forEach((key, i) => (nodes[key] = { kind: "file_tree", entries: parts[i + 1] }));

  const keys: string[] = [];
  files.forEach((f, i) => {
    const [add, del] = counts(f);
    const fileKey = `f:${i}`;
    const lineCount = f.hunks.reduce((n, x) => n + x.lines.length, 0);
    const reason = f.reason ?? (lineCount > 1000 ? "large" : undefined);
    const lazy = !inline && f.status !== "binary" && (f.lazy || reason === "lockfile" || reason === "generated" || reason === "large") && !loaded.has(`${page}|${fileKey}`);
    const children: string[] = [];
    if (!lazy) {
      let next = { old: 0, new: 0 };
      f.hunks.forEach((part, k) => {
        const key = `h:${i}:${k}`;
        // A part without a header goes on from where the one before it ended.
        const hunk = part.header === undefined ? { ...part, old_start: next.old, new_start: next.new } : part;
        next = { old: hunk.old_start + hunk.lines.filter(([op]) => op !== "+").length, new: hunk.new_start + hunk.lines.filter(([op]) => op !== "-").length };
        nodes[key] = { kind: "diff_hunk", ...hunk, mark: { item: item(f.path), labels: labels(hunk) } };
        children.push(key);
      });
    }
    threads.forEach((t, k) => {
      if (t.file !== i || (lazy && t.node)) return;
      const key = `t:${k}`;
      nodes[key] = {
        kind: "thread",
        anchor: { node: t.node ?? fileKey, ...(t.line !== undefined ? { line: t.line } : {}) },
        ...(t.number ? { number: t.number } : {}),
        state: t.state,
        ...(t.kicker ? { kicker: t.kicker } : {}),
        items: t.items.map((x) => ({ ...x })),
      };
      children.push(key);
    });
    nodes[fileKey] = {
      kind: "diff_file",
      path: f.path,
      ...(f.old_path ? { old_path: f.old_path } : {}),
      status: f.status,
      add,
      del,
      ...(reason ? { collapsed: true, reason } : {}),
      ...(lazy ? { lazy: true, actions: [{ label: "Load diff", on: { action: "load", args: { path: f.path } } }] } : {}),
      mark: { item: item(f.path) },
      children,
    };
    keys.push(fileKey);
  });
  // In stacks of a bounded size, as the plugin sends them.
  const stacks: string[] = [];
  for (let i = 0; i < keys.length; i += FILES_PART) {
    const key = `files:${stacks.length}`;
    nodes[key] = { kind: "stack", axis: "column", children: keys.slice(i, i + FILES_PART) };
    stacks.push(key);
  }
  nodes.files = { kind: "stack", axis: "column", children: stacks };
  return ["tree", "files"];
}

function changePage(c: Change, n?: number): J | undefined {
  const rev = n === undefined ? latest(c) : c.revisions.find((r) => r.n === n);
  if (!rev) return undefined;
  const frozen = n !== undefined;
  const page = frozen ? `change-${c.id}-r${rev.n}` : `change-${c.id}`;
  const nodes: Record<string, J> = {};
  // As the plugin's: the header, the views, the revision picker, what the revision says first, then the files.
  const top = ["head", "views"];
  const behind = c.behind ? ` · ${c.base} is ${c.behind} ahead` : "";
  nodes.head = { kind: "header", title: c.title, subtitle: `${where(c)}${behind}`, trailing: [] };
  if (c.pr) {
    nodes.pr = { kind: "button", label: `PR #${c.pr}`, icon: { symbol: "git" }, style: "secondary", on: { url: `${c.remote}/pulls/${c.pr}` } };
    nodes.head.trailing = ["pr"];
  }
  nodes.views = views(c, "branch", n, rev.commits.length);
  const picker = revisionPicker(c, rev.n, "branch");
  if (picker) {
    nodes.revisions = picker;
    top.push("revisions");
  }
  if (rev.n < latest(c).n) {
    nodes.newer = { kind: "notice", kicker: `r${latest(c).n} is newer`, tone: "accent", text: "This is an earlier revision of the change", on: { page: `change-${c.id}-r${latest(c).n}` } };
    top.push("newer");
  }
  if (c.state === "merged") {
    nodes.merged = { kind: "notice", kicker: "Merged", tone: "ok", text: `Merged into ${c.base}` };
    top.push("merged");
  }
  // A thread from a later revision is not on an earlier one; one outdated on the latest shows in place on its own.
  const threads = c.threads.map((t) => (frozen && rev.n !== latest(c).n && t.state !== "outdated" ? { ...t, file: -1 } : t));
  const files = filesInto(nodes, page, rev.files, threads, (path) => `change ${c.id} r${rev.n} · ${path}`);
  nodes.top = { kind: "stack", chat: c.topic, children: [...top, ...files] };
  return { title: c.title, root: "top", nodes };
}

/** How many commits a Commits view lists at first, and adds on each Show more. */
const COMMITS_STEP = 200;

function commitsPage(c: Change, n?: number): J | undefined {
  const rev = n === undefined ? latest(c) : c.revisions.find((r) => r.n === n);
  if (!rev) return undefined;
  const page = n === undefined ? `commits-${c.id}` : `commits-${c.id}-r${n}`;
  const all = commitsOf(c, rev);
  const shown = Math.min(all.length, shownCommits.get(page) ?? COMMITS_STEP);
  const nodes: Record<string, J> = {};
  const top = ["head", "views"];
  nodes.head = { kind: "header", title: c.title, search: true, search_label: "Search commits", subtitle: where(c) };
  nodes.views = views(c, "commits", n, all.length);
  const picker = revisionPicker(c, rev.n, "commits");
  if (picker) {
    nodes.revisions = picker;
    top.push("revisions");
  }
  if (rev.n < latest(c).n) {
    nodes.newer = { kind: "notice", kicker: `r${latest(c).n} is newer`, tone: "accent", text: "This is an earlier revision of the change", on: { page: `commits-${c.id}-r${latest(c).n}` } };
    top.push("newer");
  }
  const rows: string[] = [];
  for (const m of all.slice(0, shown)) {
    const key = `commit:${sha12(m.sha)}`;
    const [add, del] = bigStats.get(m.sha) ?? sum(commitFiles(c, m));
    nodes[key] = {
      kind: "row",
      title: m.subject,
      spans: [{ text: m.sha.slice(0, 8), mono: true, faint: true }, { text: `+${add} −${del}`, mono: true }, AGE(m.time)],
      search: [m.subject, m.author ?? "", m.sha],
      on: { page: `commit-${c.id}-${sha12(m.sha)}` },
    };
    rows.push(key);
  }
  nodes.list = { kind: "list", title: `${plural(all.length, "commit")}, newest first`, children: rows, empty: "No commits" };
  top.push("list");
  if (shown < all.length) {
    nodes.more = { kind: "button", label: `Show ${Math.min(COMMITS_STEP, all.length - shown)} more`, style: "secondary", on: { action: "more" } };
    top.push("more");
  }
  nodes.top = { kind: "stack", chat: c.topic, children: top };
  return { title: `Commits · ${c.title}`, root: "top", nodes };
}

/** The big change's commits' counts, which they carry without files. */
const bigStats = new Map<string, [number, number]>(bigChange(now).commits.map((c) => [c.sha, [c.add, c.del]]));

/** One commit's own diff: a page of its own, reached from Commits, without the views' control; its way back is marked `back`. */
function commitPage(c: Change, sha: string): J | undefined {
  const m = findCommit(c, sha);
  if (!m) return undefined;
  const page = `commit-${c.id}-${sha}`;
  const files = commitFiles(c, m);
  const [add, del] = bigStats.get(m.sha) ?? sum(files);
  const nodes: Record<string, J> = {};
  nodes.head = { kind: "header", title: m.subject, subtitle: `${m.sha.slice(0, 8)} · ${m.author ?? "Agent"} · +${add} −${del}`, trailing: [] };
  nodes.back = { kind: "button", label: "Back to commits", style: "ghost", back: true, on: { page: `commits-${c.id}` } };
  const keys = filesInto(nodes, page, files, m.threads ?? [], (path) => `commit ${m.sha.slice(0, 7)} · ${path}`);
  nodes.top = { kind: "stack", chat: c.topic, children: ["head", "back", ...keys] };
  return { title: m.subject, root: "top", nodes };
}

function workPage(c: Change): J {
  const w = c.work;
  const page = `work-${c.id}`;
  const nodes: Record<string, J> = {};
  nodes.top = { kind: "stack", chat: c.topic, children: ["head", "views", "notice"] };
  nodes.head = { kind: "header", title: c.title, subtitle: `${c.branch} → ${c.base} · uncommitted` };
  nodes.views = views(c, "work", undefined, latest(c).commits.length);
  if (w.sandbox) {
    nodes.notice = { kind: "notice", kicker: "Not on this host", tone: "muted", text: `This change's work tree is in the sandbox ${w.sandbox}: Uncommitted shows only work trees on this host.` };
    return { title: `Uncommitted · ${c.title}`, root: "top", nodes };
  }
  nodes.notice = { kind: "notice", kicker: "Not committed yet", tone: "ask", text: `Staged, unstaged and untracked changes in ${w.path}, read at ${hhmm(w.read)}. They are never part of a revision or merged state.` };
  if (!w.files.length) {
    nodes.none = { kind: "empty", title: "Nothing uncommitted", text: `The work tree matches the last commit on ${c.branch}.` };
    nodes.top.children.push("none");
    return { title: `Uncommitted · ${c.title}`, root: "top", nodes };
  }
  const keys = filesInto(nodes, page, w.files, w.threads, (path) => `uncommitted ${c.id} · ${path}`);
  nodes.top.children.push(...keys);
  return { title: `Uncommitted · ${c.title}`, root: "top", nodes };
}

/** What the agent changed since its latest turn began: the work tree's files after the first, which were there at its start. */
function turnFiles(c: Change): File[] {
  return c.work.files.slice(1).map((f) => ({ ...f, tree: undefined }));
}

function turnPage(c: Change): J {
  const w = c.work;
  const page = `turn-${c.id}`;
  const nodes: Record<string, J> = {};
  nodes.top = { kind: "stack", chat: c.topic, children: ["head", "views", "began"] };
  nodes.head = { kind: "header", title: c.title, subtitle: `${c.branch} → ${c.base} · this turn` };
  nodes.views = views(c, "turn", undefined, latest(c).commits.length);
  if (w.sandbox) {
    nodes.began = { kind: "notice", kicker: "Not on this host", tone: "muted", text: "This change's work tree is not on this host: This turn shows only work trees on this host." };
    return { title: `This turn · ${c.title}`, root: "top", nodes };
  }
  nodes.began = { kind: "row", kicker: "Turn began", spans: [{ time: w.read, style: "age" }, { text: "read again when you open this view or the agent's turn ends", faint: true }] };
  const files = turnFiles(c);
  if (!files.length) {
    nodes.none = { kind: "empty", title: "Nothing changed this turn", text: "The work tree is as it was when the turn began." };
    nodes.top.children.push("none");
    return { title: `This turn · ${c.title}`, root: "top", nodes };
  }
  const keys = filesInto(nodes, page, files, [], (path) => `change ${c.id} this turn · ${path}`);
  nodes.top.children.push(...keys);
  return { title: `This turn · ${c.title}`, root: "top", nodes };
}

/** A page of the plugin by id: `changes`, `agent-TOPIC`, `team-TOPIC`, `change-ID[-rN]`, `commits-ID[-rN]`, `commit-ID-SHA12`, `work-ID`; nothing for any other. */
export function diffPage(page: string): { title: string; root: string; nodes: Record<string, J> } | undefined {
  if (page === "changes") return listPage();
  const agent = /^agent-(.+)$/.exec(page);
  if (agent) return agentPage(agent[1]);
  const team = /^team-(.+)$/.exec(page);
  if (team) return teamPage(team[1]);
  const find = (id: string) => world.find((x) => x.id === id);
  const change = /^change-([a-z0-9]+)(?:-r(\d+))?$/.exec(page);
  if (change) {
    const c = find(change[1]);
    return c && changePage(c, change[2] ? Number(change[2]) : undefined);
  }
  const list = /^commits-([a-z0-9]+)(?:-r(\d+))?$/.exec(page);
  if (list) {
    const c = find(list[1]);
    return c && commitsPage(c, list[2] ? Number(list[2]) : undefined);
  }
  const one = /^commit-([a-z0-9]+)-([0-9a-f]{12})$/.exec(page);
  if (one) {
    const c = find(one[1]);
    return c && commitPage(c, one[2]);
  }
  const turn = /^turn-([a-z0-9]+)$/.exec(page);
  if (turn) {
    const c = find(turn[1]);
    return c && turnPage(c);
  }
  const work = /^work-([a-z0-9]+)$/.exec(page);
  if (work) {
    const c = find(work[1]);
    return c && workPage(c);
  }
  return undefined;
}

export function diffContributions(): J[] {
  return [
    { plugin: "diff", id: "changes", slot: "nav", label: "Changes", icon: { symbol: "git" }, order: 5, badge: changesBadge(), on: { page: "changes" } },
    { plugin: "diff", id: "changes", slot: "chat_menu", label: "Changes", icon: { symbol: "git" }, on: { action: "changes" } },
  ];
}

/** How long the plugin takes to read a file's hunks. */
const LOAD_MS = 250;

/**
 * The plugin's actions: the chat menu's Changes (that agent's changes), a lazy
 * file's Load diff (its hunks a moment later, by patch), and Show more commits.
 * The node and item are looked up in the page as published, as the worker does.
 */
export function diffAction(frame: J): J {
  const topic = frame.context?.topic;
  if (frame.node === "changes" && !frame.page) {
    if (typeof topic !== "string" || !topics[topic]) return { ok: false, message: "No such action" };
    return { ok: true, on: { page: `agent-${topic}` } };
  }
  const page = typeof frame.page === "string" ? frame.page : "";
  const node = diffPage(page)?.nodes[frame.node];
  const on = typeof frame.choice === "number" ? node?.ask?.choices?.[frame.choice]?.on : typeof frame.item === "number" ? node?.actions?.[frame.item]?.on : node?.on;
  if (on?.action === "close_deleted") {
    for (const c of world) if (ofDeleted(c) && (on.args.close === "all" || c.deleted === "gone")) c.state = "closed";
    diffHooks.changed();
    return { ok: true };
  }
  if (on?.action === "load") {
    setTimeout(() => {
      loaded.add(`${page}|${frame.node}`);
      diffHooks.changed();
    }, LOAD_MS);
    return { ok: true };
  }
  if (on?.action === "more") {
    if (!/^commits-([a-z0-9]+)(?:-r\d+)?$/.test(page)) return { ok: false, message: "No such action" };
    shownCommits.set(page, (shownCommits.get(page) ?? COMMITS_STEP) + COMMITS_STEP);
    diffHooks.changed();
    return { ok: true };
  }
  return { ok: false, message: "No such action" };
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

/** The change a page shows and the threads its marks join: the branch's, a commit's, or the work tree's. */
function threadsOf(page: string): { c: Change; threads: Thread[] } | undefined {
  const match = /^(change|commit|work)-([a-z0-9]+)(?:-([0-9a-f]{12}))?/.exec(page);
  const c = match && world.find((x) => x.id === match[2]);
  if (!c) return undefined;
  if (match[1] === "work") return { c, threads: c.work.threads };
  if (match[1] === "commit") {
    const m = findCommit(c, match[3]);
    return m ? { c, threads: (m.threads ??= []) } : undefined;
  }
  return { c, threads: c.threads };
}

/** Every thread a change has, on any of its views, for the next number. */
const allThreads = (c: Change) => [...c.threads, ...c.work.threads, ...c.revisions.flatMap((r) => r.commits.flatMap((m) => m.threads ?? []))];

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
    const on = threadsOf(mark.page);
    const file = /^[fh]:(\d+)/.exec(mark.node)?.[1];
    if (!on || file === undefined) continue;
    const hunk = mark.node.startsWith("h:");
    const thread: Thread = {
      file: Number(file),
      ...(hunk ? { node: mark.node, line: mark.end_line ?? mark.line } : {}),
      number: Math.max(0, ...allThreads(on.c).map((t) => t.number ?? 0)) + 1,
      state: "open",
      items: [{ who: "owner", text: mark.note, time: Date.now() }],
    };
    on.threads.push(thread);
    on.c.updated = Date.now();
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

/** `/page-marks` lists the page-mark sends the mock took; `/diff?perf=inline|lazy` sends the big change as an older plugin did, or as now; `/diff?deleted=ID:gone,ID:there` deletes those changes' chats. */
export function diffRoute(url: URL): Response | undefined {
  if (url.pathname === "/page-marks") return Response.json(pageMarkSends);
  if (url.pathname === "/diff") {
    const perf = url.searchParams.get("perf");
    if (perf) diffWorld.inline = perf === "inline";
    for (const one of url.searchParams.get("deleted")?.split(",") ?? []) {
      const [id, branch] = one.split(":");
      const c = world.find((c) => c.id === id);
      if (c) c.deleted = branch === "gone" ? "gone" : "there";
    }
    diffHooks.changed();
    return new Response("ok");
  }
  return undefined;
}
