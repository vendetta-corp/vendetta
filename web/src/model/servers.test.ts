import { IDBFactory } from "fake-indexeddb";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { Endpoints } from "../kit/connect";

class Kept implements Storage {
  [name: string]: unknown;
  get length() {
    return Object.keys(this).length;
  }
  key() {
    return null;
  }
  clear() {
    for (const name of Object.keys(this)) delete this[name];
  }
  getItem(name: string) {
    return Object.hasOwn(this, name) ? (this[name] as string) : null;
  }
  setItem(name: string, value: string) {
    this[name] = value;
  }
  removeItem(name: string) {
    delete this[name];
  }
}

const HUB = "wss://hub.example/v1";
let reloads = 0;

/** A page load, in the same tab unless `tab` is new. */
async function page({ tab = false, hash = "#/" } = {}) {
  location.hash = hash;
  if (tab) vi.stubGlobal("sessionStorage", new Kept());
  vi.resetModules();
  return import("./servers");
}

/** What the page keeps of a coordinator with computers `ids`. */
function coordinatorOf(...ids: string[]): string {
  const endpoints = new Endpoints(HUB);
  endpoints.workers(ids.map((id) => ({ id, name: `${id}-desk`, os: "linux", url: `wss://${id}.example/v1`, state: "linked" })));
  return endpoints.save();
}

beforeEach(() => {
  reloads = 0;
  vi.stubGlobal("localStorage", new Kept());
  vi.stubGlobal("sessionStorage", new Kept());
  vi.stubGlobal("indexedDB", new IDBFactory());
  vi.stubGlobal("history", { replaceState: (_: unknown, __: string, url: string) => (location.hash = url.slice(url.indexOf("#"))) });
  vi.stubGlobal("location", { pathname: "/", reload: () => reloads++ });
});

/** Pairs with `server`, as the pairing screen's page does. */
async function pair(server: string, token: string) {
  (await page()).choose();
  (await page()).credentials.save({ server, token });
  return page();
}

/** Pairs with the coordinator, which then names its computers. */
async function hub(...ids: string[]) {
  const servers = await pair(HUB, "hub-token");
  servers.writeHere("endpoints", coordinatorOf(...ids));
  return servers;
}

describe("the servers a page at its own address keeps", () => {
  it("lists the coordinator first, then its computers, which take its pairing, and what was paired apart", async () => {
    await pair("wss://attic.example/v1", "attic-token");
    const servers = await hub("b", "a");
    expect(servers.places().map(({ name, url }) => [name, url])).toEqual([
      ["Coordinator", HUB],
      ["a-desk", "wss://a.example/v1"],
      ["attic.example", "wss://attic.example/v1"],
      ["b-desk", "wss://b.example/v1"],
    ]);
    servers.choose(servers.places()[1]);
    const next = await page();
    expect(reloads).toBeGreaterThan(0);
    expect(next.credentials.load()).toMatchObject({ server: "wss://a.example/v1", token: "hub-token" });
    expect(next.placeHere()?.name).toBe("a-desk");
  });

  it("stays on the chosen one: another tab's choice moves only tabs opened later", async () => {
    const servers = await hub("a", "b");
    const mine = sessionStorage;
    servers.choose(servers.places()[1]);
    expect((await page()).placeHere()?.key).toBe("a");
    const other = await page({ tab: true });
    other.choose(other.places().find((place) => place.key === "b"));
    vi.stubGlobal("sessionStorage", mine);
    expect((await page()).placeHere()?.key).toBe("a");
    expect((await page({ tab: true })).placeHere()?.key).toBe("b");
  });

  it("goes to the server a link is about, in that tab alone", async () => {
    await pair("wss://attic.example/v1", "attic-token");
    const servers = await hub("a");
    const chosen = localStorage.getItem("vendetta.server");
    const linked = await page({ tab: true, hash: "#/at/a.example/view/plan" });
    expect(linked.placeHere()?.key).toBe("a");
    expect(location.hash).toBe("#/view/plan");
    expect(linked.visiting()).toBe("link");
    expect(linked.visiting()).toBeUndefined();
    expect(localStorage.getItem("vendetta.server")).toBe(chosen);
    // A reload stays, and it is still the owner's to choose once its coordinator lists it no more.
    servers.writeHere("endpoints", coordinatorOf());
    expect((await page()).placeHere()?.key).toBe("a");
    expect((await page({ tab: true })).placeHere()?.url).toBe(HUB);
    // About the server the tab is on anyway, it says nothing.
    expect((await page({ hash: "#/at/hub.example/" })).visiting()).toBeUndefined();
  });

  it("neither pairs nor goes anywhere for a link that needs the owner's word", async () => {
    await pair("wss://attic.example/v1", "attic-token");
    await hub();
    for (const hash of ["#/at/other.example/view/plan", "#/at/other.example/pair/CODE", "#/at/attic.example/pair/CODE"]) {
      const servers = await page({ tab: true, hash });
      expect(servers.placeHere()?.url, hash).toBe(HUB);
      expect(servers.reach()).not.toContain("wss://other.example/v1");
      // The store asks, and takes it out of the address.
      expect(location.hash).toBe(hash);
      expect(servers.linked).toBeUndefined();
    }
  });

  it("fills in the pairing page from a link, whose code leaves the address at once", async () => {
    const servers = await page({ hash: "#/at/other.example/pair/CODE" });
    expect(servers.linked).toMatchObject({ host: "other.example", code: "CODE" });
    expect(location.hash).toBe("#/at/other.example/");
    // Paired, the page opens what the link is about.
    await page({ hash: "#/at/other.example/view/plan" });
    (await page({ hash: location.hash })).credentials.save({ server: "wss://other.example/v1", token: "t" });
    expect((await page({ hash: location.hash })).placeHere()?.url).toBe("wss://other.example/v1");
    expect(location.hash).toBe("#/view/plan");
  });

  it("keeps each one's values and stores apart", async () => {
    const servers = await hub("a");
    servers.writeHere("drafts", { root: "for the hub" });
    servers.choose(servers.places()[1]);
    const next = await page();
    expect(next.readHere("drafts", {})).toEqual({});
    next.writeHere("drafts", { root: "for a" });
    next.choose(next.places()[0]);
    expect((await page()).readHere("drafts", {})).toEqual({ root: "for the hub" });
  });

  it("goes on with what it kept of a server paired again, or known from its coordinator", async () => {
    const servers = await hub("a");
    servers.choose(servers.places()[1]);
    (await page()).writeHere("drafts", { root: "for a" });
    const own = await pair("wss://a.example/v1", "a-token");
    expect(own.placeHere()?.key).toBe("a");
    expect(own.credentials.load()?.token).toBe("a-token");
    expect(own.readHere("drafts", {})).toEqual({ root: "for a" });
    expect(own.places().map((place) => place.key)).toHaveLength(2);
  });

  it("keeps a chosen computer that its coordinator lists no more, or without its address", async () => {
    const servers = await hub("a", "b");
    servers.choose(servers.places()[1]);
    const a = await page();
    a.writeHere("drafts", { root: "for a" });
    for (const listed of [coordinatorOf("b"), JSON.stringify({ ...JSON.parse(coordinatorOf("a", "b")), listed: [{ id: "a", name: "a-desk", state: "linked" }] }), JSON.stringify({ coordinator: HUB })]) {
      localStorage.setItem(`vendetta.${a.placeHere()!.pairing.key}.endpoints`, JSON.stringify(listed));
      const now = await page();
      expect(now.placeHere()).toMatchObject({ key: "a", name: "a-desk", url: "wss://a.example/v1" });
      expect(now.places()[0].name).toBe("Coordinator");
      expect(now.readHere("drafts", {})).toEqual({ root: "for a" });
    }
    // Unpaired there, nothing of the coordinator's pairing stays.
    (await page()).credentials.clear();
    expect(JSON.stringify(localStorage)).not.toMatch(/hub|for a/);
    expect((await page()).placeHere()).toBeUndefined();
  });

  it("forgets, as it unpairs, what it kept while it paired", async () => {
    localStorage.setItem("vendetta.new.endpoints", "1");
    (await hub()).credentials.clear();
    expect(localStorage.getItem("vendetta.new.endpoints")).toBeNull();
  });

  it("forgets, as it unpairs, the pairing with its computers, and no other", async () => {
    await pair("wss://attic.example/v1", "attic-token");
    const servers = await hub("a");
    servers.choose(servers.places().find((place) => place.key === "a"));
    const a = await page();
    a.writeHere("drafts", { root: "for a" });
    a.credentials.clear();
    const left = await page();
    expect(left.places().map((place) => place.name)).toEqual(["attic.example"]);
    expect(left.credentials.load()?.token).toBe("attic-token");
    expect(JSON.stringify(localStorage)).not.toMatch(/hub|for a/);
    left.credentials.clear();
    expect((await page()).credentials.load()).toBeNull();
  });

  it("ends the pairing it uses, where a computer moved from one coordinator to another", async () => {
    const one = await hub("x");
    one.choose(one.places().find((place) => place.key === "x"));
    // The first lists it no more; the second does, at a new address.
    localStorage.setItem(`vendetta.${one.places()[0].key}.endpoints`, JSON.stringify(coordinatorOf()));
    const other = "wss://second.example/v1";
    const two = await pair(other, "second-token");
    const listed = new Endpoints(other);
    listed.workers([{ id: "x", name: "x-desk", os: "linux", url: "wss://x.new/v1", state: "linked" }]);
    two.writeHere("endpoints", listed.save());
    const x = two.places().filter((place) => place.key === "x");
    expect(x.map((place) => [place.url, place.pairing.server])).toEqual([["wss://x.new/v1", other]]);
    two.choose(x[0]);
    const on = await page();
    expect(on.credentials.load()).toMatchObject({ server: "wss://x.new/v1", token: "second-token" });
    on.writeHere("drafts", { root: "for x" });
    expect(JSON.parse(localStorage.getItem("vendetta.servers")!).map((pairing: { used?: object[] }) => pairing.used?.length ?? 0)).toEqual([0, 1]);
    on.credentials.clear();
    expect(JSON.parse(localStorage.getItem("vendetta.servers")!).map((pairing: { token: string }) => pairing.token)).toEqual(["hub-token"]);
    expect(JSON.stringify(localStorage)).not.toMatch(/for x/);
  });

  it("keeps to the pairing it loaded with", async () => {
    await pair("wss://second.example/v1", "second-token");
    const second = (await page()).places()[0].key;
    const servers = await hub("x");
    const first = servers.placeHere()!.key;
    servers.choose(servers.places().find((place) => place.key === "x"));
    const open = await page();
    localStorage.setItem(`vendetta.${first}.endpoints`, JSON.stringify(coordinatorOf()));
    localStorage.setItem(`vendetta.${second}.endpoints`, JSON.stringify(coordinatorOf("x")));
    expect(open.placeHere()?.pairing.key).toBe(second);
    open.credentials.clear();
    expect((await page()).places().map((place) => place.pairing.token)).toEqual(["second-token", "second-token"]);
  });

  it("listed by two coordinators, a computer goes on with the one it was chosen under", async () => {
    await pair("wss://second.example/v1", "second-token");
    const list = (await page()).places()[0].key;
    localStorage.setItem(`vendetta.${list}.endpoints`, JSON.stringify(coordinatorOf("x")));
    const servers = await hub("x");
    servers.choose({ key: "x", name: "x-desk", url: "wss://x.example/v1", coordinator: false, pairing: servers.placeHere()!.pairing });
    const on = await page();
    expect(on.places().filter((place) => place.key === "x")).toHaveLength(1);
    expect(on.credentials.load()?.token).toBe("hub-token");
    // Unpaired from that one, it is the other's.
    on.credentials.clear();
    expect((await page()).places().find((place) => place.key === "x")?.pairing.token).toBe("second-token");
  });

  const names = () => Object.keys(localStorage).filter((name) => name.includes(".held.")).sort();
  const stores = async () => (await indexedDB.databases()).map(({ name }) => name).sort();
  const opened = (name: string) => new Promise<void>((resolve, reject) => {
    const open = indexedDB.open(name);
    open.onsuccess = () => (open.result.close(), resolve());
    open.onerror = () => reject(open.error);
  });

  it("forgets at its start what is left of a pairing that is over, and nothing of those that go on", async () => {
    await pair("wss://attic.example/v1", "attic-token");
    const attic = (await page()).placeHere()!.key;
    const servers = await hub("a", "b");
    const coordinator = servers.placeHere()!.key;
    servers.choose(servers.places().find((place) => place.key === "a"));
    // Chosen once, and listed no more; the other is listed, and was never chosen.
    localStorage.setItem(`vendetta.${coordinator}.endpoints`, JSON.stringify(coordinatorOf("b")));
    const going = [attic, coordinator, "a", "b"];
    for (const key of [...going, "over"]) {
      localStorage.setItem(`vendetta.${key}.held.m`, '"text"');
      await opened(`vendetta-state.${key}`);
    }
    localStorage.setItem("vendetta.listBy", '"project"');
    await opened("vendetta-narration");
    await page();
    expect(names()).toEqual(going.map((key) => `vendetta.${key}.held.m`).sort());
    expect(localStorage.getItem("vendetta.listBy")).toBe('"project"');
    await vi.waitFor(async () => expect(await stores()).toEqual([...going.map((key) => `vendetta-state.${key}`), "vendetta-narration"].sort()));
  });

  it("forgets nothing without a list of pairings it can read", async () => {
    localStorage.setItem("vendetta.one.held.m", '"text"');
    await opened("vendetta-state.one");
    await page();
    localStorage.setItem("vendetta.servers", "[{");
    await page();
    // Answered after the page's own look at them.
    await stores();
    expect(names()).toEqual(["vendetta.one.held.m"]);
    expect(await stores()).toEqual(["vendetta-state.one"]);
  });

  it("keeps a computer's things for the coordinator that still reaches it, once the one it was chosen under is unpaired", async () => {
    const second = (await pair("wss://second.example/v1", "second-token")).placeHere()!.key;
    localStorage.setItem(`vendetta.${second}.endpoints`, JSON.stringify(coordinatorOf("x")));
    const servers = await hub("x");
    servers.choose({ key: "x", name: "x-desk", url: "wss://x.example/v1", coordinator: false, pairing: servers.placeHere()!.pairing });
    (await page()).writeHere("held.m", "text");
    servers.credentials.clear();
    // Listed there no more, it is still the owner's to choose.
    localStorage.setItem(`vendetta.${second}.endpoints`, JSON.stringify(coordinatorOf()));
    const now = await page();
    expect(now.places().find((place) => place.key === "x")?.pairing.token).toBe("second-token");
    expect(names()).toEqual(["vendetta.x.held.m"]);
  });

  it("keeps the things of a computer the page came to without its being chosen", async () => {
    const coordinator = (await hub("x")).placeHere()!.key;
    // Paired by its own address as well, and unpaired from that: the coordinator still lists it.
    const direct = await pair("wss://x.example/v1", "x-token");
    expect(direct.here).toBe("x");
    direct.credentials.clear();
    const on = await page();
    expect(on.placeHere()).toMatchObject({ key: "x", pairing: { key: coordinator } });
    on.writeHere("held.m", "text");
    localStorage.setItem(`vendetta.${coordinator}.endpoints`, JSON.stringify(coordinatorOf()));
    expect((await page()).readHere("held.m", "")).toBe("text");
  });

  it("remembers a listed computer the page starts on", async () => {
    const coordinator = (await hub("x")).placeHere()!.key;
    sessionStorage.setItem("server", "x");
    (await page()).writeHere("held.m", "text");
    localStorage.setItem(`vendetta.${coordinator}.endpoints`, JSON.stringify(coordinatorOf()));
    expect((await page()).readHere("held.m", "")).toBe("text");
  });

  it("forgets a server's stores in a browser that can't list them", async () => {
    await hub();
    localStorage.setItem("vendetta.over.held.m", '"text"');
    for (const key of ["over", "one"]) await opened(`vendetta-state.${key}`);
    Object.defineProperty(indexedDB, "databases", { configurable: true, value: undefined });
    await page();
    Reflect.deleteProperty(indexedDB, "databases");
    await vi.waitFor(async () => expect(await stores()).toEqual(["vendetta-state.one"]));
  });

  it("unpairs in a browser whose storage is full", async () => {
    await pair("wss://attic.example/v1", "attic-token");
    const attic = (await page()).placeHere()!.key;
    const servers = await hub();
    servers.writeHere("held.m", "text");
    localStorage.setItem(`vendetta.${attic}.held.m`, '"text"');
    const size = () => Object.entries(localStorage).reduce((sum, [name, value]) => sum + name.length + String(value).length, 0);
    const full = size();
    const set = Kept.prototype.setItem;
    // Not one byte more, and none anew while it is that full.
    vi.spyOn(Kept.prototype, "setItem").mockImplementation(function (this: Kept, name, value) {
      if (size() >= full) throw new DOMException("full", "QuotaExceededError");
      set.call(this, name, value);
    });
    try {
      servers.credentials.clear();
    } finally {
      vi.restoreAllMocks();
    }
    expect(names()).toEqual([`vendetta.${attic}.held.m`]);
    expect((await page()).places().map((place) => place.pairing.token)).toEqual(["attic-token"]);
  });

  it("keeps nothing more once its pairing ended, here or in another tab", async () => {
    const servers = await hub();
    const other = await page({ tab: true });
    servers.credentials.clear();
    // Before the other tab hears of it.
    other.writeHere("held.late", "text");
    expect(names()).toHaveLength(1);
    other.endHere();
    for (const tab of [servers, other]) {
      tab.writeHere("held.later", "text");
      tab.writeEntryHere("drafts", "root", "text");
    }
    expect(JSON.stringify(localStorage)).not.toMatch(/text/);
    // The same server, paired again, keeps its own as before.
    const again = await pair(HUB, "hub-token");
    again.writeHere("held.m", "text");
    expect((await page()).readHere("held.m", "")).toBe("text");
  });

  it("forgets, as it unpairs, the server Pair was pressed for", async () => {
    const servers = await hub();
    servers.pairNext({ url: "wss://other.example/v1", code: "CODE" });
    servers.credentials.clear();
    expect((await page()).nextPairing()).toBeUndefined();
  });
});
