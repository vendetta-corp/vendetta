import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { stateLabel } from "./models";
import { parseProjectFiles } from "./projectFiles";
import { countsLabel, matchingProjects, matchingRows, nameMatches, projectSummaries } from "./projects";
import { type HistoryEntry, arrange } from "./support";
import type * as Wire from "./wire";

const topic = (id: string, state: Wire.TopicState, group: string, fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id, title: id, state, group, master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

/**
 * vendetta: lead (a manager) with a and b beneath it, c running, d exited.
 * shop: cart idle, x asking, and lead's member y running there. The Master tops it all.
 */
function world(): chat.ChatState {
  const [state] = chat.apply(chat.emptyState(), {
    type: "snapshot",
    epoch: "e1",
    seq: 1,
    device: "d1",
    features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 },
    groups: [
      { id: "g1", name: "vendetta" },
      { id: "g2", name: "shop" },
    ],
    topics: [
      topic("lead", "idle", "g1", { manager: true, created_ms: 50 }),
      topic("a", "running", "g1", { managers: ["lead"], created_ms: 10 }),
      topic("b", "approval", "g1", { managers: ["lead"], created_ms: 20 }),
      topic("c", "running", "g1", { created_ms: 30 }),
      topic("d", "exited", "g1", { created_ms: 5 }),
      topic("cart", "idle", "g2", { created_ms: 40 }),
      topic("x", "question", "g2", { created_ms: 60 }),
      topic("y", "running", "g2", { managers: ["lead"], created_ms: 70 }),
      { ...topic("tm", "idle", "g9", { master: true }), title: "Master" },
    ],
    messages: [],
    root_read: "0",
    queues: [],
  });
  return state;
}

const entry = (id: string, project: string, state: HistoryEntry["state"], updatedMs: number, topicId?: string): HistoryEntry => ({ id, provider: "claude", project, title: id, state, updatedMs, exited: state === "exited", conversationKey: `k-${id}`, kept: false, ephemeral: false, ...(topicId ? { topic: topicId } : {}) });

describe("the projects view", () => {
  const history = [
    entry("h-d", "vendetta", "exited", 900, "d"),
    entry("h-old", "vendetta", "exited", 100),
    entry("h-garden", "garden", "exited", 500),
    entry("h-attic", "attic", "exited", 800),
    entry("h-live", "shop", "idle", 1000, "cart"),
  ];

  it("counts each project's agents by state as the tree lists them, a member with its manager and in its own project", () => {
    const state = world();
    const summaries = projectSummaries(state, chat.tree(state), history);
    const vendetta = summaries.find((p) => p.name === "vendetta")!;
    // lead's member y runs in shop: listed, and counted, beneath lead and in shop.
    expect(vendetta.counts).toEqual({ idle: 1, running: 3, approval: 1 });
    // d's chat and one conversation only history knows.
    expect(vendetta.exited).toBe(2);
    expect(vendetta.attention).toBe(1);
    const shop = summaries.find((p) => p.name === "shop")!;
    expect(shop.counts).toEqual({ idle: 1, question: 1, running: 1 });
    expect(shop.exited).toBe(0);
    expect(shop.attention).toBe(1);
  });

  it("lists projects in the tree's order, pins first, then those only history knows, most recent first", () => {
    const state = world();
    const tree = chat.tree(state);
    expect(projectSummaries(state, tree, history).map((p) => p.name)).toEqual([...tree.sections.map((s) => s.title), "attic", "garden"]);
    const pinned = arrange(tree, { projects: ["shop"], chats: [] });
    expect(projectSummaries(state, pinned, history)[0].name).toBe("shop");
    const garden = projectSummaries(state, tree, history).find((p) => p.name === "garden")!;
    expect(garden).toMatchObject({ counts: {}, exited: 1, attention: 0 });
    expect(garden.section).toBeUndefined();
    // Never the Master.
    expect(projectSummaries(state, tree, history).some((p) => p.section?.topics.some((t) => t.master))).toBe(false);
  });

  it("lists a project only its vendetta.toml names, and says what each project's file needs from the owner", () => {
    const state = world();
    const files = parseProjectFiles([
      { folder: "/p/shop", project: "shop", hash: "a", state: "trusted", trusted: true, pending: [{ kind: "agent", id: "docs" }] },
      { folder: "/p/api", project: "api", hash: "b", state: "untrusted", trusted: false },
      { folder: "/p/api-wt", project: "api", hash: "c", state: "invalid", trusted: true, error: "bad" },
      { folder: "/p/vendetta", project: "vendetta", hash: "d", state: "trusted", trusted: true },
      { folder: "/p/garden", project: "garden", hash: "e", state: "untrusted", trusted: false, error: "bad" },
    ]);
    const summaries = projectSummaries(state, chat.tree(state), history, files);
    expect(summaries.at(-1)).toMatchObject({ name: "api", fileNeed: "trust", counts: {}, exited: 0 });
    expect(summaries.filter((p) => p.name === "api")).toHaveLength(1);
    expect(summaries.find((p) => p.name === "shop")?.fileNeed).toBe("approval");
    expect(summaries.find((p) => p.name === "vendetta")?.fileNeed).toBeUndefined();
    // An untrusted file that does not check is one to fix, not to trust.
    expect(summaries.find((p) => p.name === "garden")?.fileNeed).toBe("invalid");
  });

  it("counts unread messages of chats that are not muted, as Vendetta's own badge does", () => {
    const base = world();
    const message = (id: string, topicId: string): Wire.Message => ({ id, topic: topicId, from: "agent", ts: 1, kind: "text", text: "news", format: "plain" });
    const [state] = chat.apply(base, { type: "messages", seq: 2, messages: [message("11", "c"), message("12", "a"), message("13", "a"), message("14", "x")] });
    const [muted] = chat.apply(state, { type: "topic", seq: 3, topic: { ...topic("a", "running", "g1", { managers: ["lead"], created_ms: 10 }), muted: true } });
    const vendetta = (s: chat.ChatState) => projectSummaries(s, chat.tree(s), history).find((p) => p.name === "vendetta")!;
    expect(vendetta(state).unread).toBe(3);
    // a's two still show on its own row, never in its project's.
    expect(vendetta(muted).unread).toBe(1);
    expect(chat.unread(muted, "a")).toBe(2);
    expect(chat.totalUnread(muted)).toBe(2);
  });

  it("counts no unread of a chat whose agent exited, as Vendetta's own badge does", () => {
    const base = world();
    const message = (id: string, topicId: string): Wire.Message => ({ id, topic: topicId, from: "agent", ts: 1, kind: "text", text: "news", format: "plain" });
    const [state] = chat.apply(base, { type: "messages", seq: 2, messages: [message("11", "c"), message("12", "a")] });
    const [exited] = chat.apply(state, { type: "topic", seq: 3, topic: topic("c", "exited", "g1", { created_ms: 30 }) });
    const vendetta = (s: chat.ChatState) => projectSummaries(s, chat.tree(s), history).find((p) => p.name === "vendetta")!;
    expect(chat.totalUnread(state)).toBe(2);
    expect(vendetta(state).unread).toBe(2);
    // Hidden from the list unasked, nothing in it waits on the owner; its own row still counts it.
    expect(chat.totalUnread(exited)).toBe(1);
    expect(vendetta(exited).unread).toBe(1);
    expect(chat.unread(exited, "c")).toBe(1);
  });

  it("finds projects by name, and says what a row counts", () => {
    const state = world();
    const all = projectSummaries(state, chat.tree(state), history);
    expect(matchingProjects(all, "SHO").map((p) => p.name)).toEqual(["shop"]);
    expect(matchingProjects(all, "  ")).toHaveLength(all.length);
    expect(countsLabel(all.find((p) => p.name === "vendetta")!, stateLabel)).toBe("1 approval required, 3 running, 1 ready, 2 exited");
    expect(countsLabel({ counts: {}, exited: 0 }, stateLabel)).toBe("No agents");
    expect(countsLabel({ counts: { starting: 1 }, exited: 0 }, stateLabel)).toBe("1 starting");
  });
});

describe("a project's page search", () => {
  const rows = () => chat.tree(world()).sections.find((s) => s.title === "vendetta")!.rows;
  const ids = (found: chat.TreeRow[]) => found.map((r) => `${r.depth}${r.topic.id}`);

  it("keeps every row for no query, and matches names in any case", () => {
    expect(matchingRows(rows(), "  ")).toEqual(rows());
    expect(nameMatches("Fix the HUD", "hud")).toBe(true);
    expect(nameMatches("Fix the HUD", "  ")).toBe(true);
    expect(nameMatches("Fix the HUD", "cart")).toBe(false);
  });

  it("keeps a matching manager's whole team, and a manager beside its matching members", () => {
    const all = ids(rows());
    expect(all).toContain("0lead");
    expect(all).toContain("1y");
    // The manager matches: its whole team stays, members from another project included.
    expect(ids(matchingRows(rows(), "LEAD"))).toEqual(all.filter((r) => r.startsWith("1") || r === "0lead"));
    // A member matches: its manager stays above it, alone of its team.
    expect(ids(matchingRows(rows(), "y"))).toEqual(["0lead", "1y"]);
    // A chat of its own.
    expect(ids(matchingRows(rows(), "c"))).toEqual(["0c"]);
    expect(matchingRows(rows(), "nothing here")).toEqual([]);
  });

  it("keeps the managers above a matching member at any depth, and a matching sub-manager's whole team", () => {
    // b, in lead's team, manages y.
    const [state] = chat.apply(world(), { type: "topic", seq: 2, topic: topic("b", "approval", "g1", { managers: ["lead"], manager: true, created_ms: 20 }) });
    const [sub] = chat.apply(state, { type: "topic", seq: 3, topic: topic("y", "running", "g2", { managers: ["b"], created_ms: 70 }) });
    const nested = chat.tree(sub).sections.find((s) => s.title === "vendetta")!.rows;
    expect(ids(nested)).toEqual(["0c", "0lead", "1b", "2y", "1a", "0d"]);
    expect(ids(matchingRows(nested, "y"))).toEqual(["0lead", "1b", "2y"]);
    expect(ids(matchingRows(nested, "b"))).toEqual(["0lead", "1b", "2y"]);
  });
});

describe("Chats", () => {
  // The Master runs in Chats, quieter than pinebox and shop; shop is pinned.
  const [state] = chat.apply(chat.emptyState(), {
    type: "snapshot",
    epoch: "e1",
    seq: 1,
    device: "d1",
    features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 },
    groups: [
      { id: "g-chats", name: "Chats" },
      { id: "g-shop", name: "shop" },
    ],
    topics: [{ ...topic("tm", "idle", "g-chats", { master: true, created_ms: 1 }), title: "Master" }, topic("cart", "running", "g-shop", { created_ms: 90 })],
    messages: [],
    root_read: "0",
    queues: [],
  });
  const sandbox = (name: string): Wire.SandboxProject => ({ name, state: "running", repo: `/home/nora/projects/${name}`, origin: "new", image_current: true, memory: "4g", agents: 1 });
  const titles = (tree: chat.Tree) => tree.sections.map((s) => s.title);

  it("is listed right below the Master with only the Master in it, the Master never a row of it", () => {
    const home = chat.withProjects(chat.tree(state), state, [sandbox("pinebox")]);
    expect(home.master?.id).toBe("tm");
    expect(titles(home)).toEqual(["Chats", "shop", "pinebox"]);
    expect(home.sections[0].id).toBe("g-chats");
    expect(home.sections[0].topics).toEqual([]);
    expect(projectSummaries(state, home).map((p) => p.name)).toEqual(["Chats", "shop", "pinebox"]);
    // The Master's past conversations are in Chats, never a project of their own.
    expect(projectSummaries(state, home, [entry("h-old", "Chats", "exited", 100)]).map((p) => p.name)).toEqual(["Chats", "shop", "pinebox"]);
  });

  it("stays above a pinned project, pinned or not, and with chats of its own", () => {
    const home = chat.withProjects(chat.tree(state), state, [sandbox("pinebox")]);
    expect(titles(arrange(home, { projects: ["pinebox", "shop"], chats: [] }))).toEqual(["Chats", "pinebox", "shop"]);
    expect(titles(arrange(home, { projects: ["shop", "Chats"], chats: [] }))).toEqual(["Chats", "shop", "pinebox"]);
    const [chatting] = chat.apply(state, { type: "topic", seq: 2, topic: topic("weather", "idle", "g-chats", { created_ms: 2 }) });
    const listed = arrange(chat.withProjects(chat.tree(chatting), chatting, []), { projects: ["shop"], chats: [] });
    expect(titles(listed)).toEqual(["Chats", "shop"]);
    expect(listed.sections[0].topics.map((t) => t.id)).toEqual(["weather"]);
  });

  it("is listed before anything ran in it, and searched by name with the rest", () => {
    const fresh = chat.emptyState();
    expect(titles(chat.withProjects(chat.tree(fresh), fresh, []))).toEqual(["Chats"]);
    // An empty Chats alone is still no agents; the Master is one.
    expect(chat.noAgents(chat.withProjects(chat.tree(fresh), fresh, []))).toBe(true);
    expect(chat.noAgents(chat.withProjects(chat.tree(state), state, []))).toBe(false);
    expect(titles(chat.withProjects(chat.tree(state, "cha"), state, [], "cha"))).toEqual(["Chats"]);
    expect(titles(chat.withProjects(chat.tree(state, "shop"), state, [], "shop"))).toEqual(["shop"]);
  });
});

describe("a project shared with this person", () => {
  // Georgi shares acme-web with Vasil: one chat live, one exited, and an older conversation only history has.
  const [state] = chat.apply(chat.emptyState(), {
    type: "snapshot",
    epoch: "e1",
    seq: 1,
    device: "d1",
    features: { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 },
    groups: [{ id: "g-acme-web", name: "acme-web", shared_by: "Georgi" }],
    topics: [
      topic("live", "running", "g-acme-web", { shared: { by: "Georgi", state: "linked" }, created_ms: 20 }),
      topic("done", "exited", "g-acme-web", { shared: { by: "Georgi", state: "linked" }, created_ms: 10 }),
    ],
    messages: [],
    root_read: "0",
    queues: [],
  });
  const shared = (e: HistoryEntry): HistoryEntry => ({ ...e, shared: { by: "Georgi", state: "linked" } });
  const history = [shared(entry("h-done", "acme-web", "exited", 900, "done")), shared(entry("h-old", "acme-web", "exited", 100))];

  it("is one project, its history's exited conversations counted there", () => {
    const withShare = { ...state, shares: { given: [], received: [{ id: "r1", project: "acme-web", group: "g-acme-web", by: "Georgi", person: "georgi", state: "linked" as const }] } };
    const home = chat.withProjects(chat.tree(withShare, "", true), withShare, []);
    const summaries = projectSummaries(withShare, home, history);
    expect(summaries.map((p) => p.name)).toEqual(["Chats", "acme-web · Georgi"]);
    expect(summaries[1].counts).toEqual({ running: 1 });
    expect(summaries[1].exited).toBe(2);
  });

  it("stays apart from this person's own project of the same name", () => {
    const own = [...history, entry("h-mine", "acme-web", "exited", 500)];
    const summaries = projectSummaries(state, chat.tree(state, "", true), own);
    expect(summaries.map((p) => [p.name, p.exited])).toEqual([
      ["acme-web · Georgi", 2],
      ["acme-web", 1],
    ]);
  });
});
