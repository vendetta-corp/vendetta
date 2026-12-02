// The web mock's People (mock/people.ts) against the shared fixture it starts from
// (fixtures/kit/people_overview.json): it recomputes every list the fixture holds,
// and answers `sharing login` and `set` on Claude as the worker does, as iOS's mock.
import { beforeEach, describe, expect, it } from "vitest";
import { createPeople } from "../../mock/people";
import { type Item, loginChoice, loginShown, parseOverview } from "./people";

const fixture = Object.values(import.meta.glob<Record<string, unknown>>("../../../fixtures/kit/people_overview.json", { eager: true, import: "default" }))[0] as Record<string, any>;

function world() {
  const pushed: any[] = [];
  const people = createPeople({ emit: (f) => pushed.push(f), later: () => {}, startJob: () => ({ id: "job-x" }), admin: () => true, takeRefusal: () => false });
  const overview = () => people.handle("people", "overview", {}) as { ok: true; value: any };
  const ask = (action: string, args: Record<string, unknown>) => people.handle("sharing", action, args)!;
  const list = (to: string): Item[] => {
    const o = parseOverview(overview().value)!;
    if (to === "host") return o.host?.sharing ?? [];
    if (to.startsWith("person:")) return o.people.find((p) => p.name === to.slice(7))!.sharing;
    const name = to.slice(8);
    if (!name.includes("/")) return o.projects[name];
    return o.people.find((p) => p.name === name.split("/")[0])!.project_sharing[name.split("/")[1]];
  };
  const claude = (to: string) => list(to).find((i) => i.kind === "claude");
  return { people, overview, ask, list, claude, pushed };
}

describe("the mock's People", () => {
  let w: ReturnType<typeof world>;
  beforeEach(() => {
    w = world();
  });

  it("recomputes the fixture's lists exactly, the host's and Claude's sources too", () => {
    const got = w.overview().value;
    const want = fixture.overview;
    expect(got.everyone).toEqual(want.everyone);
    expect(got.projects).toEqual(want.projects);
    expect(got.host).toEqual(want.host);
    expect(got.me.line).toEqual(want.me.line);
    for (const p of want.people) {
      const mine = got.people.find((q: any) => q.name === p.name);
      expect(mine.sharing, p.name).toEqual(p.sharing);
      expect(mine.project_sharing, p.name).toEqual(p.project_sharing);
      expect(mine.line, p.name).toEqual(p.line);
    }
  });

  it("chooses Claude's source per target, as the worker does", () => {
    expect(w.claude("person:ana")?.what).toBe("claude@own");
    expect(loginShown(loginChoice(w.claude("person:ana"))!)).toBe("This worker");
    expect(loginShown(loginChoice(w.claude("person:cleo"))!)).toBe("Default · Coordinator");

    // Her own entry: its source is replaced; her projects follow her.
    let r = w.ask("login", { to: "person:ana", login: "coordinator" });
    expect(r).toEqual({ ok: true, value: { entry: { to: "person:ana", what: "claude@coordinator" }, login: "coordinator" } });
    expect(w.claude("person:ana")).toMatchObject({ what: "claude@coordinator", detail: "Your login, from the coordinator", login: { uses: "coordinator", here: "coordinator" } });
    expect(w.claude("project:ana/pinebox")?.login?.uses).toBe("coordinator");
    expect(w.pushed.at(-1)?.type).toBe("people_overview");

    // Default drops the source and keeps the entry: still hers.
    w.ask("login", { to: "person:ana", login: "default" });
    expect(w.claude("person:ana")).toMatchObject({ what: "claude", here: true });
    expect(w.claude("person:ana")?.login?.here).toBeUndefined();

    // A project that has Claude from her gets an entry naming the source.
    w.ask("login", { to: "project:ana/pinebox", login: "own" });
    expect(w.claude("project:ana/pinebox")).toMatchObject({ here: true, sources: ["person", "project"], login: { here: "own", uses: "own" } });

    // My own agents and projects always have Claude: default drops the entry.
    expect(w.claude("host")).toMatchObject({ always: true, login: { here: "own" } });
    w.ask("login", { to: "host", login: "default" });
    expect(w.claude("host")?.login?.here).toBeUndefined();
    expect(loginShown(loginChoice(w.claude("host"))!)).toBe("Default · Coordinator");
    expect(w.list("project:vendetta")[0]).toMatchObject({ kind: "claude", always: true });
    w.ask("login", { to: "project:vendetta", login: "own" });
    expect(w.claude("project:vendetta")).toMatchObject({ detail: "Your login, from this worker", login: { here: "own" } });
    expect(w.list("project:vendetta").filter((i) => i.kind === "claude")).toHaveLength(1);
    w.ask("login", { to: "project:vendetta", login: "default" });
    expect(w.claude("project:vendetta")?.login?.here).toBeUndefined();

    // Refused: an unknown source or target.
    expect(w.ask("login", { to: "person:ana", login: "mine" })).toMatchObject({ ok: false, reason: "sharing_unknown" });
    expect(w.ask("login", { to: "person:zed", login: "own" })).toMatchObject({ ok: false, reason: "sharing_unknown" });
  });

  it("turns Claude off by the item's own what, and on as plain Claude", () => {
    expect(w.ask("set", { to: "person:ana", what: "claude@own", on: false })).toMatchObject({ ok: true });
    expect(w.claude("person:ana")).toBeUndefined();
    w.ask("set", { to: "person:ana", what: "claude", on: true });
    expect(w.claude("person:ana")).toMatchObject({ what: "claude", here: true, login: { uses: "coordinator" } });
    // My own project still refuses Git.
    expect(w.ask("set", { to: "project:vendetta", what: "git", on: true })).toMatchObject({ ok: false, reason: "sharing_not_here" });
  });
});
