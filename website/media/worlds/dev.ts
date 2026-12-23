// The developer world: Mara, a backend developer, with eight agents in atlas-api,
// atlas-web, and infra, and a Master. It starts from the mock's own demo world
// (MOCK_DEMO=1) and replaces what that leaves from the test fixtures.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { type J, type Mock, connections, hour, minute, swapWords, tools, usage } from "./lib";

export default function dev(m: Mock) {
  const w = m.world;
  const t = tools(m);
  const { now, ago, said, working } = t;
  connections(m, "mara-k");
  // The mock's drawn pictures stand in for the opt-in pictures plugin's; the agents here have none.
  for (const topic of Object.values(w.topics)) if (topic.avatar?.generated) delete topic.avatar;

  // No project file waits for anything, and nothing of the test fixtures' is left.
  w.projectFiles.length = 0;
  for (const bag of [w.todos, w.progress, w.startedBy]) for (const k of Object.keys(bag)) delete bag[k];
  w.startedBy.t7 = "nightly-audit";
  w.demoEnded.splice(0, w.demoEnded.length,
    { id: "history-seed", provider: "codex", project: "infra", title: "Bump base images", state: "exited", updated_ms: now - 86 * minute, conversation_key: "k-seed" },
    { id: "history-a11y", provider: "codex", project: "atlas-web", title: "Accessibility pass", state: "exited", updated_ms: now - 26 * hour, conversation_key: "k-a11y" },
    { id: "history-seed-data", provider: "claude", project: "atlas-api", title: "Seed staging data", state: "exited", updated_ms: now - 29 * hour, conversation_key: "k-seed-data" },
    { id: "history-flags", provider: "claude", project: "atlas-web", title: "Remove the old feature flags", state: "exited", updated_ms: now - 3 * 24 * hour, conversation_key: "k-flags" },
  );
  Object.assign(w.details, { question: "Where should the limiter keep its counters?", approval: "Run pnpm db:migrate --env staging", running: "Running the tests" });
  w.topics.t1.detail = "Bash(cargo test auth:: --no-fail-fast)";
  w.topics.t5.detail = "Edit(src/ui/Field.tsx)";
  w.topics.t6.detail = "Bash(pg_upgrade --check)";
  w.topics.t8.detail = "Bash(vendetta agent team)";

  const lines: Record<string, string> = {
    t1: "Fifty runs in a row pass with the lease read before the sleep.",
    t5: "Field and Select take ref as a plain prop now; running the browser tests.",
    t6: "The check passes for every extension but pg_cron, which needs 1.6.4 first.",
    t8: "Two reviewed PRs are safe to merge; rate limiting waits on Mara's answer.",
  };
  m.custom.runningLine = (topic: string) => lines[topic];

  usage(m, {
    master: [84_200, 1_000_000, 96], t1: [312_400, 1_000_000, 418], t3: [141_900, 1_000_000, 203], t7: [38_100, 1_000_000, 44], t8: [96_700, 1_000_000, 131],
    t4: [88_300, 272_000, 74], t5: [164_800, 272_000, 187], t2: [61_200, 200_000, 52], t6: [118_500, 200_000, 139],
  });

  // MARK: Conversations

  w.messages.length = 0;
  for (const k of Object.keys(w.drafts)) delete w.drafts[k];

  said("master", 34, "owner", "What needs me this morning?");
  said("master", 33, "agent", "Two things:\n\n1. **Add rate limiting** asks where the limiter should keep its counters.\n2. **Checkout redesign** needs your approval to run a migration on staging.\n\nThe others are moving. The nightly audit found one advisory; the details are in its chat.");

  said("t1", 48, "owner", "The auth suite fails about one run in five on CI. Find out why and fix it.");
  working(
    "t1", 2,
    "I'll reproduce it first by running the auth tests in a loop. " +
      "A failure this rare with no code change points at timing, not logic. The session expiry test is the only one that sleeps, so that's where to look first. " +
      "It fails about one run in five: `session_expires` races the lease timer. The test sleeps for the lease's exact length, so whichever wakes first wins.\n\n⏺ Bash(cargo test auth:: --no-fail-fast)\n⏺ Read(src/auth/lease.rs)\n⏺ Edit(tests/auth/session.rs)",
    [["Reproduce the failure", "done"], ["Find the race", "done"], ["Fix the race", "active"], ["Run the suite 50 times", "pending"]],
    { thinking: [1] },
  );

  said("t2", 21, "owner", "Rate limit the public API, per key.");
  said("t2", 20, "agent", "The limiter layer is ready to write in `src/http/middleware.rs`. One call is yours first.");
  m.questions.ask(
    "t2", "rate",
    [{
      question: "Where should the limiter keep its counters?",
      options: [
        { label: "Redis", detail: "Shared across instances" },
        { label: "In memory", detail: "Simplest, per process" },
        { label: "Postgres", detail: "No new infrastructure" },
      ],
      recommended: 0,
    }],
    { then: "Redis it is. I'm writing the limiter layer with a sliding window per key now.", ts: ago(19), live: false },
  );

  said("t4", 95, "owner", "Review the open PRs and tell me which are safe to merge.");
  said("t4", 90, "agent", "I reviewed the four open PRs:\n\n| PR | Verdict | Why |\n| --- | --- | --- |\n| #412 Retry budget | Merge | Well tested |\n| #415 Tracing spans | Merge | Only logging |\n| #418 Token refresh | Changes | Races on expiry |\n| #421 Bulk import | Hold | Needs an index |");
  said("t4", 89, "agent", "#412 and #415 are safe to merge. I left comments on #418 and #421.");

  said("t3", 16, "owner", "Ship the new checkout behind the flag.");
  said("t3", 12, "agent", "The redesign is ready behind `checkout_v2`. Staging needs one new table first.");
  w.add({
    topic: "t3", from: "agent", ts: ago(11), text: "Approval needed\n\nBash: pnpm db:migrate --env staging\nApply the checkout_sessions migration to staging", format: "plain",
    approval: { tool: "Bash", title: "Apply the checkout_sessions migration to staging", code: "pnpm db:migrate --env staging", reason: "Commands that change a database need approval." },
    buttons: [[{ text: "Allow once", data: "a:t3dialog:allow" }, { text: "Deny", data: "a:t3dialog:deny", role: "cancel" }]],
  });

  said("t5", 30, "owner", "Upgrade to React 19 and fix whatever breaks.");
  working(
    "t5", 4,
    "The upgrade itself was clean. Two components still pass `ref` through `forwardRef` in a way 19 warns about, so I'm moving them to plain props.\n\n⏺ Bash(pnpm test)\n⏺ Edit(src/ui/Field.tsx)",
    [["Bump React and types", "done"], ["Fix ref warnings", "active"], ["Run the browser tests", "pending"]],
  );

  said("t6", 40, "owner", "Plan the Postgres 17 upgrade and rehearse it on staging.");
  working(
    "t6", 6,
    "Staging is restored from last night's backup. Running the compatibility check before the rehearsal.\n\n⏺ Bash(pg_upgrade --check)",
    [["Restore staging", "done"], ["Compatibility check", "active"], ["Rehearse the upgrade", "pending"], ["Write the runbook", "pending"]],
  );

  said("t8", 26, "owner", "You manage agents in atlas-api. Your team: Add rate limiting, Review open PRs.\n\nThe owner asks:\nGet 2.4 ready to ship by Friday.");
  working(
    "t8", 3,
    "Rate limiting is waiting on your call about the counters; the PR review is done. Checking which reviewed PRs block 2.4.\n\n⏺ Bash(vendetta agent team)",
    [["Read the team's progress", "done"], ["Sort out what blocks 2.4", "active"], ["Report to the owner", "pending"]],
  );

  said("t7", 300, "owner", "Run the dependency audit and report anything new.", { origin: { kind: "schedule", name: "nightly-audit" } });
  said("t7", 295, "agent", "One new advisory since yesterday: `tar` 7.4 has a path traversal fix in 7.4.3. It only runs at build time, so the risk is low. I opened #427 with the bump.");

  // MARK: Tasks and schedules

  w.setTasks([
    t.task("task-1", "Renew the TLS certificate", { priority: "high", project_ids: ["infra"], deadline: { date: w.day(-1), zone: w.tasksZone } }),
    t.task("task-2", "Review the Q4 roadmap", { scheduled: { instant: t.hoursFromNow(2), zone: w.tasksZone } }),
    t.task("task-3", "Approve the checkout copy", { status: "in_progress", project_ids: ["atlas-web"], scheduled: { date: w.day(0), zone: w.tasksZone } }),
    t.task("task-4", "Rotate the staging API keys", { priority: "urgent", project_ids: ["atlas-api"], deadline: { instant: new Date(now + 2 * 24 * hour).toISOString(), zone: w.tasksZone } }),
    t.task("task-5", "Read the Postgres 17 release notes", { priority: "low", project_ids: ["infra"] }),
    t.task("task-6", "Plan the team offsite", { details: "- Pick dates in March\n- Shortlist two venues", snoozed_until: new Date(now + 3 * 24 * hour).toISOString() }),
    t.task("task-7", "Write the 2.4 release notes", { project_ids: ["atlas-api"], scheduled: { date: w.day(1), zone: w.tasksZone } }),
    t.task("task-8", "Reply to the pen test report", { priority: "high", project_ids: ["infra"], deadline: { date: w.day(3), zone: w.tasksZone } }),
  ]);
  t.realTiming();
  const at = (cron: string, daysBack: number) => {
    const [mi, h] = cron.split(" ").map(Number);
    const d = new Date(now);
    return new Date(d.getFullYear(), d.getMonth(), d.getDate() - daysBack, h, mi).getTime();
  };
  /** How many days ago the last runs on these weekdays were (0 is Sunday). */
  const daysBack = (days: number[]) => [...Array(30).keys()].filter((d) => days.includes(new Date(at("0 0", d)).getDay()));
  const [weekdays, mondays] = [daysBack([1, 2, 3, 4, 5]), daysBack([1])];
  w.setSchedules([
    { schedule: t.job("nightly-audit", "infra", "Run the dependency audit and report anything new.", { cron: "0 3 * * *" }), recovery_needed: false, last_outcome: { status: "submitted", at_ms: at("0 3", 0), occurrence: "minute:1" } },
    { schedule: t.job("weekly-pr-sweep", "atlas-api", "Review the open PRs and tell me which are safe to merge.", { cron: "0 9 * * 1", provider: "codex" }), recovery_needed: false, last_outcome: { status: "submitted", at_ms: at("0 9", mondays[0]), occurrence: "minute:2" } },
    { schedule: t.job("staging-smoke", "atlas-web", "Run the smoke tests against staging.", { cron: "30 7 * * 1-5" }), recovery_needed: true, last_outcome: { status: "failed", at_ms: at("30 7", weekdays[0]), occurrence: "minute:3" } },
    { schedule: t.job("deploy-review", "atlas-api", "A deploy finished. Read its log and tell me if anything looks off.", { new: undefined, reuse: true }), conversation: { provider: "claude", session_id: "sess-deploy-review", conversation_key: "k-t8", since_ms: now - 51 * hour }, recovery_needed: false, last_outcome: { status: "submitted", at_ms: now - 3 * hour, occurrence: "webhook:deploy:run-41" } },
  ]);
  const run = (id: string, occurrence: string, started: number, status: string, extra: J = {}) => ({ id, occurrence, status, started_ms: started, finished_ms: started + 3000, ...extra });
  const runsOf = (id: string) => {
    const session = w.schedules.find((r: J) => r.schedule.id === id)?.schedule.tmux_session;
    const receipt = { receipt: { action: "new", tmux_session: session } };
    if (id === "nightly-audit") return [0, 1, 2, 3, 4, 5, 6].map((d) => run(id, `minute:${30 - d}`, at("0 3", d), "submitted", { ...receipt, ...(d === 0 ? { topic: "t7" } : {}) }));
    if (id === "weekly-pr-sweep") return mondays.slice(0, 3).map((d) => run(id, `minute:${20 - d}`, at("0 9", d), "submitted", receipt));
    if (id === "staging-smoke")
      return [
        run(id, "minute:14", at("30 7", weekdays[0]), "failed", { error: "The agent did not start: atlas-web's session was busy with an approval" }),
        ...weekdays.slice(1, 5).map((d) => run(id, `minute:${13 - d}`, at("30 7", d), "submitted", receipt)),
      ];
    if (id === "deploy-review")
      return [
        run(id, "webhook:deploy:run-41", now - 3 * hour, "submitted", { receipt: { action: "prompted", tmux_session: session } }),
        run(id, "webhook:deploy:run-40", now - 27 * hour, "submitted", { receipt: { action: "prompted", tmux_session: session } }),
        run(id, "webhook:deploy:run-39", now - 51 * hour, "submitted", { receipt: { action: "new", tmux_session: session } }),
      ];
    return [];
  };

  // MARK: What the clips need

  // Three messages wait for the end of the auth agent's turn.
  w.queues.t1 = { items: [{ id: "q1", text: "Then run clippy and fix what it finds." }, { id: "q2", text: "Open a PR when the suite is green." }, { id: "q3", text: "Add a line to the changelog." }], paused: false };

  // The checkout agent's screenshot of the page it built, to mark.
  const png = readFileSync(join(import.meta.dir, "assets/checkout.png"));
  const shot = m.media.keep(png, "image/png", "checkout-v2.png", { width: 1680, height: 1050 });
  w.blobs[shot.id] = { mime: "image/png", data: png.toString("base64") };
  m.custom.beats.screenshot = () => {
    t.live({ topic: "t5", from: "agent", kind: "image", text: "", format: "plain", blob: shot });
    t.live({ topic: "t5", from: "agent", text: "The new checkout on staging, at 1120 wide. Mark anything that looks off." });
  };

  // The auth fix as a change with one revision, to read and comment on.
  const h = m.diff.hunk;
  const sha = (seed: string) => (seed + w.sha(seed)).slice(0, 40);
  m.diff.arrangeChanges([
    {
      id: "c2a91", title: "Stop session_expires racing the lease timer", project: "atlas-api", branch: "fix/auth-flake", base: "main", behind: 0, topic: "t1", state: "open", updated: ago(3),
      remote: "https://git.atlas.example/atlas/atlas-api", pr: 431,
      revisions: [{
        n: 1,
        commits: [{ sha: sha("9be41c2"), subject: "auth: read the lease before sleeping in session_expires", author: "Claude", time: ago(3) }],
        files: [
          { path: "tests/auth/session.rs", status: "modified", hunks: [h("@@ -41,13 +41,16 @@ async fn session_expires() {", 41, 41, `
 async fn session_expires() {
     let app = TestApp::spawn().await;
     let session = app.login("mara").await;
-    // The lease is 2 s; wait it out.
-    tokio::time::sleep(Duration::from_secs(2)).await;
+    // Wait until the lease itself says it is over, then one tick more.
+    let lease = app.leases().get(session.id).await.unwrap();
+    tokio::time::sleep_until(lease.expires_at()).await;
+    tokio::time::sleep(app.leases().tick()).await;
     let reply = app.get("/me").bearer(&session.token).send().await;
-    assert_eq!(reply.status(), 401);
+    assert_eq!(reply.status(), StatusCode::UNAUTHORIZED);
+    assert!(app.leases().get(session.id).await.is_none());
 }
`)] },
          { path: "src/auth/lease.rs", status: "modified", hunks: [h("@@ -72,6 +72,16 @@ impl Leases {", 72, 72, `
         self.sweep(now).await;
     }
 
+    /// When the lease ends, as the sweeper sees it.
+    pub fn expires_at(&self) -> Instant {
+        self.started + self.length
+    }
+
+    /// How often the sweeper runs.
+    pub fn tick(&self) -> Duration {
+        self.every
+    }
+
     async fn sweep(&self, now: Instant) {
         let mut held = self.held.lock().await;
         held.retain(|_, lease| lease.expires_at() > now);
`)] },
        ],
      }],
      threads: [],
      work: { path: "/home/me/projects/atlas-api", read: ago(1), files: [], threads: [] },
    },
    {
      id: "c77d0", title: "Move Field and Select off forwardRef", project: "atlas-web", branch: "chore/react-19", base: "main", behind: 2, topic: "t5", state: "open", updated: ago(9),
      remote: "https://git.atlas.example/atlas/atlas-web",
      revisions: [{ n: 1, commits: [{ sha: sha("41aa0e7"), subject: "ui: ref as a prop in Field and Select", author: "Codex", time: ago(9) }], files: [{ path: "src/ui/Field.tsx", status: "modified", hunks: [h("@@ -8,9 +8,7 @@ import { cx } from \"../cx\";", 8, 8, `
-export const Field = forwardRef<HTMLInputElement, FieldProps>(function Field({ label, ...rest }, ref) {
+export function Field({ label, ref, ...rest }: FieldProps & { ref?: Ref<HTMLInputElement> }) {
   return (
     <label className={cx("field")}>
       <span>{label}</span>
       <input ref={ref} {...rest} />
     </label>
   );
-});
+}
`)] }] }],
      threads: [],
      work: { path: "/home/me/projects/atlas-web", read: ago(2), files: [], threads: [] },
    },
    {
      id: "c5e13", title: "Bump tar to 7.4.3", project: "infra", branch: "deps/tar-7.4.3", base: "main", behind: 0, topic: "t7", state: "merged", updated: ago(280),
      remote: "https://git.atlas.example/atlas/infra", pr: 427,
      revisions: [{ n: 1, commits: [{ sha: sha("0c9d7f1"), subject: "deps: tar 7.4.3", author: "Claude", time: ago(290) }], files: [{ path: "package.json", status: "modified", hunks: [h("@@ -21,7 +21,7 @@", 21, 21, `
     "semver": "^7.6.3",
-    "tar": "^7.4.0",
+    "tar": "^7.4.3",
     "undici": "^6.21.0"
`)] }] }],
      threads: [],
      work: { path: "/home/me/projects/infra", read: ago(200), files: [], threads: [] },
    },
  ]);

  // A plugin of Mara's own: one short program that lists deploys, and its page in every app.
  let deploys = false;
  const deploy = (n: number, what: string, minutes: number, ok = true) => ({ kind: "row", title: `#${n} ${what}`, project: { name: "atlas-api" }, spans: [ok ? { text: "Live", tone: "ok" } : { text: "Rolled back", tone: "alarm" }, { text: `${40 + (n % 7) * 6}s`, mono: true }, { time: ago(minutes), style: "age" }] });
  m.custom.contributions = () => (deploys ? [{ plugin: "deploys", id: "deploys", slot: "nav", label: "Deploys", icon: { symbol: "server" }, order: 6, on: { page: "deploys" } }] : []);
  m.custom.page = (plugin: string, page: string) =>
    deploys && plugin === "deploys" && page === "deploys"
      ? {
          title: "Deploys", root: "top",
          nodes: {
            top: { kind: "stack", children: ["head", "rows"] },
            head: { kind: "header", title: "Deploys", subtitle: "atlas-api · production · 5 this week" },
            rows: { kind: "list", children: ["d41", "d40", "d39", "d38", "d37"] },
            d41: deploy(41, "Retry budget for outbound calls", 180), d40: deploy(40, "Tracing spans on the queue workers", 27 * 60), d39: deploy(39, "Bulk import index", 51 * 60, false),
            d38: deploy(38, "Token refresh window", 3 * 24 * 60), d37: deploy(37, "Postgres pool size from config", 4 * 24 * 60),
          },
        }
      : undefined;
  // The flaky-test agent asks for the token that opens its pull request.
  m.custom.beats.secret = async () => {
    const card = (await m.load("secrets")).addSecretCard("read", "t1", undefined, true);
    card.text = "Fix flaky auth tests asks for GitHub PAT (password, Agents, Proton Pass)";
    Object.assign(card.secret, { requester: { name: "Fix flaky auth tests", provider: "claude", project: "atlas-api" }, reason: "Open the pull request for the fix", command: "gh pr create --fill" });
    m.engine.emit({ type: "message", message: card });
    return "ok";
  };
  // Titles first: the names below are also words in them.
  const issues = {
    "Rest timer keeps running after the training ends": "Rate limiter counts a retry twice",
    "Move backups to the new NAS": "Move backups to the new region",
    "Dark mode colours in the sidebar": "Dark mode colours in the account menu",
    "Index the kernel notes by subsystem": "Index the runbooks by service",
    "Log sets with a single tap": "Send Retry-After with every 429",
    "Faster startup when many chats are kept": "Faster first load of the dashboard",
    "Same on the iPhone app.": "Same on my phone.",
    "me/vendetta": "atlas/web", "me/peak-coach": "atlas/api", "me/homelab": "atlas/infra", "me/notes": "atlas/runbooks",
    vendetta: "atlas-web", "peak-coach": "atlas-api", homelab: "infra", notes: "hub",
    ana: "ines", bo: "theo", cy: "noor",
  };
  m.custom.pageFilter = (plugin: string, _page: string, built: J) => (plugin === "forges" ? swapWords(built, issues) : built);

  m.custom.beats.plugin = () => {
    deploys = true;
    m.engine.emit({ type: "topic", topic: w.topics.master });
  };
  // The scheduler lists runs oldest first.
  m.custom.scheduleHistory = (id: string) => [...runsOf(id)].reverse();
}
