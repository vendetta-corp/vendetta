// The company world with more of the product in view, for the site's per-capability stills:
// a turn with thinking, tools, a plan, and subagents; ended conversations; a limited and a
// stale agent; a multi-step question and one of Claude's own dialogs; alerts and a timer;
// a voice note; screenshots an agent sent; and tasks with dates for the calendar.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import company from "./company";
import { type Mock, hour, minute, tools } from "./lib";

export default function showcase(m: Mock) {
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
  m.diff.arrangeChanges([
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
  ]);
}
