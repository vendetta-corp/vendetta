// A world of sandboxes on other computers, as the iPhone mock's MockHosts.swift has it: two
// computers, desk and attic, whose sandboxes run on the hosts lab and garage. MOCK_HOSTS=long
// names them all at 25 characters and more, the hosts and the computers alike but for their last
// letters. Two chats differ only in their host, and two only in their computer. MOCK_HOSTS=alone has
// no hosts: every sandbox is on its own computer.
import { type J, minute, now } from "./base";
import { VM, WORKER, hostsFleet } from "./fleet";
import { drawPictures } from "./pictures";
import { setHostRecords } from "./projects";
import { add, blobs, details, drafts, groups, messages, projectFiles, providers, sandboxes, setSchedules, setTasks, topics } from "./world";

interface Chat {
  id: string;
  title: string;
  state?: string;
  project: string;
  /** It runs on attic, not desk. */
  attic?: boolean;
  /** Its sandbox runs on another computer. */
  host?: string;
  sandbox?: string | null;
  /** Why it is not running, as the worker says it. */
  why?: string;
  branch?: string;
  asked: string;
  told: string;
  minutes: number;
}

export function hostsWorld(names: string) {
  const long = names === "long";
  const alone = names === "alone";
  const [desk, attic, lab, garage] = long
    ? ["workshop-downstairs-linux-01", "workshop-downstairs-linux-02", "rack-2-east-basement-node-a", "rack-2-east-basement-node-b"]
    : ["desk", "attic", "lab", "garage"];
  const [groceries, garden, recipes, receipts, notes] = long
    ? ["groceries-planner-and-pantry", "garden-irrigation-controller", "grandmas-recipes-scanned-2026", "household-receipts-and-taxes", "workshop-notes-and-drawings"]
    : ["groceries", "garden", "recipes", "receipts", "notes"];
  const chats: Chat[] = [
    { id: "h-week", title: "Plan the week's groceries", state: "running", project: groceries, host: lab, branch: long ? "meal-plan-for-the-long-weekend" : "meal-plan", asked: "Plan five dinners from what is in the pantry.", told: "Reading the pantry list first.", minutes: 3 },
    { id: "h-prices", title: "Compare the shops' prices", project: groceries, host: garage, asked: "Which shop is cheapest for the list?", told: "The market on the corner, by 4.20.", minutes: 12 },
    { id: "h-stock", title: "Count the pantry", project: groceries, attic: true, host: lab, asked: "What is running low?", told: "Rice, olive oil and coffee.", minutes: 25 },
    { id: "h-garden", title: "Water the seedlings", project: garden, host: lab, state: "exited", sandbox: "stopped", why: `${garden} ran out of its 8 GB of memory`, asked: "Water the seedlings every other day.", told: "The timer runs every other day at 07:00.", minutes: 48 },
    { id: "h-recipes", title: "Scan the recipe cards", project: recipes, host: garage, sandbox: alone ? "unreachable" : "starting", why: `${garage} is pulling the sandbox's image, 2.1 of 3.4 GB`, asked: "Read the cards I photographed.", told: "Twelve cards read, three are blurred.", minutes: 61 },
    { id: "h-receipts", title: "Sort the receipts", project: receipts, asked: "Sort last month's receipts.", told: "Sorted into food, tools and travel.", minutes: 75 },
    { id: "h-notes", title: "Tidy the workshop notes", project: notes, attic: true, sandbox: null, asked: "Tidy the notes.", told: "Grouped by tool, oldest last.", minutes: 90 },
  ];

  hostsFleet(desk, attic);
  groups.splice(0, groups.length, { id: "g-chats", name: "Chats" }, ...[groceries, garden, recipes, receipts, notes].map((name) => ({ id: `g-${name}`, name })));
  for (const record of [topics, sandboxes, drafts]) for (const key of Object.keys(record)) delete record[key];
  messages.length = 0;
  projectFiles.length = 0;
  setTasks([]);
  setSchedules([]);
  topics.master = { id: "master", title: "Master", state: "idle", group: "g-chats", master: true, read: "0", created_ms: now - 600 * minute, worker: { ...WORKER } };
  add({ topic: "master", from: "agent", ts: now - 60 * minute, text: "Good morning. Seven agents, all quiet.", format: "markdown" });
  details.running = "Reading the pantry list";
  for (const chat of chats) {
    providers[chat.id] = "claude";
    topics[chat.id] = { id: chat.id, title: chat.title, state: chat.state ?? "idle", group: `g-${chat.project}`, master: false, provider: "claude", read: "0", created_ms: now - 200 * minute, worker: { ...(chat.attic ? VM : WORKER) } };
    const sandbox = chat.sandbox === undefined ? "running" : chat.sandbox;
    if (sandbox) sandboxes[chat.id] = { name: chat.project, state: sandbox, ...(chat.host && !alone ? { host: chat.host } : {}), ...(chat.why && !alone ? { reason: chat.why } : {}) };
    add({ topic: chat.id, from: "owner", ts: now - (chat.minutes + 1) * minute, text: chat.asked, format: "plain", outcome: "accepted" });
    add({ topic: chat.id, from: "agent", ts: now - chat.minutes * minute, text: chat.told, format: "markdown" });
  }
  // A sandbox project's group says how its sandbox is, as the server's does.
  // One whose chats run in several says none.
  for (const group of groups) {
    const all = chats.filter((chat) => chat.project === group.name).map((chat) => sandboxes[chat.id]);
    if (all[0] && (alone || all.length === 1)) group.sandbox = { ...all[0] };
  }
  drawPictures(topics, blobs, chats.map((chat) => chat.id));

  const folder = (name: string) => `/home/me/projects/${name}`;
  const record = (id: string, name: string, at: string, places: J[], chats = false) => ({
    id,
    name,
    default_place: at,
    chats,
    places: places.map((place) => ({ os: "linux", tags: [], clonable: false, ...place })) as never[],
    checkouts: chats ? [] : [{ place: at, path: folder(name), name, gone: false }],
  });
  // The projects a new agent starts in: one with no sandbox yet, one in the sandbox it has, whose
  // sandbox is stopped, and a folder without git.
  setHostRecords(
    [
      record("chats", "Chats", "host", [{ place: "host", checkout: "/home/me/.local/share/vendetta/chats" }], true),
      record(`git:https://forge.example/me/${groceries}`, groceries, "host", [{ place: "host", checkout: folder(groceries) }, { place: attic, kind: "host", clonable: true }, { place: groceries, kind: "sandbox", clonable: true, ...(alone ? {} : { beside_hosts: true }) }, ...(alone ? [] : [lab, garage]).map((host) => ({ place: `${groceries}@${host}`, kind: "sandbox", host, clonable: true }))]),
      record(`local:${garden}:/work`, garden, garden, [{ place: garden, kind: "sandbox", ...(alone ? {} : { host: lab }), checkout: folder(garden) }]),
      record(`local:${folder(notes)}`, notes, "host", [{ place: "host", checkout: folder(notes) }]),
    ],
    Object.fromEntries(chats.map((chat) => [chat.id, { place: chat.sandbox === null ? "host" : chat.project, path: folder(chat.project), name: chat.project, branch: chat.branch ?? "main", cwd: `~/projects/${chat.project}` }])),
  );
}
