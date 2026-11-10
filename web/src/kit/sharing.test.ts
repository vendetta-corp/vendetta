import { describe, expect, test } from "vitest";
import * as chat from "./chatState";
import { fromWireTopic, originLabel, parseRefusal } from "./models";
import { parseOverview } from "./overview";
import { colorTarget, parseCanvas } from "./canvas";
import {
  allows,
  canShare,
  cloneName,
  groupTitle,
  inputBlocked,
  jobSteps,
  parseClaudeLogin,
  parseContainerProjects,
  parseGroup,
  parseInstances,
  parseJobs,
  parsePairing,
  parsePeople,
  parsePlan,
  parseShared,
  parseShares,
  sharedWith,
  shareable,
  validDisplayName,
  validPersonName,
  machineName,
  folderName,
  STEP_LABEL,
  stepLabel,
  until,
  targetName,
  tokens,
  endedShares,
  endedText,
  repeatsEnded,
  plainJobFailure,
  parseCapabilities,
  capabilityNote,
  CAPABILITY,
} from "./sharing";
import type * as Wire from "./wire";

const topic = (fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id: "t1", title: "shopper", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ...fields });

/** A received chat's `shared` as the wire carries it; any role or kind it still has is ignored. */
const shared = { by: "Georgi", state: "linked" } as const;
const wireShared = (fields: object = {}) => ({ ...shared, ...fields }) as unknown as Wire.SharedFrom;

describe("shared chats", () => {
  test("a received chat carries its sharer and link; a given one, who has its project", () => {
    const received = fromWireTopic(topic({ shared: wireShared({ role: "collaborator", kind: "project" }), machine: { name: "groceries", state: "running" } }));
    expect(received.shared).toEqual(shared);
    expect("shares" in received).toBe(false);
    const given = fromWireTopic(topic({ shares: [{ id: "s1", name: "Ana" }] as unknown as Wire.ShareTo[] }));
    expect(given.shares).toEqual([{ id: "s1", name: "Ana" }]);
    expect("shared" in fromWireTopic(topic())).toBe(false);
  });

  test("a share without its sharer is none; an unknown link state reads unreachable", () => {
    expect(parseShared({ state: "linked" })).toBeUndefined();
    expect(parseShared({ by: "Georgi", state: "asleep" })?.state).toBe("unreachable");
    expect(parseShared({ by: "Georgi" })).toEqual({ by: "Georgi", state: "unreachable" });
  });

  test("a shared project lets the person prompt, answer, interrupt, resume, and start agents; never stop, delete, or approve", () => {
    for (const action of ["send", "answer", "interrupt", "commands", "photo", "resume", "create", "mute"] as const) expect(allows(shared, action)).toBe(true);
    for (const action of ["stop", "delete", "rename", "keep", "team", "approve", "share"] as const) expect(allows(shared, action)).toBe(false);
    // Out of reach, nothing writes; their own mute is still theirs.
    expect(allows({ ...shared, state: "unreachable" }, "send")).toBe(false);
    expect(allows({ ...shared, state: "unreachable" }, "mute")).toBe(true);
    // In one's own chats everything.
    expect(allows(undefined, "delete")).toBe(true);
  });

  test("the composer's place says why a shared chat takes no input: only an unreachable sharer", () => {
    expect(inputBlocked({ ...shared, state: "unreachable" })).toBe("Georgi’s Muxscope is not reachable.");
    expect(inputBlocked(shared)).toBeUndefined();
    expect(inputBlocked(undefined)).toBeUndefined();
  });

  test("only one's own container projects can be shared", () => {
    const machine = { name: "groceries", state: "running" } as const;
    expect(canShare({ machine })).toBe(true);
    expect(canShare({})).toBe(false);
    expect(canShare({ machine, shared })).toBe(false);
    expect(canShare({ machine, sharedBy: "Georgi" })).toBe(false);
  });

  test("a given chat's header names who has its project", () => {
    expect(sharedWith(undefined)).toBeUndefined();
    expect(sharedWith([{ id: "a", name: "Ana" }])).toBe("Shared with Ana");
    expect(sharedWith([{ id: "a", name: "Ana" }, { id: "b", name: "Ana" }, { id: "c", name: "Ben" }])).toBe("Shared with Ana and Ben");
    expect(sharedWith(["Ana", "Ben", "Cy"].map((name, i) => ({ id: String(i), name })))).toBe("Shared with Ana and 2 others");
  });

  test("a person's prompt is a card labelled with their name", () => {
    const [state] = chat.apply(chat.emptyState(), { type: "message", seq: 1, message: { id: "1", topic: "t1", from: "owner", ts: 1, kind: "text", text: "hi", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "agent", name: "Shopper" } } } });
    expect(state.messages.t1[0].origin).toEqual({ kind: "person", name: "Ana", via: { kind: "agent", name: "Shopper" } });
    expect(originLabel({ kind: "person", name: "Ana" })).toEqual({ lead: "From", name: "Ana" });
    expect(originLabel({ kind: "person", name: "Ana", via: { kind: "agent", name: "Shopper" } })).toEqual({ lead: "From", name: "Ana (agent “Shopper”)" });
    expect(originLabel({ kind: "person", name: "Ana", via: { kind: "app" } })).toEqual({ lead: "From", name: "Ana" });
  });

  test("sharing's refusals are kept as reasons", () => {
    for (const reason of ["machine_busy", "share_none", "sharer_only", "share_revoked", "peer_unreachable", "peer_unsupported", "not_container", "not_git", "sudo_password", "admin_only"]) expect(parseRefusal(reason)).toBe(reason);
    expect(parseRefusal("nope")).toBeUndefined();
  });
});

describe("groups", () => {
  test("a received project is its own group, titled with its sharer", () => {
    const group = parseGroup({ id: "g9", name: "groceries", shared_by: "Georgi", machine: { name: "groceries", state: "stopped" } });
    expect(group).toEqual({ id: "g9", name: "groceries", sharedBy: "Georgi", machine: { name: "groceries", state: "stopped" } });
    expect(groupTitle(group!)).toBe("groceries · Georgi");
    expect(groupTitle({ name: "groceries" })).toBe("groceries");
    expect(parseGroup({ name: "x" })).toBeUndefined();
  });

  test("the chat list keeps a shared project apart from one's own of the same name", () => {
    let state = chat.emptyState();
    const events = [
      { type: "group", seq: 1, group: { id: "g1", name: "groceries", machine: { name: "groceries", state: "running" } } },
      { type: "group", seq: 2, group: { id: "g2", name: "groceries", shared_by: "Georgi" } },
      { type: "topic", seq: 3, topic: topic({ id: "a", group: "g1" }) },
      { type: "topic", seq: 4, topic: topic({ id: "b", group: "g2", shared: wireShared() }) },
    ];
    for (const e of events) [state] = chat.apply(state, e);
    const sections = chat.tree(state).sections;
    expect(sections.map((s) => s.title).sort()).toEqual(["groceries", "groceries · Georgi"]);
    expect(sections.find((s) => s.title === "groceries · Georgi")?.group?.sharedBy).toBe("Georgi");
  });
});

describe("events", () => {
  test("people, shares, and jobs events replace their lists; the admin feature is kept", () => {
    let state = chat.emptyState();
    [state] = chat.apply(state, { type: "welcome", epoch: "e", seq: 0, device: "d", features: { personal_hub: false, narration: false, narration_rewrite: false, admin: true } });
    expect(state.admin).toBe(true);
    [state] = chat.apply(state, { type: "people", seq: 1, people: [{ name: "ana", display_name: "Ana", admin: false, me: false, state: "linked" }, { name: "georgi", display_name: "Georgi", admin: true, me: true, state: "linked" }] });
    expect(shareable(state.people!).map((p) => p.name)).toEqual(["ana"]);
    [state] = chat.apply(state, { type: "shares", seq: 2, given: [{ id: "s1", project: "groceries", person: "ana", name: "Ana", created_ms: 5 }], received: [] });
    expect(state.shares?.given[0].name).toBe("Ana");
    [state] = chat.apply(state, { type: "jobs", seq: 3, jobs: [{ id: "j1", kind: "project_create", instance: "georgi", target: "groceries", step: "image", steps: ["config", "image", "create"], state: "running", started_ms: 1 }] });
    expect(state.jobs?.[0].step).toBe("image");
  });

  test("a job on the admin's own machine before its first step reads as starting, every step waiting", () => {
    let state = chat.emptyState();
    [state] = chat.apply(state, { type: "jobs", seq: 1, jobs: [{ id: "j1", kind: "instance_add", instance: null, target: "mira", step: null, steps: ["user", "home"], state: "running", started_ms: 1 }] as never });
    const [job] = state.jobs!;
    expect(job.instance).toBeUndefined();
    expect(job.step).toBeUndefined();
    expect(stepLabel(job.step, job.kind)).toBe("Starting");
    expect(jobSteps(job).map((s) => s.state)).toEqual(["waiting", "waiting"]);
  });

  test("a shared chat that goes is only a chat going: a share's end is the shares list's to say", () => {
    let state = chat.emptyState();
    [state] = chat.apply(state, { type: "topic", seq: 1, topic: topic({ id: "s", title: "shopper", shared: wireShared() }) });
    const [after, effects] = chat.apply(state, { type: "topic_deleted", seq: 2, topic: "s" });
    expect(effects).toEqual([]);
    expect(after.topics.s).toBeUndefined();
  });

  test("a refused share request carries its reason and is certain", () => {
    const [, effects] = chat.apply(chat.emptyState(), { type: "shares_result", request: "r1", action: "share", ok: false, uncertain: true, reason: "not_container", message: "Only container projects can be shared" });
    expect(effects).toEqual([{ type: "result", result: { request: "r1", ok: false, value: null, message: "Only container projects can be shared", uncertain: false, reason: "not_container" } }]);
    const [, done] = chat.apply(chat.emptyState(), { type: "people_result", request: "r2", action: "list", ok: true, value: { people: [] } });
    expect(done[0]).toMatchObject({ type: "result", result: { ok: true, value: { people: [] } } });
    for (const type of ["projects_result", "claude_login_result"]) expect(chat.apply(chat.emptyState(), { type, request: "r", ok: true, value: {} })[1]).toHaveLength(1);
  });
});

describe("parsers", () => {
  test("shares lists: one project to one person, with no role or kind", () => {
    const shares = parseShares({
      given: [{ id: "s1", kind: "project", project: "groceries", person: "ana", name: "Ana", role: "collaborator", created_ms: 9 }, { id: "bad" }],
      received: [{ id: "s2", project: "garden", group: "g2", by: "Georgi", state: "unreachable" }],
    });
    expect(shares.given).toEqual([{ id: "s1", project: "groceries", person: "ana", name: "Ana", created_ms: 9 }]);
    expect(shares.received[0]).toEqual({ id: "s2", project: "garden", group: "g2", by: "Georgi", state: "unreachable" });
  });

  test("people default their display name to their name", () => {
    expect(parsePeople({ people: [{ name: "ana" }, { display_name: "nobody" }] })).toEqual([{ name: "ana", display_name: "ana", admin: false, me: false, state: "unreachable" }]);
  });

  test("instances list each person's projects with their machines, never chats", () => {
    const [ana] = parseInstances({ instances: [{ name: "ana", display_name: "Ana", uid: 1001, port: 8744, web_url: "https://x:8744/", state: "ready", worker_running: true, endpoint_up: true, current: false, link: "linked", projects: [{ name: "garden", machine: { name: "garden", state: "stopped" } }, { name: "notes" }] }] });
    const [named] = parseInstances({ instances: [{ name: "ana", display_name: "Ana", port: 8744, web_url: "https://x:8744/", state: "ready", worker_running: true, endpoint_up: true, current: true, link: "linked", projects: [], address: { state: "waiting", service: "svc:muxscope-ana", web_url: "https://x:8744/", port_web_url: "https://x:8744/", service_web_url: null, note: "muxscope-ana.t.ts.net is waiting for approval.", policy: "P" } }] });
    expect(named.address).toEqual({ state: "waiting", service: "svc:muxscope-ana", web_url: "https://x:8744/", port_web_url: "https://x:8744/", note: "muxscope-ana.t.ts.net is waiting for approval.", policy: "P" });
    expect(parseInstances({ instances: [{ name: "b", address: { state: "off" } }] })[0].address).toBeUndefined();
    expect(ana.current).toBe(false);
    expect(ana.projects).toEqual([{ name: "garden", machine: { name: "garden", state: "stopped" } }, { name: "notes" }]);
    expect(parsePairing({ code: "123-456", qr: "muxscope://pair?x", web_url: "https://x", expires_ms: 7 })?.code).toBe("123-456");
    expect(parsePairing({})).toBeUndefined();
  });

  test("what a person takes from the admin: known names in order, unknown ones left out, unsure read as not", () => {
    const [ana] = parseInstances({
      instances: [
        {
          name: "ana",
          capabilities: [
            { name: "voice", on: false, applied: false, available: true },
            { name: "printer", on: true, applied: true, available: true },
            { name: "claude", on: true, applied: true, available: true },
            { name: "git", on: true, applied: "yes", available: false },
            { name: "claude", on: false, applied: true, available: true },
            "voice",
          ],
        },
      ],
    });
    expect(ana.capabilities).toEqual([
      { name: "voice", on: false, applied: false, available: true },
      { name: "claude", on: true, applied: true, available: true },
      { name: "git", on: true, applied: false, available: false },
    ]);
    // An older worker lists none: no switches.
    expect(parseInstances({ instances: [{ name: "b" }] })[0].capabilities).toEqual([]);
    expect(parseCapabilities(null)).toEqual([]);
    expect(Object.keys(CAPABILITY)).toEqual(["claude", "git", "voice"]);
    expect(CAPABILITY.voice.label).toBe("Voice");
    expect(stepLabel("share", "instance_update")).toBe("Set up what they take from you");
  });

  test("a capability's note: not configured here before not yet set up there", () => {
    expect(capabilityNote({ name: "claude", on: true, applied: true, available: true })).toBeUndefined();
    expect(capabilityNote({ name: "voice", on: false, applied: false, available: true })).toBe("Pending update");
    expect(capabilityNote({ name: "git", on: true, applied: false, available: false })).toBe("Not set up on your side");
  });

  test("container projects", () => {
    const [p] = parseContainerProjects({ projects: [{ name: "groceries", state: "rebooting", repo: "/home/g/projects/groceries", origin: "clone", image_current: false, memory: "4g", agents: 2, unfetched: ["wip"], shares: [{ id: "s1", name: "Ana" }] }] });
    expect(p).toMatchObject({ name: "groceries", state: "unreachable", origin: "clone", image_current: false, agents: 2, unfetched: ["wip"] });
    expect(p.shares).toHaveLength(1);
  });

  test("a job's steps: done before its step, its step as the job is, waiting after", () => {
    const [job] = parseJobs({ jobs: [{ id: "j", kind: "project_create", instance: "g", target: "p", step: "image", steps: ["config", "image", "create", "ready"], state: "failed", error: "podman build: no space", started_ms: 1, ended_ms: 2 }] });
    expect(jobSteps(job)).toEqual([
      { step: "config", state: "done" },
      { step: "image", state: "failed" },
      { step: "create", state: "waiting" },
      { step: "ready", state: "waiting" },
    ]);
    expect(jobSteps({ ...job, state: "done" }).every((s) => s.state === "done")).toBe(true);
    expect(parseJobs({ jobs: [{ id: "x", state: "lost" }] })).toEqual([]);
  });

  test("a removal plan keeps its token whole", () => {
    expect(parsePlan({ plan: { name: "ana", hash: "h" }, lines: ["user ana", 3] })).toEqual({ plan: { name: "ana", hash: "h" }, lines: ["user ana"], warnings: [], folderOptional: false, deleteFolder: false });
    // A container project's: what would be lost, and its folder.
    expect(parsePlan({ plan: "shop:1:ab", lines: ["a", "1 commit in /p isn't pushed anywhere and will be lost"], warnings: ["1 commit in /p isn't pushed anywhere and will be lost"], folder: "/p", folder_optional: true, delete_folder: true })).toEqual({ plan: "shop:1:ab", lines: ["a", "1 commit in /p isn't pushed anywhere and will be lost"], warnings: ["1 commit in /p isn't pushed anywhere and will be lost"], folder: "/p", folderOptional: true, deleteFolder: true });
    expect(parsePlan({ lines: [] })).toBeUndefined();
  });

  test("the Claude login is the proxy's report, never a token", () => {
    const login = parseClaudeLogin({
      source: { present: true, expires_ms: 99, refreshed_ms: 5, refresh: "ok", access_token: "sk-secret" },
      targets: [
        { id: "machine:groceries", kind: "machine", instance: null, machine: "groceries", state: "active", last_used_ms: 7, requests: 42, input_tokens: 120000, output_tokens: 8000, error: null },
        { id: "instance:ana/machine:recipes", kind: "machine", instance: "ana", machine: "recipes", state: "odd", requests: 1, input_tokens: 0, output_tokens: 0 },
      ],
    });
    expect(login?.source).toEqual({ present: true, expires_ms: 99, refreshed_ms: 5, refresh: "ok" });
    expect(login?.targets[0]).toEqual({ id: "machine:groceries", kind: "machine", machine: "groceries", state: "active", last_used_ms: 7, requests: 42, input_tokens: 120000, output_tokens: 8000 });
    expect(login?.targets[1].state).toBe("error");
    expect(JSON.stringify(login)).not.toContain("sk-secret");
    expect(targetName(login!.targets[0])).toBe("groceries");
    expect(targetName(login!.targets[1], (n) => (n === "ana" ? "Ana" : n))).toBe("Ana / recipes");
    expect(parseClaudeLogin({ source: null, targets: [], plugin: "unavailable" })).toEqual({ targets: [], unavailable: true });
    expect(parseClaudeLogin({})).toBeUndefined();
    expect([tokens(950), tokens(31000), tokens(1_200_000)]).toEqual(["950", "31k", "1.2M"]);
  });

  test("a time ahead", () => {
    expect(until(10 * 60_000, 0)).toBe("in 10 min");
    expect(until(5 * 3_600_000, 0)).toBe("in 5 h");
    expect(until(3 * 86_400_000, 0)).toBe("in 3 days");
    expect(until(0, 5)).toBe("now");
  });

  test("names", () => {
    expect(validPersonName("ana")).toBe(true);
    expect(validPersonName("1ana")).toBe(false);
    expect(validDisplayName("Ana")).toBe(true);
    expect(validDisplayName('A"na')).toBe(false);
    expect(validDisplayName("")).toBe(false);
    expect(cloneName("https://git.example.com/me/Shop-List.git")).toBe("Shop-List");
    expect(machineName(cloneName("https://git.example.com/me/Shop-List.git"))).toBe("shop-list");
    expect(cloneName("git@host:me/notes/")).toBe("notes");
    expect(machineName(folderName("~/projects/MyApp/"))).toBe("myapp");
  });

  test("an added person's job carries their first pairing code", () => {
    const [job] = parseJobs({ jobs: [{ id: "j1", kind: "instance_add", target: "mira", steps: ["ready"], step: "ready", state: "done", started_ms: 1, pairing: { code: "ABCD", qr: "https://w/#pair=ABCD", web_url: "https://w/", expires_ms: 9 } }] });
    expect(job.pairing).toEqual({ code: "ABCD", qr: "https://w/#pair=ABCD", web_url: "https://w/", expires_ms: 9 });
    expect(parseJobs({ jobs: [{ id: "j2", kind: "instance_add", target: "ana", steps: [], state: "done", started_ms: 1 }] })[0].pairing).toBeUndefined();
  });

  test("removing a person's steps say what goes, never how they were added", () => {
    for (const step of ["removing", "serve", "linger", "processes", "mounts", "files", "subids", "user", "home", "forget"]) {
      const label = stepLabel(step, "instance_remove");
      expect(label, step).not.toMatch(/^(Make|Give|Let|Serve|Record|Add|Copy|Set up|Start)/);
    }
    expect(stepLabel("user", "instance_remove")).toBe("Remove their Linux user");
    expect(stepLabel("user", "instance_add")).toBe("Make their Linux user");
  });

  // The worker's own cases (crates/protocol), which the iOS kit runs too.
  const names = Object.values(import.meta.glob<{ typed: string; name: string | null }[]>("../../../fixtures/machine-names.json", { eager: true, import: "default" }))[0] ?? [];
  test("typed project names fold as the worker folds them", () => {
    expect(names.length).toBeGreaterThan(10);
    for (const { typed, name } of names) expect([typed, machineName(typed)]).toEqual([typed, name ?? undefined]);
  });
});

describe("a share that ends", () => {
  const recipes = { id: "r1", project: "recipes", by: "Ana", state: "linked" } as const;
  const trip = { id: "r2", project: "trip", by: "Boris", state: "unreachable" } as const;
  test("says whose project went, never one this person left", () => {
    expect(endedShares([recipes, trip], [trip], new Set())).toEqual([{ id: "r1", by: "Ana", what: "recipes" }]);
    expect(endedShares([recipes, trip], [], new Set(["r1"]))).toEqual([{ id: "r2", by: "Boris", what: "trip" }]);
    expect(endedShares(undefined, [], new Set())).toEqual([]);
    expect(endedText({ by: "Ana", what: "recipes" })).toBe("Ana stopped sharing recipes with you.");
  });

  test("Muxscope's own toast for the same share is a repeat", () => {
    expect(repeatsEnded("Ana stopped sharing recipes with you.", [{ by: "Ana" }])).toBe(true);
    expect(repeatsEnded("Boris stopped sharing trip with you.", [{ by: "Ana" }])).toBe(false);
    expect(repeatsEnded("Up to date", [{ by: "Ana" }])).toBe(false);
  });
});

describe("overview agents", () => {
  test("carry their share as chats do", () => {
    const agent = (fields: Partial<Wire.OverviewAgent>): Wire.OverviewAgent => ({ id: "", title: "Meal plan", provider: "claude", project: "recipes", state: "running", detail: "", updated_ms: 0, conversation_key: "k1", kept: false, ...fields });
    const overview = parseOverview({
      attention: [],
      running: [agent({ shared: { by: "Ana", state: "linked" } as unknown as Wire.SharedFrom }), agent({ conversation_key: "k2" })],
      ready: [],
      ended: [agent({ state: "exited", shared: { state: "linked" } as unknown as Wire.SharedFrom })],
      projects: [],
      schedules: [],
      tasks: { available: false, items: [] },
    });
    expect(overview?.running.map((a) => a.shared?.by)).toEqual(["Ana", undefined]);
    expect("shared" in overview!.running[1]).toBe(false);
    expect(overview?.ended[0].shared).toBeUndefined();
  });
});

describe("the board", () => {
  test("another person's project is its own frame, named with them; its color names the person", () => {
    const canvas = parseCanvas({
      windows: [
        { key: "k1", title: "Pantry", project: "groceries", x: 0, y: 0, w: 80, h: 24, state: "idle", terminal: false },
        { key: "k2", title: "Meal plan", project: "groceries", x: 0, y: 30, w: 80, h: 24, state: "idle", terminal: false, shared: { by: "Georgi", state: "linked" } },
      ],
      frames: [
        { project: "groceries", state: "ready", color: 1, x: 0, y: 0, w: 84, h: 28 },
        { project: "groceries", state: "ready", color: 3, x: 0, y: 30, w: 84, h: 28, person: "georgi", shared_by: "Georgi" },
      ],
    })!;
    expect(canvas.windows.map((w) => w.project)).toEqual(["groceries", "groceries · Georgi"]);
    expect(canvas.windows[1].shared).toEqual({ by: "Georgi", state: "linked" });
    expect(canvas.frames.map((f) => f.project)).toEqual(["groceries", "groceries · Georgi"]);
    expect(colorTarget(canvas.frames[0])).toEqual({ project: "groceries" });
    expect(colorTarget(canvas.frames[1])).toEqual({ project: "groceries", person: "georgi" });
  });
});

describe("job steps", () => {
  // The worker's own step lists (src/admin/mod.rs, src/machines/container.rs).
  const REAL: [Wire.JobKind, string[]][] = [
    ["instance_add", ["record", "user", "groups", "home", "subids", "linger", "copy", "setup", "worker", "serve", "ready"]],
    ["instance_update", ["copy", "setup", "restart", "installed"]],
    ["instance_remove", ["removing", "serve", "linger", "processes", "mounts", "files", "subids", "user", "home", "forget"]],
    ["project_create", ["config", "image", "clone", "claude", "create", "restart", "ready"]],
    ["project_remove", ["shares", "container", "forget"]],
    ["machine_recreate", ["recreate"]],
  ];
  test("every step the worker runs has a title", () => {
    // A title of its own, for that kind or for every job: never the name made readable.
    for (const [kind, steps] of REAL) for (const step of steps) expect(step in STEP_LABEL || stepLabel(step, kind) !== stepLabel(step), `${kind} ${step}`).toBe(true);
    expect(stepLabel("restart", "project_create")).toBe("Start with the computer");
    expect(stepLabel("restart", "instance_update")).toBe("Restart their Muxscope");
    // Removing a person never reads as adding them.
    const removing = REAL.find(([kind]) => kind === "instance_remove")![1].map((step) => stepLabel(step, "instance_remove"));
    expect(removing).toEqual([
      "Mark them as leaving",
      "Stop serving their apps",
      "Stop running their services while logged out",
      "Stop their processes",
      "Unmount their folders",
      "Remove their files",
      "Take back their container IDs",
      "Remove their Linux user",
      "Remove their home",
      "Forget them",
    ]);
    for (const step of REAL.find(([kind]) => kind === "instance_add")![1]) expect(removing).not.toContain(stepLabel(step, "instance_add"));
    expect(stepLabel("brand_new")).toBe("Brand new");
  });
});

describe("plainJobFailure", () => {
  test("says what a failed create means, plainly", () => {
    expect(plainJobFailure("project_create", "== qa-badclone: clone ==\nfatal: repository 'http://muxscope-git/x.git/' not found")).toBe("That repository wasn't found, or you can't reach it.");
    expect(plainJobFailure("project_create", "fatal: could not read Username for 'https://github.com'")).toBe("That repository wasn't found, or you can't reach it.");
    expect(plainJobFailure("project_create", "The requested URL returned error: 403")).toBe("That repository wasn't found, or you can't reach it.");
    expect(plainJobFailure("project_create", "destination path 'soup' already exists")).toBe("A project with that name already exists.");
    expect(plainJobFailure("project_create", "write error: No space left on device")).toBe("This computer is out of disk space.");
    expect(plainJobFailure("project_create", "podman: image build failed")).toBe("Making the project didn't work.");
    expect(plainJobFailure("machine_recreate", "anything")).toBe("That didn't work.");
  });
});
