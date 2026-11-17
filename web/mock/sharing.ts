// The mock's sharing world (docs/app-protocol.md "People", "Sandbox projects",
// "Shares"): this device's person is the admin, Georgi; Ana
// shares her sandbox project recipes and Boris his project trip, his Vendetta
// out of reach; Georgi shares groceries with Ana and garden with Boris. A share
// is a whole sandbox project, with one level of access: the receiver prompts,
// answers, interrupts, resumes, and starts agents; the sharer alone stops,
// deletes, renames, and manages the sandbox. Off by default so the other fixtures stay as they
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
//   /sharing/note?topic=ts1&text=…
//                                 Ana writes a note to Georgi in a chat she shares
//   /sharing/updating?name=garden&state=updating|running
//                                 Georgi's sandbox is being updated (as the worker after
//                                 an install) or runs again: its list and chats follow
// Garden runs on the host lab; `projects list` names the hosts lab and studio, and
// `create` takes `host`. A recreate reads updating until its job ends.
// Notes between people ("Notes between people"): a shared chat's people are its sharer
// and whoever else it is shared with; `notes add` writes a note, which arrives as a message.
import { createPeople } from "./people";
import { createHosts } from "./hosts";
import { fleetWorker, relayWorker } from "./fleet";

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
  /** The sandbox of a chat of this person's, by chat. */
  sandboxes: Record<string, J>;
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

const PROJECT_STEPS = ["config", "image", "clone", "create", "restart_enabled", "claude", "ready"];
const PROJECT_REMOVE_STEPS = ["shares", "sandbox", "folder", "forget"];
const STEP_MS = 600;
/** The hosts a new project of Georgi's can run on (`[hosts]`); a person has none. */
const HOSTS = [{ name: "lab", tags: ["gpu"] }, { name: "studio" }];
/** The worker's folding of a typed project name (vendetta_protocol::sandbox_name). */
function sandboxName(typed: string): string | undefined {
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
  let projects: Record<string, J[]> = {};
  let jobs: J[] = [];
  /** Jobs on other fleet workers, by name: read with `jobs list {at}`, never announced here. */
  let remoteJobs: Record<string, J[]> = {};
  let failStep: string | undefined;
  let refuseShare = false;
  let nextJob = 1;
  let nextShare = 1;
  let generation = 0;

  /** Hosts made as VMs and the runtimes a new project can take. */
  const hostsWorld = createHosts({
    startJob: (kind, target, steps, done, at, stepMs) => startJob(kind, undefined, target, steps, done, undefined, at, stepMs),
    worker: (name) => fleetWorker(name),
    relay: () => relayWorker(),
  });

  /** People and what is shared with them: the shared fixture's world. */
  const peopleWorld = createPeople({
    emit: d.emit,
    later: d.later,
    startJob: (kind, target, steps, done, title) => startJob(kind, undefined, target, steps, done, title),
    admin: () => d.features.admin === true,
    takeRefusal: () => {
      const refuse = refuseShare;
      refuseShare = false;
      return refuse;
    },
  });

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
    projects = {
      georgi: [
        { name: "groceries", state: "running", repo: "/home/georgi/projects/groceries", origin: "existing", image_current: true, memory: "4g", agents: 1, shares: [{ id: "s-groceries", name: "Ana" }] },
        { name: "garden", state: "stopped", repo: "/home/georgi/projects/garden", origin: "new", image_current: false, memory: "4g", agents: 0, unfetched: ["watering-v2"], shares: [{ id: "s-garden", name: "Boris" }], host: "lab" },
        // A create a restart cut off, or that failed: recorded, with no sandbox and no job.
        { name: "half-made", state: "absent", repo: "/home/georgi/projects/half-made", origin: "new", image_current: false, memory: null, agents: 0, runtime: "docker" },
      ],
      ana: [{ name: "recipes", state: "running", repo: "/home/ana/projects/recipes", origin: "clone", image_current: true, memory: "4g", agents: 2 }],
      boris: [],
    };
    jobs = [];
    remoteJobs = {};
    hostsWorld.reset();
    failStep = undefined;
    refuseShare = false;
    peopleWorld.reset();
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
      { id: "g-peer-ana-recipes", name: "recipes", shared_by: "Ana", sandbox: { name: "recipes", state: "running" } },
      { id: "g-peer-boris-trip", name: "trip", shared_by: "Boris", sandbox: { name: "trip", state: "running" } },
      { id: "g-peer-ana-qa-hello", name: "qa-hello", shared_by: "Ana" },
    );
    const shared = (id: string, title: string, group: string, state: string, share: string, person: string, sandbox: string, ago: number) => {
      sharedTopics[id] = { share, person };
      d.topics[id] = { id, title, state, group, master: false, read: "0", created_ms: now - ago * minute, peerSandbox: { name: sandbox, state: "running" } };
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

  /** What a chat's topic event carries for sharing: `shared` for a received chat, `shares` for a given one, and a received chat's sandbox. */
  function topicFields(t: J): J {
    if (!on) return {};
    const received_ = sharedTopics[t.id];
    if (received_) {
      const share = received.find((s) => s.id === received_.share);
      if (!share) return {};
      return {
        shared: { by: share.by, state: stateOf(share.person) },
        sandbox: { ...t.peerSandbox },
      };
    }
    const sandbox = d.sandboxes[t.id]?.name;
    const project = d.groups.find((g) => g.id === t.group)?.name;
    const to = given
      .filter((s) => s.project === project && sandbox)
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
  /** This person's own chats in a sandbox project. */
  const projectChats = (name: string) => Object.keys(d.sandboxes).filter((id) => d.sandboxes[id].name === name && d.topics[id] && !sharedTopics[id]);
  const announceShares = () => d.emit({ type: "shares", ...sharesValue() });
  const announcePeople = () => d.emit({ type: "people", people: people.map((p) => ({ ...p })) });
  const announceJobs = () => d.emit({ type: "jobs", jobs: jobs.map(labelled) });
  const announceLocal = announceJobs;
  const toastAll = (text: string) => {
    for (const ws of d.sockets) if (ws.data.authed) d.out(ws, JSON.stringify({ type: "toast", text }));
  };
  const refreshTopics = (person: string) => {
    for (const [id, s] of Object.entries(sharedTopics)) if (s.person === person && d.topics[id]) d.emit({ type: "topic", topic: d.topics[id] });
  };
  /** A project's sandbox changes state: its list entry and each of its chats' topic events follow. */
  const setSandbox = (project: J, state: string) => {
    project.state = state;
    if (state !== "unavailable") delete project.error;
    for (const id of Object.keys(d.sandboxes)) {
      if (d.sandboxes[id].name !== project.name || !d.topics[id]) continue;
      d.sandboxes[id] = { name: project.name, state };
      d.emit({ type: "topic", topic: d.topics[id] });
    }
  };
  const refreshGiven = () => {
    for (const t of Object.values(d.topics)) if (!sharedTopics[t.id] && d.sandboxes[t.id]) d.emit({ type: "topic", topic: t });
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
   * Starts a job whose steps each take STEP_MS (or `stepMs`); `/sharing/job-fail` fails the next at a step.
   * As the worker's: no `person` on the admin's own sandbox, no `step` before the first.
   */
  function startJob(kind: string, instance: string | undefined, target: string, steps: string[], done?: (job: J) => void, title?: string, at?: string, stepMs = STEP_MS): J {
    const job: J = { id: `job-${nextJob++}`, kind, ...(title ? { title } : {}), ...(instance && instance !== ME.name ? { person: instance } : {}), target, steps, state: "running", started_ms: Date.now() };
    const failAt = failStep;
    failStep = undefined;
    // Another worker's job: only `jobs list {at}` reads it.
    const announceJobs = at ? () => {} : announceLocal;
    if (at) (remoteJobs[at] ??= []).unshift(job);
    else {
      jobs.unshift(job);
      jobs = jobs.slice(0, 32);
    }
    announceJobs();
    const run = generation;
    const advance = (i: number) => {
      if (run !== generation) return;
      job.step = steps[i];
      if (failAt === steps[i]) {
        Object.assign(job, { state: "failed", error: failAt === "clone" ? `== ${target}: clone ==\nfatal: repository 'http://vendetta-git/${target}.git/' not found` : `${steps[i]}: exit status 1\n${failAt === "image" ? "podman build: no space left on device" : "the command failed"}`, ended_ms: Date.now() });
        peopleWorld.jobStep(job);
        return announceJobs();
      }
      if (i === steps.length - 1) {
        Object.assign(job, { state: "done", ended_ms: Date.now() });
        done?.(job);
        announceJobs();
        return peopleWorld.jobStep(job);
      }
      announceJobs();
      peopleWorld.jobStep(job);
      d.later(() => advance(i + 1), stepMs);
    };
    d.later(() => advance(0), stepMs);
    return job;
  }

  /** Answers `people`, `projects`, `shares`, `jobs`, and `notes`; false for any other frame. */
  function handle(ws: any, frame: J): boolean {
    if (!["people", "projects", "hosts", "shares", "jobs", "notes", "sharing"].includes(frame.type)) return false;
    const args: J = frame.args ?? {};
    const reply = (body: J) => setTimeout(() => d.out(ws, JSON.stringify({ type: `${frame.type}_result`, request: frame.request, ...(frame.action ? { action: frame.action } : {}), ...body })), 300);
    const ok = (value: J = {}) => reply({ ok: true, value });
    const fail = (reason: string, message: string) => reply({ ok: false, uncertain: false, reason, message });
    if (!on) {
      // A worker without sharing: nobody else on this host.
      if (frame.type === "people" && frame.action === "list") return ok({ people: [{ ...ME, admin: false, state: "linked" }] }), true;
      if (frame.type === "people" && frame.action === "overview") return ok({ me: { name: ME.name, display_name: ME.display_name, admin: false, line: "", projects: [] }, people: [], projects: {}, available: {} }), true;
      if (frame.type === "shares" && frame.action === "list") return ok({ given: [], received: [] }), true;
      if (frame.type === "jobs" && frame.action === "list") return ok({ jobs: [] }), true;
      if (frame.type === "notes") return fail("not_shared", "No one else sees this chat."), true;
      return fail("admin_only", "Only the admin's devices can do this."), true;
    }
    const admin = d.features.admin === true;
    const personOf = (name: string) => people.find((p) => p.name === name && !p.me);
    switch (frame.type) {
      case "jobs":
        if (frame.action === "list" && args.at && args.at !== relayWorker()) return ok({ jobs: (remoteJobs[args.at] ?? []).map(labelled) }), true;
        if (frame.action === "list") return ok({ jobs: jobs.map(labelled) }), true;
        return fail("invalid", "Unsupported jobs action"), true;
      case "sharing":
      case "people": {
        if (frame.type === "people" && frame.action === "list") return ok({ people: people.map((p) => ({ ...p })) }), true;
        const answer = peopleWorld.handle(frame.type, frame.action, args);
        if (!answer) return fail("invalid", "Unknown people action."), true;
        return answer.ok ? ok(answer.value) : fail(answer.reason, answer.message), true;
      }
      case "hosts": {
        if (!admin) return fail("admin_only", "Only the admin's devices can do this."), true;
        const answer = hostsWorld.handle(frame.action, args);
        return answer.ok ? ok(answer.value) : fail(answer.reason, answer.message), true;
      }
      case "projects": {
        if (frame.action === "runtimes") return ok(hostsWorld.runtimes()), true;
        const owner = args.person ? String(args.person) : ME.name;
        if (args.person && !admin) return fail("admin_only", "Only the admin's devices can do this."), true;
        if (args.person && !personOf(owner)) return fail("unknown", "No such person."), true;
        if (args.person && personOf(owner)?.state !== "linked") return fail("peer_unreachable", `${personOf(owner)?.display_name}'s Vendetta is not reachable.`), true;
        const list = (projects[owner] ??= []);
        const project = list.find((p) => p.name === args.name);
        const sandboxAction = (state?: string) => {
          if (!project) return fail("unknown", "No such sandbox project."), true;
          if (state) {
            // As the worker's list: it catches up after a moment. A stopping sandbox's
            // link ends first, so it reads unreachable with the link's own words.
            const before = project.state;
            if (state === "stopped" && before === "running") {
              project.state = "unreachable";
              project.error = "The sandbox's event channel closed";
            }
            d.later(() => {
              project.state = state;
              delete project.error;
            }, 2500);
          }
          return ok({ sandbox: { ...project }, said: state === "running" ? `Started ${project.name}` : state === "stopped" ? `Stopped ${project.name}` : `${project.name}: done` }), true;
        };
        switch (frame.action) {
          case "list":
            return ok({ projects: structuredClone(list), hosts: owner === ME.name ? structuredClone(HOSTS) : [] }), true;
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
            name = sandboxName(typed) ?? "";
            if (!name) return fail("invalid", `“${typed.trim()}” has no letters or digits a project name can use`), true;
            // Retry reruns a create whose job failed: each step checks before it acts.
            const earlier = list.find((p) => p.name === name);
            if (earlier && earlier.state !== "absent") return fail("exists", typed.trim() === name ? `${name} is already a sandbox project` : `“${typed.trim()}” becomes ${name}, which is already a sandbox project`), true;
            // As the worker: only a configured host, and only for one's own project.
            const host = args.host === undefined ? undefined : String(args.host);
            if (host !== undefined && (owner !== ME.name || !HOSTS.some((b) => b.name === host))) return fail("invalid", `There is no host ${host} in [hosts]`), true;
            // As the worker: a runtime that cannot run here is refused, nothing made.
            const runtime = args.runtime === undefined ? undefined : hostsWorld.runtimes().runtimes.find((r) => r.runtime === args.runtime);
            if (args.runtime !== undefined && !runtime?.available) return fail("invalid", `${args.runtime} can't run sandboxes here${runtime?.reason ? `: ${runtime.reason}` : ""}`), true;
            const entry: J = earlier ?? { name, state: "absent", repo: `/home/${owner}/projects/${name}`, origin, image_current: true, memory: args.size?.memory ?? "4g", agents: 0, ...(host ? { host } : {}), ...(runtime ? { runtime: runtime.runtime, ...(args.size ? { size: args.size } : {}) } : {}) };
            if (!earlier) list.push(entry);
            const steps = PROJECT_STEPS.filter((s) => s !== "clone" || origin === "clone");
            const job = startJob("project_create", owner, name, steps, () => {
              // As the worker's list: a moment behind the job.
              d.later(() => {
                entry.state = "running";
              }, 4000);
            });
            return ok({ job: job.id }), true;
          }
          case "start":
            return sandboxAction("running");
          case "stop":
            return sandboxAction("stopped");
          case "fetch": {
            if (!project) return fail("unknown", "No such sandbox project."), true;
            const count = project.unfetched?.length ?? 0;
            project.unfetched = [];
            return ok({ name: project.name, said: `Fetched ${count} branches into refs/remotes/sandbox/` }), true;
          }
          case "update":
            if (project) project.image_current = true;
            return sandboxAction();
          case "finish": {
            // As the worker: a recorded project with no sandbox, finished from its record.
            if (!project) return fail("unknown", "No such sandbox project."), true;
            if (project.state !== "absent") return fail("exists", `${project.name} is already a sandbox project`), true;
            const steps = PROJECT_STEPS.filter((s) => s !== "clone" || project.origin === "clone");
            const job = startJob("project_create", owner, project.name, steps, () => {
              project.state = "running";
              project.image_current = true;
            });
            return ok({ job: job.id }), true;
          }
          case "recreate": {
            if (!project) return fail("unknown", "No such sandbox project."), true;
            // As the worker: a running sandbox is recreated only when the person said to stop it.
            if (project.state === "running" && args.stop !== true) return fail("sandbox_busy", `${project.name} is running. Recreating it stops it first, which ends its agents.`), true;
            // As the worker: it reads updating while its sandbox is made again, its chats too.
            setSandbox(project, "updating");
            const job = startJob("sandbox_recreate", owner, project.name, ["image", "create", "ready"], () => {
              setSandbox(project, "running");
              project.image_current = true;
            });
            return ok({ job: job.id }), true;
          }
          case "remove_plan": {
            if (!project) return fail("unknown", "No such sandbox project."), true;
            const lines = [`The sandbox ${project.name}`];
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
            if (project.unfetched?.length) warnings.push(`In the sandbox, ${project.unfetched.length} ${project.unfetched.length === 1 ? "branch" : "branches"} not fetched (${project.unfetched.join(", ")}) ${project.unfetched.length === 1 ? "isn't" : "aren't"} pushed anywhere and will be lost`);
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
                  delete d.sandboxes[id];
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
        // The People screens' projects are the shared fixture's.
        const fixed = frame.action === "list" ? undefined : peopleWorld.share(frame.action, args);
        if (fixed) return fixed.ok ? ok(fixed.value) : fail(fixed.reason, fixed.message), true;
        switch (frame.action) {
          case "list":
            return ok(sharesValue()), true;
          case "share": {
            const person = people.find((p) => p.name === args.person);
            if (!person) return fail("unknown", "No such person."), true;
            if (person.me) return fail("invalid", "You cannot share with yourself."), true;
            // A whole sandbox project, with one level of access.
            const project = (projects[ME.name] ?? []).find((p) => p.name === args.project);
            if (!project) return fail("not_sandbox", "Only sandbox projects can be shared."), true;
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

  /** A sandbox project's listed shares follow the given ones. */
  function syncProjectShares() {
    for (const p of projects[ME.name] ?? []) {
      const to = given.filter((s) => s.project === p.name).map(({ id, name }) => ({ id, name }));
      if (to.length) p.shares = to;
      else delete p.shares;
    }
  }

  /** Answers `/sharing…`; undefined for any other path. `reset` restores every fixture. */
  function route(url: URL, reset: () => void): Response | undefined {
    if (url.pathname === "/sharing") {
      if (url.searchParams.has("on")) on = true;
      if (url.searchParams.has("off")) on = false;
      reset();
      return new Response(on ? "sharing on" : "sharing off");
    }
    const hosts = hostsWorld.route(url);
    if (hosts) return hosts;
    if (!url.pathname.startsWith("/sharing/")) return undefined;
    const q = (name: string) => url.searchParams.get(name) ?? "";
    switch (url.pathname) {
      case "/sharing/peer": {
        const person = people.find((p) => p.name === q("name"));
        if (!person) return new Response("no such person", { status: 404 });
        person.state = q("state") || "linked";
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
      case "/sharing/updating": {
        const project = (projects[ME.name] ?? []).find((p) => p.name === q("name"));
        if (!project) return new Response("no such project", { status: 404 });
        const state = q("state") || "updating";
        setSandbox(project, state);
        if (state === "running") project.image_current = true;
        d.emit({ type: "sandboxes" });
        return new Response(state);
      }
    }
    return new Response("Not found", { status: 404 });
  }

  /** A chat started in a received shared project joins it. */
  function adopt(topic: string, group: string) {
    const share = received.find((s) => s.group === group);
    if (!share) return;
    sharedTopics[topic] = { share: share.id, person: share.person };
    d.topics[topic].peerSandbox = { name: share.project, state: "running" };
  }

  /** Exited conversations of received projects that no longer have a chat: history alone lists them. */
  function history(): J[] {
    if (!on) return [];
    const share = received.find((s) => s.id === "r-boris-trip");
    if (!share) return [];
    return [{ id: "history-peer-trip", provider: "claude", project: "trip", title: "Book the hostel", state: "exited", updated_ms: now - 2 * 86_400_000, conversation_key: "k-peer-trip", shared: { by: share.by, state: stateOf(share.person) }, sandbox: { name: "trip", state: "running" } }];
  }

  /** Back to the sharing world a fresh mock starts with. */
  function off() {
    on = !!process.env.MOCK_SHARING;
    before = undefined;
  }

  /** A world from outside (mock/custom.ts): sharing on, with its own people, shares, projects. */
  function arrange(next: J) {
    on = true;
    world();
    Object.assign(ME, next.me ?? {});
    people = next.people ?? people;
    given = next.given ?? [];
    received = next.received ?? [];
    projects = next.projects ?? {};
    Object.assign(sharedTopics, next.sharedTopics ?? {});
    Object.assign(RECEIVED_PEOPLE, next.receivedPeople ?? {});
    if (next.admin === false) delete d.features.admin;
    else d.features.admin = true;
  }

  return { arrange, off, install, installEmpty, adopt, topicFields, history, refusal, agentsRefusal, handle, route: (url: URL, reset: () => void) => peopleWorld.route(url) ?? route(url, reset), isShared: (topic: string) => on && !!sharedTopics[topic] };
}

const mealPlanPage = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Meal plan</title><style>:root{--bg:#fff;--fg:#111}@media (prefers-color-scheme: dark){:root{--bg:#111;--fg:#eee}}body{margin:0;padding:16px;background:var(--bg);color:var(--fg);font:16px system-ui}li{padding:4px 0}</style></head><body><h1>Meal plan</h1><ol><li>Monday: lentil curry</li><li>Tuesday: pasta e fagioli</li><li>Wednesday: shakshuka</li><li>Thursday: tofu stir-fry</li><li>Friday: pizza</li></ol></body></html>`;

/** A step in words, as the server's `Job::step_title` (crates/app-wire/src/lib.rs) says it. */
function stepTitle(step: string, kind: string): string {
  const removing = kind === "people_remove" || kind === "project_remove";
  const person = kind === "people_add" || kind === "people_update" || kind === "people_remove";
  const titles: Record<string, string> = {
    config: "Write the configuration",
    image: "Build the image",
    clone: "Clone the repository",
    claude: "Connect Claude",
    create: "Create the sandbox",
    recreate: "Recreate the sandbox",
    restart: person ? "Restart their Vendetta" : "Start it after a reboot",
    ready: kind === "people_add" ? "Mark them ready" : "Ready",
    record: "Record them",
    removing: "Mark them as leaving",
    units: "Set up the services that run their Vendetta",
    folder: removing ? "Remove or keep their folder" : "Write their folder and settings",
    worker: removing ? "Stop their Vendetta" : "Start their Vendetta",
    serve: removing ? "Take back their address" : "Give them their address",
    master: "Make their Master",
    sandboxes: removing ? "Remove their containers and volumes" : "Move their stopped sandboxes to the new image",
    targets: "Remove their Claude and git access",
    shares: "End the shares",
    sandbox: "Remove the sandbox",
    volumes: "Delete the volumes",
    forget: kind === "project_remove" ? "Forget the project" : "Forget them",
    ...(kind.startsWith("host_")
      ? { image: "Get the host image", disks: "Make its disks", boot: "Start the VM", enroll: "Join the fleet", linked: "Wait for its worker to link", start: "Start the VM", stop: "Stop the VM", update: "Make a new OS disk", leave: "Leave the fleet", destroy: "Delete the VM and its disks", forget: "Forget it" }
      : {}),
  };
  const words = step.replace(/_/g, " ");
  return titles[step] ?? words.charAt(0).toUpperCase() + words.slice(1);
}

/** A job as the server sends it: its steps in words beside their names. */
function labelled(job: { kind: string; step?: string; steps: string[] }) {
  return { ...job, steps: [...job.steps], labels: job.steps.map((step) => stepTitle(step, job.kind)), step_label: job.step ? stepTitle(job.step, job.kind) : "Starting" };
}
