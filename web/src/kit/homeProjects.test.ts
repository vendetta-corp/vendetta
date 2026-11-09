import { describe, expect, it } from "vitest";
import { emptyState, changedProjectJobs, tree, withProjects } from "./chatState";
import type * as Wire from "./wire";

const container = (name: string, state: Wire.ContainerState = "running"): Wire.ContainerProject => ({ name, state, repo: `/home/nora/projects/${name}`, origin: "new", image_current: true, memory: "4g", agents: 0 });
const job = (id: string, state: Wire.JobState, target = "soup", kind: Wire.JobKind = "project_create"): Wire.Job => ({ id, kind, target, steps: ["config", "ready"], state, started_ms: 1 }) as Wire.Job;

describe("home's projects without agents", () => {
  it("lists every container project with how its machine is, after the projects with agents", () => {
    const state = { ...emptyState(), jobs: [job("j1", "running", "soup"), job("j2", "failed", "stew")] };
    const home = withProjects(tree(state), state, [container("garden", "stopped"), container("soup", "absent"), container("stew", "absent"), container("shop")]);
    expect(home.sections.map((s) => [s.title, s.status, s.topics.length])).toEqual([
      ["garden", "stopped", 0],
      ["soup", "building", 0],
      ["stew", "failed", 0],
      ["shop", "running", 0],
    ]);
    expect(home.sections[0].group?.machine).toEqual({ name: "garden", state: "stopped" });
  });

  it("lists a project shared with this person that has no chats yet, and a search filters them", () => {
    const state = { ...emptyState(), groups: { "g-ana-recipes": { id: "g-ana-recipes", name: "recipes", sharedBy: "Ana" } } };
    expect(withProjects(tree(state), state, []).sections.map((s) => s.group?.sharedBy)).toEqual(["Ana"]);
    expect(withProjects(tree(state), state, [container("garden")], "gar").sections.map((s) => s.title)).toEqual(["garden"]);
  });

  it("rereads the projects as a project job starts and ends, once each, for whose they are", () => {
    expect(changedProjectJobs([], [job("j0", "running")])).toEqual([undefined]);
    expect(changedProjectJobs([job("j0", "running")], [{ ...job("j0", "running"), step: "ready" }])).toEqual([]);
    expect(changedProjectJobs([job("j1", "running")], [job("j1", "done")])).toEqual([undefined]);
    expect(changedProjectJobs([job("j1", "done")], [job("j1", "done")])).toEqual([]);
    expect(changedProjectJobs([], [{ ...job("j2", "done"), instance: "ana" }])).toEqual(["ana"]);
    expect(changedProjectJobs([job("j3", "running", "ana", "instance_add")], [job("j3", "done", "ana", "instance_add")])).toEqual([]);
  });
});
