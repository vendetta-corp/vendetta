// The company world: Ilya runs northwind, a booking tool, with a chief of staff, three
// leads, and their members, all declared in the project's vendetta.toml.
import { type J, type Mock, clear, connections, hour, minute, tools, usage } from "./lib";

const FOLDER = "/home/me/projects/northwind";
export const pricing = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Pricing options</title><style>
:root{color-scheme:light dark;--bg:#fbfaf8;--fg:#1c1b19;--muted:#77736a;--line:#e4e1da;--card:#fff}
@media (prefers-color-scheme: dark){:root{--bg:#151517;--fg:#ececee;--muted:#9a9aa2;--line:#2a2a2f;--card:#1b1b1f}}
*{box-sizing:border-box}body{margin:0;padding:18px;background:var(--bg);color:var(--fg);font:15px/1.45 "IBM Plex Sans",system-ui,sans-serif}
h1{font-size:19px;margin:0 0 4px;font-weight:500}p{margin:0 0 14px;color:var(--muted);font-size:13px}
.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:10px}
.opt{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:14px}
.opt b{font-weight:500}.price{font:500 22px "JetBrains Mono",ui-monospace,monospace;margin:6px 0}.opt small{color:var(--muted);display:block;min-height:3.2em}
button{font:inherit;margin-top:10px;width:100%;min-height:40px;border-radius:6px;border:1px solid var(--fg);background:var(--fg);color:var(--bg);cursor:pointer}
</style></head><body><h1>Three ways to price the team plan</h1><p>From 412 trials in October. Pick one and I'll set up the test.</p><div class="grid">
<div class="opt"><b>Per seat</b><div class="price">€9</div><small>Per person a month. 31% of trials had 2 seats or fewer.</small><button onclick="vendetta.send('Go with per seat at €9.')">Choose</button></div>
<div class="opt"><b>Flat, up to 10</b><div class="price">€49</div><small>One price for small teams. Best fit for 58% of trials.</small><button onclick="vendetta.send('Go with the flat €49 plan for up to 10 people.')">Choose</button></div>
<div class="opt"><b>Per booking</b><div class="price">€0.20</div><small>Pay as customers book. Revenue follows the season.</small><button onclick="vendetta.send('Go with per booking at €0.20.')">Choose</button></div>
</div></body></html>`;

export default function company(m: Mock) {
  const w = m.world;
  const t = tools(m);
  const { now, said, working, ago } = t;
  clear(m);
  connections(m, "ilya-northwind");
  usage(m, {}, [72, 81]);
  Object.assign(w.details, { question: "Refund the double charge for Harbor Yoga?", approval: "Run stripe refunds create", running: "Working" });

  t.project("g-nw", "northwind");
  const declared = (id: string) => ({ declared: { folder: FOLDER, id, paused: false, idle_stopped: false } });
  t.agent("chief", "Chief of staff", "idle", "g-nw", "claude", { manager: true, created_ms: now - 20 * 24 * hour, ...declared("chief") });
  t.agent("eng", "Engineering lead", "running", "g-nw", "claude", { manager: true, managers: ["chief"], muted: true, tools: [{ name: "Bash", detail: "vendetta agent team" }], ...declared("eng") });
  t.agent("growth", "Growth lead", "idle", "g-nw", "claude", { manager: true, managers: ["chief"], muted: true, ...declared("growth") });
  t.agent("support", "Support lead", "running", "g-nw", "claude", { manager: true, managers: ["chief"], muted: true, tools: [{ name: "Read", detail: "inbox/2026-11-17.json" }], ...declared("support") });
  t.agent("e1", "Calendar sync", "running", "g-nw", "codex", { managers: ["eng"], muted: true, tools: [{ name: "Bash", detail: "pnpm test sync" }] });
  t.agent("e2", "Invoice exports", "idle", "g-nw", "claude", { managers: ["eng"], muted: true });
  t.agent("g1", "Pricing page test", "idle", "g-nw", "claude", { managers: ["growth"], muted: true });
  t.agent("g2", "Onboarding emails", "running", "g-nw", "omp", { managers: ["growth"], muted: true, tools: [{ name: "Edit", detail: "emails/day-3.md" }] });
  t.agent("s1", "Inbox triage", "question", "g-nw", "claude", { managers: ["support"], muted: true });
  t.agent("s2", "Help centre", "idle", "g-nw", "codex", { managers: ["support"], muted: true });
  const lines: Record<string, string> = {
    eng: "Calendar sync is on its last failing test; invoice exports are merged.",
    support: "14 new tickets since Friday: 9 answered from the help centre, 4 drafted, 1 needs Ilya.",
    e1: "Recurring events across a clock change now keep their local time.",
    g2: "Day 3 now links to the calendar setup, where most trials stop.",
  };
  m.custom.runningLine = (topic: string) => lines[topic];

  said("master", 5 * 60, "owner", "What is engineering blocked on?");
  said("master", 5 * 60 - 1, "agent", "Nothing right now. **Calendar sync** has one failing test for recurring events over a clock change, and the Engineering lead expects it today.");

  said("chief", 600, "owner", "Collect last week's work from each lead and report.", { origin: { kind: "schedule", name: "monday" } });
  said("chief", 596, "agent", "**Last week**\n\n**Engineering.** Invoice exports shipped on Thursday. Calendar sync is one test from done.\n\n**Growth.** 412 trials, 38 paid (9.2%). The pricing page test is ready and needs your choice of plan.\n\n**Support.** 61 tickets, median first reply 14 minutes. One double charge needs your approval to refund.\n\n| Lead | Done | Open | Needs you |\n| --- | --- | --- | --- |\n| Engineering | 7 | 2 | 0 |\n| Growth | 4 | 3 | 1 |\n| Support | 61 | 5 | 1 |");

  said("eng", 55, "owner", "Vendetta team update: Calendar sync finished its turn; Invoice exports is idle.", { origin: { kind: "worker", name: "Team update" } });
  working("eng", 3, "Invoice exports is merged. Reading what Calendar sync has left before I report to the Chief of staff.\n\n⏺ Bash(vendetta agent team)", [["Read the team's replies", "done"], ["Check the open PRs", "active"], ["Report to the Chief of staff", "pending"]]);

  said("growth", 240, "owner", "Which team plan should we test first?", { origin: { kind: "agent", name: "Chief of staff", topic: "chief" } });
  const page = w.pageBlob(pricing, "2026-11-17-pricing-options.html");
  said("growth", 232, "agent", "I compared three ways to price the team plan against October's trials. The choice is Ilya's, so I drew them as a page.\n\n[Pricing options](https://workstation.example.ts.net:8743/?page=2026-11-17-pricing-options)", { blobs: [page] });

  working("support", 2, "Triage is through the weekend's tickets. One customer was charged twice; the refund needs the owner.\n\n⏺ Read(inbox/2026-11-17.json)", [["Sort the new tickets", "done"], ["Answer what the help centre covers", "done"], ["Draft the rest", "active"]]);
  said("s1", 21, "owner", "New ticket from the support inbox: \"Charged twice for November\" from Harbor Yoga.", { origin: { kind: "schedule", name: "support-inbox" } });
  said("s1", 20, "agent", "Harbor Yoga was charged €49 twice on 3 November: the second charge came from a retried webhook. A refund is the fix, and money leaving the account is your call.");
  m.questions.ask("s1", "refund", [{ question: "Refund the double charge for Harbor Yoga?", options: [{ label: "Refund €49", detail: "And reply with an apology" }, { label: "Offer a credit instead" }, { label: "Leave it to me" }], recommended: 0 }], { then: "Refund requested. Stripe will ask for your approval before it runs.", ts: ago(19), live: false });
  working("e1", 4, "Recurring events drifted an hour after the clock change because the rule was stored in UTC. Storing the local time and zone fixes eleven of the twelve tests.\n\n⏺ Bash(pnpm test sync)", [["Reproduce the drift", "done"], ["Store local time with its zone", "done"], ["Fix the last test", "active"]]);
  said("e2", 4 * 24 * 60, "agent", "Invoice exports are merged: CSV and PDF, with the VAT column accountants asked for.");
  said("g1", 300, "agent", "The test is built for all three plans behind `pricing_v3`. It starts when a plan is chosen.");
  working("g2", 6, "Rewriting day 3 around calendar setup, since 44% of trials stop there.\n\n⏺ Edit(emails/day-3.md)", [["Read the funnel", "done"], ["Rewrite day 3", "active"], ["Rewrite day 7", "pending"]]);
  said("s2", 26 * 60, "agent", "Added four help centre pages from last week's repeated questions.");

  // The project file, trusted, and what it declares.
  const fileAgent = (id: string, name: string, manager?: string, extra: J = {}) => ({ id, name, state: "running", provider: "claude", manages: true, ...(manager ? { manager } : {}), ...extra });
  const monday = { id: "monday", cron: "0 8 * * 1", timezone: w.tasksZone, agent: "chief", provider: "claude", reuse: false };
  w.projectFiles.push({ folder: FOLDER, project: "northwind", hash: "nw-3", state: "trusted", trusted: true, agents: [fileAgent("chief", "Chief of staff"), fileAgent("eng", "Engineering lead", "chief"), fileAgent("growth", "Growth lead", "chief"), fileAgent("support", "Support lead", "chief")], schedules: [monday] });
  t.realTiming();
  // Mondays at 08:00.
  const mondays = [0, 7, 14].map((d) => new Date(now).setHours(8, 0, 0, 0) - (((new Date(now).getDay() + 6) % 7) + d) * 24 * hour);
  w.setSchedules([
    { schedule: t.job("file-7c2d41aa90b3-monday", "northwind", "Collect last week's work from each lead and report.", { cron: "0 8 * * 1", source: { kind: "file", folder: FOLDER, id: "monday", agent: "chief" } }), recovery_needed: false, last_outcome: { status: "submitted", at_ms: mondays[0], occurrence: "minute:30" } },
    { schedule: t.job("support-inbox", "northwind", "A new ticket arrived in the support inbox. Triage it.", { new: undefined, reuse: true }), conversation: { provider: "claude", session_id: "sess-inbox-triage", conversation_key: "k-s1", since_ms: now - 5 * 24 * hour }, recovery_needed: false, last_outcome: { status: "submitted", at_ms: now - 21 * minute, occurrence: "webhook:support-inbox:tkt-2291" } },
  ]);
  const runs: J[] = [
    { n: 2291, ago: 21 }, { n: 2290, ago: 95 }, { n: 2289, ago: 230 }, { n: 2288, ago: 19 * 60 }, { n: 2287, ago: 26 * 60 },
  ].map((r) => ({ id: "support-inbox", occurrence: `webhook:support-inbox:tkt-${r.n}`, status: "submitted", started_ms: now - r.ago * minute, finished_ms: now - r.ago * minute + 2000, receipt: { action: "prompted", tmux_session: "northwind" } }));
  const weekly = mondays.map((at, i) => ({ id: "file-7c2d41aa90b3-monday", occurrence: `minute:${30 - i}`, status: "submitted", started_ms: at, finished_ms: at + 3000, receipt: { action: "prompted", tmux_session: "northwind" } }));
  const runsOf = (id: string) => (id === "support-inbox" ? runs : id.endsWith("-monday") ? weekly : []);

  // A webhook from the support inbox runs the schedule: a new run, and triage takes the ticket.
  m.custom.beats.webhook = () => {
    const at = Date.now();
    runs.unshift({ id: "support-inbox", occurrence: "webhook:support-inbox:tkt-2292", status: "submitted", started_ms: at, finished_ms: at + 1500, receipt: { action: "prompted", tmux_session: "northwind" } });
    w.schedules.find((r: J) => r.schedule.id === "support-inbox").last_outcome = { status: "submitted", at_ms: at, occurrence: "webhook:support-inbox:tkt-2292" };
    t.agent("s3", "Ticket 2292", "running", "g-nw", "claude", { managers: ["support"], muted: true, created_ms: at, tools: [{ name: "Read", detail: "inbox/tkt-2292.json" }] });
    w.startedBy.s3 = "support-inbox";
    lines.s3 = "Reading ticket 2292: a calendar that stopped syncing on Sunday.";
    m.engine.emit({ type: "topic", topic: w.topics.s3 });
    t.live({ topic: "s3", from: "owner", text: "A new ticket arrived in the support inbox. Triage it.", format: "plain", outcome: "accepted", origin: { kind: "schedule", name: "support-inbox" } });
  };
  // The scheduler lists runs oldest first.
  m.custom.scheduleHistory = (id: string) => [...runsOf(id)].reverse();
}
