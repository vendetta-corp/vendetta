import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { parseProjectFiles } from "./projectFiles";
import { nameMatches, projectSummaries } from "./projects";
import type { HistoryEntry } from "./support";
import type * as Wire from "./wire";
import { served } from "../test/served";

/** The list the server sends for these chats, as home shows it; `empty` names projects with none, as the history or a project file knows them. */
const listed = (state: chat.ChatState, inputs: Parameters<typeof served>[1] = {}, query = "", exited = true) => chat.tree(served(state, inputs), query, exited);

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

const entry = (id: string, project: string, state: HistoryEntry["state"], updatedMs: number, topicId?: string): HistoryEntry => ({ id, provider: "claude", project, title: id, state, updatedMs, exited: state === "exited", conversationKey: `k-${id}`, muted: false, kept: false, ephemeral: false, ...(topicId ? { topic: topicId } : {}) });

describe("project summaries", () => {
  it("count a group's question once: in its agents' own chats, or in the group while one has none here", () => {
    const shop = (...topics: (string | undefined)[]) => {
      const members = topics.map((own, i) => ({ no: i + 1, name: `M${i}`, harness: "claude", waits_for: "question", topic: own }));
      const [state] = chat.apply(world(), { type: "topic", seq: 2, topic: topic("group", "question", "g2", { group_chat: { members, asks: [] } }) });
      return projectSummaries(state, listed(state)).find((it) => it.name === "shop")!.counts;
    };
    expect(shop("x")).toEqual({ question: 1, running: 2, idle: 1 });
    expect(shop(undefined)).toEqual({ question: 2, running: 1, idle: 1 });
    expect(shop("x", undefined)).toEqual({ question: 2, running: 1, idle: 1 });
  });

  const history = [
    entry("h-d", "vendetta", "exited", 900, "d"),
    entry("h-old", "vendetta", "exited", 100),
    entry("h-garden", "garden", "exited", 500),
    entry("h-attic", "attic", "exited", 800),
    entry("h-live", "shop", "idle", 1000, "cart"),
  ];

  it("counts each project's agents by state as the tree lists them, a member with its manager and in its own project", () => {
    const state = world();
    const summaries = projectSummaries(state, listed(state), history);
    const vendetta = summaries.find((p) => p.name === "vendetta")!;
    // lead's member y runs in shop: listed, and counted, beneath lead and in shop.
    expect(vendetta.counts).toEqual({ idle: 1, running: 3, approval: 1 });
    // d's chat and one conversation only history knows.
    expect(vendetta.exited).toBe(2);
    const shop = summaries.find((p) => p.name === "shop")!;
    expect(shop.counts).toEqual({ idle: 1, question: 1, running: 1 });
    expect(shop.exited).toBe(0);
  });

  it("lists projects in the server's order, those only history knows among them", () => {
    const state = world();
    const empty: [string, string][] = [
      ["project:attic", "attic"],
      ["project:garden", "garden"],
    ];
    const tree = listed(state, { empty });
    expect(projectSummaries(state, tree, history).map((p) => p.name)).toEqual(tree.sections.map((s) => s.title));
    expect(tree.sections.map((s) => s.title).slice(-2)).toEqual(["attic", "garden"]);
    expect(projectSummaries(state, listed(state, { empty, projects: ["shop"] }), history)[1].name).toBe("shop");
    const garden = projectSummaries(state, tree, history).find((p) => p.name === "garden")!;
    expect(garden).toMatchObject({ counts: {}, exited: 1 });
    expect(garden.section?.topics).toEqual([]);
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
    const summaries = projectSummaries(state, listed(state, { empty: [["project:garden", "garden"], ["project:api", "api"]] }), history, files);
    expect(summaries.at(-1)).toMatchObject({ name: "api", fileNeed: "trust", counts: {}, exited: 0 });
    expect(summaries.filter((p) => p.name === "api")).toHaveLength(1);
    expect(summaries.find((p) => p.name === "shop")?.fileNeed).toBe("approval");
    expect(summaries.find((p) => p.name === "vendetta")?.fileNeed).toBeUndefined();
    // An untrusted file that does not check is one to fix, not to trust.
    expect(summaries.find((p) => p.name === "garden")?.fileNeed).toBe("invalid");
  });

  it("keeps a finished task's chat listed and on the badge until its reply is read", () => {
    const message = (id: string, topicId: string): Wire.Message => ({ id, topic: topicId, from: "agent", ts: 1, kind: "text", text: "Done.", format: "markdown" });
    const [replied] = chat.apply(world(), { type: "message", seq: 2, message: message("11", "c") });
    const [exited] = chat.apply(replied, { type: "topic", seq: 3, topic: topic("c", "exited", "g1", { created_ms: 30 }) });
    const shown = (s: chat.ChatState) => listed(s, {}, "", false).sections.flatMap((section) => section.topics.map((t) => t.id));
    expect(shown(exited)).toContain("c");
    expect(chat.totalUnread(exited)).toBe(1);
    const [read] = chat.markAllRead(exited, "c");
    expect(shown(read)).not.toContain("c");
    expect(chat.totalUnread(read)).toBe(0);
  });

  it("says what a project header counts", () => {
    const state = world();
    const all = projectSummaries(state, listed(state), history);
    // The kit's wording (fixtures/kit/chat_row.json).
    expect(all.find((p) => p.name === "vendetta")!.spoken).toBe("1 approval required, 3 working, 1 ready, 2 ended");
  });
});

describe("a project's page search", () => {
  const page = (state: chat.ChatState, query = "") => chat.tree(served(state), query, true, { project: "vendetta" }).sections[0]?.rows ?? [];
  const ids = (found: chat.TreeRow[]) => found.map((r) => `${r.depth}${r.topic.id}`);

  it("keeps every row for no query, and matches names in any case", () => {
    expect(page(world(), "  ")).toEqual(page(world()));
    expect(nameMatches("Fix the HUD", "hud")).toBe(true);
    expect(nameMatches("Fix the HUD", "  ")).toBe(true);
    expect(nameMatches("Fix the HUD", "cart")).toBe(false);
  });

  it("keeps a matching manager's whole team, and a manager beside its matching members", () => {
    const all = ids(page(world()));
    expect(all).toContain("0lead");
    expect(all).toContain("1y");
    // The manager matches: its whole team stays, members from another project included.
    expect(ids(page(world(), "LEAD"))).toEqual(all.filter((r) => r.startsWith("1") || r === "0lead"));
    // A member matches: its manager stays above it, alone of its team.
    expect(ids(page(world(), "y"))).toEqual(["0lead", "1y"]);
    // A chat of its own.
    expect(ids(page(world(), "c"))).toEqual(["0c"]);
    expect(page(world(), "nothing here")).toEqual([]);
  });

  it("keeps the managers above a matching member at any depth, and a matching sub-manager's whole team", () => {
    // b, in lead's team, manages y.
    const [state] = chat.apply(world(), { type: "topic", seq: 2, topic: topic("b", "approval", "g1", { managers: ["lead"], manager: true, created_ms: 20 }) });
    const [sub] = chat.apply(state, { type: "topic", seq: 3, topic: topic("y", "running", "g2", { managers: ["b"], created_ms: 70 }) });
    expect(ids(page(sub))).toEqual(["0lead", "1b", "2y", "1a", "0c", "0d"]);
    expect(ids(page(sub, "y"))).toEqual(["0lead", "1b", "2y"]);
    expect(ids(page(sub, "b"))).toEqual(["0lead", "1b", "2y"]);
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
  const titles = (tree: chat.Tree) => tree.sections.map((s) => s.title);

  const pinebox: [string, string][] = [["project:pinebox", "pinebox"]];

  it("is listed right below the Master with only the Master in it, the Master never a row of it", () => {
    const home = listed(state, { empty: pinebox });
    expect(home.master?.id).toBe("tm");
    expect(titles(home)).toEqual(["Chats", "shop", "pinebox"]);
    expect(home.sections[0].id).toBe("g-chats");
    expect(home.sections[0].topics).toEqual([]);
    expect(projectSummaries(state, home).map((p) => p.name)).toEqual(["Chats", "shop", "pinebox"]);
    // The Master's past conversations are in Chats, never a project of their own.
    expect(projectSummaries(state, home, [entry("h-old", "Chats", "exited", 100)]).map((p) => p.name)).toEqual(["Chats", "shop", "pinebox"]);
  });

  it("stays above a pinned project, pinned or not, and with chats of its own", () => {
    expect(titles(listed(state, { empty: pinebox, projects: ["pinebox", "shop"] }))).toEqual(["Chats", "pinebox", "shop"]);
    expect(titles(listed(state, { empty: pinebox, projects: ["shop", "Chats"] }))).toEqual(["Chats", "shop", "pinebox"]);
    const [chatting] = chat.apply(state, { type: "topic", seq: 2, topic: topic("weather", "idle", "g-chats", { created_ms: 2 }) });
    const home = listed(chatting, { projects: ["shop"] });
    expect(titles(home)).toEqual(["Chats", "shop"]);
    expect(home.sections[0].topics.map((t) => t.id)).toEqual(["weather"]);
  });

  it("is listed before anything ran in it, and searched by name with the rest", () => {
    const fresh = chat.emptyState();
    expect(titles(listed(fresh))).toEqual(["Chats"]);
    // An empty Chats alone is still no agents; the Master is one.
    expect(chat.noAgents(listed(fresh))).toBe(true);
    expect(chat.noAgents(listed(state))).toBe(false);
    expect(titles(listed(state, {}, "cha"))).toEqual(["Chats"]);
    expect(titles(listed(state, {}, "shop"))).toEqual(["shop"]);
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
    const summaries = projectSummaries(withShare, listed(withShare), history);
    expect(summaries.map((p) => p.name)).toEqual(["Chats", "acme-web · Georgi"]);
    expect(summaries[1].counts).toEqual({ running: 1 });
    expect(summaries[1].exited).toBe(2);
  });

  it("stays apart from this person's own project of the same name", () => {
    const own = [...history, entry("h-mine", "acme-web", "exited", 500)];
    // Listed by the server as two sections of one name: the client keeps each its own.
    const list: Wire.ChatList = {
      sections: [
        { id: "chats", title: "Chats", rows: [] },
        { id: "g-acme-web", title: "acme-web", rows: [{ topic: "live", depth: 0, band: "live" }, { topic: "done", depth: 0, band: "exited" }] },
        { id: "project:acme-web", title: "acme-web", rows: [] },
      ],
    };
    const summaries = projectSummaries(state, chat.tree({ ...state, list }), own);
    expect(summaries.map((p) => [p.name, p.exited])).toEqual([
      ["Chats", 0],
      ["acme-web · Georgi", 2],
      ["acme-web", 1],
    ]);
  });
});
