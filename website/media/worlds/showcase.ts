// The company world with more of the product in view, for the site's per-capability stills:
// a turn with thinking, tools, a plan, and subagents; ended conversations; a limited and a
// stale agent; a multi-step question and one of Claude's own dialogs; alerts and a timer;
// a voice note; screenshots an agent sent; and tasks with dates for the calendar.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import company from "./company";
import { type J, type Mock, hour, minute, peopleAs, swapWords, tools } from "./lib";

export default async function showcase(m: Mock) {
  company(m);
  const w = m.world;
  const t = tools(m);
  const { now, said, working, ago } = t;
  const P = "\u2029";

  said("master", 25, "owner", "What needs me today?");
  said("master", 24, "agent", "Three things, most urgent first:\n\n1. **Inbox triage** asks whether to refund Harbor Yoga's double charge (€49).\n2. **Plan migration** needs two choices before it writes the yearly plans.\n3. **VAT on exports** waits for you to allow an edit to the invoice template.\n\nEngineering is on track: **Refund flow** has eleven of twelve tests passing. Growth is waiting on your pick of team plan price.");

  // A Claude turn under way: a response, its thinking, tools, another response, and the plan.
  t.agent("r1", "Refund flow", "running", "g-nw", "claude", { managers: ["eng"], muted: true, tools: [{ name: "Bash", detail: "pnpm test refunds" }], created_ms: ago(40) });
  said("r1", 38, "owner", "Refunds for double charges should go through one function with an idempotency key. Build it and test it against last month's webhooks.", { origin: { kind: "agent", name: "Engineering lead", topic: "eng" } });
  working(
    "r1", 1,
    "Reading how the webhook handler charges today." + P +
      "The second charge for Harbor Yoga came from a retried `invoice.paid` webhook. The handler charges before it records the event, so a retry inside the same second charges again. An idempotency key from the event id closes that, and a refund can use the same key to find the charge." + P +
      "The handler now records the event before it charges, keyed by the event id.\n\n⏺ Read(src/billing/webhooks.ts)\n⏺ Edit(src/billing/webhooks.ts)\n⏺ Edit(src/billing/refunds.ts)\n⏺ Bash(pnpm test refunds)" + P +
      "Eleven of twelve tests pass. The last one replays two webhooks 40 ms apart; it needs the lock taken before the read.",
    [["Find where the double charge comes from", "done"], ["Key charges by the event id", "done"], ["One refund function", "active"], ["Replay last month's webhooks", "pending"]],
    { thinking: [1, 3] },
  );
  m.engine.setSubagents("r1", [
    { id: "sa-replay", description: "Replay October's webhooks against the new handler", status: "running", kind: "general-purpose", model: "claude-sonnet-5-5", started_ms: now - 4 * minute, activity: "Replaying 1,912 events", tools: [{ name: "Bash", detail: "pnpm replay --month 2026-10", done: false }] },
    { id: "sa-find", description: "Find every caller of chargeInvoice", status: "running", kind: "Explore", model: "claude-haiku-5-5", started_ms: now - 2 * minute, activity: "Reading the callers", tools: [{ name: "Grep", detail: "chargeInvoice in src", done: true }, { name: "Read", detail: "src/billing/plans.ts" }] },
    { id: "sa-review", description: "Review the refund diff", status: "pending", kind: "code-reviewer", started_ms: now - 10_000 },
  ]);

  // The Engineering lead's plan for the week, as `vendetta agent plan set` keeps it.
  const items: [string, string, string][] = [["1", "done", "Invoice exports"], ["2", "done", "Key charges by the event id"], ["3", "active", "One refund function"], ["4", "active", "Recurring events across clock changes"], ["5", "pending", "Replay October's webhooks"], ["6", "pending", "Report to the Chief of staff"]];
  const count = (st: string) => items.filter(([, s]) => s === st).length;
  w.progress.eng = { id: "p-eng", rev: 3, phases: [{ name: "This week", items: items.map(([id, status, text]) => ({ id, status, text })) }], summary: { abandoned: 0, active: count("active"), blocked: 0, done: count("done"), pending: count("pending"), total: items.length, last_done: { id: "2", status: "done", text: "Key charges by the event id" } } };

  // Ended conversations, for History.
  t.agent("x1", "Q3 churn report", "exited", "g-nw", "claude", { created_ms: now - 3 * 24 * hour });
  said("x1", 3 * 24 * 60 - 5, "owner", "Why did churn go up in September?", { history: true });
  said("x1", 3 * 24 * 60 - 40, "agent", "Most of September's churn came from studios that never connected a calendar. The report is in `reports/q3-churn.md`.", { history: true });
  t.agent("x2", "Move invoices to the new schema", "exited", "g-nw", "codex", { created_ms: now - 5 * 24 * hour });
  said("x2", 5 * 24 * 60 - 90, "agent", "All 18,240 invoices are on the new schema; the old table is renamed `invoices_old` until Friday.", { history: true });
  // Stopped days ago: auto-delete removes them in a few days unless kept.
  w.stoppedMs.x1 = now - 5 * 24 * hour;
  w.stoppedMs.x3 = now - 24 * hour;
  t.agent("x3", "Landing page copy", "exited", "g-nw", "claude", { created_ms: now - 26 * hour });
  said("x3", 25 * 60, "agent", "The three headline variants are in `copy/landing.md`.", { history: true });

  // At its usage limit, and one whose status went quiet.
  t.agent("lim", "Ad copy variants", "limited", "g-nw", "claude", { managers: ["growth"], muted: true, limit_resets_ms: now + 130 * minute });
  said("lim", 50, "agent", "Six variants written; the last two wait for the limit to reset.");
  t.agent("st", "Search tuning", "unknown", "g-nw", "codex", { stale_ms: now - 3 * hour });
  said("st", 3 * 60 + 5, "agent", "Re-indexing the help centre with the new synonyms.");

  // A question in two steps, and Claude's own dialog in its terminal.
  t.agent("pm", "Plan migration", "question", "g-nw", "claude", { managers: ["eng"], muted: true });
  said("pm", 15, "owner", "Plan the move from monthly to yearly plans for existing customers.", { origin: { kind: "agent", name: "Engineering lead", topic: "eng" } });
  said("pm", 9, "agent", "The migration needs two choices from you before I write it.");
  m.questions.ask("pm", "plans", [
    { header: "Who", question: "Which customers move first?", options: [{ label: "New signups only", detail: "Existing customers stay monthly" }, { label: "Everyone at renewal" }, { label: "Everyone now, prorated" }], recommended: 1 },
    { header: "Price", question: "What should yearly cost?", options: [{ label: "10 months' price" }, { label: "11 months' price" }, { label: "Same as monthly × 12" }], recommended: 0 },
  ], { notes: true, then: "Thanks. Writing the migration for renewals at ten months' price.", ts: ago(8), live: false });

  t.agent("ef", "VAT on exports", "question", "g-nw", "claude", { managers: ["eng"], muted: true });
  said("ef", 6, "owner", "Add the reverse-charge note to EU invoices.");
  said("ef", 5, "agent", "The note goes into the PDF template.");
  m.questions.ask("ef", "edit", [
    { header: "Edit", question: "Do you want to make this edit to templates/invoice.html?", options: [{ label: "Yes" }, { label: "Yes, allow all edits during this session" }, { label: "No, and tell Claude what to do differently" }], custom: false },
  ], { dialog: true, then: "Editing the template.", ts: ago(4), live: false });

  w.topics.pm.detail = "Which customers move first?";
  w.topics.ef.detail = "Edit templates/invoice.html?";

  // Alerts and a timer in the Chief of staff's chat.
  said("chief", 30, "agent", "Stripe: the refund for Harbor Yoga is waiting for approval.", { format: "plain", alert: "bell", origin: { kind: "plugin", name: "webhooks" } });
  said("chief", 3, "agent", "Board call", { format: "plain", timer: { id: "alert-board", ends_ms: now + 9 * minute + 30_000, state: "running" } });

  // A voice note to the Help centre agent and its reply, to listen to.
  w.add({ topic: "s2", from: "owner", ts: ago(70), kind: "voice", text: "", format: "plain", blob: w.blob("audio/wav", w.tone(5.2, 200), { duration: 5 }), transcript: "Write a help page for moving a booking to another day. People keep asking support how.", outcome: "accepted" });
  said("s2", 66, "agent", "Added **Move a booking** to the help centre: where the button is, what the customer sees, and what happens to a deposit. Support can link it from the macro.");

  // Screenshots the pricing test agent sent.
  const png = readFileSync(join(import.meta.dir, "assets", "northwind-checkout.png"));
  const shot = w.blob("image/png", png.toString("base64"), { width: 1280, height: 800, file_name: "checkout-team-plan.png" });
  said("g1", 120, "owner", "Show me the checkout with the team plan.");
  w.add({ topic: "g1", from: "agent", ts: ago(118), kind: "image", text: "", format: "plain", blob: shot });
  said("g1", 117, "agent", "The checkout with the team plan selected. The total and the plan card disagree by €2; I'll fix the rounding once a plan is chosen.");


  // Background work after a turn ended, a start that failed, and the stale one above.
  t.agent("bg", "Nightly calendar import", "running", "g-nw", "claude", { managers: ["eng"], muted: true, background: { jobs: 2, since_ms: ago(12) } });
  said("bg", 14, "owner", "Import last night's calendars from the 18 studios that connected Google and check for double bookings.");
  said("bg", 12, "agent", "Both imports run in the background: one per calendar provider. I'll report double bookings once they finish; the first 9 studios are clean so far.");
  t.agent("tax", "Stripe tax audit", "starting", "g-nw", "codex", { start: { phase: "failed", reason: "It exited before it took input: pnpm: command not found in the sandbox's PATH.", since_ms: ago(1), retry: true } });
  said("tax", 2, "owner", "Check every EU invoice since July for the right VAT rate and list the ones to correct.");

  // Settings and Sharing as the admin: Ilya shares northwind with Mira and Jonas.
  peopleAs(m, {
    '"vendetta"': '"northwind"', "project:vendetta": "project:northwind", "s-vendetta-ana": "s-northwind-mira",
    xdealer: "northwind-site", dotfiles: "ops-notes", pinebox: "studio-crm", groceries: "pricing-lab", shop: "mobile-app",
    "ana-k": "mira-nw", ana: "mira", Ana: "Mira", boris: "jonas", Boris: "Jonas", georgi: "ilya", Georgi: "Ilya",
    humanizer: "brand-voice", "Remove signs of AI writing": "Northwind's tone for customer emails",
    "writing-plans": "release-notes", "Plans for multi-step work": "Writes release notes from merged changes",
    "refero-design": "ui-kit", "UI design research": "Northwind's components and colours",
    "systematic-debugging": "incident-review", "Find the cause before fixing": "Timeline and cause before a fix",
    "proton-pass": "keyring", brave: "browser",
  }, ["cleo", "dana"]);
  const person = (name: string, display_name: string) => ({ name, display_name, admin: false, me: false, state: "linked" });
  w.sharing.arrange({
    me: { name: "ilya", display_name: "Ilya" },
    people: [{ name: "ilya", display_name: "Ilya", admin: true, me: true, state: "linked" }, person("mira", "Mira"), person("jonas", "Jonas")],
    given: [{ id: "s-northwind-mira", project: "northwind", person: "mira", name: "Mira", created_ms: now - 9 * 24 * hour }],
    projects: { ilya: [{ name: "northwind", state: "running", repo: "/home/me/projects/northwind", origin: "existing", image_current: true, memory: "8g", agents: 4, shares: [{ id: "s-northwind-mira", name: "Mira" }] }], mira: [], jonas: [] },
  });

  // The worker's MCP gateway, the Resources page, and the Secrets page, in this world's names.
  const words = {
    '"vendetta"': '"northwind"', "_project-vendetta": "_project-northwind", "Tools for vendetta": "Tools for northwind", "vendetta · project": "northwind · project", "token · vendetta": "token · northwind",
    arch: "desk", bambu: "stripe", camera_snapshot: "list_refunds", get_printer_status: "get_balance", pause_print: "create_refund", "printer-cam": "sentry",
    homelab: "ops", karakeep_search_bookmarks: "search_docs", plane_cycle: "linear_cycle", plane_workitem: "linear_issue", posthog_query: "analytics_query",
    search_console_inspect_url: "seo_inspect_url", windmill_run_script: "run_job", weather: "calendar", "old-feed": "old-status", "tools-ana": "tools-mira", Ana: "Mira",
    "Release notes": "Refund flow", Release: "Refund flow", "publish v1.2": "refund a test charge", "Deploy bot": "Deploy preview", Migrate: "Move invoices",
    "Fix the login flow": "Refund flow", "Resources plugin": "Calendar sync", "Invoice export": "Invoice exports", rustc: "node", "isim-runtime": "postgres", brave: "chrome",
    groceries: "pricing-lab", '"billing"': '"northwind-site"', '"web"': '"northwind"', '"infra"': '"northwind"', "Cloudflare deploy": "Preview deploy", "owner@example.test": "ilya@northwind.example",
  };
  m.custom.pageFilter = (_plugin: string, _page: string, built: J) => swapWords(built, words);
  (await m.load("tools")).toolsRoute(new URL("http://mock/mcp-gateway?state=ready"));
  (await m.load("resources")).resourcesRoute(new URL("http://mock/resources?on=1&variant=full&move=0"));

  // Plugins (Settings, Advanced): two installed, one waiting to install, the index's.
  const plugin = (title: string, detail: string, extra: J = {}) => ({ kind: "toggle_row", title, detail, ...extra });
  const pluginNodes: Record<string, J> = {
    header: { kind: "header", title: "Plugins", subtitle: "3 installed, 2 on" },
    "job:4": plugin("invoice-mailer 0.2.0", "Your Claude login · Network: api.postmark.example · Runs a timer every hour", { status: "Waiting for you", tone: "ask", actions: [{ label: "Install", on: { action: "install", args: { job: 4 } } }, { label: "Discard", on: { action: "discard", args: { job: 4 } } }] }),
    jobs: { kind: "section", title: "To confirm", children: ["job:4"] },
    "installed:linear-sync": plugin("linear-sync", "0.4.1 · git.example.dev/northwind/linear-sync at 3fa81c0d92e1 · Mirrors Linear issues into Issues", { value: true, on: { action: "enable", args: { name: "linear-sync", on: false } }, actions: [{ label: "Update", on: { action: "update" } }, { label: "Remove", on: { action: "remove" } }] }),
    "installed:status-page": plugin("status-page", "1.2.0 · git.example.dev/northwind/status-page at 09c4a1e7b2d4 · A page of every service's uptime", { value: true, on: { action: "enable", args: { name: "status-page", on: false } }, actions: [{ label: "Update", on: { action: "update" } }, { label: "Remove", on: { action: "remove" } }] }),
    "installed:standup": plugin("standup", "0.9.3 · git.example.dev/mira/standup at b71e2d4c88a0 · Each morning's standup from the agents' plans", { value: false, on: { action: "enable", args: { name: "standup", on: true } }, actions: [{ label: "Update", on: { action: "update" } }, { label: "Remove", on: { action: "remove" } }] }),
    "installed:add": { kind: "button", label: "Install from a repository", icon: "plus", style: "secondary", on: { action: "review", args: {} } },
    installed: { kind: "section", title: "Installed", children: ["installed:linear-sync", "installed:status-page", "installed:standup", "installed:add"] },
    "index:calendar-bridge": plugin("calendar-bridge", "Google and Outlook calendars as tasks and deadlines · calendar, tasks", { actions: [{ label: "Review", on: { action: "review" } }] }),
    "index:linear-sync": plugin("linear-sync", "Mirrors Linear issues into Issues · issues", { status: "Installed", tone: "ok" }),
    "index:sentry-alerts": plugin("sentry-alerts", "New Sentry issues as alerts in the chat of the agent that shipped the change · alerts", { actions: [{ label: "Review", on: { action: "review" } }] }),
    "index:uptime": plugin("uptime", "Pings your sites and alerts when one is down · alerts, monitoring", { actions: [{ label: "Review", on: { action: "review" } }] }),
    "index:note": { kind: "text", style: "caption", text: "From the Vendetta plugin index. Plugins run as you: install only those you trust." },
    index: { kind: "section", title: "Available", children: ["index:calendar-bridge", "index:linear-sync", "index:sentry-alerts", "index:uptime", "index:note"] },
    root: { kind: "stack", axis: "column", children: ["header", "jobs", "installed", "index"] },
  };
  m.custom.contributions = () => [{ plugin: "vendetta", id: "plugins", slot: "settings", label: "Plugins", icon: { symbol: "box" }, order: 30, modes: ["advanced"], on: { page: "plugins" } }];
  m.custom.page = (plugin: string, page: string) => (plugin === "vendetta" && page === "plugins" ? { title: "Plugins", root: "root", nodes: pluginNodes } : undefined);

  // Apps: northwind's own, a teammate's source, and two in use in its chats.
  const { arrangeApps } = await m.load("apps");
  const digest = (n: number) => n.toString(16).padStart(8, "0").repeat(8);
  arrangeApps({
    chats: { "k-chief": { topic: "chief", title: "Chief of staff", project: "northwind" }, "k-eng": { topic: "eng", title: "Engineering lead", project: "northwind" }, "k-s1": { topic: "s1", title: "Inbox triage", project: "northwind" } },
    instances: [
      { app: "vendetta/board", page: "board-5c2e19", title: "Launch board", chat: "k-eng", used: 25 * minute },
      { app: "vendetta/checklist", page: "checklist-7a03f2", title: "Team plan launch", chat: "k-chief", used: 2 * 24 * hour, newer: true },
    ],
    local: [
      { id: "refund-review", name: "Refund review", version: "1.1.0", summary: "Each refund request with the charge, the customer's history, and Approve or Decline.", icon: "check", tags: ["support"], files: [{ path: "index.html", sha256: digest(0x51e7c4), size: 4210 }, { path: "AGENT.md", sha256: digest(0xa6e47), size: 880 }], notes: "Lists the refunds support asked about; each choice goes back to the agent.", chat: "k-s1", added: 2 * 24 * hour },
      { id: "copy-review", name: "Copy review", version: "1.0.0", summary: "Each line of a page's copy with Keep, Change, and a note, sent back in one message.", icon: "form", tags: ["writing"], files: [{ path: "index.html", sha256: digest(0xc0b7), size: 6120 }, { path: "AGENT.md", sha256: digest(0x7e57), size: 1020 }], notes: "Shows the copy the agent wrote, a line a row. Your picks and notes go back to the agent together.", chat: "k-chief", added: 5 * hour },
    ],
    added: {
      name: "mira", url: "https://apps.northwind.example/mira/index.json",
      apps: [
        { id: "churn-tracker", name: "Churn tracker", version: "0.3.0", summary: "Cancelled studios by week, with the reason they gave and a weekly chart.", icon: "chart", tags: ["growth"], files: [{ path: "index.html", sha256: digest(0xc1b), size: 16540 }, { path: "AGENT.md", sha256: digest(0xa9e), size: 1440 }], notes: "Lists each week's cancellations; the agent reads the reasons and suggests what to fix." },
        { id: "standup-notes", name: "Standup notes", version: "1.4.1", summary: "Yesterday, today, and blockers per agent, filled in from their plans.", icon: "cards", tags: ["teams"], files: [{ path: "index.html", sha256: digest(0xf1a5), size: 12880 }, { path: "AGENT.md", sha256: digest(0xdec), size: 1205 }], notes: "Shows each agent's standup; the agent writes it from the plans." },
      ],
    },
  });


  // A pinned page, a quiet note, a link to another chat, a project file change to approve, and a follow-up.
  w.topics.growth.pins = [{ page: "2026-11-17-pricing-options", title: "Pricing options", blob: w.pageBlobId("2026-11-17-pricing-options") }];
  said("e2", 30, "agent", "Reloaded to pick up new tools: stripe.", { format: "plain", quiet: true });
  said("chief", 12, "agent", `**Refund flow** found where the double charge comes from: a retried webhook charged before it recorded the event. [See its explanation](${w.referenceLink("r1")}). The fix is under test.`);
  const file = w.projectFiles.find((f: J) => f.project === "northwind");
  const qa = { id: "qa", name: "QA lead", state: "awaiting_approval", manager: "chief", provider: "claude", manages: true };
  file.agents.push(qa);
  file.pending = [{ kind: "agent", id: "qa", agent: qa }];
  w.setSchedules([...w.schedules, {
    schedule: t.job("refund-flow-follow-up", "northwind", "Check whether the replay of October's webhooks finished and report how many charges differ.", { at: new Date(now + 40 * minute).toISOString(), new: false, session_id: "6f1c2e8a-4b7d-4e19-9a52-0c3d7e1b2f64", cron: undefined }),
    recovery_needed: false,
  }]);

  // Calendar sync waits for a permission: the one approval, pinned atop command mode too.
  w.topics.e1.state = "approval";
  delete w.topics.e1.tools;
  w.add({
    topic: "e1", from: "agent", ts: ago(2), text: "Approval needed\n\nBash: pnpm db:migrate --env staging\nAdd the recurrence zone column on staging", format: "plain",
    approval: { tool: "Bash", title: "Add the recurrence zone column on staging", code: "pnpm db:migrate --env staging", reason: "Commands that change a database need approval." },
    buttons: [[{ text: "Allow once", data: "a:e1dialog:allow" }, { text: "Deny", data: "a:e1dialog:deny", role: "cancel" }]],
  });

  // Beats: a press on a card that can no longer be answered, and a message in another chat.
  m.custom.beats.unanswerable = () => (w.setUnanswerable("restarted"), "ok");
  const { fleetRequest } = await m.load("fleet");
  m.custom.beats.fleet = () => (fleetRequest(new URL("http://mock/fleet?on&url=ws://desk.example.ts.net:8743/v1"), new Set()), "ok");
  const { homeAction } = await m.load("home");
  for (const page of ["2026-11-17-pricing-options", "board-5c2e19", "checklist-7a03f2"]) homeAction("home_pin", page);
  m.custom.beats.calls = () => ((w.features.voice_conversation = true), "ok");
  m.custom.beats.elsewhere = () => t.live({ topic: "chief", from: "agent", text: "Growth picked the flat €49 plan for the test; the checkout rounding is fixed.", format: "markdown" });

  // Tasks with dates, for the list and the calendar.
  // Days count from next week's Monday, so the calendar's next week holds them all.
  const monday = new Date(now).setHours(0, 0, 0, 0) - ((new Date(now).getDay() + 6) % 7) * 24 * hour;
  const at = (d: number, h: number) => ({ instant: new Date(monday + (7 + d) * 24 * hour + h * hour).toISOString(), zone: w.tasksZone });
  w.setTasks([
    t.task("tk1", "Approve the Harbor Yoga refund", { priority: "high", project_ids: ["northwind"], scheduled: at(3, 11) }),
    t.task("tk2", "Pick the team plan price", { priority: "urgent", project_ids: ["northwind"], deadline: at(4, 10) }),
    t.task("tk3", "Board call prep", { project_ids: ["northwind"], scheduled: at(2, 15) }),
    t.task("tk4", "Read the Q3 churn report", { project_ids: ["northwind"], scheduled: at(1, 10) }),
    t.task("tk5", "Renew the domain", { priority: "low", deadline: at(4, 17) }),
    t.task("tk6", "Payroll", { priority: "high", scheduled: at(0, 10), status: "done" }),
    t.task("tk7", "Interview: support hire", { scheduled: at(1, 14) }),
  ]);

  // The agents' changes, to list and read.
  const h = m.diff.hunk;
  const sha = (seed: string) => (seed + w.sha(seed)).slice(0, 40);
  const changes: J[] = [
    {
      id: "n1", title: "Key charges by the webhook's event id", project: "northwind", branch: "fix/double-charge", base: "main", behind: 0, topic: "r1", state: "open", updated: ago(2),
      remote: "https://git.example.dev/northwind/northwind",
      revisions: [{ n: 1, commits: [{ sha: sha("3fa81c0"), subject: "billing: record the event before charging", author: "Claude", time: ago(2) }], files: [{ path: "src/billing/webhooks.ts", status: "modified", hunks: [h("@@ -18,9 +18,12 @@ export async function onInvoicePaid(event: StripeEvent) {", 18, 18, `
 export async function onInvoicePaid(event: StripeEvent) {
-  const charge = await chargeInvoice(event.data.invoice);
-  await events.record(event.id);
+  // A retried webhook finds its event and charges nothing.
+  if (!(await events.claim(event.id))) return;
+  const charge = await chargeInvoice(event.data.invoice, { idempotencyKey: event.id });
   await receipts.send(charge);
 }
`)] }] }],
      threads: [], work: { path: "/home/me/projects/northwind", read: ago(1), files: [], threads: [] },
    },
    {
      id: "n2", title: "Keep recurring events in local time", project: "northwind", branch: "fix/dst-drift", base: "main", behind: 1, topic: "e1", state: "open", updated: ago(5),
      remote: "https://git.example.dev/northwind/northwind",
      revisions: [{ n: 1, commits: [{ sha: sha("b71e2d4"), subject: "calendar: store the rule's local time and zone", author: "Codex", time: ago(5) }], files: [{ path: "src/calendar/recurrence.ts", status: "modified", hunks: [h("@@ -40,6 +40,7 @@ export function nextOccurrence(rule: Rule, after: Date) {", 40, 40, `
 export function nextOccurrence(rule: Rule, after: Date) {
-  return addInterval(rule.startUtc, rule.interval, after);
+  const local = addInterval(rule.startLocal, rule.interval, toZone(after, rule.zone));
+  return fromZone(local, rule.zone);
 }
`)] }] }],
      threads: [], work: { path: "/home/me/projects/northwind", read: ago(4), files: [], threads: [] },
    },
    {
      id: "n3", title: "Invoice exports: CSV and PDF with VAT", project: "northwind", branch: "feat/invoice-exports", base: "main", behind: 0, topic: "e2", state: "merged", updated: ago(4 * 24 * 60),
      remote: "https://git.example.dev/northwind/northwind",
      revisions: [{ n: 1, commits: [{ sha: sha("09c4a1e"), subject: "exports: CSV and PDF invoices", author: "Claude", time: ago(4 * 24 * 60) }], files: [{ path: "src/exports/invoices.ts", status: "added", hunks: [h("@@ -0,0 +1,4 @@", 0, 1, `
+export async function exportInvoices(month: string, format: "csv" | "pdf") {
+  const rows = await invoices.forMonth(month);
+  return format === "csv" ? toCsv(rows, VAT_COLUMNS) : toPdf(rows);
+}
`)] }] }],
      threads: [], work: { path: "/home/me/projects/northwind", read: ago(4 * 24 * 60), files: [], threads: [] },
    },
  ];
  // Review on the first revision follows the code into the second: one thread moved with its line, one outdated.
  const n1 = changes[0];
  const r1 = { n: 1, commits: [{ sha: sha("1d0be77"), subject: "billing: charge once per event", author: "Claude", time: ago(30) }], files: [{ path: "src/billing/webhooks.ts", status: "modified", hunks: [h("@@ -18,9 +18,10 @@ export async function onInvoicePaid(event: StripeEvent) {", 18, 18, `
 export async function onInvoicePaid(event: StripeEvent) {
-  const charge = await chargeInvoice(event.data.invoice);
-  await events.record(event.id);
+  await events.record(event.id);
+  const charge = await chargeInvoice(event.data.invoice);
   await receipts.send(charge);
 }
`)] }] };
  n1.revisions = [r1, { ...n1.revisions[0], n: 2 }];
  n1.threads = [
    { file: 0, node: "h:0:0", line: 5, number: 1, state: "open", items: [
      { who: "owner", text: "What happens when two retries claim the event at the same moment?", time: ago(20) },
      { who: "agent", text: "claim() is one INSERT … ON CONFLICT DO NOTHING, so only one of them gets true. I kept this thread on the line it moved to.", time: ago(3) },
    ] },
    { file: 0, node: "h:0:0", line: 4, number: 2, state: "outdated", kicker: "on r1", items: [
      { who: "owner", text: "Recording first still charges twice if the charge fails and the webhook retries.", time: ago(26) },
      { who: "agent", text: "Right: r2 claims the event and passes its id as the idempotency key instead.", time: ago(4) },
    ] },
  ];
  m.diff.arrangeChanges(changes);
}
