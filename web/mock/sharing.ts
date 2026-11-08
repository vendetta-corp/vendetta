// The mock's sharing world (docs/app-protocol.md "People", "Container projects",
// "Shares", "Claude login"): this device's person is the admin, Georgi; Ana
// shares a container project (recipes) as Collaborator and Boris a chat as
// Viewer, his Muxscope out of reach; Georgi shares groceries with Ana and the
// garden chat with Boris. Off by default so the other fixtures stay as they
// are; MOCK_SHARING=1 or `/sharing?on` turns it on (and resets).
//   /sharing?on | ?off            the world, reset
//   /sharing/peer?name=ana&state=unreachable|linked
//                                 a person's link: their chats follow
//   /sharing/revoke?id=r-ana-recipes
//                                 a sharer ends a share: its chats go (topic_deleted)
//   /sharing/role?id=r-ana-recipes&role=viewer
//                                 a sharer changes a role
//   /sharing/prompt?topic=t9&text=…
//                                 Ana prompts a chat Georgi shares with her
//   /sharing/job-fail?step=image  the next job fails at that step
//   /sharing/jobs                 the jobs so far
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
];

const INSTANCE_STEPS = ["record", "user", "groups", "home", "linger", "subids", "copy", "setup", "claude_socket", "worker", "serve", "ready"];
const UPDATE_STEPS = ["copy", "setup", "claude_socket", "worker", "ready"];
const REMOVE_STEPS = ["shares", "worker", "linger", "user", "home", "claude_socket", "record"];
const PROJECT_STEPS = ["config", "image", "clone", "create", "restart_enabled", "claude", "ready"];
const PROJECT_REMOVE_STEPS = ["shares", "container", "volumes", "clone"];
const STEP_MS = 600;

export function createSharing(d: SharingDeps) {
  const now = Date.now();
  const minute = 60_000;
  let on = !!process.env.MOCK_SHARING;
  let people: J[] = [];
  let given: J[] = [];
  let received: J[] = [];
  let instances: J[] = [];
  let projects: Record<string, J[]> = {};
  let jobs: J[] = [];
  let failStep: string | undefined;
  let nextJob = 1;
  let nextShare = 1;
  let generation = 0;

  /** Received shares' chats, by chat: the sharer and the project's group. */
  const sharedTopics: Record<string, { share: string; person: string }> = {};

  const displayName = (person: string) => people.find((p) => p.name === person)?.display_name ?? person;
  const stateOf = (person: string) => people.find((p) => p.name === person)?.state ?? "unreachable";

  function world() {
    people = structuredClone(INITIAL_PEOPLE);
    given = [
      { id: "s-groceries", kind: "project", project: "groceries", person: "ana", name: "Ana", role: "collaborator", created_ms: now - 50 * minute },
      { id: "s-garden", kind: "chat", project: "garden", topic: "t10", conversation_key: "k-t10", person: "boris", name: "Boris", role: "viewer", created_ms: now - 40 * minute },
    ];
    received = [
      { id: "r-ana-recipes", kind: "project", project: "recipes", group: "g-peer-ana-recipes", person: "ana", by: "Ana", role: "collaborator" },
      { id: "r-boris-trip", kind: "chat", project: "trip", topic: "ts3", group: "g-peer-boris-trip", person: "boris", by: "Boris", role: "viewer" },
    ];
    instances = [
      {
        name: "ana", display_name: "Ana", uid: 1001, port: 8798, web_url: "https://host.tailnet.ts.net:8798", state: "ready",
        worker_running: true, endpoint_up: true, current: true, link: "linked",
        projects: [{ name: "recipes", machine: { name: "recipes", state: "running" } }, { name: "notes" }],
      },
      {
        name: "boris", display_name: "Boris", uid: 1002, port: 8799, web_url: "https://host.tailnet.ts.net:8799", state: "ready",
        worker_running: false, endpoint_up: false, current: false, link: "unreachable", projects: [],
      },
    ];
    projects = {
      georgi: [
        { name: "groceries", state: "running", repo: "/home/georgi/projects/groceries", origin: "existing", image_current: true, memory: "4g", agents: 1, shares: [{ id: "s-groceries", name: "Ana", role: "collaborator", kind: "project" }] },
        { name: "garden", state: "stopped", repo: "/home/georgi/projects/garden", origin: "new", image_current: false, memory: "4g", agents: 0, unfetched: ["watering-v2"] },
      ],
      ana: [{ name: "recipes", state: "running", repo: "/home/ana/projects/recipes", origin: "clone", image_current: true, memory: "4g", agents: 2 }],
      boris: [],
    };
    jobs = [];
    failStep = undefined;
    generation += 1;
    for (const k of Object.keys(sharedTopics)) delete sharedTopics[k];
  }

  /** The received world's groups, chats, and history; called on a fresh fixture set. */
  function install() {
    if (!on) return;
    world();
    d.features.admin = true;
    d.groups.push(
      { id: "g-peer-ana-recipes", name: "recipes", shared_by: "Ana", machine: { name: "recipes", state: "running" } },
      { id: "g-peer-boris-trip", name: "trip", shared_by: "Boris", machine: { name: "trip", state: "running" } },
    );
    const shared = (id: string, title: string, group: string, state: string, share: string, person: string, machine: string, ago: number) => {
      sharedTopics[id] = { share, person };
      d.topics[id] = { id, title, state, group, master: false, read: "0", created_ms: now - ago * minute, offBoard: true, peerMachine: { name: machine, state: "running" } };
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
    // This person's own prompt in the shared chat: a bubble, as anywhere.
    d.add({ topic: "ts1", from: "owner", ts: now - 60 * minute, text: "Swap Thursday for something with tofu.", format: "plain", history: true });
    d.add({ topic: "ts1", from: "agent", ts: now - 59 * minute, text: "Thursday is now a tofu stir-fry.", history: true });
    // Ana's agent prompted this one: a person card with what of hers sent it.
    d.add({ topic: "ts2", from: "owner", ts: now - 25 * minute, text: "Turn the meal plan into a shopping list.", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "agent", name: "Planner" } }, history: true });
    d.add({ topic: "ts3", from: "owner", ts: now - 290 * minute, text: "Collect the train times for Saturday.", format: "plain", origin: { kind: "person", name: "Boris", via: { kind: "chooser" } }, history: true });
    d.add({ topic: "ts3", from: "agent", ts: now - 288 * minute, text: "The 08:12 and the 09:40 both reach Leipzig before noon.", history: true });
    // Ana prompted groceries, which this person shares with her.
    d.add({ topic: "t9", from: "owner", ts: now - 45 * minute, text: "Add oat milk to the pantry list.", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "app" } }, history: true });
    d.add({ topic: "t9", from: "agent", ts: now - 44 * minute, text: "Added oat milk.", history: true });
  }

  /** What a chat's topic event carries for sharing: `shared` for a received chat, `shares` for a given one, and a received chat's machine. */
  function topicFields(t: J): J {
    if (!on) return {};
    const received_ = sharedTopics[t.id];
    if (received_) {
      const share = received.find((s) => s.id === received_.share);
      if (!share) return {};
      return {
        shared: { by: share.by, role: share.role, kind: share.kind, state: stateOf(share.person) },
        machine: { ...t.peerMachine },
      };
    }
    const machine = d.machines[t.id]?.name;
    const project = d.groups.find((g) => g.id === t.group)?.name;
    const to = given
      .filter((s) => (s.kind === "chat" ? s.topic === t.id : s.project === project && machine))
      .map(({ id, name, role, kind }) => ({ id, name, role, kind }));
    return to.length ? { shares: to } : {};
  }

  /** Why the worker refuses this request in a received chat, or nothing. `need` is the role it takes, or "never". */
  function refusal(topic: string | undefined | null, need: "viewer" | "collaborator" | "never"): { reason: string; message: string } | undefined {
    if (!on || !topic) return undefined;
    const share = sharedTopics[topic] && received.find((s) => s.id === sharedTopics[topic].share);
    if (!share) return undefined;
    if (stateOf(share.person) !== "linked") return { reason: "peer_unreachable", message: `${share.by}'s Muxscope is not reachable; nothing was sent.` };
    if (need === "never") return { reason: "share_role", message: "Only the person who shares this chat can do that." };
    if (need === "collaborator" && share.role !== "collaborator") return { reason: "share_role", message: `${share.by} shares this chat with you to view, not to prompt.` };
    return undefined;
  }

  /** What each `agents` action on a received chat takes. */
  function agentsRefusal(frame: J): { reason: string; message: string } | undefined {
    const topic = frame.args?.topic ?? frame.args?.id;
    const need: Record<string, "viewer" | "collaborator" | "never"> = {
      info: "viewer", commands: "collaborator", interrupt: "collaborator", resume: "collaborator", mute: "viewer",
      stop: "never", delete: "never", delete_plan: "never", rename: "never", keep: "never", avatar: "never", assign: "never", release: "never",
    };
    if (frame.action === "create" && frame.args?.group && on) {
      const share = received.find((s) => s.group === frame.args.group);
      if (share && share.kind !== "project") return { reason: "share_role", message: "Only a shared project lets you start agents in it." };
      if (share && share.role !== "collaborator") return { reason: "share_role", message: `${share.by} shares this project with you to view, not to start agents.` };
    }
    return need[frame.action] ? refusal(topic, need[frame.action]) : undefined;
  }

  const sharesValue = () => ({
    given: given.map((s) => ({ ...s })),
    received: received.map(({ person, ...s }) => ({ ...s, state: stateOf(person) })),
  });
  const announceShares = () => d.emit({ type: "shares", ...sharesValue() });
  const announcePeople = () => d.emit({ type: "people", people: people.map((p) => ({ ...p })) });
  const announceJobs = () => d.emit({ type: "jobs", jobs: jobs.map((j) => ({ ...j, steps: [...j.steps] })) });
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

  /** Starts a job whose steps each take STEP_MS; `/sharing/job-fail` fails the next at a step. */
  function startJob(kind: string, instance: string, target: string, steps: string[], done?: () => void): J {
    const job: J = { id: `job-${nextJob++}`, kind, instance, target, step: steps[0], steps, state: "running", started_ms: Date.now() };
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
        Object.assign(job, { state: "failed", error: `${steps[i]}: exit status 1\n${failAt === "image" ? "podman build: no space left on device" : "the command failed"}`, ended_ms: Date.now() });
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

  /** Answers `people`, `projects`, `shares`, and `claude_login`; false for any other frame. */
  function handle(ws: any, frame: J): boolean {
    if (!["people", "projects", "shares", "claude_login"].includes(frame.type)) return false;
    const args: J = frame.args ?? {};
    const reply = (body: J) => setTimeout(() => d.out(ws, JSON.stringify({ type: `${frame.type}_result`, request: frame.request, ...(frame.action ? { action: frame.action } : {}), ...body })), 300);
    const ok = (value: J = {}) => reply({ ok: true, value });
    const fail = (reason: string, message: string) => reply({ ok: false, uncertain: false, reason, message });
    if (!on) {
      // A worker without sharing: nobody else on this computer.
      if (frame.type === "people" && frame.action === "list") return ok({ people: [{ ...ME, admin: false, state: "linked" }] }), true;
      if (frame.type === "shares" && frame.action === "list") return ok({ given: [], received: [] }), true;
      if (frame.type === "claude_login") return reply({ ok: true, value: { source: null, targets: [], plugin: "unavailable" } }), true;
      return fail("admin_only", "Only the admin's devices can do this."), true;
    }
    const admin = d.features.admin === true;
    const instanceOf = (name: string) => instances.find((i) => i.name === name);
    switch (frame.type) {
      case "people": {
        if (frame.action === "list") return ok({ people: people.map((p) => ({ ...p })) }), true;
        if (!admin) return fail("admin_only", "Only the admin's devices can do this."), true;
        switch (frame.action) {
          case "instances":
            return ok({ instances: structuredClone(instances) }), true;
          case "add": {
            const name = String(args.name ?? "");
            if (!/^[a-z][a-z0-9-]{0,30}$/.test(name)) return fail("invalid", "A name is lowercase letters, digits, and dashes, starting with a letter."), true;
            if (instanceOf(name) || name === ME.name) return fail("exists", `${name} already exists.`), true;
            if (name === "nosudo") return fail("sudo_password", "Run `muxscope instance add nosudo` in a terminal once: sudo asks for a password."), true;
            const display = String(args.display_name ?? "") || name[0].toUpperCase() + name.slice(1);
            const job = startJob("instance_add", name, name, INSTANCE_STEPS, () => {
              instances.push({ name, display_name: display, uid: 1003 + instances.length, port: 8800 + instances.length, web_url: `https://host.tailnet.ts.net:${8800 + instances.length}`, state: "ready", worker_running: true, endpoint_up: true, current: true, link: "linked", projects: [] });
              people.push({ name, display_name: display, admin: false, me: false, state: "linked" });
              projects[name] = [];
              announcePeople();
            });
            return ok({ job: job.id }), true;
          }
          case "pair": {
            const instance = instanceOf(String(args.name ?? ""));
            if (!instance) return fail("unknown", "No such person."), true;
            if (instance.link !== "linked") return fail("peer_unreachable", `${instance.display_name}'s Muxscope is not reachable.`), true;
            const code = "PAIR" + instance.name.toUpperCase().padEnd(16, "X").slice(0, 16);
            return ok({ code, qr: `${instance.web_url}/#pair=${code}`, web_url: instance.web_url, expires_ms: Date.now() + 10 * minute }), true;
          }
          case "update": {
            const target = args.name ? String(args.name) : "all";
            if (args.name && !instanceOf(target)) return fail("unknown", "No such person."), true;
            const job = startJob("instance_update", target, target, UPDATE_STEPS, () => {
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
                `${name}'s home goes: their conversations, chats, paired devices, and their container projects with their clones.`,
                `Linux user ${instance.name} (uid ${instance.uid}) and its home /home/${instance.name}`,
                `Shares to and from ${name}`,
                `Their Claude socket directory /var/lib/muxscope-claude/${instance.name}`,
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
            const job = startJob("instance_remove", instance.name, instance.name, REMOVE_STEPS, () => {
              instances = instances.filter((i) => i.name !== instance.name);
              people = people.filter((p) => p.name !== instance.name);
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
        if (args.instance && instanceOf(owner)?.link !== "linked") return fail("peer_unreachable", `${instanceOf(owner)?.display_name}'s Muxscope is not reachable.`), true;
        const list = (projects[owner] ??= []);
        const project = list.find((p) => p.name === args.name);
        const machineAction = (state?: string) => {
          if (!project) return fail("unknown", "No such container project."), true;
          if (state) project.state = state;
          return ok({ machine: { ...project } }), true;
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
            } else if (typeof from.new === "string") {
              name = from.new;
              origin = "new";
            } else if (typeof from.clone === "string") {
              name = from.name ?? from.clone.replace(/\.git$/, "").split("/").at(-1) ?? "";
              origin = "clone";
            } else return fail("invalid", "Say what to make it from: existing, new, or clone."), true;
            if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name)) return fail("invalid", "That is not a project name."), true;
            // Retry reruns a create whose job failed: each step checks before it acts.
            const earlier = list.find((p) => p.name === name);
            if (earlier && earlier.state !== "absent") return fail("exists", `${name} is already a container project.`), true;
            const entry: J = earlier ?? { name, state: "absent", repo: `/home/${owner}/projects/${name}`, origin, image_current: true, memory: "4g", agents: 0 };
            if (!earlier) list.push(entry);
            const steps = PROJECT_STEPS.filter((s) => s !== "clone" || origin === "clone");
            const job = startJob("project_create", owner, name, steps, () => {
              entry.state = "running";
              const instance = instanceOf(owner);
              if (instance) instance.projects.push({ name, machine: { name, state: "running" } });
            });
            return ok({ job: job.id }), true;
          }
          case "start":
            return machineAction("running");
          case "stop":
            return machineAction("stopped");
          case "fetch":
            if (project) project.unfetched = [];
            return machineAction();
          case "update":
            if (project) project.image_current = true;
            return machineAction();
          case "recreate": {
            if (!project) return fail("unknown", "No such container project."), true;
            const job = startJob("machine_recreate", owner, project.name, ["image", "create", "ready"], () => {
              project.state = "running";
              project.image_current = true;
            });
            return ok({ job: job.id }), true;
          }
          case "remove_plan": {
            if (!project) return fail("unknown", "No such container project."), true;
            const lines = [`The container ${project.name}`];
            if (args.purge) lines.push(`Its volumes and its clone of ${project.repo}`);
            if (project.unfetched?.length) lines.push(`Branches not fetched yet, which go with it: ${project.unfetched.join(", ")}`);
            const ending = given.filter((s) => s.project === project.name);
            if (ending.length) lines.push(`Shares that end: ${ending.map((s) => s.name).join(", ")}`);
            lines.push(`${project.repo} stays as it is.`);
            return ok({ plan: JSON.stringify({ owner, name: project.name, purge: !!args.purge, unfetched: project.unfetched ?? [] }), lines }), true;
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
            if (target.unfetched?.length && !args.force) return fail("unfetched", `Branches not fetched yet: ${target.unfetched.join(", ")}. Fetch them, or remove with force.`), true;
            const job = startJob("project_remove", owner, target.name, PROJECT_REMOVE_STEPS.filter((s) => plan.purge || (s !== "volumes" && s !== "clone")), () => {
              projects[owner] = list.filter((p) => p !== target);
              given = given.filter((s) => s.project !== target.name);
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
            if (args.role !== "viewer" && args.role !== "collaborator") return fail("invalid", "A role is viewer or collaborator."), true;
            let entry: J;
            if (args.kind === "project") {
              const project = (projects[ME.name] ?? []).find((p) => p.name === args.project);
              if (!project) return fail("not_container", "Only container projects can be shared."), true;
              entry = { kind: "project", project: project.name };
            } else if (args.kind === "chat") {
              const topic = d.topics[args.topic];
              if (!topic || sharedTopics[args.topic]) return fail("share_none", "No such chat of yours."), true;
              if (!d.machines[args.topic]) return fail("not_container", "Only chats in container projects can be shared."), true;
              entry = { kind: "chat", project: d.machines[args.topic].name, topic: args.topic, conversation_key: `k-${args.topic}` };
            } else return fail("invalid", "A share is of a chat or a project."), true;
            const same = given.find((s) => s.person === person.name && s.kind === entry.kind && s.project === entry.project && s.topic === entry.topic);
            if (same) {
              same.role = args.role;
              announceShares();
              refreshGiven();
              return ok({ share: { ...same } }), true;
            }
            const share = { id: `s-${nextShare++}`, ...entry, person: person.name, name: person.display_name, role: args.role, created_ms: Date.now() };
            given.push(share);
            syncProjectShares();
            announceShares();
            refreshGiven();
            return ok({ share: { ...share } }), true;
          }
          case "set_role": {
            const share = given.find((s) => s.id === args.id);
            if (!share) return fail("share_none", "No such share."), true;
            if (args.role !== "viewer" && args.role !== "collaborator") return fail("invalid", "A role is viewer or collaborator."), true;
            share.role = args.role;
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
            if (stateOf(share.person) !== "linked") return fail("peer_unreachable", `${share.by}'s Muxscope is not reachable.`), true;
            endReceived(share.id);
            return ok({}), true;
          }
        }
        return fail("invalid", "Unknown shares action."), true;
      }
      case "claude_login": {
        if (!admin) return reply({ ok: false, uncertain: false, reason: "admin_only", message: "Only the admin's devices can do this." }), true;
        return reply({ ok: true, value: claudeLogin() }), true;
      }
    }
    return false;
  }

  /** The proxy's report (CONTRACT-proxy.md section 6), never a token. */
  function claudeLogin(): J {
    const t = Date.now();
    return {
      source: { present: true, expires_ms: t + 3 * 3_600_000, refreshed_ms: t - 5 * 3_600_000, refresh: "ok" },
      targets: [
        { id: "machine:groceries", kind: "machine", instance: null, machine: "groceries", state: "active", last_used_ms: t - 20_000, requests: 42, input_tokens: 120000, output_tokens: 8000, error: null },
        { id: "machine:garden", kind: "machine", instance: null, machine: "garden", state: "ready", last_used_ms: t - 8 * 3_600_000, requests: 0, input_tokens: 0, output_tokens: 0, error: null },
        { id: "instance:ana", kind: "instance", instance: "ana", machine: null, state: "ready", last_used_ms: t - 40 * minute, requests: 7, input_tokens: 31000, output_tokens: 2100, error: null },
        { id: "instance:ana/machine:recipes", kind: "machine", instance: "ana", machine: "recipes", state: "active", last_used_ms: t - 5_000, requests: 18, input_tokens: 64000, output_tokens: 5200, error: null },
        { id: "instance:boris", kind: "instance", instance: "boris", machine: null, state: "waiting", last_used_ms: null, requests: 0, input_tokens: 0, output_tokens: 0, error: null },
      ],
    };
  }

  /** A container project's listed shares follow the given ones. */
  function syncProjectShares() {
    for (const p of projects[ME.name] ?? []) {
      const to = given.filter((s) => s.kind === "project" && s.project === p.name).map(({ id, name, role, kind }) => ({ id, name, role, kind }));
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
      case "/sharing/role": {
        const share = received.find((s) => s.id === q("id"));
        if (!share) return new Response("no such share", { status: 404 });
        share.role = q("role") === "viewer" ? "viewer" : "collaborator";
        announceShares();
        refreshTopics(share.person);
        return new Response(share.role);
      }
      case "/sharing/prompt": {
        const topic = q("topic") || "t9";
        if (!d.topics[topic]) return new Response("no such chat", { status: 404 });
        const text = q("text") || "Add oat milk to the pantry list.";
        d.emit({ type: "message", message: d.add({ topic, from: "owner", ts: Date.now(), text, format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "app" } } }) });
        d.later(() => d.emit({ type: "message", message: d.add({ topic, from: "agent", ts: Date.now(), text: "Done." }) }), 500);
        return new Response("prompted");
      }
      case "/sharing/job-fail":
        failStep = q("step") || "image";
        return new Response(`failing at ${failStep}`);
      case "/sharing/jobs":
        return Response.json(jobs);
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

  return { install, adopt, topicFields, refusal, agentsRefusal, handle, route, isShared: (topic: string) => on && !!sharedTopics[topic] };
}

const mealPlanPage = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Meal plan</title><style>:root{--bg:#fff;--fg:#111}@media (prefers-color-scheme: dark){:root{--bg:#111;--fg:#eee}}body{margin:0;padding:16px;background:var(--bg);color:var(--fg);font:16px system-ui}li{padding:4px 0}</style></head><body><h1>Meal plan</h1><ol><li>Monday: lentil curry</li><li>Tuesday: pasta e fagioli</li><li>Wednesday: shakshuka</li><li>Thursday: tofu stir-fry</li><li>Friday: pizza</li></ol></body></html>`;
