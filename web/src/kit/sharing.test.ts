import { describe, expect, test } from "vitest";
import * as chat from "./chatState";
import { fromWireTopic, originLabel, parseRefusal } from "./models";
import { parseOverview } from "./overview";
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
  validProjectName,
  until,
  targetName,
  tokens,
  endedShares,
  endedText,
  repeatsEnded,
} from "./sharing";
import type * as Wire from "./wire";

const topic = (fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id: "t1", title: "shopper", state: "idle", master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ...fields });

const collaborator = { by: "Georgi", role: "collaborator", kind: "project", state: "linked" } as const;
const viewer = { by: "Georgi", role: "viewer", kind: "chat", state: "linked" } as const;

describe("shared chats", () => {
  test("a received chat carries its sharer and role; a given one, who sees it", () => {
    const received = fromWireTopic(topic({ shared: collaborator, machine: { name: "groceries", state: "running" } }));
    expect(received.shared).toEqual(collaborator);
    expect("shares" in received).toBe(false);
    const given = fromWireTopic(topic({ shares: [{ id: "s1", name: "Ana", role: "viewer", kind: "chat" }] }));
    expect(given.shares).toEqual([{ id: "s1", name: "Ana", role: "viewer", kind: "chat" }]);
    expect("shared" in fromWireTopic(topic())).toBe(false);
  });

  test("a share this client cannot read is none; an unknown link state reads unreachable", () => {
    expect(parseShared({ by: "Georgi", role: "owner", kind: "chat", state: "linked" })).toBeUndefined();
    expect(parseShared({ role: "viewer", kind: "chat" })).toBeUndefined();
    expect(parseShared({ by: "Georgi", role: "viewer", kind: "chat", state: "asleep" })?.state).toBe("unreachable");
  });

  test("a Viewer reads; a Collaborator sends, answers, interrupts, and resumes; nobody stops, deletes, or approves", () => {
    for (const action of ["send", "answer", "interrupt", "commands", "photo", "resume"] as const) {
      expect(allows(viewer, action)).toBe(false);
      expect(allows(collaborator, action)).toBe(true);
    }
    for (const action of ["stop", "delete", "rename", "keep", "team", "approve", "share"] as const) expect(allows(collaborator, action)).toBe(false);
    // Their own mute is theirs.
    expect(allows(viewer, "mute")).toBe(true);
    // Only a project share starts agents.
    expect(allows(collaborator, "create")).toBe(true);
    expect(allows({ ...collaborator, kind: "chat" }, "create")).toBe(false);
    // Out of reach, nothing writes.
    expect(allows({ ...collaborator, state: "unreachable" }, "send")).toBe(false);
    // In one's own chats everything.
    expect(allows(undefined, "delete")).toBe(true);
  });

  test("the composer's place says why a shared chat takes no input", () => {
    expect(inputBlocked(viewer)).toMatch(/Only collaborators can send/);
    expect(inputBlocked({ ...collaborator, state: "unreachable" })).toBe("Georgi’s Muxscope is not reachable.");
    expect(inputBlocked(collaborator)).toBeUndefined();
    expect(inputBlocked(undefined)).toBeUndefined();
  });

  test("only one's own container projects and their chats can be shared", () => {
    const machine = { name: "groceries", state: "running" } as const;
    expect(canShare({ machine })).toBe(true);
    expect(canShare({})).toBe(false);
    expect(canShare({ machine, shared: collaborator })).toBe(false);
    expect(canShare({ machine, sharedBy: "Georgi" })).toBe(false);
  });

  test("a given chat's header names who sees it", () => {
    expect(sharedWith(undefined)).toBeUndefined();
    expect(sharedWith([{ id: "a", name: "Ana", role: "viewer", kind: "chat" }])).toBe("Shared with Ana");
    expect(sharedWith([{ id: "a", name: "Ana", role: "viewer", kind: "chat" }, { id: "b", name: "Ana", role: "collaborator", kind: "project" }, { id: "c", name: "Ben", role: "viewer", kind: "chat" }])).toBe("Shared with Ana and Ben");
    expect(sharedWith(["Ana", "Ben", "Cy"].map((name, i) => ({ id: String(i), name, role: "viewer" as const, kind: "chat" as const })))).toBe("Shared with Ana and 2 others");
  });

  test("a person's prompt is a card labelled with their name", () => {
    const [state] = chat.apply(chat.emptyState(), { type: "message", seq: 1, message: { id: "1", topic: "t1", from: "owner", ts: 1, kind: "text", text: "hi", format: "plain", origin: { kind: "person", name: "Ana", via: { kind: "agent", name: "Shopper" } } } });
    expect(state.messages.t1[0].origin).toEqual({ kind: "person", name: "Ana", via: { kind: "agent", name: "Shopper" } });
    expect(originLabel({ kind: "person", name: "Ana" })).toEqual({ lead: "From", name: "Ana" });
    expect(originLabel({ kind: "person", name: "Ana", via: { kind: "agent", name: "Shopper" } })).toEqual({ lead: "From", name: "Ana (agent “Shopper”)" });
    expect(originLabel({ kind: "person", name: "Ana", via: { kind: "app" } })).toEqual({ lead: "From", name: "Ana" });
  });

  test("sharing's refusals are kept as reasons", () => {
    for (const reason of ["share_none", "share_role", "share_revoked", "peer_unreachable", "peer_unsupported", "not_container", "not_git", "sudo_password", "admin_only"]) expect(parseRefusal(reason)).toBe(reason);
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
      { type: "topic", seq: 4, topic: topic({ id: "b", group: "g2", shared: collaborator }) },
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
    [state] = chat.apply(state, { type: "shares", seq: 2, given: [{ id: "s1", kind: "project", project: "groceries", person: "ana", name: "Ana", role: "viewer", created_ms: 5 }], received: [] });
    expect(state.shares?.given[0].name).toBe("Ana");
    [state] = chat.apply(state, { type: "jobs", seq: 3, jobs: [{ id: "j1", kind: "project_create", instance: "georgi", target: "groceries", step: "image", steps: ["config", "image", "create"], state: "running", started_ms: 1 }] });
    expect(state.jobs?.[0].step).toBe("image");
  });

  test("a shared chat that goes says its share ended; one's own goes quietly", () => {
    let state = chat.emptyState();
    [state] = chat.apply(state, { type: "topic", seq: 1, topic: topic({ id: "s", title: "shopper", shared: viewer }) });
    [state] = chat.apply(state, { type: "topic", seq: 2, topic: topic({ id: "o" }) });
    const [after, effects] = chat.apply(state, { type: "topic_deleted", seq: 3, topic: "s" });
    expect(effects).toEqual([{ type: "shareEnded", title: "shopper", by: "Georgi" }]);
    expect(after.topics.s).toBeUndefined();
    expect(chat.apply(after, { type: "topic_deleted", seq: 4, topic: "o" })[1]).toEqual([]);
    // A project share's chat names the project.
    let project = chat.emptyState();
    [project] = chat.apply(project, { type: "group", seq: 1, group: { id: "g", name: "recipes", shared_by: "Ana" } });
    [project] = chat.apply(project, { type: "topic", seq: 2, topic: topic({ id: "m", title: "Meal plan", group: "g", shared: collaborator }) });
    expect(chat.apply(project, { type: "topic_deleted", seq: 3, topic: "m" })[1]).toEqual([{ type: "shareEnded", title: "recipes", by: "Georgi" }]);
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
  test("shares lists", () => {
    const shares = parseShares({
      given: [{ id: "s1", kind: "chat", project: "groceries", topic: "t1", conversation_key: "k", person: "ana", name: "Ana", role: "collaborator", created_ms: 9 }, { id: "bad", kind: "chat" }],
      received: [{ id: "s2", kind: "project", project: "garden", group: "g2", by: "Georgi", role: "viewer", state: "unreachable" }],
    });
    expect(shares.given).toEqual([{ id: "s1", kind: "chat", project: "groceries", topic: "t1", conversation_key: "k", person: "ana", name: "Ana", role: "collaborator", created_ms: 9 }]);
    expect(shares.received[0]).toEqual({ id: "s2", kind: "project", project: "garden", group: "g2", by: "Georgi", role: "viewer", state: "unreachable" });
  });

  test("people default their display name to their name", () => {
    expect(parsePeople({ people: [{ name: "ana" }, { display_name: "nobody" }] })).toEqual([{ name: "ana", display_name: "ana", admin: false, me: false, state: "unreachable" }]);
  });

  test("instances list each person's projects with their machines, never chats", () => {
    const [ana] = parseInstances({ instances: [{ name: "ana", display_name: "Ana", uid: 1001, port: 8744, web_url: "https://x:8744/", state: "ready", worker_running: true, endpoint_up: true, current: false, link: "linked", projects: [{ name: "garden", machine: { name: "garden", state: "stopped" } }, { name: "notes" }] }] });
    expect(ana.current).toBe(false);
    expect(ana.projects).toEqual([{ name: "garden", machine: { name: "garden", state: "stopped" } }, { name: "notes" }]);
    expect(parsePairing({ code: "123-456", qr: "muxscope://pair?x", web_url: "https://x", expires_ms: 7 })?.code).toBe("123-456");
    expect(parsePairing({})).toBeUndefined();
  });

  test("container projects", () => {
    const [p] = parseContainerProjects({ projects: [{ name: "groceries", state: "rebooting", repo: "/home/g/projects/groceries", origin: "clone", image_current: false, memory: "4g", agents: 2, unfetched: ["wip"], shares: [{ id: "s1", name: "Ana", role: "viewer", kind: "project" }] }] });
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
    expect(parsePlan({ plan: { name: "ana", hash: "h" }, lines: ["user ana", 3] })).toEqual({ plan: { name: "ana", hash: "h" }, lines: ["user ana"] });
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
    expect(validProjectName("groceries")).toBe(true);
    expect(validProjectName("Big Project")).toBe(false);
    expect(validPersonName("ana")).toBe(true);
    expect(validPersonName("1ana")).toBe(false);
    expect(validDisplayName("Ana")).toBe(true);
    expect(validDisplayName('A"na')).toBe(false);
    expect(validDisplayName("")).toBe(false);
    expect(cloneName("https://git.example.com/me/Shop-List.git")).toBe("shop-list");
    expect(cloneName("git@host:me/notes/")).toBe("notes");
  });
});

describe("a share that ends", () => {
  const recipes = { id: "r1", kind: "project", project: "recipes", by: "Ana", role: "collaborator", state: "linked" } as const;
  const trip = { id: "r2", kind: "chat", project: "trip", topic: "ts3", by: "Boris", role: "viewer", state: "unreachable" } as const;
  test("says whose share went and what it covered, never one this person left", () => {
    expect(endedShares([recipes, trip], [trip], new Set())).toEqual([{ id: "r1", by: "Ana", what: "recipes" }]);
    expect(endedShares([recipes, trip], [], new Set(["r1"]), { r2: "Trip notes" })).toEqual([{ id: "r2", by: "Boris", what: "Trip notes" }]);
    expect(endedShares(undefined, [], new Set())).toEqual([]);
    expect(endedText({ by: "Ana", what: "recipes" })).toBe("Ana stopped sharing recipes with you.");
  });

  test("Muxscope's own toast for the same share is a repeat", () => {
    expect(repeatsEnded("Ana stopped sharing recipes with you.", [{ by: "Ana" }])).toBe(true);
    expect(repeatsEnded("Ana stopped sharing a chat with you.", [{ by: "Ana" }])).toBe(true);
    expect(repeatsEnded("Boris stopped sharing trip with you.", [{ by: "Ana" }])).toBe(false);
    expect(repeatsEnded("Up to date", [{ by: "Ana" }])).toBe(false);
  });
});

describe("overview agents", () => {
  test("carry their share as chats do", () => {
    const agent = (fields: Partial<Wire.OverviewAgent>): Wire.OverviewAgent => ({ id: "", title: "Meal plan", provider: "claude", project: "recipes", state: "running", detail: "", updated_ms: 0, conversation_key: "k1", kept: false, ...fields });
    const overview = parseOverview({
      attention: [],
      running: [agent({ shared: { by: "Ana", role: "collaborator", kind: "project", state: "linked" } }), agent({ conversation_key: "k2" })],
      ready: [],
      ended: [agent({ state: "exited", shared: { by: "Ana", role: "owner", kind: "chat", state: "linked" } as unknown as Wire.SharedFrom })],
      projects: [],
      schedules: [],
      tasks: { available: false, items: [] },
    });
    expect(overview?.running.map((a) => a.shared?.by)).toEqual(["Ana", undefined]);
    expect("shared" in overview!.running[1]).toBe(false);
    expect(overview?.ended[0].shared).toBeUndefined();
  });
});
