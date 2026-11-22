// The mock's sharing world (docs/app-protocol.md "People", "Container projects",
// "Shares"): this device's person is the admin, Georgi; Ana
// shares her container project recipes and Boris his project trip, his Vendetta
// out of reach; Georgi shares groceries with Ana and garden with Boris. A share
// is a whole container project, with one level of access: the receiver prompts,
// answers, interrupts, resumes, and starts agents; the sharer alone stops,
// deletes, renames, and manages the machine. Off by default so the other fixtures stay as they
// are; MOCK_SHARING=1 or `/sharing?on` turns it on (and resets).
//   /sharing?on | ?off            the world, reset
//   /sharing/peer?name=ana&state=unreachable|linked
//                                 a person's link: their chats follow
//   /sharing/revoke?id=r-ana-recipes
//                                 a sharer ends a share: its chats go (topic_deleted)
//   /sharing/prompt?topic=t9&text=…
//                                 Ana prompts a chat of a project Georgi shares with her
//   /sharing/job-fail?step=image  the next job fails at that step
//   /sharing/share-refuse         the next People switch is refused
//   /sharing/jobs                 the jobs so far
//   /sharing/picks                what the admin picked of their tools, and the reloads asked
//   /sharing/note?topic=ts1&text=…
//                                 Ana writes a note to Georgi in a chat she shares
// Notes between people ("Notes between people"): a shared chat's people are its sharer
// and whoever else it is shared with; `notes add` writes a note, which arrives as a message.
type J = any;

export interface SharingDeps {
  add(message: J): J;
  emit(frame: J): void;
  out(ws: any, text: string): void;
  later(fn: () => void, ms: number): void;
  blob(mime: string, data: string, extra?: J): J;
  svg(hue: number, label: string, w?: number, h?: number): string;
  groups: J[];
  topics: Record<string, J>;
  messages: J[];
  features: J;
  sockets: Set<any>;
  /** The machine of a chat of this person's, by chat. */
  machines: Record<string, J>;
}

const ME = { name: "georgi", display_name: "Georgi", admin: true, me: true };
const INITIAL_PEOPLE: J[] = [
  { ...ME, state: "linked" },
  { name: "ana", display_name: "Ana", admin: false, me: false, state: "linked" },
  { name: "boris", display_name: "Boris", admin: false, me: false, state: "unreachable" },
  { name: "cara", display_name: "Cara", admin: false, me: false, state: "linked" },
];

/** Who else sees each received share's chats, beyond this person: the sharer first. */
const RECEIVED_PEOPLE: Record<string, J[]> = {
  "r-ana-recipes": [{ name: "ana", display_name: "Ana" }, { name: "cara", display_name: "Cara" }],
  "r-boris-trip": [{ name: "boris", display_name: "Boris" }],
  "r-ana-qa-hello": [{ name: "ana", display_name: "Ana" }],
};

const INSTANCE_STEPS = ["record", "units", "folder", "worker", "serve", "ready", "image", "master"];
const UPDATE_STEPS = ["image", "units", "folder", "restart", "machines"];
const REMOVE_STEPS = ["removing", "serve", "machines", "worker", "targets", "folder", "forget"];
const PROJECT_STEPS = ["config", "image", "clone", "create", "restart_enabled", "claude", "ready"];
const PROJECT_REMOVE_STEPS = ["shares", "container", "folder", "forget"];
const STEP_MS = 600;
/** What a person takes from the admin, as the worker's capabilities; the admin here has no git hosts configured. */
const capabilities = (over: Record<string, J> = {}): J[] =>
  ["claude-login", "git-proxy", "services", "master"].map((name) => ({ name, on: true, applied: true, available: name !== "git-proxy", ...over[name] }));
const GIVEN: Record<string, J> = {
  "claude-login": { name: "Claude", description: "Your Claude login, through the proxy", icon: { symbol: "sparkles" } },
  "git-proxy": { name: "Git", description: "Your git login for your git hosts", icon: { symbol: "git" } },
  services: { name: "Services", description: "Your shared services, such as transcription and narration", icon: { symbol: "server" } },
  master: { name: "Master", description: "Their Master agent, which runs as you", icon: { symbol: "crown" }, confirm_off: "Their Master stops and its chats end until you turn it on again." },
};
/**
 * The admin's own tools a person takes one by one (the wire's `items`), all
 * made up: no client names one. Two servers (`reload`: they need a reload to
 * reach running conversations) and several recipes, one refused, one with a
 * status no client knows and an action none knows.
 */
const TOOLS: J[] = [
  { kind: "mcp", name: "almanac", state: "ok", reload: true },
  { kind: "mcp", name: "switchboard", state: "ok", reload: true },
  { kind: "skill", name: "brewing", description: "Steeps, ferments, and bottles", state: "ok" },
  { kind: "skill", name: "juggling", description: "Keeps three things in the air", state: "ok" },
  { kind: "skill", name: "knots", description: "Ties and unties them", state: "ok" },
  { kind: "skill", name: "ledger", description: "Books the accounts", state: "refused", reason: "Refused: ledger/notes.md looks like it holds a secret" },
  { kind: "skill", name: "mapmaking", description: "Draws maps of anywhere", state: "ok" },
  { kind: "skill", name: "origami", description: "Folds paper into cranes", state: "ok" },
  { kind: "skill", name: "sundials", description: "Tells time by the sun", state: "ok" },
  { kind: "skill", name: "telescopes", description: "Grinds lenses", state: "ok", status: "polishing", detail: "Being copied again" },
  { kind: "skill", name: "typesetting", description: "Sets pages in lead", state: "ok", extra: ["levitate"] },
];
const OWN_MACHINES = "_machines";

/** What is shared on whom (the sharing store): Everyone, each person, each project (`OWNER/NAME`); and each person's Master. */
interface Grants {
  everyone: string[];
  person: Record<string, string[]>;
  project: Record<string, string[]>;
  master: Record<string, boolean>;
  log: J[];
}
function initialGrants(): Grants {
  return {
    everyone: ["skill:mapmaking"],
    person: {
      ana: ["claude", "git", "voice", "skill:brewing", "skill:knots", "mcp:almanac", "vault:pass://team", "item:pass://agents/forge-token"],
      boris: ["claude", "git"],
      cara: ["claude", "git", "voice"],
    },
    project: { "georgi/groceries": ["mcp:switchboard", "vault:pass://agents"], "ana/recipes": ["mcp:switchboard"] },
    master: {},
    log: [],
  };
}
/** The admin's vaults and a few of their items, made up. */
const VAULTS = [
  { ref: "pass://team", name: "Team", count: 12 },
  { ref: "pass://agents", name: "Agents", count: 31 },
  { ref: "pass://personal", name: "Personal", count: 208 },
];
const ITEMS = [
  { ref: "pass://agents/forge-token", name: "Forge token" },
  { ref: "pass://agents/deploy-key", name: "Deploy key" },
  { ref: "pass://agents/weather-api", name: "Weather API key" },
  { ref: "pass://team/printer", name: "Office printer" },
  { ref: "pass://team/wifi", name: "Studio Wi-Fi" },
  { ref: "pass://personal/library", name: "Library card" },
];
const toolId = (t: J) => `${t.kind}:${t.name}`;

/** Who has what: picks per person (and the admin's own machines), everyone's, theirs that win, and conversations waiting for a reload. */
function initialPicks(): J {
  return {
    people: { ana: ["mcp:almanac", "skill:brewing", "skill:knots"], boris: [] } as Record<string, string[]>,
    machines: ["skill:origami"],
    everyone: ["skill:mapmaking"],
    own: { ana: ["skill:knots"] } as Record<string, string[]>,
    stale: { ana: 1 } as Record<string, number>,
    reloads: [] as J[],
  };
}

const KIND_TITLE: Record<string, string> = { mcp: "MCP server", skill: "Skill" };
const STATUS_WORDS: Record<string, string> = { shared: "On", off: "Off", own: "Theirs wins", unavailable: "Unavailable" };
const RELOAD_NOTE = "Each reloads once idle; nothing working, asking, or waiting for approval is interrupted.";

/** A reload's answer in one line, as the picker's plugin words it: "1 reloaded · 3 reload when idle". */
function reloadLine(sessions: J[]): string {
  if (!sessions.length) return "No running conversations to reload";
  const reloaded = sessions.filter((s) => s.state === "reloaded").length;
  const pending = sessions.length - reloaded;
  return [reloaded ? `${reloaded} reloaded` : "", pending ? `${pending} reload${pending === 1 ? "s" : ""} when idle` : ""].filter(Boolean).join(" · ");
}

/**
 * The admin's picker of their tools for a person (or their own machines), as
 * the shared-tools plugin builds page `share-NAME`: a header with the
 * picker's status, search, and Reload when it is offered; then a section per
 * kind with a switch per tool, and Everyone as the row's action.
 */
function toolsPage(picks: J, person: string, display: string): J {
  const machines = person === OWN_MACHINES;
  const their = machines ? "Your container projects’" : "Their";
  const own: string[] = machines ? picks.machines : picks.people[person] ?? [];
  const theirs: string[] = picks.own[person] ?? [];
  const nodes: Record<string, J> = {};
  const kinds: Record<string, string[]> = { mcp: [], skill: [] };
  let on = 0;
  for (const t of TOOLS) {
    const id = toolId(t);
    const everyone = !machines && picks.everyone.includes(id);
    const picked = own.includes(id) || everyone;
    const available = t.state === "ok";
    const status = t.status ?? (!available ? "unavailable" : picked && theirs.includes(id) ? "own" : picked ? "shared" : "off");
    if (status === "shared") on += 1;
    const detail = !available ? t.reason : status === "own" ? "They have their own of this name, which wins" : t.detail ?? (t.kind === "mcp" ? "Runs as you: they can use it as you can" : t.description);
    const known = STATUS_WORDS[status];
    const key = `item:${id}`;
    const share = (yes: boolean, extra: J = {}) => ({ action: "share", args: { name: person, item: id, on: yes, ...extra } });
    const row: J = {
      kind: "toggle_row",
      title: t.name,
      status: known ?? t.detail ?? "Unavailable",
      tone: status === "shared" ? "ok" : "muted",
      ...(known && detail ? { detail } : {}),
      value: picked,
      search: [t.name, detail ?? "", KIND_TITLE[t.kind]],
    };
    if (available || own.includes(id)) {
      row.on = share(!own.includes(id));
      if (everyone) row.locked = true;
      // A server turned on reaches running conversations after a reload: asked first.
      if (!picked && t.reload) {
        row.ask = {
          title: `Share ${t.name}`,
          text: `${their} running conversations get it after a reload. Reload them now?`,
          note: RELOAD_NOTE,
          choices: [{ label: "Later", on: share(true) }, { label: "Reload now", style: "primary", on: share(true, { reload: true }) }],
        };
      }
      if (!machines && (available || everyone)) {
        row.actions = [
          {
            label: "Everyone",
            icon: { symbol: "team" },
            pressed: everyone,
            aria: `Share ${t.name} with everyone`,
            on: { action: "share", args: { item: id, everyone: true, on: !everyone } },
            ask: everyone
              ? { title: `Stop sharing ${t.name} with everyone?`, text: "Each person keeps it only where you turned it on for them.", choices: [{ label: "Stop sharing with everyone", style: "primary", on: { action: "share", args: { item: id, everyone: true, on: false } } }] }
              : { title: `Share ${t.name} with everyone?`, text: "Everyone has it, now and people you add later, until you stop it here.", choices: [{ label: "Share with everyone", style: "primary", on: { action: "share", args: { item: id, everyone: true, on: true } } }] },
          },
        ];
      }
    }
    nodes[key] = row;
    kinds[t.kind].push(key);
  }
  const stale = picks.stale[person] ?? 0;
  let line = on === 0 ? "Nothing shared. Pick each one to share it" : `${on} shared`;
  if (stale > 0) line += ` · ${stale} running conversation${stale === 1 ? "" : "s"} get new tools after a reload`;
  nodes.top = { kind: "stack", axis: "column", children: ["head", "groups"] };
  nodes.head = { kind: "header", title: "Workshop tools", subtitle: `For ${display} · ${line}`, search: true, search_label: "Search Workshop tools", trailing: stale > 0 ? ["reload"] : [] };
  if (stale > 0) {
    nodes.reload = {
      kind: "button",
      label: "Reload their sessions",
      icon: { symbol: "list" },
      on: { action: "reload", args: { name: person } },
      ask: { title: "Reload their sessions", text: `${their} running conversations get what you share after a reload. Reload them now?`, note: RELOAD_NOTE, cancel: "Later", choices: [{ label: "Reload now", style: "primary", on: { action: "reload", args: { name: person } } }] },
    };
  }
  nodes.groups = { kind: "sections", children: ["group:0", "group:1"] };
  nodes["group:0"] = { kind: "section", title: KIND_TITLE.mcp, children: kinds.mcp };
  nodes["group:1"] = { kind: "section", title: KIND_TITLE.skill, children: kinds.skill };
  return { title: "Workshop tools", root: "top", nodes };
}

/** An instance as `instances` gives it: what they take from the admin is the `people` page's, not the list's. */
function wireInstance(i: J): J {
  const { capabilities: _, own: __, ...rest } = structuredClone(i);
  return rest;
}

/** A person's own provider as the worker words it on People: "Acme Code: connected as ana-cooks". */
function ownLine(p: J): string {
  if (p.state.status === "connected") return `${p.name}: connected${p.state.account ? ` as ${p.state.account}` : ""}`;
  if (p.state.status === "not_connected") return `${p.name}: not connected`;
  return `${p.name}: unavailable`;
}

/**
 * What a person takes from the admin, as the worker builds `people-NAME`
 * (docs/dev/plugin-ui-providers.md "The worker's People switches"): a caption,
 * a switch per capability, busy while an update of theirs runs, and a line for
 * each provider of their own. `_machines` is empty.
 */
function peoplePage(i: J | undefined, busy: boolean): J {
  if (!i) return { title: "Takes from you", root: "top", nodes: { top: { kind: "stack", axis: "column", children: [] } } };
  const nodes: Record<string, J> = { caption: { kind: "text", style: "caption", text: "Takes from you" } };
  const children = ["caption"];
  for (const c of i.capabilities) {
    const given = GIVEN[c.name];
    const status = !c.available ? "Not set up on your side" : !c.applied ? "Pending update" : undefined;
    nodes[`cap:${c.name}`] = {
      kind: "toggle_row",
      title: given.name,
      detail: given.description,
      ...(status ? { status } : {}),
      value: c.on,
      ...(busy ? { busy: true } : {}),
      on: { action: "share", args: { capability: c.name, on: !c.on } },
      ...(given.confirm_off ? { confirm_off: given.confirm_off } : {}),
    };
    children.push(`cap:${c.name}`);
  }
  for (const p of i.own ?? []) {
    nodes[`own:${p.id}`] = { kind: "text", style: "caption", text: ownLine(p) };
    children.push(`own:${p.id}`);
  }
  nodes.top = { kind: "stack", axis: "column", children };
  return { title: "Takes from you", root: "top", nodes };
}

/** The worker's folding of a typed project name (vendetta_protocol::machine_name). */
function machineName(typed: string): string | undefined {
  let folded = "";
  for (const ch of typed) {
    const c = ch >= "A" && ch <= "Z" ? ch.toLowerCase() : ch;
    if (/^[a-z0-9_.-]$/.test(c)) folded += c;
    else if (!folded.endsWith("-")) folded += "-";
  }
  const name = folded.replace(/^[_.-]+|[_.-]+$/g, "").slice(0, 63).replace(/[_.-]+$/, "");
  return /^[a-z0-9][a-z0-9_.-]{0,62}$/.test(name) ? name : undefined;
}

export function createSharing(d: SharingDeps) {
  const now = Date.now();
  const minute = 60_000;
  let on = !!process.env.MOCK_SHARING;
  /** Whether sharing was on before an empty world turned it on; the next reset restores it. */
  let before: boolean | undefined;
  let people: J[] = [];
  let given: J[] = [];
  let received: J[] = [];
  let instances: J[] = [];
  let projects: Record<string, J[]> = {};
  let jobs: J[] = [];
  let failStep: string | undefined;
  let refuseShare = false;
  let nextJob = 1;
  let nextShare = 1;
  let generation = 0;
  let picks: J = initialPicks();
  let grants: Grants = initialGrants();
  /** Addresses already approved: their state reads live. */
  let live = new Set<string>();

  /** Received shares' chats, by chat: the sharer and the project's group. */
  const sharedTopics: Record<string, { share: string; person: string }> = {};

  const displayName = (person: string) => people.find((p) => p.name === person)?.display_name ?? person;
  const stateOf = (person: string) => people.find((p) => p.name === person)?.state ?? "unreachable";

  function world() {
    people = structuredClone(INITIAL_PEOPLE);
    given = [
      { id: "s-groceries", project: "groceries", person: "ana", name: "Ana", created_ms: now - 50 * minute },
      { id: "s-garden", project: "garden", person: "boris", name: "Boris", created_ms: now - 40 * minute },
    ];
    received = [
      { id: "r-ana-recipes", project: "recipes", group: "g-peer-ana-recipes", person: "ana", by: "Ana" },
      { id: "r-boris-trip", project: "trip", group: "g-peer-boris-trip", person: "boris", by: "Boris" },
      // Shared before any agent ran in it: listed all the same.
      { id: "r-ana-qa-hello", project: "qa-hello", group: "g-peer-ana-qa-hello", person: "ana", by: "Ana" },
    ];
    instances = [
      {
        name: "ana", display_name: "Ana", port: 8798, web_url: "https://host.tailnet.ts.net:8798", state: "ready",
        worker_running: true, endpoint_up: true, current: true, link: "linked",
        projects: [{ name: "recipes", machine: { name: "recipes", state: "running" } }, { name: "notes" }],
        capabilities: capabilities(),
        own: [{ id: "acme", name: "Acme Code", state: { status: "connected", account: "ana-cooks" } }, { id: "lab", name: "Lab", icon: { symbol: "flask" }, state: { status: "hibernating" } }],
        github: "ana-cooks",
        address: {
          state: "waiting", service: "svc:vendetta-ana", web_url: "https://host.tailnet.ts.net:8798/", port_web_url: "https://host.tailnet.ts.net:8798/",
          note: "vendetta-ana.tailnet.ts.net is waiting for approval. First define svc:vendetta-ana at https://login.tailscale.com/admin/services (Advertise, then Define a Service: name vendetta-ana, endpoint tcp:443). Then approve host as its host there, or, once for every name, add the policy snippet to the tailnet policy. Until then: https://host.tailnet.ts.net:8798/",
          policy: '"autoApprovers": {\n  "services": {\n    "svc:vendetta": ["tag:server"],\n    "svc:vendetta-ana": ["tag:server"]\n  }\n},\n"grants": [\n  {"src": ["autogroup:member"], "dst": ["svc:vendetta", "svc:vendetta-ana"], "ip": ["tcp:443"]}\n]',
        },
      },
      {
        name: "cara", display_name: "Cara", port: 8800, web_url: "https://host.tailnet.ts.net:8800", state: "ready",
        worker_running: true, endpoint_up: true, current: true, link: "linked", projects: [],
        capabilities: capabilities(),
      },
      {
        name: "boris", display_name: "Boris", port: 8799, web_url: "https://host.tailnet.ts.net:8799", state: "ready",
        worker_running: false, endpoint_up: false, current: false, link: "unreachable", projects: [],
        // Turned off here, but their side not updated since.
        capabilities: capabilities({ services: { on: false, applied: false }, master: { on: false } }),
        own: [{ id: "acme", name: "Acme Code", state: { status: "not_connected" } }],
      },
    ];
    projects = {
      georgi: [
        { name: "groceries", state: "running", repo: "/home/georgi/projects/groceries", origin: "existing", image_current: true, memory: "4g", agents: 1, shares: [{ id: "s-groceries", name: "Ana" }] },
        { name: "garden", state: "stopped", repo: "/home/georgi/projects/garden", origin: "new", image_current: false, memory: "4g", agents: 0, unfetched: ["watering-v2"], shares: [{ id: "s-garden", name: "Boris" }] },
        // A create a restart cut off, or that failed: recorded, with no machine and no job.
        { name: "half-made", state: "absent", repo: "/home/georgi/projects/half-made", origin: "new", image_current: false, memory: "4g", agents: 0 },
      ],
      ana: [{ name: "recipes", state: "running", repo: "/home/ana/projects/recipes", origin: "clone", image_current: true, memory: "4g", agents: 2 }],
      boris: [],
    };
    jobs = [];
    failStep = undefined;
    refuseShare = false;
    picks = initialPicks();
    grants = initialGrants();
    live = new Set(["ana"]);
    generation += 1;
    for (const k of Object.keys(sharedTopics)) delete sharedTopics[k];
  }

  /** A fresh instance of a person who is not the admin: sharing on, nothing given, received, or made yet. */
  function installEmpty() {
    before ??= on;
    on = true;
    world();
    people = [
      { name: "nora", display_name: "Nora", admin: false, me: true, state: "linked" },
      { ...ME, me: false, state: "linked" },
    ];
    given = [];
    received = [];
    instances = [];
    projects = { [ME.name]: [] };
  }

  /** The received world's groups, chats, and history; called on a fresh fixture set. */
  function install() {
    if (before !== undefined) {
      on = before;
      before = undefined;
    }
    if (!on) return;
    world();
    d.features.admin = true;
    d.groups.push(
      { id: "g-peer-ana-recipes", name: "recipes", shared_by: "Ana", machine: { name: "recipes", state: "running" } },
      { id: "g-peer-boris-trip", name: "trip", shared_by: "Boris", machine: { name: "trip", state: "running" } },
      { id: "g-peer-ana-qa-hello", name: "qa-hello", shared_by: "Ana" },
    );
    const shared = (id: string, title: string, group: string, state: string, share: string, person: string, machine: string, ago: number) => {
      sharedTopics[id] = { share, person };
      d.topics[id] = { id, title, state, group, master: false, read: "0", created_ms: now - ago * minute, peerMachine: { name: machine, state: "running" } };
    };
    shared("ts1", "Meal plan", "g-peer-ana-recipes", "idle", "r-ana-recipes", "ana", "recipes", 120);
    shared("ts2", "Shopping list", "g-peer-ana-recipes", "running", "r-ana-recipes", "ana", "recipes", 30);
    shared("ts3", "Trip notes", "g-peer-boris-trip", "idle", "r-boris-trip", "boris", "trip", 300);
    // Ana's own prompt in her project: a card with her name, never this person's bubble.
    d.add({ topic: "ts1", from: "owner", ts: now - 110 * minute, text: "Plan dinners for the week, vegetarian on Monday.", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "app" } }, history: true });
    d.add({
      topic: "ts1",
      from: "agent",
      ts: now - 108 * minute,
      text: "Here's the week. Monday is a lentil curry; the rest are on the page.",
      blobs: [
        d.blob("image/svg+xml", Buffer.from(d.svg(120, "Lentil curry")).toString("base64"), { width: 1200, height: 800 }),
        d.blob("text/html", Buffer.from(mealPlanPage).toString("base64"), { file_name: "ana--recipes--2026-11-08-meal-plan.html" }),
      ],
      history: true,
    });
    // Ana's note to this person, from before Vendetta started.
    note("ts1", "@Georgi could you pick up the lentils on your way home?", { name: "ana", display_name: "Ana" }, ["georgi"], now - 100 * minute, true);
    // This person's own prompt in the shared chat: a bubble, as anywhere.
    d.add({ topic: "ts1", from: "owner", ts: now - 60 * minute, text: "Swap Thursday for something with tofu.", format: "plain", history: true });
    d.add({ topic: "ts1", from: "agent", ts: now - 59 * minute, text: "Thursday is now a tofu stir-fry.", history: true });
    // Ana's agent prompted this one: a person card with what of hers sent it.
    d.add({ topic: "ts2", from: "owner", ts: now - 25 * minute, text: "Turn the meal plan into a shopping list.", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "agent", name: "Planner" } }, history: true });
    d.add({ topic: "ts3", from: "owner", ts: now - 290 * minute, text: "Collect the train times for Saturday.", format: "plain", origin: { kind: "person", name: "Boris", via: { kind: "terminal" } }, history: true });
    d.add({ topic: "ts3", from: "agent", ts: now - 288 * minute, text: "The 08:12 and the 09:40 both reach Leipzig before noon.", history: true });
    // Ana prompted groceries, which this person shares with her.
    d.add({ topic: "t9", from: "owner", ts: now - 45 * minute, text: "Add oat milk to the pantry list.", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "app" } }, history: true });
    d.add({ topic: "t9", from: "agent", ts: now - 44 * minute, text: "Added oat milk.", history: true });
  }

  /** Who else sees a chat, this person left out; undefined for a chat no one else sees. */
  function chatPeople(topic: string): J[] | undefined {
    if (!on || !d.topics[topic]) return undefined;
    const received_ = sharedTopics[topic];
    if (received_) return received.some((s) => s.id === received_.share) ? RECEIVED_PEOPLE[received_.share] ?? [] : undefined;
    const to = topicFields(d.topics[topic]).shares as J[] | undefined;
    return to?.length ? given.filter((s) => to.some((t) => t.id === s.id)).map((s) => ({ name: s.person, display_name: s.name })) : undefined;
  }

  /** A note in a shared chat, as the sharer keeps it: a message from the owner side with `note`, one content key. */
  function note(topic: string, text: string, by: J, mentions: string[], ts: number, history = false): J {
    const everyone = [{ name: ME.name, display_name: ME.display_name }, ...(chatPeople(topic) ?? Object.values(RECEIVED_PEOPLE).flat())];
    const person = (name: string) => {
      const found = everyone.find((p) => p.name === name) ?? { name, display_name: name };
      return { name: found.name, display_name: found.display_name, ...(found.name === ME.name ? { me: true } : {}) };
    };
    const message = d.add({ topic, from: "owner", ts, text, format: "plain", note: { by: person(by.name), mentions: mentions.map(person) }, ...(history ? { history: true } : {}) });
    message.same = [`note:${message.id}`];
    return message;
  }

  /** What a chat's topic event carries for sharing: `shared` for a received chat, `shares` for a given one, and a received chat's machine. */
  function topicFields(t: J): J {
    if (!on) return {};
    const received_ = sharedTopics[t.id];
    if (received_) {
      const share = received.find((s) => s.id === received_.share);
      if (!share) return {};
      return {
        shared: { by: share.by, state: stateOf(share.person) },
        machine: { ...t.peerMachine },
      };
    }
    const machine = d.machines[t.id]?.name;
    const project = d.groups.find((g) => g.id === t.group)?.name;
    const to = given
      .filter((s) => s.project === project && machine)
      .map(({ id, name }) => ({ id, name }));
    return to.length ? { shares: to } : {};
  }

  /** Why the worker refuses this request in a received chat, or nothing: "never" is what the sharer alone does. */
  function refusal(topic: string | undefined | null, need: "shared" | "never"): { reason: string; message: string } | undefined {
    if (!on || !topic) return undefined;
    const share = sharedTopics[topic] && received.find((s) => s.id === sharedTopics[topic].share);
    if (!share) return undefined;
    if (stateOf(share.person) !== "linked") return { reason: "peer_unreachable", message: `${share.by}'s Vendetta is not reachable; nothing was sent.` };
    if (need === "never") return { reason: "sharer_only", message: `Only ${share.by}, who shares this project, can do that.` };
    return undefined;
  }

  /** What each `agents` action on a received chat takes. */
  function agentsRefusal(frame: J): { reason: string; message: string } | undefined {
    const topic = frame.args?.topic ?? frame.args?.id;
    const need: Record<string, "shared" | "never"> = {
      info: "shared", commands: "shared", interrupt: "shared", resume: "shared", mute: "shared",
      stop: "never", delete: "never", rename: "never", keep: "never", avatar: "never", assign: "never", release: "never",
    };
    if (frame.action === "create" && frame.args?.group && on) {
      const share = received.find((s) => s.group === frame.args.group);
      if (share && stateOf(share.person) !== "linked") return { reason: "peer_unreachable", message: `${share.by}'s Vendetta is not reachable; nothing was started.` };
    }
    return need[frame.action] ? refusal(topic, need[frame.action]) : undefined;
  }

  const sharesValue = () => ({
    given: given.map((s) => ({ ...s })),
    received: received.map((s) => ({ ...s, state: stateOf(s.person) })),
  });
  /** This person's own chats in a container project's machine. */
  const projectChats = (name: string) => Object.keys(d.machines).filter((id) => d.machines[id].name === name && d.topics[id] && !sharedTopics[id]);
  const announceShares = () => d.emit({ type: "shares", ...sharesValue() });
  const announcePeople = () => d.emit({ type: "people", people: people.map((p) => ({ ...p })) });
  const announceJobs = () => d.emit({ type: "jobs", jobs: jobs.map(labelled) });
  const toastAll = (text: string) => {
    for (const ws of d.sockets) if (ws.data.authed) d.out(ws, JSON.stringify({ type: "toast", text }));
  };
  const refreshTopics = (person: string) => {
    for (const [id, s] of Object.entries(sharedTopics)) if (s.person === person && d.topics[id]) d.emit({ type: "topic", topic: d.topics[id] });
  };
  const refreshGiven = () => {
    for (const t of Object.values(d.topics)) if (!sharedTopics[t.id] && d.machines[t.id]) d.emit({ type: "topic", topic: t });
  };

  /** A received share ends: its chats and its group go, as topic_deleted. */
  function endReceived(id: string, toast?: string) {
    const share = received.find((s) => s.id === id);
    if (!share) return false;
    received = received.filter((s) => s.id !== id);
    for (const [topic, s] of Object.entries(sharedTopics)) {
      if (s.share !== id) continue;
      delete sharedTopics[topic];
      delete d.topics[topic];
      d.emit({ type: "topic_deleted", topic });
    }
    if (!received.some((s) => s.group === share.group)) {
      const index = d.groups.findIndex((g) => g.id === share.group);
      if (index >= 0) d.groups.splice(index, 1);
    }
    announceShares();
    if (toast) toastAll(toast);
    return true;
  }

  /**
   * Starts a job whose steps each take STEP_MS; `/sharing/job-fail` fails the next at a step.
   * As the worker's: no `instance` on the admin's own machine, no `step` before the first.
   */
  function startJob(kind: string, instance: string | undefined, target: string, steps: string[], done?: () => void, title?: string): J {
    const job: J = { id: `job-${nextJob++}`, kind, ...(title ? { title } : {}), ...(instance && instance !== ME.name ? { instance } : {}), target, steps, state: "running", started_ms: Date.now() };
    const failAt = failStep;
    failStep = undefined;
    jobs.unshift(job);
    jobs = jobs.slice(0, 32);
    announceJobs();
    const run = generation;
    const advance = (i: number) => {
      if (run !== generation) return;
      job.step = steps[i];
      if (failAt === steps[i]) {
        Object.assign(job, { state: "failed", error: failAt === "clone" ? `== ${target}: clone ==\nfatal: repository 'http://vendetta-git/${target}.git/' not found` : `${steps[i]}: exit status 1\n${failAt === "image" ? "podman build: no space left on device" : "the command failed"}`, ended_ms: Date.now() });
        return announceJobs();
      }
      if (i === steps.length - 1) {
        Object.assign(job, { state: "done", ended_ms: Date.now() });
        done?.();
        return announceJobs();
      }
      announceJobs();
      d.later(() => advance(i + 1), STEP_MS);
    };
    d.later(() => advance(0), STEP_MS);
    return job;
  }

  const announceSharing = () => d.emit({ type: "sharing" });

  /** A grant's words: Claude, a skill's name, a vault's. */
  function label(what: string): string {
    const basic: Record<string, string> = { claude: "Claude", git: "Git", voice: "Voice" };
    if (basic[what]) return basic[what];
    const [kind, ref] = [what.slice(0, what.indexOf(":")), what.slice(what.indexOf(":") + 1)];
    if (kind === "vault") return VAULTS.find((v) => v.ref === ref)?.name ?? ref;
    if (kind === "item") return ITEMS.find((v) => v.ref === ref)?.name ?? ref;
    return ref;
  }
  const items = (list: string[], from: string) => list.map((what) => ({ what, label: label(what), from }));
  /** Everyone's, then the owner person's, then the project's own: one entry per item and source. */
  function resolved(person?: string, project?: string): J[] {
    return [...items(grants.everyone, "everyone"), ...(person ? items(grants.person[person] ?? [], "person") : []), ...(project ? items(grants.project[project] ?? [], "project") : [])];
  }
  function addressOf(i: J): J {
    const url = `https://vendetta-${i.name}.tailnet.ts.net`;
    if (!i.worker_running) return { state: "offline", url };
    if (live.has(i.name)) return { state: "live", url };
    return {
      state: "fix",
      url,
      note: `${i.display_name} can use ${i.web_url} until then; Connect a device shows it.`,
      steps: [
        { label: "Define the service in Tailscale", detail: "Opens the admin console with the name filled in", url: `https://login.tailscale.com/admin/services?name=vendetta-${i.name}` },
        { label: "Approve this computer as its host", url: "https://login.tailscale.com/admin/services" },
        { label: "Or approve every name at once", detail: "Copies a policy snippet", copy: i.address?.policy ?? `"autoApprovers": {"services": {"svc:vendetta-${i.name}": ["tag:server"]}}` },
      ],
    };
  }
  function overview(): J {
    const mine = (projects[ME.name] ?? []).filter((p) => p.state !== "absent");
    return {
      admin: d.features.admin === true,
      me: { name: ME.name, display_name: ME.display_name },
      everyone: { sharing: items(grants.everyone, "everyone") },
      people: instances.map((i) => ({
        name: i.name,
        display_name: i.display_name,
        status: i.worker_running && i.link === "linked" ? "online" : "offline",
        outdated: !i.current,
        ...(i.github ? { github: i.github } : {}),
        master: grants.master[i.name] ?? true,
        address: addressOf(i),
        projects: [
          ...(projects[i.name] ?? []).map((p) => ({ name: p.name, owner: "them", shared: received.some((r) => r.person === i.name && r.project === p.name) })),
          ...i.projects.filter((p: J) => !(projects[i.name] ?? []).some((q) => q.name === p.name)).map((p: J) => ({ name: p.name, owner: "them", shared: received.some((r) => r.person === i.name && r.project === p.name) })),
          ...given.filter((g) => g.person === i.name).map((g) => ({ name: g.project, owner: "me", shared: true })),
        ],
        sharing: resolved(i.name),
      })),
      projects: [
        ...mine.map((p) => ({ name: p.name, container: true, shared_with: given.filter((g) => g.project === p.name).map((g) => g.person), sharing: resolved(undefined, `${ME.name}/${p.name}`) })),
        ...received.map((r) => ({ name: r.project, owner: r.person, container: true, shared_with: [], sharing: resolved(r.person, `${r.person}/${r.project}`) })),
      ],
    };
  }
  /** `sharing set` and `sharing sources`. */
  function sharingFrame(args: J, action: string, ok: (v?: J) => void, fail: (r: string, m: string) => void) {
    if (d.features.admin !== true) return fail("admin_only", "Only the admin's devices can do this.");
    const person = args.person ? String(args.person) : undefined;
    if (person && !instances.some((i) => i.name === person)) return fail("unknown", "No such person.");
    const key = args.project ? `${args.owner ?? ME.name}/${args.project}` : undefined;
    if (action === "set") {
      const what = String(args.what ?? "");
      if (!/^(claude|git|voice|(skill|mcp|vault|item):.+)$/.test(what)) return fail("invalid", "Nothing like that can be shared.");
      if (refuseShare) {
        refuseShare = false;
        return fail("refused", "Vendetta could not change that just now. Nothing changed.");
      }
      const tool = TOOLS.find((t) => toolId(t) === what);
      if (args.on && tool && tool.state !== "ok") return fail("refused", tool.reason ?? "That can't be shared.");
      const list = args.everyone ? grants.everyone : person ? (grants.person[person] ??= []) : key ? (grants.project[key] ??= []) : undefined;
      if (!list) return fail("invalid", "Share it with someone or on a project.");
      const at = list.indexOf(what);
      if (args.on && at < 0) list.push(what);
      if (!args.on && at >= 0) list.splice(at, 1);
      grants.log.push({ to: args.everyone ? "everyone" : person ?? key, what, on: !!args.on });
      announceSharing();
      return ok({});
    }
    if (action === "sources") {
      const kind = String(args.kind ?? "");
      const query = String(args.query ?? "").toLowerCase();
      const own: string[] = person ? picks.own[person] ?? [] : [];
      const who = person ? displayName(person) : "";
      if (kind === "skill" || kind === "mcp") {
        return ok({
          items: TOOLS.filter((t) => t.kind === kind).map((t) => ({
            what: toolId(t),
            label: t.name,
            detail: t.kind === "mcp" ? "Acts as you" : t.description,
            ...(t.state !== "ok" ? { refused: t.reason ?? "Can't be shared" } : {}),
            ...(own.includes(toolId(t)) ? { clash: `${who} has one of the same name; theirs wins` } : {}),
          })),
        });
      }
      if (kind === "pass") return ok({ items: VAULTS.map((v) => ({ what: `vault:${v.ref}`, label: v.name, count: v.count })) });
      if (kind === "item") return ok({ items: ITEMS.filter((i) => !query || i.name.toLowerCase().includes(query)).slice(0, 20).map((i) => ({ what: `item:${i.ref}`, label: i.name, detail: `${VAULTS.find((v) => i.ref.startsWith(v.ref))?.name} vault` })) });
      return fail("invalid", "Unknown kind.");
    }
    return fail("invalid", "Unknown sharing action.");
  }

  /** Answers `people`, `projects`, `shares`, `jobs`, and `notes`; false for any other frame. */
  function handle(ws: any, frame: J): boolean {
    if (!["people", "projects", "shares", "jobs", "notes", "sharing"].includes(frame.type)) return false;
    const args: J = frame.args ?? {};
    const reply = (body: J) => setTimeout(() => d.out(ws, JSON.stringify({ type: `${frame.type}_result`, request: frame.request, ...(frame.action ? { action: frame.action } : {}), ...body })), 300);
    const ok = (value: J = {}) => reply({ ok: true, value });
    const fail = (reason: string, message: string) => reply({ ok: false, uncertain: false, reason, message });
    if (!on) {
      // A worker without sharing: nobody else on this computer.
      if (frame.type === "people" && frame.action === "list") return ok({ people: [{ ...ME, admin: false, state: "linked" }] }), true;
      if (frame.type === "people" && frame.action === "overview") return ok({ admin: false, me: { name: ME.name, display_name: ME.display_name }, everyone: { sharing: [] }, people: [], projects: [] }), true;
      if (frame.type === "shares" && frame.action === "list") return ok({ given: [], received: [] }), true;
      if (frame.type === "jobs" && frame.action === "list") return ok({ jobs: [] }), true;
      if (frame.type === "notes") return fail("not_shared", "No one else sees this chat."), true;
      return fail("admin_only", "Only the admin's devices can do this."), true;
    }
    const admin = d.features.admin === true;
    const instanceOf = (name: string) => instances.find((i) => i.name === name);
    switch (frame.type) {
      case "jobs":
        if (frame.action === "list") return ok({ jobs: jobs.map(labelled) }), true;
        return fail("invalid", "Unsupported jobs action"), true;
      case "sharing":
        return sharingFrame(args, frame.action, ok, fail), true;
      case "people": {
        if (frame.action === "list") return ok({ people: people.map((p) => ({ ...p })) }), true;
        if (frame.action === "overview") return ok(overview()), true;
        if (frame.action === "master" && admin) {
          const instance = instanceOf(String(args.name ?? ""));
          if (!instance) return fail("unknown", "No such person."), true;
          grants.master[instance.name] = !!args.on;
          announceSharing();
          return ok({}), true;
        }
        if (!admin) return fail("admin_only", "Only the admin's devices can do this."), true;
        switch (frame.action) {
          case "instances":
            return ok({ instances: instances.map((i) => wireInstance(i)) }), true;
          case "add": {
            const name = String(args.name ?? "");
            if (!/^[a-z][a-z0-9-]{0,30}$/.test(name)) return fail("invalid", "A name is lowercase letters, digits, and dashes, starting with a letter."), true;
            if (instanceOf(name) || name === ME.name) return fail("exists", `${name} already exists.`), true;
            const display = String(args.display_name ?? "") || name[0].toUpperCase() + name.slice(1);
            const job: J = startJob("instance_add", undefined, name, INSTANCE_STEPS, () => {
              const web_url = `https://host.tailnet.ts.net:${8800 + instances.length}`;
              instances.push({ name, display_name: display, port: 8800 + instances.length, web_url, state: "ready", worker_running: true, endpoint_up: true, current: true, link: "linked", projects: [], capabilities: capabilities() });
              people.push({ name, display_name: display, admin: false, me: false, state: "linked" });
              grants.person[name] = ["claude", "git", "voice"];
              if (name !== "slowstart") live.add(name);
              announceSharing();
              projects[name] = [];
              // As the worker: Done carries the first code once their Vendetta linked;
              // "slowstart" stands for one that did not link in time.
              if (name !== "slowstart") {
                const code = "PAIR" + name.toUpperCase().padEnd(16, "X").slice(0, 16);
                job.pairing = { code, qr: `${web_url}/#pair=${code}`, web_url, expires_ms: Date.now() + 10 * minute };
              }
              announcePeople();
            });
            return ok({ job: job.id }), true;
          }
          case "pair": {
            const instance = instanceOf(String(args.name ?? ""));
            if (!instance) return fail("unknown", "No such person."), true;
            if (instance.link !== "linked") return fail("peer_unreachable", `${instance.display_name}'s Vendetta is not reachable.`), true;
            const code = "PAIR" + instance.name.toUpperCase().padEnd(16, "X").slice(0, 16);
            return ok({ code, qr: `${instance.web_url}/#pair=${code}`, web_url: instance.web_url, expires_ms: Date.now() + 10 * minute }), true;
          }
          case "update": {
            const target = args.name ? String(args.name) : "all";
            if (args.name && !instanceOf(target)) return fail("unknown", "No such person."), true;
            const job = startJob("instance_update", undefined, target, UPDATE_STEPS, () => {
              for (const i of instances) if (!args.name || i.name === target) i.current = true;
            });
            return ok({ job: job.id }), true;
          }
          case "remove_plan": {
            const instance = instanceOf(String(args.name ?? ""));
            if (!instance) return fail("unknown", "No such person."), true;
            const name = instance.display_name;
            return ok({
              plan: JSON.stringify({ name: instance.name, projects: instance.projects.length }),
              lines: [
                `${name}'s folder goes: their conversations, chats, paired devices, and their projects' clones (~/.local/state/vendetta/people/${instance.name}, 1.2G)`,
                `Their workers: vendetta-person-schedule@${instance.name}.service, vendetta-person-notify@${instance.name}.service`,
                ...instance.projects.filter((p: J) => p.machine).map((p: J) => `Machine ${p.name}: container vendetta.${instance.name}.${p.name} and volumes vendetta.${instance.name}.${p.name}-state`),
                `tailscale serve https:${instance.port} → http://127.0.0.1:${instance.port}`,
              ],
            }), true;
          }
          case "remove": {
            let plan: J;
            try {
              plan = JSON.parse(args.plan);
            } catch {
              return fail("invalid", "Invalid removal plan."), true;
            }
            const instance = instanceOf(plan.name);
            if (!instance || instance.projects.length !== plan.projects) return fail("changed", "What removing them takes changed; review it again."), true;
            const job = startJob("instance_remove", undefined, instance.name, REMOVE_STEPS, () => {
              instances = instances.filter((i) => i.name !== instance.name);
              people = people.filter((p) => p.name !== instance.name);
              delete grants.person[instance.name];
              announceSharing();
              given = given.filter((s) => s.person !== instance.name);
              for (const s of received.filter((s) => s.person === instance.name)) endReceived(s.id);
              announcePeople();
              announceShares();
              refreshGiven();
            });
            return ok({ job: job.id }), true;
          }
          case "rename": {
            const instance = instanceOf(String(args.name ?? ""));
            const display = String(args.display_name ?? "");
            if (!instance) return fail("unknown", "No such person."), true;
            if (!display || display.length > 40 || /["\n\r\x00-\x1f]/.test(display)) return fail("invalid", "A display name is 1 to 40 characters, with no quotes."), true;
            instance.display_name = display;
            for (const p of people) if (p.name === instance.name) p.display_name = display;
            for (const s of given) if (s.person === instance.name) s.name = display;
            for (const s of received) if (s.person === instance.name) s.by = display;
            for (const g of d.groups) {
              const share = received.find((s) => s.group === g.id);
              if (share) g.shared_by = share.by;
            }
            announcePeople();
            announceShares();
            refreshTopics(instance.name);
            refreshGiven();
            return ok({}), true;
          }
        }
        return fail("invalid", "Unknown people action."), true;
      }
      case "projects": {
        const owner = args.instance ? String(args.instance) : ME.name;
        if (args.instance && !admin) return fail("admin_only", "Only the admin's devices can do this."), true;
        if (args.instance && !instanceOf(owner)) return fail("unknown", "No such person."), true;
        if (args.instance && instanceOf(owner)?.link !== "linked") return fail("peer_unreachable", `${instanceOf(owner)?.display_name}'s Vendetta is not reachable.`), true;
        const list = (projects[owner] ??= []);
        const project = list.find((p) => p.name === args.name);
        const machineAction = (state?: string) => {
          if (!project) return fail("unknown", "No such container project."), true;
          if (state) {
            // As the worker's list: it catches up after a moment. A stopping machine's
            // link ends first, so it reads unreachable with the link's own words.
            const before = project.state;
            if (state === "stopped" && before === "running") {
              project.state = "unreachable";
              project.error = "The machine's event channel closed";
            }
            d.later(() => {
              project.state = state;
              delete project.error;
            }, 2500);
          }
          return ok({ machine: { ...project }, said: state === "running" ? `Started ${project.name}` : state === "stopped" ? `Stopped ${project.name}` : `${project.name}: done` }), true;
        };
        switch (frame.action) {
          case "list":
            return ok({ projects: structuredClone(list) }), true;
          case "create": {
            const from: J = args.from ?? {};
            let name: string;
            let origin: string;
            if (typeof from.existing === "string") {
              name = from.existing.replace(/\/+$/, "").split("/").at(-1) ?? "";
              origin = "existing";
              // A folder named plain-* is no git repository: the app offers to make it one.
              if (name.startsWith("plain-") && args.make_git !== true) return fail("not_git", `${from.existing} is not a git repository.`), true;
              // A folder named missing-* is not there, as the worker says.
              if (name.startsWith("missing-")) return fail("invalid", `${from.existing} does not exist: No such file or directory`), true;
            } else if (typeof from.new === "string") {
              name = from.new;
              origin = "new";
            } else if (typeof from.clone === "string") {
              name = from.name ?? from.clone.replace(/\.git$/, "").split("/").at(-1) ?? "";
              origin = "clone";
            } else return fail("invalid", "Say what to make it from: existing, new, or clone."), true;
            // As the worker does: the typed name folds; only nothing left is refused.
            const typed = name;
            name = machineName(typed) ?? "";
            if (!name) return fail("invalid", `“${typed.trim()}” has no letters or digits a project name can use`), true;
            // Retry reruns a create whose job failed: each step checks before it acts.
            const earlier = list.find((p) => p.name === name);
            if (earlier && earlier.state !== "absent") return fail("exists", typed.trim() === name ? `${name} is already a container project` : `“${typed.trim()}” becomes ${name}, which is already a container project`), true;
            const entry: J = earlier ?? { name, state: "absent", repo: `/home/${owner}/projects/${name}`, origin, image_current: true, memory: "4g", agents: 0 };
            if (!earlier) list.push(entry);
            const steps = PROJECT_STEPS.filter((s) => s !== "clone" || origin === "clone");
            const job = startJob("project_create", owner, name, steps, () => {
              // As the worker's list: a moment behind the job.
              d.later(() => {
                entry.state = "running";
              }, 4000);
              const instance = instanceOf(owner);
              if (instance) instance.projects.push({ name, machine: { name, state: "running" } });
            });
            return ok({ job: job.id }), true;
          }
          case "start":
            return machineAction("running");
          case "stop":
            return machineAction("stopped");
          case "fetch": {
            if (!project) return fail("unknown", "No such container project."), true;
            const count = project.unfetched?.length ?? 0;
            project.unfetched = [];
            return ok({ name: project.name, said: `Fetched ${count} branches into refs/remotes/machine/` }), true;
          }
          case "update":
            if (project) project.image_current = true;
            return machineAction();
          case "finish": {
            // As the worker: a recorded project with no machine, finished from its record.
            if (!project) return fail("unknown", "No such container project."), true;
            if (project.state !== "absent") return fail("exists", `${project.name} is already a container project`), true;
            const steps = PROJECT_STEPS.filter((s) => s !== "clone" || project.origin === "clone");
            const job = startJob("project_create", owner, project.name, steps, () => {
              project.state = "running";
              project.image_current = true;
            });
            return ok({ job: job.id }), true;
          }
          case "recreate": {
            if (!project) return fail("unknown", "No such container project."), true;
            // As the worker: a running machine is recreated only when the person said to stop it.
            if (project.state === "running" && args.stop !== true) return fail("machine_busy", `${project.name} is running. Recreating it stops it first, which ends its agents.`), true;
            const job = startJob("machine_recreate", owner, project.name, ["image", "create", "ready"], () => {
              project.state = "running";
              project.image_current = true;
            });
            return ok({ job: job.id }), true;
          }
          case "remove_plan": {
            if (!project) return fail("unknown", "No such container project."), true;
            const lines = [`The container ${project.name}`];
            // As the worker's: each of its conversations, deleted with its chats; one that runs stops first.
            for (const id of projectChats(project.name)) {
              const t = d.topics[id];
              lines.push(t.state === "exited" ? `Its conversation ${t.title}, with its chats and topics` : `Its conversation ${t.title}, which runs: it stops, then goes with its chats and topics`);
            }
            // As the worker's: its volumes and clone always go; the folder Vendetta made goes too,
            // one the person brought only when asked; what would be lost is said first.
            lines.push(`Its volumes and its clone`);
            const ending = given.filter((s) => s.project === project.name);
            if (ending.length) lines.push(`Shares that end: ${ending.map((s) => s.name).join(", ")}`);
            const folderOptional = project.origin === "existing";
            const deleteFolder = !folderOptional || args.delete_folder === true;
            lines.push(deleteFolder ? (folderOptional ? `Your folder ${project.repo}, as you asked` : `Its folder ${project.repo}, which Vendetta made`) : `Your folder ${project.repo} stays`);
            const warnings: string[] = [];
            if (deleteFolder && project.name === "garden") warnings.push(`2 changes and 1 commit in ${project.repo} aren't pushed anywhere and will be lost`);
            if (project.unfetched?.length) warnings.push(`In the machine, ${project.unfetched.length} ${project.unfetched.length === 1 ? "branch" : "branches"} not fetched (${project.unfetched.join(", ")}) ${project.unfetched.length === 1 ? "isn't" : "aren't"} pushed anywhere and will be lost`);
            lines.push(...warnings);
            return ok({ plan: JSON.stringify({ owner, name: project.name, deleteFolder }), lines, warnings, folder: project.repo, folder_optional: folderOptional, delete_folder: deleteFolder }), true;
          }
          case "remove": {
            let plan: J;
            try {
              plan = JSON.parse(args.plan);
            } catch {
              return fail("invalid", "Invalid removal plan."), true;
            }
            const target = list.find((p) => p.name === plan.name);
            if (!target || plan.owner !== owner) return fail("changed", "This project changed; review the removal again."), true;
            const job = startJob("project_remove", owner, target.name, PROJECT_REMOVE_STEPS, () => {
              projects[owner] = list.filter((p) => p !== target);
              given = given.filter((s) => s.project !== target.name);
              // Its conversations go as a confirmed deletion: their chats too.
              if (owner === ME.name)
                for (const id of projectChats(target.name)) {
                  delete d.topics[id];
                  delete d.machines[id];
                  d.emit({ type: "topic_deleted", topic: id });
                }
              announceShares();
              refreshGiven();
            });
            return ok({ job: job.id }), true;
          }
        }
        return fail("invalid", "Unknown projects action."), true;
      }
      case "shares": {
        switch (frame.action) {
          case "list":
            return ok(sharesValue()), true;
          case "share": {
            const person = people.find((p) => p.name === args.person);
            if (!person) return fail("unknown", "No such person."), true;
            if (person.me) return fail("invalid", "You cannot share with yourself."), true;
            // A whole container project, with one level of access.
            const project = (projects[ME.name] ?? []).find((p) => p.name === args.project);
            if (!project) return fail("not_container", "Only container projects can be shared."), true;
            const same = given.find((s) => s.person === person.name && s.project === project.name);
            if (same) return ok({ share: { ...same } }), true;
            const share = { id: `s-${nextShare++}`, project: project.name, person: person.name, name: person.display_name, created_ms: Date.now() };
            given.push(share);
            syncProjectShares();
            announceShares();
            refreshGiven();
            return ok({ share: { ...share } }), true;
          }
          case "unshare": {
            const before = given.length;
            given = given.filter((s) => s.id !== args.id);
            if (given.length === before) return fail("share_none", "No such share."), true;
            syncProjectShares();
            announceShares();
            refreshGiven();
            return ok({}), true;
          }
          case "leave": {
            const share = received.find((s) => s.id === args.id);
            if (!share) return fail("share_none", "This is not shared with you."), true;
            if (stateOf(share.person) !== "linked") return fail("peer_unreachable", `${share.by}'s Vendetta is not reachable.`), true;
            endReceived(share.id);
            return ok({}), true;
          }
        }
        return fail("invalid", "Unknown shares action."), true;
      }
      case "notes": {
        const topic = String(args.topic ?? "");
        const chatOf = chatPeople(topic);
        if (!chatOf) return fail("not_shared", "No one else sees this chat."), true;
        if (frame.action === "people") return ok({ topic, people: chatOf.map((p) => ({ ...p })) }), true;
        if (frame.action === "add") {
          const text = typeof args.text === "string" ? args.text.trim() : "";
          const mentions: string[] = Array.isArray(args.mentions) ? args.mentions.map(String) : [];
          if (!text || !mentions.length) return fail("invalid", "A note needs its text and the people it names."), true;
          const gone = mentions.find((m) => !chatOf.some((p) => p.name === m));
          if (gone) return fail("not_in_chat", `${gone} no longer sees this chat.`), true;
          d.emit({ type: "message", message: note(topic, text, ME, mentions, Date.now()) });
          return ok({ topic }), true;
        }
        return fail("invalid", "Unknown notes action."), true;
      }
    }
    return false;
  }

  /** A container project's listed shares follow the given ones. */
  function syncProjectShares() {
    for (const p of projects[ME.name] ?? []) {
      const to = given.filter((s) => s.project === p.name).map(({ id, name }) => ({ id, name }));
      if (to.length) p.shares = to;
      else delete p.shares;
    }
  }

  /** Their conversations that predate what is shared: one reloads now, the rest once idle. */
  function reloadOf(name: string): J {
    const stale = picks.stale[name] ?? 0;
    picks.stale[name] = 0;
    picks.reloads.push({ name });
    const sessions = Array.from({ length: stale }, (_, n) => ({ key: `${name}-${n}`, state: n === 0 ? "reloaded" : "pending" }));
    d.emit({ type: "people", people: people.map((p) => ({ ...p })) });
    return { name, sessions };
  }

  /**
   * The shared-tools plugin's actions, as the worker passes them with the
   * arguments the page published: `share` one of the admin's tools on or off
   * for a person, their own machines, or everyone, at once; and `reload`.
   */
  function toolsAct(args: J): J {
    const fail = (message: string) => ({ ok: false, message });
    const name = String(args.name ?? "");
    if (args.item === undefined) {
      if (name !== OWN_MACHINES && !instances.some((i) => i.name === name)) return fail("No such person.");
      return { ok: true, notice: reloadLine(reloadOf(name).sessions) };
    }
    const item = String(args.item);
    const tool = TOOLS.find((t) => toolId(t) === item);
    if (!tool) return fail(`There is no ${item} to share.`);
    if (typeof args.on !== "boolean") return fail("Missing on");
    const everyone = args.everyone === true;
    if (!everyone && name !== OWN_MACHINES && !instances.some((i) => i.name === name)) return fail("No such person.");
    if (args.on && tool.state !== "ok") return fail(`${tool.name} can't be shared: ${tool.reason}`);
    const list: string[] = everyone ? picks.everyone : name === OWN_MACHINES ? picks.machines : (picks.people[name] ??= []);
    const at = list.indexOf(item);
    if (args.on && at < 0) list.push(item);
    if (!args.on && at >= 0) list.splice(at, 1);
    // A server turned on reaches running conversations only after a reload.
    const reached = everyone ? instances.map((i) => i.name) : [name];
    if (args.on && tool.reload) for (const n of reached) picks.stale[n] = (picks.stale[n] ?? 0) + 2;
    const reloads = args.reload === true ? reached.map(reloadOf) : [];
    d.emit({ type: "people", people: people.map((p) => ({ ...p })) });
    return { ok: true, ...(reloads.length ? { notice: reloadLine(reloads.flatMap((r) => r.sessions)) } : {}) };
  }

  /**
   * The worker's People switches (plugin `vendetta`): `people-NAME` and its
   * `share {capability, on}`, which records the choice and starts their update,
   * titled, answering at once; the page shows the rest.
   */
  const takes = {
    page: (person: string) => {
      if (!on || d.features.admin !== true) return undefined;
      if (person === OWN_MACHINES) return peoplePage(undefined, false);
      const instance = instances.find((i) => i.name === person);
      const busy = jobs.some((j) => j.kind === "instance_update" && j.state === "running" && (j.target === person || j.target === "all"));
      return instance ? peoplePage(instance, busy) : undefined;
    },
    act: (person: string, args: J): J => {
      const instance = instances.find((i) => i.name === person);
      if (!instance) return { ok: false, message: "No such person." };
      const capability = instance.capabilities.find((c: J) => c.name === args.capability);
      if (!capability || typeof args.on !== "boolean") return { ok: false, message: `There is no ${args.capability} to share.` };
      if (refuseShare) {
        refuseShare = false;
        return { ok: false, message: `${instance.name} is not a person Vendetta added` };
      }
      Object.assign(capability, { on: args.on, applied: false });
      const title = `Turning ${GIVEN[capability.name].name} ${args.on ? "on" : "off"} for ${instance.display_name}`;
      startJob("instance_update", undefined, instance.name, UPDATE_STEPS, () => Object.assign(capability, { applied: true }), title);
      return { ok: true };
    },
  };

  /** The tools picker for a person (or `_machines`), as the shared-tools plugin publishes it; nothing for no such person. */
  const tools = {
    admin: () => on && d.features.admin === true,
    page: (person: string) => {
      if (!on) return undefined;
      if (person === OWN_MACHINES) return toolsPage(picks, person, "your container projects");
      const instance = instances.find((i) => i.name === person);
      return instance ? toolsPage(picks, person, instance.display_name) : undefined;
    },
    act: toolsAct,
  };

  /** Answers `/sharing…`; undefined for any other path. `reset` restores every fixture. */
  function route(url: URL, reset: () => void): Response | undefined {
    if (url.pathname === "/sharing") {
      if (url.searchParams.has("on")) on = true;
      if (url.searchParams.has("off")) on = false;
      reset();
      return new Response(on ? "sharing on" : "sharing off");
    }
    if (!url.pathname.startsWith("/sharing/")) return undefined;
    const q = (name: string) => url.searchParams.get(name) ?? "";
    switch (url.pathname) {
      case "/sharing/peer": {
        const person = people.find((p) => p.name === q("name"));
        if (!person) return new Response("no such person", { status: 404 });
        person.state = q("state") || "linked";
        for (const i of instances) if (i.name === person.name) i.link = person.state;
        announcePeople();
        announceShares();
        refreshTopics(person.name);
        return new Response(person.state);
      }
      case "/sharing/revoke": {
        const share = received.find((s) => s.id === q("id"));
        if (!share) return new Response("no such share", { status: 404 });
        // Clients toast a received share's chats going themselves, as the server sends no toast.
        endReceived(share.id);
        return new Response("revoked");
      }
      case "/sharing/prompt": {
        const topic = q("topic") || "t9";
        if (!d.topics[topic]) return new Response("no such chat", { status: 404 });
        const text = q("text") || "Add oat milk to the pantry list.";
        d.emit({ type: "message", message: d.add({ topic, from: "owner", ts: Date.now(), text, format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "app" } } }) });
        d.later(() => d.emit({ type: "message", message: d.add({ topic, from: "agent", ts: Date.now(), text: "Done." }) }), 500);
        return new Response("prompted");
      }
      case "/sharing/note": {
        const topic = q("topic") || "ts1";
        if (!chatPeople(topic)) return new Response("not a shared chat", { status: 404 });
        d.emit({ type: "message", message: note(topic, q("text") || "@Georgi dinner is at eight.", { name: "ana" }, ["georgi"], Date.now()) });
        return new Response("noted");
      }
      case "/sharing/job-fail":
        failStep = q("step") || "image";
        return new Response(`failing at ${failStep}`);
      case "/sharing/share-refuse":
        refuseShare = true;
        return new Response("refusing the next share");
      case "/sharing/jobs":
        return Response.json(jobs);
      case "/sharing/picks":
        return Response.json(picks);
      case "/sharing/grants":
        return Response.json(grants);
      case "/sharing/address": {
        // `?name=cara&live=1`: their address is approved (or not yet).
        const name = url.searchParams.get("name") ?? "";
        if (url.searchParams.get("live") === "1") live.add(name);
        else live.delete(name);
        announceSharing();
        return new Response("ok");
      }
    }
    return new Response("Not found", { status: 404 });
  }

  /** A chat started in a received shared project joins it. */
  function adopt(topic: string, group: string) {
    const share = received.find((s) => s.group === group);
    if (!share) return;
    sharedTopics[topic] = { share: share.id, person: share.person };
    d.topics[topic].peerMachine = { name: share.project, state: "running" };
  }

  /** Exited conversations of received projects that no longer have a chat: history alone lists them. */
  function history(): J[] {
    if (!on) return [];
    const share = received.find((s) => s.id === "r-boris-trip");
    if (!share) return [];
    return [{ id: "history-peer-trip", provider: "claude", project: "trip", title: "Book the hostel", state: "exited", updated_ms: now - 2 * 86_400_000, conversation_key: "k-peer-trip", shared: { by: share.by, state: stateOf(share.person) }, machine: { name: "trip", state: "running" } }];
  }

  /** Back to the sharing world a fresh mock starts with. */
  function off() {
    on = !!process.env.MOCK_SHARING;
    before = undefined;
  }

  return { off, install, installEmpty, adopt, topicFields, history, refusal, agentsRefusal, handle, route, tools, takes, isShared: (topic: string) => on && !!sharedTopics[topic] };
}

const mealPlanPage = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Meal plan</title><style>:root{--bg:#fff;--fg:#111}@media (prefers-color-scheme: dark){:root{--bg:#111;--fg:#eee}}body{margin:0;padding:16px;background:var(--bg);color:var(--fg);font:16px system-ui}li{padding:4px 0}</style></head><body><h1>Meal plan</h1><ol><li>Monday: lentil curry</li><li>Tuesday: pasta e fagioli</li><li>Wednesday: shakshuka</li><li>Thursday: tofu stir-fry</li><li>Friday: pizza</li></ol></body></html>`;

/** A step in words, as the server's `Job::step_title` (crates/app-wire/src/lib.rs) says it. */
function stepTitle(step: string, kind: string): string {
  const removing = kind === "instance_remove" || kind === "project_remove";
  const person = kind === "instance_add" || kind === "instance_update" || kind === "instance_remove";
  const titles: Record<string, string> = {
    config: "Write the configuration",
    image: "Build the image",
    clone: "Clone the repository",
    claude: "Connect Claude",
    create: "Create the machine",
    recreate: "Recreate the machine",
    restart: person ? "Restart their Vendetta" : "Start it after a reboot",
    ready: kind === "instance_add" ? "Mark them ready" : "Ready",
    record: "Record them",
    removing: "Mark them as leaving",
    units: "Set up the services that run their Vendetta",
    folder: removing ? "Remove or keep their folder" : "Write their folder and settings",
    worker: removing ? "Stop their Vendetta" : "Start their Vendetta",
    serve: removing ? "Take back their address" : "Give them their address",
    master: "Make their Master",
    machines: removing ? "Remove their containers and volumes" : "Move their stopped machines to the new image",
    targets: "Remove their Claude and git access",
    shares: "End the shares",
    container: "Remove the container",
    volumes: "Delete the volumes",
    forget: kind === "project_remove" ? "Forget the project" : "Forget them",
  };
  const words = step.replace(/_/g, " ");
  return titles[step] ?? words.charAt(0).toUpperCase() + words.slice(1);
}

/** A job as the server sends it: its steps in words beside their names. */
function labelled(job: { kind: string; step?: string; steps: string[] }) {
  return { ...job, steps: [...job.steps], labels: job.steps.map((step) => stepTitle(step, job.kind)), step_label: job.step ? stepTitle(job.step, job.kind) : "Starting" };
}
