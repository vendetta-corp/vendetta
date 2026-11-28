import { describe, expect, it } from "vitest";
import { projectSummaries } from "./projects";
import type { HistoryEntry } from "./support";
import { type ChatState, emptyState, changedProjectJobs, tree, withProjects } from "./chatState";
import type * as Wire from "./wire";

const container = (name: string, state: Wire.ContainerState = "running"): Wire.ContainerProject => ({ name, state, repo: `/home/nora/projects/${name}`, origin: "new", image_current: true, memory: "4g", agents: 0 });
const job = (id: string, state: Wire.JobState, target = "soup", kind: Wire.JobKind = "project_create"): Wire.Job => ({ id, kind, target, steps: ["config", "ready"], state, started_ms: 1 }) as Wire.Job;

describe("home's projects without agents", () => {
  it("lists every container project with how its machine is, after Chats and the projects with agents", () => {
    const state = { ...emptyState(), jobs: [job("j1", "running", "soup"), job("j2", "failed", "stew")] };
    const home = withProjects(tree(state), state, [container("garden", "stopped"), container("soup", "absent"), container("stew", "absent"), container("shop")]);
    expect(home.sections.map((s) => [s.title, s.status, s.topics.length])).toEqual([
      ["Chats", undefined, 0],
      ["garden", "stopped", 0],
      ["soup", "building", 0],
      ["stew", "failed", 0],
      ["shop", "running", 0],
    ]);
    expect(home.sections[1].group?.machine).toEqual({ name: "garden", state: "stopped" });
    // A create job that is done is ready, though the list a moment behind still says absent.
    const done = { ...emptyState(), jobs: [job("j3", "done", "soup")] };
    expect(withProjects(tree(done), done, [container("soup", "absent")]).sections.map((s) => s.status)).toEqual([undefined, "running"]);
    // With no create running, as after a restart cut one off, it was never finished: never building for good.
    const none = emptyState();
    expect(withProjects(tree(none), none, [container("half", "absent")]).sections.map((s) => s.status)).toEqual([undefined, "failed"]);
    // One being made again on a new image reads updating, though the list meanwhile says absent or unavailable.
    const recreating = { ...emptyState(), jobs: [job("j4", "running", "garden", "machine_recreate")] };
    expect(withProjects(tree(recreating), recreating, [container("garden", "absent"), container("shop", "updating")]).sections.map((s) => s.status)).toEqual([undefined, "updating", "updating"]);
  });

  it("lists a project shared with this person that has no chats yet, and a search filters them", () => {
    const groups = { "g-ana-recipes": { id: "g-ana-recipes", name: "recipes", sharedBy: "Ana" } };
    const state = { ...emptyState(), groups, shares: { given: [], received: [{ id: "r1", project: "recipes", group: "g-ana-recipes", by: "Ana", person: "ana", state: "linked" as const }] } };
    expect(withProjects(tree(state), state, []).sections.map((s) => s.group?.sharedBy)).toEqual([undefined, "Ana"]);
    // Once the share ends, its group left behind is not listed.
    const ended = { ...state, shares: { given: [], received: [] } };
    expect(withProjects(tree(ended), ended, []).sections.map((s) => s.title)).toEqual(["Chats"]);
    expect(withProjects(tree(state), state, [container("garden")], "gar").sections.map((s) => s.title)).toEqual(["garden"]);
  });

  it("rereads the projects as a project job starts and ends, once each, for whose they are", () => {
    expect(changedProjectJobs([], [job("j0", "running")])).toEqual([undefined]);
    expect(changedProjectJobs([job("j0", "running")], [{ ...job("j0", "running"), step: "ready" }])).toEqual([]);
    expect(changedProjectJobs([job("j1", "running")], [job("j1", "done")])).toEqual([undefined]);
    expect(changedProjectJobs([job("j1", "done")], [job("j1", "done")])).toEqual([]);
    expect(changedProjectJobs([], [{ ...job("j2", "done"), person: "ana" }])).toEqual(["ana"]);
    expect(changedProjectJobs([job("j3", "running", "ana", "people_add")], [job("j3", "done", "ana", "people_add")])).toEqual([]);
  });
});

describe("a project whose chats are all gone", () => {
  // Auto-delete removed shkolo-calendar's only agent; its group stays.
  const groups = {
    "g-cal": { id: "g-cal", name: "shkolo-calendar" },
    "g-chats": { id: "g-chats", name: "Chats" },
    "g-shared": { id: "g-shared", name: "recipes", sharedBy: "Ana" },
  };
  const state = { ...emptyState(), groups };

  it("is still listed, empty, after Chats and the projects with agents; an ended share's is not", () => {
    const home = withProjects(tree(state), state, []);
    expect(home.sections.map((s) => [s.id, s.title, s.topics.length])).toEqual([
      ["g-chats", "Chats", 0],
      ["g-cal", "shkolo-calendar", 0],
    ]);
    expect(home.sections[1].group).toEqual(groups["g-cal"]);
    // With the Master in it, Chats is still listed, once, and the Master is no row of it.
    const master = { ...state, topics: { tm: { id: "tm", title: "Master", state: "idle", group: "g-chats", master: true } as unknown as ChatState["topics"][string] } };
    const withMaster = withProjects(tree(master), master, []);
    expect(withMaster.sections.map((s) => [s.id, s.topics.length])).toEqual([
      ["g-chats", 0],
      ["g-cal", 0],
    ]);
  });

  it("opens to its history and starts agents there", () => {
    const history: HistoryEntry[] = [{ id: "h1", title: "calendar sync", provider: "claude", project: "shkolo-calendar", state: "exited", exited: true, updatedMs: 5, conversationKey: "c1", kept: false, ephemeral: false }];
    const summaries = projectSummaries(state, withProjects(tree(state, "", true), state, []), history);
    expect(summaries.map((p) => [p.name, p.section?.group?.id, p.exited])).toEqual([
      ["Chats", "g-chats", 0],
      ["shkolo-calendar", "g-cal", 1],
    ]);
  });

  it("is searched by name with the rest", () => {
    expect(withProjects(tree(state), state, [], "shk").sections.map((s) => s.title)).toEqual(["shkolo-calendar"]);
    expect(withProjects(tree(state), state, [], "garden").sections).toEqual([]);
  });
});
