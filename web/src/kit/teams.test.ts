import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { RULE, chatMenu } from "./chatMenu";
import { arrange } from "./support";
import { MEMBER_TAG_LENGTH, above, between, clip, foldTeams, inTeams, isManager, managerChoices, memberTags, teamSize, toggleFold } from "./teams";
import type * as Wire from "./wire";
import { engineTopic } from "../test/topic";

/** The manager a row is listed beneath, if any. */
const rowManager = (row: chat.TreeRow) => (row.depth > 0 ? row.above?.at(-1) : undefined);

const topic = (id: string, state: Wire.TopicState, group: string, fields: Partial<Wire.Topic> = {}): Wire.Topic => ({ id, title: id, state, group, master: false, manager: false, read: "0", created_ms: 0, muted: false, kept: false, ephemeral: false, reload_pending: false, ...fields });

/**
 * vendetta: lead manages a and b; c is free. shop: cart runs on its own, and
 * x, in lead's team, runs there too. The Master tops it all.
 */
function world(change: (topics: Wire.Topic[]) => Wire.Topic[] = (t) => t): chat.ChatState {
  const topics = change([
    topic("lead", "idle", "g1", { manager: true, created_ms: 50 }),
    topic("a", "running", "g1", { managers: ["lead"], created_ms: 10 }),
    topic("b", "approval", "g1", { managers: ["lead"], created_ms: 20 }),
    topic("c", "running", "g1", { created_ms: 30 }),
    topic("cart", "idle", "g2", { created_ms: 40 }),
    topic("x", "idle", "g2", { managers: ["lead"], created_ms: 60 }),
    { ...topic("tm", "idle", "g9", { master: true }), title: "Master" },
  ]);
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
    topics,
    messages: [],
    root_read: "0",
    queues: [],
  });
  return state;
}

/** Three levels: boss manages lead and w; lead manages a, b, and x. */
const nested = () =>
  world((topics) => [
    ...topics.map((t) => (t.id === "lead" ? { ...t, managers: ["boss"] } : t)),
    topic("boss", "idle", "g1", { manager: true, created_ms: 70 }),
    topic("w", "idle", "g1", { managers: ["boss"], created_ms: 5 }),
  ]);

const rows = (section?: chat.TreeSection) => section?.rows.map((r) => `${"  ".repeat(r.depth)}${r.topic.id}`);
const sectionOf = (tree: chat.Tree, title: string) => tree.sections.find((s) => s.title === title);

describe("teams in the tree", () => {
  it("reads a chat's manager and team from the wire", () => {
    expect(engineTopic(topic("lead", "idle", "g1", { manager: true }))).toMatchObject({ manager: true });
    expect(engineTopic(topic("a", "idle", "g1", { managers: ["lead"] }))).toMatchObject({ manager: false, managers: ["lead"] });
    expect(engineTopic(topic("c", "idle", "g1"))).not.toHaveProperty("managers");
  });

  it("lists members beneath their manager in the list's own order, even from another project, and also at their own place, managed by it", () => {
    const tree = chat.tree(world());
    expect(tree.master?.id).toBe("tm");
    expect(rows(sectionOf(tree, "vendetta"))).toEqual(["c", "lead", "  b", "  a", "  x"]);
    expect(sectionOf(tree, "vendetta")?.topics.map((t) => t.id)).toEqual(["c", "lead", "b", "a", "x"]);
    // Beneath lead, x shows its own project; a and b share lead's.
    expect(sectionOf(tree, "vendetta")?.rows.filter((r) => r.elsewhere).map((r) => r.topic.id)).toEqual(["x"]);
    expect(rows(sectionOf(tree, "shop"))).toEqual(["x", "cart"]);
    expect(sectionOf(tree, "shop")?.rows.map((r) => r.managedBy ?? null)).toEqual(["lead", null]);
    // The marks last through pins and a project page's split.
    const pinned = chat.arrangeTree(tree, { projects: ["vendetta"], chats: ["x"] });
    expect(sectionOf(pinned, "shop")?.rows[0]).toMatchObject({ managedBy: "lead" });
    expect(sectionOf(pinned, "vendetta")?.rows.find((r) => r.topic.id === "x")).toMatchObject({ elsewhere: true });
    expect(chat.liveAndEnded(sectionOf(tree, "shop")!.rows).live[0]).toMatchObject({ managedBy: "lead" });
  });

  it("lists a project whose only agents run under a manager elsewhere, each managed by it", () => {
    const tree = chat.tree(world((topics) => topics.filter((t) => t.id !== "cart")));
    expect(tree.sections.map((s) => s.title)).toEqual(["shop", "vendetta"]);
    expect(sectionOf(tree, "shop")?.rows.map((r) => [r.topic.id, r.managedBy])).toEqual([["x", "lead"]]);
  });

  it("lists members at their own place when their manager is not shown: exited and hidden, or filtered out", () => {
    const exited = world((topics) => topics.map((t) => (t.id === "lead" ? { ...t, state: "exited" } : t)));
    const live = chat.tree(exited, "", false);
    expect(rows(sectionOf(live, "vendetta"))).toEqual(["b", "c", "a"]);
    expect(rows(sectionOf(live, "shop"))).toEqual(["x", "cart"]);
    const found = chat.tree(world(), "b");
    expect(rows(sectionOf(found, "vendetta"))).toEqual(["b"]);
  });

  it("still nests beneath an exited manager while exited chats show", () => {
    const exited = world((topics) => topics.map((t) => (t.id === "lead" ? { ...t, state: "exited" } : t)));
    expect(rows(sectionOf(chat.tree(exited), "vendetta"))).toEqual(["c", "lead", "  b", "  a", "  x"]);
  });

  it("nests a sub-manager's team beneath it, at any depth, never the Master, and never in a loop", () => {
    const state = world((topics) => [
      ...topics.map((t) => (t.id === "lead" ? { ...t, managers: ["c"] } : t.id === "c" ? { ...t, manager: true } : t)),
      topic("loop1", "idle", "g2", { managers: ["loop2"] }),
      topic("loop2", "idle", "g2", { managers: ["loop1"] }),
      topic("into-loop", "idle", "g2", { managers: ["loop1"] }),
      topic("self", "idle", "g2", { managers: ["self"] }),
      topic("under-master", "idle", "g2", { managers: ["tm"] }),
    ]);
    const tree = chat.tree(state);
    // c manages lead, which manages a, b, and x, wherever they run.
    expect(rows(sectionOf(tree, "vendetta"))).toEqual(["c", "  lead", "    b", "    a", "    x"]);
    // A loop nests nowhere; one that names a chat in it still goes beneath that chat.
    // x, beneath lead in vendetta, also heads its own.
    expect(rows(sectionOf(tree, "shop"))).toEqual(["x", "cart", "loop1", "  into-loop", "loop2", "self", "under-master"]);
  });

  it("lists the rest of a chain past the deepest level at that level, as iOS does", () => {
    const chain = Array.from({ length: chat.MAX_TEAM_DEPTH + 3 }, (_, i) => topic(`d${i}`, "idle", "g1", { manager: true, created_ms: 100 - i, ...(i ? { managers: [`d${i - 1}`] } : {}) }));
    const state = world((topics) => [...topics, ...chain]);
    const section = sectionOf(chat.tree(state), "vendetta")!;
    const depth = (id: string) => section.rows.find((r) => r.topic.id === id)?.depth;
    expect(depth(`d${chat.MAX_TEAM_DEPTH}`)).toBe(chat.MAX_TEAM_DEPTH);
    expect(depth(`d${chat.MAX_TEAM_DEPTH + 1}`)).toBe(chat.MAX_TEAM_DEPTH);
    expect(depth(`d${chat.MAX_TEAM_DEPTH + 2}`)).toBe(chat.MAX_TEAM_DEPTH);
  });

  it("lists a sub-manager whose manager is not shown at the top level, its own team still beneath it", () => {
    const state = world((topics) => [...topics.map((t) => (t.id === "lead" ? { ...t, managers: ["boss"] } : t)), topic("boss", "exited", "g1", { manager: true })]);
    expect(rows(sectionOf(chat.tree(state, "", false), "vendetta"))).toEqual(["c", "lead", "  b", "  a", "  x"]);
    expect(rows(sectionOf(chat.tree(state), "vendetta"))).toEqual(["c", "boss", "  lead", "    b", "    a", "    x"]);
  });

  it("keeps a sub-manager's team beneath it when pinning one of its members, first among them", () => {
    const tree = chat.tree(nested());
    expect(rows(sectionOf(arrange(tree, { projects: [], chats: ["a"] }), "vendetta"))).toEqual(["c", "boss", "  lead", "    a", "    b", "    x", "  w"]);
  });

  it("keeps only some rows, a sub-manager whose manager is left out at the top level with its team beneath", () => {
    const section = sectionOf(chat.tree(nested()), "vendetta")!;
    expect(chat.keepRows(section.rows, (t) => t.id !== "boss").map((r) => `${"  ".repeat(r.depth)}${r.topic.id}`)).toEqual(["c", "lead", "  b", "  a", "  x", "w"]);
    expect(chat.keepRows(section.rows, (t) => t.id !== "lead").map((r) => `${"  ".repeat(r.depth)}${r.topic.id}`)).toEqual(["c", "boss", "b", "a", "x", "  w"]);
  });

  it("puts a pinned member first beneath its manager, and a pinned chat first at its level, as iOS does", () => {
    const tree = chat.tree(world());
    expect(rows(sectionOf(arrange(tree, { projects: [], chats: ["a"] }), "vendetta"))).toEqual(["c", "lead", "  a", "  b", "  x"]);
    expect(rows(sectionOf(arrange(tree, { projects: [], chats: ["c", "x"] }), "vendetta"))).toEqual(["c", "lead", "  x", "  b", "  a"]);
    expect(rows(sectionOf(arrange(tree, { projects: [], chats: [] }), "vendetta"))).toEqual(rows(sectionOf(tree, "vendetta")));
  });

  it("keeps only some rows, a member without its manager among them at the top level", () => {
    const section = sectionOf(chat.tree(world()), "vendetta")!;
    const live = chat.keepRows(section.rows, (t) => t.id !== "lead");
    expect(live.map((r) => [r.topic.id, r.depth])).toEqual([
      ["c", 0],
      ["b", 0],
      ["a", 0],
      ["x", 0],
    ]);
    expect(chat.teams(section.rows).map((block) => block.map((r) => r.topic.id))).toEqual([["c"], ["lead", "b", "a", "x"]]);
  });
});

describe("folding a team", () => {
  const vendetta = () => sectionOf(chat.tree(world()), "vendetta")!.rows;
  const ids = (list: chat.TreeRow[]) => list.map((r) => `${"  ".repeat(r.depth)}${r.topic.id}`);

  it("lists every member while no team is folded, and knows each listed manager's team", () => {
    const { rows: shown, teams } = foldTeams(vendetta(), []);
    expect(ids(shown)).toEqual(["c", "lead", "  b", "  a", "  x"]);
    expect([...teams]).toEqual([["lead", { members: 3, folded: false, attention: 0 }]]);
  });

  it("hides a folded team's members, counting them and the most urgent among those needing the owner", () => {
    const { rows: shown, teams } = foldTeams(vendetta(), ["lead"]);
    expect(ids(shown)).toEqual(["c", "lead"]);
    expect(teams.get("lead")).toEqual({ members: 3, folded: true, attention: 1, urgent: "approval" });
    const asking = sectionOf(chat.tree(world((topics) => topics.map((t) => (t.id === "a" ? { ...t, state: "question" } : t.id === "b" ? { ...t, state: "idle" } : t)))), "vendetta")!.rows;
    expect(foldTeams(asking, ["lead"]).teams.get("lead")).toEqual({ members: 3, folded: true, attention: 1, urgent: "question" });
  });

  it("hides a whole subtree beneath a folded manager, and only a sub-manager's own team beneath it", () => {
    const section = sectionOf(chat.tree(nested()), "vendetta")!.rows;
    const all = foldTeams(section, []);
    expect(all.teams.get("boss")).toEqual({ members: 5, folded: false, attention: 0 });
    expect(all.teams.get("lead")).toEqual({ members: 3, folded: false, attention: 0 });
    const top = foldTeams(section, ["boss"]);
    expect(ids(top.rows)).toEqual(["c", "boss"]);
    expect(top.teams.get("boss")).toEqual({ members: 5, folded: true, attention: 1, urgent: "approval" });
    const sub = foldTeams(section, ["lead"]);
    expect(ids(sub.rows)).toEqual(["c", "boss", "  lead", "  w"]);
    expect(sub.teams.get("lead")).toMatchObject({ members: 3, folded: true, attention: 1 });
  });

  it("has nothing to fold for a manager without members beneath it, or a chat that is no manager", () => {
    const empty = sectionOf(chat.tree(world((topics) => topics.map((t) => ({ ...t, managers: undefined })))), "vendetta")!.rows;
    const { rows: shown, teams } = foldTeams(empty, ["lead", "c"]);
    expect(shown.map((r) => r.topic.id).sort()).toEqual(["a", "b", "c", "lead"]);
    expect(teams.size).toBe(0);
  });

  it("flips one manager's team, forgetting managers that are gone", () => {
    expect(toggleFold([], "lead")).toEqual(["lead"]);
    expect(toggleFold(["lead", "c"], "lead")).toEqual(["c"]);
    expect(toggleFold(["gone", "c"], "lead", (id) => id !== "gone")).toEqual(["c", "lead"]);
  });
});

describe("a member of several managers", () => {
  // a is in lead's team and c's, oldest first; c manages a alone.
  const both = () => world((topics) => topics.map((t) => (t.id === "a" ? { ...t, managers: ["lead", "c"] } : t.id === "c" ? { ...t, manager: true } : t)));

  it("is listed beneath each manager, each row knowing the manager it is beneath", () => {
    const section = sectionOf(chat.tree(both()), "vendetta")!;
    const a = section.rows.filter((r) => r.topic.id === "a");
    expect(a.map((r) => rowManager(r)).sort()).toEqual(["c", "lead"]);
    // Each row has its own key though the chat is the same.
    expect(new Set(section.rows.map(chat.rowKey)).size).toBe(section.rows.length);
  });

  it("names, beneath one manager, the others; at the top level or in its chat, every one", () => {
    const state = both();
    const section = sectionOf(chat.tree(state), "vendetta")!;
    const tags = (under: string) => { const row = section.rows.find((r) => r.topic.id === "a" && rowManager(r) === under)!; return memberTags(state, row.topic.id, rowManager(row)).map((t) => t.name); };
    expect(tags("lead")).toEqual(["c"]);
    expect(tags("c")).toEqual(["lead"]);
    expect(memberTags(state, "a").map((t) => t.id)).toEqual(["lead", "c"]);
    // A manager without a chat here, or the Master, is never named.
    const gone = world((topics) => topics.map((t) => (t.id === "a" ? { ...t, managers: ["lead", "gone", "tm"] } : t)));
    expect(memberTags(gone, "a").map((t) => t.id)).toEqual(["lead"]);
  });

  it("counts in each team, follows every manager above it, and leaves every team at once", () => {
    const state = both();
    expect(teamSize(state, "c")).toBe(1);
    expect(teamSize(state, "lead")).toBe(3);
    const deep = world((topics) => topics.map((t) => (t.id === "a" ? { ...t, managers: ["lead", "c"] } : t.id === "c" ? { ...t, manager: true, managers: ["cart"] } : t)));
    expect(above(deep, "a")).toEqual(["lead", "c", "cart"]);
    // cart is above a, through c: a never manages cart.
    expect(managerChoices(deep, ["cart"]).map((t) => t.id)).not.toContain("a");
    expect(inTeams(state, ["a"]).members.map((t) => t.id)).toEqual(["a"]);
  });

  it("keeps its place beneath each manager when exited chats are left out", () => {
    const state = both();
    const kept = chat.keepRows(sectionOf(chat.tree(state), "vendetta")!.rows, () => true);
    expect(kept.filter((r) => r.topic.id === "a").map((r) => r.above)).toEqual(expect.arrayContaining([["lead"], ["c"]]));
  });
});

describe("selecting agents for teams", () => {
  it("counts a manager's team wherever its members run", () => {
    const state = world();
    expect(teamSize(state, "lead")).toBe(3);
    expect(teamSize(state, "c")).toBe(0);
  });

  it("offers neither the Master, the chosen, nor any agent in their teams at any depth as their manager, managers first", () => {
    const state = world();
    // lead manages a already: adding it again changes nothing.
    // shop lists first now: x heads it too, its newest chat.
    expect(managerChoices(state, ["a"]).map((t) => t.id)).toEqual(["x", "cart", "c", "b"]);
    // lead manages a, not c: offered for both.
    expect(managerChoices(state, ["a", "c"]).map((t) => t.id)).toContain("lead");
    expect(managerChoices(state, ["cart", "lead"]).map((t) => t.id)).toEqual(["c"]);
    // boss above lead above a: lead may join a's team never, c's yes; boss manages it already.
    expect(managerChoices(nested(), ["lead"]).map((t) => t.id)).toEqual(["c", "w", "cart"]);
    expect(managerChoices(nested(), ["boss"]).map((t) => t.id)).toEqual(["c", "cart"]);
  });

  it("tells the chosen members and managers apart: a sub-manager leaves its team and keeps its own", () => {
    const { members, managers } = inTeams(world(), ["a", "lead", "c", "tm", "gone"]);
    expect(members.map((t) => t.id)).toEqual(["a"]);
    expect(managers.map((t) => t.id)).toEqual(["lead"]);
    const sub = inTeams(nested(), ["lead", "boss"]);
    expect(sub.members.map((t) => t.id)).toEqual(["lead"]);
    expect(sub.managers.map((t) => t.id)).toEqual(["boss"]);
  });

  it("follows a chat's managers, nearest first, never past a loop", () => {
    expect(above(nested(), "a")).toEqual(["lead", "boss"]);
    expect(above(nested(), "boss")).toEqual([]);
    const loop = world((topics) => [...topics, topic("l1", "idle", "g2", { managers: ["l2"] }), topic("l2", "idle", "g2", { managers: ["l1"] })]);
    expect(above(loop, "l1")).toEqual(["l2"]);
  });

  it("chooses a range in list order, either way", () => {
    const order = ["c", "lead", "b", "a", "x"];
    expect(between(order, "lead", "a")).toEqual(["lead", "b", "a"]);
    expect(between(order, "x", "b")).toEqual(["b", "a", "x"]);
    expect(between(order, undefined, "b")).toEqual(["b"]);
    expect(between(order, "gone", "b")).toEqual(["b"]);
  });

  it("offers a member Remove from Manager and a manager Stop Managing, never the Master", () => {
    expect(chatMenu({ member: true })).toEqual(["voice", "pin", "mute", "keep", "ephemeral", RULE, "usage", "terminal", "voiceMode", "rename", "picture", "managers", RULE, "removeFromManager", RULE, "restart", "stop", "delete"]);
    expect(chatMenu({ manager: true })).toContain("stopManaging");
    expect(chatMenu({ master: true, member: true, manager: true })).not.toContain("stopManaging");
    expect(chatMenu({ master: true, member: true })).not.toContain("removeFromManager");
  });
});

describe("team tags", () => {
  const tagged = (state: chat.ChatState, tree: chat.Tree, title: string) =>
    sectionOf(tree, title)?.rows.map((r) => `${r.topic.id}${isManager(r.topic) ? " [Manager]" : ""}${memberTags(state, r.topic.id, rowManager(r)).length ? ` ↳ ${memberTags(state, r.topic.id, rowManager(r)).map((t) => t.name).join(", ")}` : ""}`);

  it("tags a sub-manager beneath its manager as Manager only, and with its manager's name where it stands alone", () => {
    const state = nested();
    expect(tagged(state, chat.tree(state), "vendetta")).toEqual(["c", "boss [Manager]", "lead [Manager]", "b", "a", "x", "w"]);
    expect(tagged(state, chat.tree(state, "lead"), "vendetta")).toEqual(["lead [Manager] ↳ boss"]);
  });

  it("tags managers always, and members only where they are not beneath their manager", () => {
    const state = world();
    expect(tagged(state, chat.tree(state), "vendetta")).toEqual(["c", "lead [Manager]", "b", "a", "x"]);
    // A search that leaves the manager out lists its members on their own, tagged.
    const found = chat.tree(state, "b");
    expect(tagged(state, found, "vendetta")).toEqual(["b ↳ lead"]);
    // Live rows without an exited manager: the members stand alone, tagged.
    const exited = world((t) => t.map((x) => (x.id === "lead" ? { ...x, state: "exited" } : x)));
    expect(tagged(exited, chat.tree(exited, "", false), "vendetta")).toEqual(["b ↳ lead", "c", "a ↳ lead"]);
  });

  it("names the manager as it is titled now, clipped", () => {
    const long = world((t) => t.map((x) => (x.id === "lead" ? { ...x, title: "Review team agents and await requests" } : x)));
    const name = memberTags(long, "a")[0]?.name;
    expect(name).toBe(clip("Review team agents and await requests"));
    expect(name).toBe("Review team agents and…");
    expect(Array.from(name ?? "").length).toBeLessThanOrEqual(MEMBER_TAG_LENGTH);
    expect(name?.endsWith("…")).toBe(true);
    expect(clip("short")).toBe("short");
    expect(clip("x".repeat(MEMBER_TAG_LENGTH))).toBe("x".repeat(MEMBER_TAG_LENGTH));
  });

  it("tags no member whose manager is unknown here, and never the Master", () => {
    const gone = world((t) => t.filter((x) => x.id !== "lead"));
    expect(memberTags(gone, "a")[0]?.name).toBeUndefined();
    expect(memberTags(world(), "c")[0]?.name).toBeUndefined();
    expect(memberTags(world(), "missing")[0]?.name).toBeUndefined();
    const underMaster = world((t) => t.map((x) => (x.id === "a" ? { ...x, managers: ["tm"] } : x)));
    expect(memberTags(underMaster, "a")[0]?.name).toBeUndefined();
    const self = world((t) => t.map((x) => (x.id === "c" ? { ...x, managers: ["c"] } : x)));
    expect(memberTags(self, "c")[0]?.name).toBeUndefined();
    const masterManager = world((t) => t.map((x) => (x.id === "tm" ? { ...x, manager: true } : x)));
    expect(isManager(masterManager.topics.tm)).toBe(false);
    expect(isManager(world().topics.lead)).toBe(true);
    expect(isManager(undefined)).toBe(false);
  });
});
