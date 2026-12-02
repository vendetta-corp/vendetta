import { describe, expect, it } from "vitest";
import type { TreeRow } from "./chatState";
import { launchProjects, launchWhere } from "./launch";
import type { Topic } from "./models";
import { checkoutGroups, createArgs, offersPlaces, placeChip, placeDetail, placeGroups, placeName, placeNote, placeOf, placeStarts, placeStatus, placeTitle, placesOf, rowWhere, shownPlace, startsThere, statusThere } from "./places";
import { parseProjects } from "./support";
import type * as Wire from "./wire";

/** `agents projects` as a worker with records answers it: Chats, a project on this computer and a machine, and one with no remote. */
const records = {
  projects: [
    { id: "chats", name: "Chats", color: 0, default_place: "host", chats: true, agents: 2, places: [{ place: "host", os: "linux", tags: [], checkout: "/home/me/chats", clonable: false }], checkouts: [] },
    {
      id: "git:https://forge.test/me/shop",
      name: "shop",
      color: 4,
      default_place: "gpu",
      chats: false,
      agents: 1,
      places: [
        { place: "gpu", os: "linux", tags: ["gpu", "big"], clonable: true },
        { place: "host", os: "linux", tags: [], checkout: "/home/me/work/shop", clonable: false },
        { place: "mac", os: "macos", tags: [], clonable: false, refused: "project_unreachable", reason: "forge.test does not answer from mac" },
      ],
      checkouts: [
        { place: "host", path: "/home/me/work/shop", name: "shop", gone: false },
        { place: "host", path: "/home/me/work/shop-wt/fix", name: "fix", gone: false },
      ],
    },
    {
      id: "local:host:ab12",
      name: "notes",
      color: 7,
      default_place: "host",
      chats: false,
      agents: 0,
      places: [
        { place: "host", os: "", tags: [], checkout: "/home/me/notes", clonable: false },
        { place: "gpu", os: "linux", tags: ["gpu"], clonable: false, refused: "project_no_checkout" },
      ],
      checkouts: [{ place: "host", path: "/home/me/notes", name: "notes", gone: false }],
    },
  ],
};

describe("project records", () => {
  it("reads each with its places, the default first, and its checkout as its folder", () => {
    const [chats, shop, notes] = parseProjects(records);
    expect(chats.chats).toBe(true);
    expect(chats.cwd).toBe("");
    expect(launchProjects([shop, chats], [])[0]).toMatchObject({ name: "Chats", chats: true });
    expect(shop).toMatchObject({ id: "git:https://forge.test/me/shop", color: 4, defaultPlace: "gpu", cwd: "/home/me/work/shop" });
    expect(placeOf(shop)?.place).toBe("gpu");
    expect(placeOf(shop, "mac")?.place).toBe("mac");
    expect(placeOf(shop, "nowhere")?.place).toBe("gpu");
    expect(placeTitle("host")).toBe("This computer");
    expect(placeDetail(shop.places![0])).toBe("Linux · gpu, big");
    expect(placeDetail(notes.places![0])).toBe("");
    expect(shop.places!.map(placeStatus)).toEqual(["Clones it there first", "In ~/work/shop", "forge.test does not answer from mac"]);
    expect(placeStatus(notes.places![1])).toBe("No checkout there, and it cannot be cloned");
    const unlinked: Wire.ProjectPlace = { place: "edge", os: "linux", tags: [], clonable: false, refused: "worker_unreachable" };
    expect(placeStatus(unlinked)).toBe("Not reachable now");
    expect(placeStarts(unlinked)).toBe(false);
    expect(placeDetail({ place: "mac", os: "macos", tags: [], clonable: true })).toBe("macOS");
    const fresh: Wire.ProjectPlace = { place: "shop", kind: "sandbox", os: "linux", tags: [], clonable: true };
    const made: Wire.ProjectPlace = { place: "mac/shop", kind: "sandbox", on: "mac", os: "linux", tags: [], checkout: "/src/shop", clonable: false };
    expect([placeName(fresh, "shop"), placeChip(fresh, "shop"), placeDetail(fresh), placeStatus(fresh)]).toEqual([
      "New sandbox for shop",
      "In a new sandbox",
      "On this computer · Linux",
      "Made first, with its own clone",
    ]);
    expect([placeName(made, "shop"), placeChip(made, "shop"), placeDetail(made)]).toEqual(["shop", "In sandbox shop", "Sandbox on mac · Linux"]);
    expect(placeNote(fresh, "shop", false)).toBe("Makes a sandbox for shop on this computer first");
    expect(placeGroups([fresh, unlinked, made]).computers).toEqual([unlinked]);
    expect(shop.places!.map(placeStarts)).toEqual([true, true, false]);
    // Only one's own record with more than one place asks where.
    expect([chats, shop, notes].map(offersPlaces)).toEqual([false, true, true]);
    expect(offersPlaces({ name: "soup", cwd: "/p/soup" })).toBe(false);
    expect(offersPlaces({ ...shop, group: "g1" })).toBe(false);
    expect(parseProjects({ sessions: [{ name: "x", cwd: "/x" }] })).toEqual([]);
  });

  it("names a worker's place by the worker, its machine as on it", () => {
    expect(["host", "desk", "vm/box"].map(placeTitle)).toEqual(["This computer", "desk", "box on vm"]);
  });

  it("offers Chats each place of the fleet that does not refuse, and starts it there by its id; this computer names nothing", () => {
    const fleet = structuredClone(records) as { projects: { places: Wire.ProjectPlace[] }[] };
    fleet.projects[0].places.push(
      { place: "vm", os: "linux", tags: [], clonable: false },
      { place: "mac", os: "macos", tags: [], clonable: false, refused: "place_unknown", reason: "mac is not linked" },
    );
    const [chats] = parseProjects(fleet);
    expect(placesOf(chats).map((p) => p.place)).toEqual(["host", "vm"]);
    expect(offersPlaces(chats)).toBe(true);
    expect(shownPlace(chats)?.place).toBe("host");
    expect(startsThere(placesOf(chats)[1], true)).toBe(true);
    expect(placeStarts(placesOf(chats)[1])).toBe(false);
    expect(statusThere(placesOf(chats)[1], true)).toBe("Its own Chats");
    expect(createArgs(chats, "vm")).toEqual({ project_id: "chats", place: "vm" });
    expect(createArgs(chats, "mac")).toEqual({});
    expect(createArgs(chats)).toEqual({});
    // With only this computer's, it shows no place.
    expect(shownPlace(parseProjects(records)[0])).toBeUndefined();
  });

  it("starts Chats naming nothing, a record by its id and its place away from the default, an unlisted project by its folder", () => {
    const [chats, shop] = parseProjects(records);
    expect(createArgs(chats, "host")).toEqual({});
    expect(createArgs(shop)).toEqual({ project_id: shop.id });
    expect(createArgs(shop, "gpu")).toEqual({ project_id: shop.id });
    expect(createArgs(shop, "host")).toEqual({ project_id: shop.id, place: "host" });
    expect(createArgs(shop, "nowhere")).toEqual({ project_id: shop.id });
    expect(createArgs({ name: "soup", cwd: "/p/soup" })).toEqual({ project: "soup", cwd: "/p/soup" });
    expect(launchWhere({ name: "recipes", cwd: "", group: "g-ana", by: "Ana" }, "host")).toEqual({ project: "recipes", cwd: "", group: "g-ana" });
  });

  it("groups a project's chats by checkout, a team with its head, each headed by its branch; one checkout needs no heading", () => {
    const row = (id: string, path?: string, place = "host", depth = 0, branch?: string): TreeRow => ({
      topic: { id, title: id, ...(path ? { checkout: { place, path, name: path.split("/").pop()!, ...(branch ? { branch } : {}) } } : {}) } as Topic,
      depth,
    });
    const groups = checkoutGroups([
      row("a", "/w/shop", "host", 0, "main"),
      row("m", "/w/shop-wt/fix", "host", 1, "fix"),
      row("b", "/w/shop-wt/fix", "host", 0, "fix"),
      row("c", "/w/shop", "host", 0, "main"),
      row("d", "/w/shop", "gpu", 0, "fix"),
      row("e", "/w/notes"),
      row("f"),
    ]);
    // Two groups on one branch name their folders too; with no branch, the folder; with no checkout, Other.
    expect(groups.map((g) => g.title)).toEqual(["main", "fix · fix", "fix · shop · gpu", "notes", "Other"]);
    expect(groups.map((g) => g.rows.map((r) => r.topic.id))).toEqual([["a", "m", "c"], ["b"], ["d"], ["e"], ["f"]]);
    expect(checkoutGroups([row("a", "/w/shop", "host", 0, "main"), row("c", "/w/shop", "host", 0, "main")]).map((g) => g.title)).toEqual([undefined]);
    // A group's branch is its first chat's that knows it.
    expect(checkoutGroups([row("a", "/w/shop"), row("b", "/w/shop", "host", 0, "main"), row("c", "/w/fix", "host", 0, "fix")]).map((g) => g.title)).toEqual(["main", "fix"]);
    expect(checkoutGroups([])).toEqual([]);
  });

  it("shows a row's folder as its head and last folder, and its branch", () => {
    const at = (cwd?: string, branch?: string) => rowWhere({ place: "host", path: "/w", name: "w", ...(cwd ? { cwd } : {}), ...(branch ? { branch } : {}) });
    expect(at("~/projects/vendetta-wt/coord-proxies2", "coord-proxies2")).toEqual({ head: "~/projects/vendetta-wt/", last: "coord-proxies2", branch: "coord-proxies2" });
    expect(at("~/projects/vendetta/", "main")).toEqual({ head: "~/projects/", last: "vendetta", branch: "main" });
    expect(at("/")).toEqual({ head: "", last: "/" });
    expect(at("~/w", "")).toEqual({ head: "~/", last: "w" });
    expect(at("~")).toEqual({ head: "", last: "~" });
    expect(at(undefined, "a1b2c3d")).toEqual({ head: "", last: "", branch: "a1b2c3d" });
    expect(at()).toBeUndefined();
    expect(rowWhere(undefined)).toBeUndefined();
  });
});
