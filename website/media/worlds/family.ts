// The family world: Peter hosts; Ani shares the container project groceries. This is
// Peter's Vendetta; the chat is the one both of them write to.
import { type J, type Mock, clear, connections, hour, tools, usage } from "./lib";
import { capabilities } from "./friends";

const ITEMS = ["Olive oil", "Lemons, 6", "Oat milk", "Eggs", "Tomatoes", "Feta", "Bread", "Coffee beans"];
export const checklist = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Shopping list</title><style>
:root{color-scheme:light dark;--bg:#fbfaf8;--fg:#1c1b19;--muted:#77736a;--line:#e4e1da;--done:#9a968d}
@media (prefers-color-scheme: dark){:root{--bg:#151517;--fg:#ececee;--muted:#9a9aa2;--line:#2a2a2f;--done:#6d6d75}}
*{box-sizing:border-box}body{margin:0;padding:18px 18px 12px;background:var(--bg);color:var(--fg);font:16px/1.4 "IBM Plex Sans",system-ui,sans-serif}
h1{font-size:19px;margin:0;font-weight:500}p{margin:2px 0 12px;color:var(--muted);font-size:13px}
label{display:flex;gap:12px;align-items:center;min-height:44px;border-top:1px solid var(--line);cursor:pointer}
input{width:20px;height:20px;accent-color:var(--fg);margin:0}label.done span{color:var(--done);text-decoration:line-through}
</style></head><body><h1>Saturday shop</h1><p id="left"></p><div id="list"></div><script>
const items = ${JSON.stringify(ITEMS)};
let ticked = {};
function draw() {
  document.getElementById("list").replaceChildren(...items.map((name) => {
    const row = document.createElement("label");
    row.className = ticked[name] ? "done" : "";
    const box = document.createElement("input");
    box.type = "checkbox"; box.checked = !!ticked[name];
    box.addEventListener("change", () => { ticked[name] = box.checked; draw(); vendetta.state.save({ ticked }); });
    const text = document.createElement("span"); text.textContent = name;
    row.append(box, text); return row;
  }));
  const left = items.filter((name) => !ticked[name]).length;
  document.getElementById("left").textContent = left ? left + " of " + items.length + " left" : "All done";
}
draw();
vendetta.state.load().then((saved) => { if (saved && saved.ticked) { ticked = saved.ticked; draw(); } });
</script></body></html>`;

export default function family(m: Mock) {
  const w = m.world;
  const t = tools(m);
  const { now, said, ago } = t;
  clear(m);
  connections(m, "peter-home");
  usage(m, { gr1: [31_400, 1_000_000, 58] }, [9, 14]);

  t.project("g-groc", "groceries", { machine: { name: "groceries", state: "running" } });
  t.project("g-house", "house-papers");
  t.agent("gr1", "Shopping list", "idle", "g-groc", "claude", { created_ms: now - 9 * 24 * hour });
  t.agent("hp1", "Boiler warranty", "idle", "g-house", "claude", { created_ms: now - 2 * 24 * hour });
  (w.machines ?? w.sandboxes).gr1 = { name: "groceries", state: "running" };
  const ani = (via: J = { kind: "app" }) => ({ origin: { kind: "person", name: "Ani", via } });

  said("master", 400, "owner", "Is the grocery list up to date?");
  said("master", 399, "agent", "Yes. Ani added olive oil and lemons this morning, and **Shopping list** has Saturday's list pinned in its chat.");

  said("gr1", 26 * 60, "owner", "Keep one list for the Saturday shop. Ani and I will both add to it.", { history: true });
  said("gr1", 26 * 60 - 1, "agent", "I'll keep it in `list.md` and show it as a page you can both tick.", { history: true });
  w.add({ topic: "gr1", from: "owner", ts: ago(190), kind: "voice", text: "", format: "plain", blob: w.blob("audio/wav", w.tone(4.4, 240), { duration: 4 }), transcript: "We're out of olive oil and I need lemons for Saturday.", ...ani() });
  const page = w.pageBlob(checklist, "2026-11-17-saturday-shop.html");
  said("gr1", 189, "agent", "Added olive oil and six lemons, Ani. Here is Saturday's list as a page. Tick things off as you shop.\n\n[Shopping list](https://workstation.example.ts.net:8743/?page=2026-11-17-saturday-shop)", { blobs: [page] });
  said("gr1", 44, "owner", "Add coffee beans, the ones from the roastery on the corner.");
  said("gr1", 43, "agent", "Added **Coffee beans** with a note: the roastery on the corner.");
  w.topics.gr1.pins = [{ page: "2026-11-17-saturday-shop", title: "Shopping list", blob: page.id }];
  w.pageStates["2026-11-17-saturday-shop"] = { ticked: { "Oat milk": true } };

  said("hp1", 2 * 24 * 60, "owner", "Find the boiler's warranty and tell me when it ends.");
  said("hp1", 2 * 24 * 60 - 3, "agent", "The warranty in `scans/boiler-2023.pdf` runs until 14 March 2028. The yearly service is a condition; the last one was in February.");

  t.realTiming();
  w.setSchedules([
    { schedule: t.job("weekend-list", "groceries", "Ask Peter and Ani: anything for the weekend?", { cron: "0 17 * * 5", new: undefined, reuse: true }), recovery_needed: false, last_outcome: { status: "submitted", at_ms: now - 4 * 24 * hour, occurrence: "minute:8" } },
  ]);
  const runsOf = (id: string) => [4, 11, 18].map((d) => ({ id, occurrence: `minute:${20 - d}`, status: "submitted", started_ms: now - d * 24 * hour, finished_ms: now - d * 24 * hour + 2000, receipt: { action: "prompted", tmux_session: "groceries" } }));
  w.setTasks([t.task("task-1", "Book the boiler service", { deadline: { date: w.day(9), zone: w.tasksZone } }), t.task("task-2", "Pick up the parcel", { scheduled: { date: w.day(0), zone: w.tasksZone } })]);

  w.sharing.arrange({
    me: { name: "peter", display_name: "Peter" },
    people: [{ name: "peter", display_name: "Peter", admin: true, me: true, state: "linked" }, { name: "ani", display_name: "Ani", admin: false, me: false, state: "linked" }],
    given: [{ id: "s-groc-ani", project: "groceries", person: "ani", name: "Ani", created_ms: now - 9 * 24 * hour }],
    instances: [{ name: "ani", display_name: "Ani", port: 8744, web_url: "https://workstation.example.ts.net:8744", state: "ready", worker_running: true, endpoint_up: true, current: true, link: "linked", projects: [], capabilities: capabilities({ "git-proxy": { on: false } }), own: [] }],
    projects: { peter: [{ name: "groceries", state: "running", repo: "/home/peter/projects/groceries", origin: "new", image_current: true, memory: "2g", agents: 1, shares: [{ id: "s-groc-ani", name: "Ani" }] }], ani: [] },
    tools: [{ kind: "skill", name: "recipes", description: "Reads a recipe and lists what is missing at home", state: "ok" }],
    picks: { people: { ani: ["skill:recipes"] }, machines: ["skill:recipes"], everyone: [], own: {}, stale: {}, reloads: [] },
  });

  m.custom.turn = (topic: string, prompt: string) => {
    m.engine.setState(topic, "running");
    m.engine.later(() => {
      t.live({ topic, from: "agent", text: /timer|oven/i.test(prompt) ? "Twenty minutes, starting now." : "Added to Saturday's list." });
      m.engine.setState(topic, "idle");
    }, 1800);
    return true;
  };
  // The scheduler lists runs oldest first.
  m.custom.scheduleHistory = (id: string) => [...runsOf(id)].reverse();
}
