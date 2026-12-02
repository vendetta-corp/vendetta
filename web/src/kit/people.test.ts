// The People overview as the shared fixture gives it (fixtures/kit/people_overview.json),
// read as both apps read it.
import { describe, expect, it } from "vitest";
import * as chat from "./chatState";
import { basicItem, loginChoice, loginDefaultTitle, loginShown, shownAddress, ofKind, parseConnect, parseItems, parseOverview, parseSources, personTarget, projectTarget } from "./people";

const fixture = Object.values(import.meta.glob<Record<string, unknown>>("../../../fixtures/kit/people_overview.json", { eager: true, import: "default" }))[0] as Record<string, any>;

describe("people overview", () => {
  const o = parseOverview(fixture.overview)!;

  it("reads me, Everyone, and every person with their state", () => {
    expect(o.me).toMatchObject({ name: "georgi", admin: true, line: "3 projects · 1 shared with Ana" });
    expect(o.me.projects.map((p) => [p.name, p.container])).toEqual([["vendetta", true], ["xdealer", true], ["dotfiles", false]]);
    expect(o.me.projects[0].shared_with).toEqual([{ person: "ana", display_name: "Ana", share: "s-vendetta-ana" }]);
    expect(o.me.projects[2].folder).toBe("~/projects/dotfiles");
    expect(o.everyone?.line).toBe("writing-plans");
    expect(o.people.map((p) => [p.name, p.status, p.address.state, p.outdated])).toEqual([
      ["ana", "online", "live", false],
      ["boris", "online", "fix", false],
      ["cleo", "offline", "offline", true],
      ["dana", "setting_up", "offline", false],
    ]);
    expect(o.people[3].setup).toMatchObject({ job: "job-1", step: "master", state: "running" });
    expect(o.jobs.map((j) => j.id)).toEqual(["job-1"]);
    expect(o.available).toEqual({ claude: true, git: true, voice: true, skills: true, passwords: true });
  });

  it("reads a person's projects both ways, their lists, and Boris's fix steps", () => {
    const [ana, boris] = o.people;
    expect(ana.account).toBe("GitHub ana-k");
    expect(ana.projects.map((p) => [p.name, p.owner === "me", !!p.shared_with_me, p.share])).toEqual([
      ["pinebox", false, true, "r-ana-pinebox"],
      ["groceries", false, false, undefined],
      ["vendetta", true, false, "s-vendetta-ana"],
    ]);
    const plans = ana.sharing.find((i) => i.what === "skill:writing-plans")!;
    expect(plans).toMatchObject({ kind: "skill", sources: ["everyone"], here: false, state: "ok" });
    expect(ofKind(ana.sharing, "pass").map((i) => i.title)).toEqual(["Team", "GitHub PAT"]);
    expect(ana.project_sharing.pinebox.filter((i) => i.here).map((i) => i.what)).toEqual(["mcp:gateway"]);
    expect(boris.fix?.steps.map((s) => s.label)).toEqual(["Define the service in Tailscale", "Approve this computer as its host", "Or approve every name at once"]);
    expect(boris.fix?.steps[2].copy).toContain("svc:vendetta-boris");
    expect(boris.account).toBeUndefined();
  });

  it("reads a person's own view: what the admin gives, read-only", () => {
    const view = parseOverview(fixture.person_view)!;
    expect(view.me.admin).toBe(false);
    expect(view.everyone).toBeUndefined();
    expect(view.admin?.display_name).toBe("Georgi");
    expect(view.admin?.sharing.every((i) => !i.here)).toBe(true);
  });

  it("reads pickers' sources and connect cards", () => {
    const skills = parseSources({ items: fixture.sources["person:ana"].skill });
    expect(skills.find((s) => s.what === "skill:systematic-debugging")).toMatchObject({ state: "own", detail: "Ana has one of the same name; it wins" });
    expect(skills.find((s) => s.what === "skill:proton-pass")?.state).toBe("refused");
    expect(parseConnect(fixture.connect.boris)).toMatchObject({ code: "2MX-K7Q", fallback_url: "https://host.example.ts.net:8745/" });
    expect(parseConnect(fixture.connect.ana)?.fallback_url).toBeUndefined();
  });

  it("shows an address without its scheme or trailing slash", () => {
    expect(shownAddress("https://vendetta-ana.example.ts.net/")).toBe("vendetta-ana.example.ts.net");
    expect(shownAddress("https://host.example.ts.net:8745/")).toBe("host.example.ts.net:8745");
  });

  it("names targets as the store does", () => {
    expect(personTarget("ana")).toBe("person:ana");
    expect(projectTarget("vendetta")).toBe("project:vendetta");
    expect(projectTarget("pinebox", "ana")).toBe("project:ana/pinebox");
  });
});

describe("Claude's login source", () => {
  const o = parseOverview(fixture.overview)!;

  it("reads each Claude item's login, the always items, and the host's list", () => {
    const ana = basicItem(o.people[0].sharing, "claude")!;
    expect(ana).toMatchObject({ what: "claude@own", here: true, login: { uses: "own", here: "own", default: "coordinator", choose: true } });
    expect(basicItem(o.people[0].project_sharing.pinebox, "claude")).toMatchObject({ here: false, login: { uses: "own" } });
    expect(basicItem(o.people[0].project_sharing.pinebox, "claude")?.login?.here).toBeUndefined();
    expect(o.host?.sharing).toEqual([expect.objectContaining({ what: "claude", always: true, login: { uses: "own", here: "own", default: "coordinator", choose: true } })]);
    expect(o.projects.vendetta[0]).toMatchObject({ kind: "claude", always: true });
    expect(o.people[0].sharing.find((i) => i.kind === "git")?.login).toBeUndefined();
  });

  it("words the menu as iOS: the choice here, else the default and what it uses", () => {
    expect(loginShown({ uses: "own", here: "own", default: "coordinator", choose: true })).toBe("This worker");
    expect(loginShown({ uses: "coordinator", default: "coordinator", choose: true })).toBe("Default · Coordinator");
    expect(loginShown({ uses: "own", default: "own", choose: true })).toBe("Default · This worker");
    expect(loginDefaultTitle({ uses: "own", here: "coordinator", default: "own", choose: true })).toBe("Default (This worker)");
    expect(loginDefaultTitle({ uses: "own", here: "own", default: "coordinator", choose: true })).toBe("Default (Coordinator)");
  });

  it("offers the choice only on a Claude item that says so; an unknown source offers none", () => {
    const [chosen, none, git, odd] = parseItems([
      { what: "claude@own", kind: "claude", title: "Claude", here: true, login: { uses: "own", here: "own", default: "own", choose: true } },
      { what: "claude", kind: "claude", title: "Claude", here: true, login: { uses: "own", default: "own", choose: false } },
      { what: "git", kind: "git", title: "Git", here: true, login: { uses: "own", default: "own", choose: true } },
      { what: "claude", kind: "claude", title: "Claude", here: true, login: { uses: "elsewhere", default: "own", choose: true } },
    ]);
    expect(loginChoice(chosen)?.here).toBe("own");
    expect(loginChoice(none)).toBeUndefined();
    expect(git.login).toBeUndefined();
    expect(loginChoice(odd)).toBeUndefined();
  });
});

describe("people_overview pushes", () => {
  it("pass to the app once each, with their value; a replayed one is dropped", () => {
    let state = chat.emptyState();
    [state] = chat.apply(state, { type: "welcome", epoch: "e", seq: 0, device: "d", features: { admin: true } });
    let effects: chat.Effect[];
    [state, effects] = chat.apply(state, { type: "people_overview", seq: 1, value: fixture.overview });
    expect(effects).toEqual([{ type: "peopleOverview", value: fixture.overview }]);
    [state, effects] = chat.apply(state, { type: "people_overview", seq: 1, value: fixture.overview });
    expect(effects).toEqual([]);
    [, effects] = chat.apply(state, { type: "sharing_result", request: "r1", ok: true, value: {} });
    expect(effects.map((e) => e.type)).toEqual(["result"]);
  });
});
