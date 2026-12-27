import { describe, expect, it } from "vitest";
import { launchProjects } from "./launch";
import placement from "../../../fixtures/kit/placement.json";
import { offersPlaces, placeOf, placeOfChat, placeTitle, placeViews, picksPlace, placesOf } from "./places";
import { parseProjects } from "./support";
import type * as Wire from "./wire";

/** `agents projects` as a worker with records answers it: Chats, a project on this host and a sandbox, and one with no remote. */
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
    expect(launchProjects([shop, chats])[0]).toMatchObject({ name: "Chats", chats: true });
    expect(shop).toMatchObject({ id: "git:https://forge.test/me/shop", color: 4, defaultPlace: "gpu", cwd: "/home/me/work/shop" });
    expect(placeOf(shop)?.place).toBe("gpu");
    expect(placeOf(shop, "mac")?.place).toBe("mac");
    expect(placeOf(shop, "nowhere")?.place).toBe("gpu");
    expect(placeTitle("host")).toBe("This computer");
    expect(placeViews(shop)[0].detail).toBe("Linux · gpu, big");
    expect(placeViews(notes)[0].detail).toBe("");
    expect(placeViews(shop).map((p) => p.status)).toEqual(["Clones it there first", "In ~/work/shop", "forge.test does not answer from mac"]);
    expect(placeViews(notes)[1].status).toBe("No checkout there, and it cannot be cloned");
    const unlinked: Wire.ProjectPlace = { place: "edge", os: "linux", tags: [], clonable: false, refused: "worker_unreachable" };
    const mac: Wire.ProjectPlace = { place: "mac", os: "macos", tags: [], clonable: true };
    const fresh: Wire.ProjectPlace = { place: "shop", kind: "sandbox", os: "linux", tags: [], clonable: true };
    const made: Wire.ProjectPlace = { place: "mac/shop", kind: "sandbox", on: "mac", os: "linux", tags: [], checkout: "/src/shop", clonable: false };
    const fleet: Wire.ProjectPlace[] = [fresh, unlinked, { place: "acme", kind: "run", os: "", tags: [], clonable: true }, made, mac];
    // Hosts, a new run after them, then sandboxes: only a new run is no default.
    expect(placeViews({ ...shop, places: fleet, runs: [{ kind: "acme", name: "Acme run", glyph: "", svg: "", png: "" }] }).map((p) => [p.name, p.detail, p.status, p.starts, p.can_be_default])).toEqual([
      ["edge", "Linux", "Not reachable now", false, true],
      ["mac", "macOS", "Clones it there first", true, true],
      ["New Acme run", "", "Starts one for this agent", true, false],
      ["New sandbox for shop", "On this computer · Linux", "Made first, with its own clone", true, true],
      ["shop", "Sandbox on mac · Linux", "In /src/shop", true, true],
    ]);
    expect(placeViews(shop).map((p) => p.starts)).toEqual([true, true, false]);
    // Only one's own record with more than one place asks where.
    expect([chats, shop, notes].map(offersPlaces)).toEqual([false, true, true]);
    expect(offersPlaces({ name: "soup", cwd: "/p/soup" })).toBe(false);
    expect(offersPlaces({ ...shop, group: "g1" })).toBe(false);
    expect(parseProjects({ sessions: [{ name: "x", cwd: "/x" }] })).toEqual([]);
  });

  it("names a worker's place by the worker, its sandbox as on it", () => {
    expect(["host", "desk", "vm/shop"].map(placeTitle)).toEqual(["This computer", "desk", "shop on vm"]);
  });

  it("offers Chats each place of the fleet that does not refuse", () => {
    const fleet = structuredClone(records) as { projects: { places: Wire.ProjectPlace[] }[] };
    fleet.projects[0].places.push(
      { place: "vm", os: "linux", tags: [], clonable: false },
      { place: "mac", os: "macos", tags: [], clonable: false, refused: "place_unknown", reason: "mac is not linked" },
    );
    const [chats] = parseProjects(fleet);
    expect(placesOf(chats).map((p) => p.place)).toEqual(["host", "vm"]);
    // The dialog starts Chats at once on its default; the new chat picks another.
    expect(offersPlaces(chats)).toBe(false);
    expect(picksPlace(chats)).toBe(true);
    expect(placeOf(chats)?.place).toBe("host");
    expect(placeViews(chats)[1]).toMatchObject({ starts: true, status: "In a folder of its own there" });
  });
});

describe("the place a chat runs on", () => {
  // Replays fixtures/kit/placement.json, which the kit's own tests and iOS read too.
  it.each(placement.chats)("$name", ({ places, chat, place }) => {
    const project = { name: "shop", cwd: "", places: places as Wire.ProjectPlace[] };
    const { worker, name, own, sandbox } = chat as { worker?: string; name?: string; own?: boolean; sandbox?: string };
    expect(placeOfChat(project, { worker: worker ? { id: worker, name: name! } : undefined, own: !!own, sandbox })?.place ?? null).toBe(place);
  });
});
