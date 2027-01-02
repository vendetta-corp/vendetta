// public/sw.js as the build leaves it, run on stand-ins for the browser's caches and network.
import { readFileSync } from "node:fs";
import { beforeEach, describe, expect, it, vi } from "vitest";

const SITE = "https://web.example/";
const page = (script: string) => `<script type="module" src="./assets/${script}"></script>`;

/** The browser's caches: what each name holds, in the order they were made. */
class Kept {
  sets = new Map<string, Map<string, string>>();
  async open(name: string) {
    if (!this.sets.has(name)) this.sets.set(name, new Map());
    const files = this.sets.get(name)!;
    const urlOf = (request: Request | URL | string) => (request instanceof Request ? request.url : String(request));
    return {
      addAll: async (requests: Request[]) => {
        const answers = await Promise.all(requests.map(async (r) => [r.url, await answered(r)] as const));
        if (answers.some(([, answer]) => !answer.ok)) throw new TypeError("a file did not come");
        for (const [url, answer] of answers) files.set(url, await answer.text());
      },
      put: async (request: Request | string, answer: Response) => void files.set(urlOf(request), await answer.text()),
      match: async (request: Request | URL | string) => (files.has(urlOf(request)) ? new Response(files.get(urlOf(request))) : undefined),
      keys: async () => [...files.keys()].map((url) => new Request(url)),
      delete: async (request: Request) => files.delete(request.url),
    };
  }
  keys = async () => [...this.sets.keys()];
  delete = async (name: string) => this.sets.delete(name);
  match = async (url: string) => {
    for (const files of this.sets.values()) if (files.has(url)) return new Response(files.get(url));
    return undefined;
  };
}

let caches: Kept;
/** What the server has, by name; undefined while it is off, "hangs" for one that never answers. */
let server: Record<string, string> | "hangs" | undefined;
let asked: string[];

async function answered(request: Request): Promise<Response> {
  const name = request.url.slice(SITE.length).split("?")[0];
  asked.push(name);
  if (server === undefined) throw new TypeError("no connection");
  if (server === "hangs") return new Promise(() => {});
  return name in server ? new Response(server[name]) : new Response("", { status: 404 });
}

/** One build's worker. */
function worker(build: string) {
  const source = readFileSync("public/sw.js", "utf8")
    .replace('const BUILD = "";', `const BUILD = "${build}";`)
    .replace("const APP = [];", `const APP = ["./", "assets/app-${build}.js"];`)
    .replace("const LATER = [];", `const LATER = ["assets/voice-${build}.wasm"];`);
  let windows: unknown[] = [];
  const shown: string[] = [];
  const handlers: Record<string, (event: unknown) => void> = {};
  const self = {
    location: { href: `${SITE}sw.js` },
    skipWaiting: vi.fn(),
    clients: { claim: vi.fn(async () => {}), matchAll: async (): Promise<unknown[]> => windows },
    registration: { scope: SITE, showNotification: async (title: string) => void shown.push(title) },
    navigator: {},
    addEventListener: (type: string, handler: (event: unknown) => void) => void (handlers[type] = handler),
  };
  new Function("self", "caches", "fetch", source)(self, caches, answered);
  const run = async (type: string, event: object = {}) => {
    const waits: Promise<unknown>[] = [];
    handlers[type]({ ...event, waitUntil: (wait: Promise<unknown>) => waits.push(wait) });
    await Promise.all(waits);
  };
  return {
    shown,
    /** A page handing over a notice and a push bringing one, each as it comes: no wait in between. */
    notices: async (...from: ["page" | "push", Record<string, unknown>][]) => {
      await Promise.all(from.map(([by, notice]) => (by === "push" ? run("push", { data: { json: () => notice } }) : run("message", { data: { type: "vendetta-notice", notice } }))));
      return shown;
    },
    /** The notices shown for a push while `open` are the pages. */
    push: async (open: unknown[]) => {
      windows = open;
      await run("push", { data: { json: () => ({ title: "Done", topic: "t1" }) } });
      return shown;
    },
    click: async (open: unknown[]) => {
      windows = open;
      await run("notificationclick", { notification: { close() {}, data: { topic: "t1", fleetKey: null } } });
    },
    install: async () => {
      await run("install");
      await run("activate");
    },
    /** The worker's answer, or undefined where it leaves the request to the browser. */
    open: async (name: string, mode = "cors") => {
      let answer: Promise<Response> | undefined;
      const request = new Request(SITE + name);
      Object.defineProperty(request, "mode", { value: mode });
      handlers.fetch({ request, respondWith: (given: Promise<Response>) => (answer = given) });
      return answer && (await answer).text();
    },
  };
}

const build = (name: string) => ({ "": page(`app-${name}.js`), [`assets/app-${name}.js`]: `script ${name}`, [`assets/voice-${name}.wasm`]: `voice ${name}` });

beforeEach(() => {
  caches = new Kept();
  server = build("a");
  asked = [];
});

describe("a push", () => {
  /** A focused page that says it shows the push itself, or not, or nothing. */
  const client = (answer?: boolean) => ({
    focused: true,
    visibilityState: "visible",
    postMessage: vi.fn((_: unknown, ports?: MessagePort[]) => void (answer !== undefined && ports?.[0].postMessage(answer))),
    focus: vi.fn(async () => {}),
  });

  it("asks the page in front whether it shows it, not which tab a click opens", async () => {
    const page = client(true);
    await worker("a").push([page]);
    expect(page.postMessage.mock.calls[0][0]).not.toHaveProperty("click");
  });

  it("is left to the page in front only where that one shows it", async () => {
    for (const [answers, notices] of [[[true], 0], [[false], 1], [[undefined], 1], [[], 1]] as const) {
      const shown = await worker("a").push(answers.map(client));
      expect(shown, JSON.stringify(answers)).toHaveLength(notices);
    }
  });

  it("opens, clicked, in a tab of its server before one on another", async () => {
    const [other, own] = [client(false), { ...client(true), focused: false }];
    await worker("a").click([other, own]);
    expect(own.postMessage.mock.calls[0][0]).toMatchObject({ type: "vendetta-shows", click: true });
    expect(own.focus).toHaveBeenCalled();
    expect(other.focus).not.toHaveBeenCalled();
    const alone = client(false);
    await worker("a").click([alone]);
    expect(alone.postMessage).toHaveBeenLastCalledWith({ type: "vendetta-open", topic: "t1", fleetKey: null, message: null });
  });
});

describe("a message's notice", () => {
  const said = (message: string) => ({ title: `Said ${message}`, topic: "t1", message });

  it("shows once, whoever brings it and however close together, also to a worker started again", async () => {
    const a = worker("a");
    expect(await a.notices(["page", said("1")], ["page", said("1")], ["push", said("1")], ["page", said("2")])).toEqual(["Said 1", "Said 2"]);
    expect(await worker("a").notices(["push", said("2")], ["page", said("1")], ["page", said("3")])).toEqual(["Said 3"]);
  });

  it("shows, and a push's too, where the store of what was shown fails", async () => {
    const working = caches.open.bind(caches);
    const full = () => Promise.reject(new Error("QuotaExceededError"));
    for (const broken of ["open", "match", "put", "keys"]) {
      caches.open = broken === "open" ? full : async (name) => ({ ...(await working(name)), [broken]: full });
      expect(await worker("a").notices(["push", said(`${broken}-1`)], ["page", said(`${broken}-2`)]), broken).toEqual([`Said ${broken}-1`, `Said ${broken}-2`]);
    }
  });

  it("remembers the latest messages only", async () => {
    const a = worker("a");
    for (let id = 0; id < 202; id++) await a.notices(["page", said(String(id))]);
    expect(caches.sets.get("shown")!.size).toBe(200);
  });
});

describe("the kept copy of the app", () => {
  it("opens while the server is off or never answers, and is asked for no file it keeps", async () => {
    const a = worker("a");
    await a.install();
    expect(await a.open("?pair=x", "navigate")).toBe(page("app-a.js"));
    server = undefined;
    asked = [];
    expect(await a.open("", "navigate")).toBe(page("app-a.js"));
    expect(await a.open("assets/app-a.js")).toBe("script a");
    expect(asked).toEqual([""]);
    vi.useFakeTimers();
    server = "hangs";
    const opened = a.open("", "navigate");
    await vi.advanceTimersByTimeAsync(3000);
    expect(await opened).toBe(page("app-a.js"));
    vi.useRealTimers();
    // A proxy whose server is off answers with an error page.
    server = {};
    expect(await a.open("", "navigate")).toBe(page("app-a.js"));
  });

  it("keeps a voice file once it was used", async () => {
    const a = worker("a");
    await a.install();
    expect(asked).not.toContain("assets/voice-a.wasm");
    expect(await a.open("assets/voice-a.wasm")).toBe("voice a");
    server = undefined;
    expect(await a.open("assets/voice-a.wasm")).toBe("voice a");
  });

  it("changes as one set, an open page's files staying until the next", async () => {
    await worker("a").install();
    await worker("a").open("assets/voice-a.wasm");
    server = build("b");
    const b = worker("b");
    await b.install();
    server = undefined;
    expect(await b.open("", "navigate")).toBe(page("app-b.js"));
    expect(await b.open("assets/app-b.js")).toBe("script b");
    expect(await b.open("assets/app-a.js")).toBe("script a");
    expect([...caches.sets.get("voice")!.keys()]).toEqual([]);
    server = build("c");
    await worker("c").install();
    expect([...caches.sets.keys()].filter((name) => name.startsWith("app-"))).toEqual(["app-b", "app-c"]);
  });

  it("is never half of one build and half of another", async () => {
    await worker("a").install();
    // The server changed again after it sent b's worker: b's script is there, the page is c's.
    server = { ...build("b"), ...build("c") };
    await expect(worker("b").install()).rejects.toThrow();
    server = build("c");
    await expect(worker("b").install()).rejects.toThrow();
    server = undefined;
    expect(await worker("a").open("", "navigate")).toBe(page("app-a.js"));
  });

  it("keeps the last whole set through updates that fail or are cut short", async () => {
    await worker("a").install();
    // b's page is there, its script is not; of c only the set was made.
    server = { "": page("app-b.js") };
    await expect(worker("b").install()).rejects.toThrow();
    expect([...caches.sets.keys()]).not.toContain("app-b");
    await caches.open("app-c");
    server = build("d");
    const d = worker("d");
    await d.install();
    expect([...caches.sets.keys()].filter((name) => name.startsWith("app-"))).toEqual(["app-a", "app-d"]);
    server = undefined;
    // The page still open is a's.
    expect(await d.open("assets/app-a.js")).toBe("script a");
  });

  it("holds only that address's files", async () => {
    const a = worker("a");
    await a.install();
    expect(await a.open("elsewhere", "navigate")).toBeUndefined();
    expect(await a.open("sw.js")).toBeUndefined();
  });
});
