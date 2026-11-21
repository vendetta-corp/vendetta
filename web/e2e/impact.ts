// The specs' `test`. With E2E_IMPACT=1 it records, for each test, which source files its Chrome
// pages loaded and which of their functions ran (V8 coverage), and which mock functions answered it
// (mock/impact.ts), into E2E_IMPACT_DIR; scripts/impact.ts folds them into e2e/impact.jsonl.
import { test as base, type Browser, type BrowserContext, type CDPSession, type Page } from "@playwright/test";
import { mkdirSync, writeFileSync } from "node:fs";

const ON = !!process.env.E2E_IMPACT;
const DIR = process.env.E2E_IMPACT_DIR ?? "test-results/impact";
const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

/** The repository path of a URL the dev server served, or null for what is not ours (deps, vite's client). */
function repoPath(url: string): string | null {
  let path: string;
  try {
    path = decodeURIComponent(new URL(url).pathname);
  } catch {
    return null;
  }
  if (path.startsWith("/@fs/")) {
    const at = path.indexOf("/web/");
    if (at < 0) return null;
    path = path.slice(at + "/web".length);
  }
  if (!/^\/(src|mock)\//.test(path)) return null;
  return "web" + path;
}

/** file -> the 1-based lines, in the source as committed, where each function that ran begins (0: the module loaded). */
type Ran = Record<string, number[]>;

type Fn = { ranges: { startOffset: number; count: number }[] };
type Script = { url: string; functions: Fn[] };

// What the dev server sent for each module, to read its source map: the same bytes for the same URL.
const sent = new Map<string, Promise<string>>();
const sourceOf = (url: string) => {
  if (!sent.has(url)) sent.set(url, fetch(url).then((r) => r.text()).catch(() => ""));
  return sent.get(url)!;
};

class Tracker {
  ran: Record<string, Set<number>> = {};
  pages = new Map<Page, CDPSession>();

  /** Function call counts alone (`detailed: false`): block coverage would slow every page down by a third. */
  async watch(page: Page) {
    if (this.pages.has(page)) return;
    const session = await page.context().newCDPSession(page);
    this.pages.set(page, session);
    await session.send("Profiler.enable");
    await session.send("Profiler.startPreciseCoverage", { callCount: true, detailed: false });
    // A navigation drops the old document's scripts: what they ran is taken first.
    page.on("framenavigated", (frame) => {
      if (frame === page.mainFrame()) void this.collect(session).catch(() => {});
    });
  }

  /** Takes the counts so far, which resets them. */
  async collect(session: CDPSession) {
    const { result } = (await session.send("Profiler.takePreciseCoverage")) as unknown as { result: Script[] };
    for (const script of result) {
      const file = repoPath(script.url);
      if (!file) continue;
      const lines = (this.ran[file] ??= new Set([0]));
      // The first function is the module's own body, run on load.
      const ran = script.functions.filter((fn, i) => i > 0 && fn.ranges[0]?.count > 0);
      if (!ran.length) continue;
      const map = lineMap(await sourceOf(script.url));
      for (const fn of ran) {
        const line = map(fn.ranges[0].startOffset);
        if (line) lines.add(line);
      }
    }
  }

  async take(page: Page) {
    const session = this.pages.get(page);
    if (!session) return;
    this.pages.delete(page);
    if (page.isClosed()) return;
    try {
      await this.collect(session);
      await session.detach();
    } catch {
      // A page the test closed or crashed: what it had is lost, and the spec's other tests still count.
    }
  }

  result(): Ran {
    return Object.fromEntries(Object.entries(this.ran).map(([file, lines]) => [file, [...lines].sort((a, b) => a - b)]));
  }
}

const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/** From an offset in what the dev server sent to the line of the source it came from, by its inline source map;
 * null for code the transform added. */
export function lineMap(code: string): (offset: number) => number | null {
  const inline = /\/\/# sourceMappingURL=data:application\/json;(?:charset=utf-8;)?base64,([A-Za-z0-9+/=]+)\s*$/.exec(code);
  if (!inline) return () => null;
  const mappings: string = JSON.parse(Buffer.from(inline[1], "base64").toString("utf8")).mappings ?? "";
  // Per generated line, [column, original line] pairs in column order.
  const lines: [number, number][][] = [];
  let source = 0, origLine = 0, origCol = 0;
  for (const row of mappings.split(";")) {
    const segments: [number, number][] = [];
    let col = 0;
    for (const segment of row.split(",")) {
      if (!segment) continue;
      const values: number[] = [];
      let value = 0, shift = 0;
      for (const ch of segment) {
        const digit = B64.indexOf(ch);
        value += (digit & 31) << shift;
        if (digit & 32) shift += 5;
        else {
          values.push(value & 1 ? -(value >>> 1) : value >>> 1);
          value = shift = 0;
        }
      }
      col += values[0];
      if (values.length >= 4) {
        source += values[1];
        origLine += values[2];
        origCol += values[3];
        if (source === 0) segments.push([col, origLine + 1]);
      }
    }
    lines.push(segments);
  }
  const starts = [0];
  for (let i = 0; i < code.length; i++) if (code.charCodeAt(i) === 10) starts.push(i + 1);
  return (offset) => {
    let lo = 0, hi = starts.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (starts[mid] <= offset) lo = mid;
      else hi = mid - 1;
    }
    const col = offset - starts[lo];
    let found: number | null = null;
    for (const [c, line] of lines[lo] ?? []) {
      if (c > col) break;
      found = line;
    }
    return found ?? lines[lo]?.[0]?.[1] ?? null;
  };
}

function hookContext(context: BrowserContext, tracker: Tracker) {
  const newPage = context.newPage.bind(context);
  context.newPage = async () => {
    const page = await newPage();
    await tracker.watch(page);
    return page;
  };
  const close = context.close.bind(context);
  context.close = async (options) => {
    for (const page of context.pages()) await tracker.take(page);
    return close(options);
  };
}

function hookBrowser(browser: Browser, tracker: Tracker) {
  const newContext = browser.newContext.bind(browser);
  browser.newContext = async (options) => {
    const context = await newContext(options);
    hookContext(context, tracker);
    return context;
  };
  const newPage = browser.newPage.bind(browser);
  browser.newPage = async (options) => {
    const page = await newPage(options);
    await tracker.watch(page);
    const close = page.close.bind(page);
    page.close = async (opts) => {
      await tracker.take(page);
      return close(opts);
    };
    return page;
  };
  return () => {
    browser.newContext = newContext;
    browser.newPage = newPage;
  };
}

/** The mock functions that ran since the last call. */
async function mockHits(): Promise<string[]> {
  try {
    const response = await fetch(`${MOCK}/impact`);
    return response.ok ? await response.json() : [];
  } catch {
    return [];
  }
}

type Worker = { last: string | null };

export const test = base.extend<{ impact: Tracker | null }, { impactWorker: Worker }>({
  // Mock hits since the previous test began are that test's: a timer it set may fire after it ends.
  impactWorker: [
    async ({}, use) => {
      const worker: Worker = { last: null };
      await use(worker);
      if (ON && worker.last) writeFileSync(`${worker.last}.mock.json`, JSON.stringify(await mockHits()));
    },
    { scope: "worker", auto: true },
  ],
  impact: [
    async ({ browser, browserName, impactWorker }, use, testInfo) => {
      if (!ON) return use(null);
      mkdirSync(DIR, { recursive: true });
      const hits = await mockHits();
      if (impactWorker.last) writeFileSync(`${impactWorker.last}.mock.json`, JSON.stringify(hits));
      const name = `${DIR}/${testInfo.project.name}-${testInfo.testId}`;
      impactWorker.last = browserName === "chromium" ? name : null;
      const tracker = new Tracker();
      const unhook = browserName === "chromium" ? hookBrowser(browser, tracker) : () => {};
      await use(tracker);
      unhook();
      for (const page of [...tracker.pages.keys()]) await tracker.take(page);
      const spec = testInfo.file.slice(testInfo.file.lastIndexOf("/e2e/") + 1);
      writeFileSync(`${name}.json`, JSON.stringify({
        spec, title: testInfo.titlePath.slice(1).join(" › "), project: testInfo.project.name,
        status: testInfo.status, ms: testInfo.duration, ran: tracker.result(),
      }));
    },
    { auto: true },
  ],
  // The test's own page is watched before it first navigates.
  page: async ({ page, impact }, use) => {
    if (impact && page.context().browser()?.browserType().name() === "chromium") {
      hookContext(page.context(), impact);
      await impact.watch(page);
    }
    await use(page);
    if (impact) await impact.take(page);
  },
});
