// What the end-to-end specs split from app.spec.ts share: the mock's address, opening the app on fresh fixtures, and common locators.
import { type Locator, type Page, expect } from "@playwright/test";

// Every spec takes `test` from here: with E2E_IMPACT=1 it records what each test ran (e2e/impact.ts).
import { test } from "./impact";
export { test };

export const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

/** Opens the app on fresh fixtures; `delays` holds the mock's replies to those requests, as "<type>.<action>" or "launch". */
export async function open(page: Page, route = "#/", prefs: Record<string, string> = {}, delays: Record<string, number> = {}) {
  await fetch(`${MOCK}/reset`);
  // E2E_THROTTLE=6 slows the page's CPU that many times, as a busy host does: how load flakes show up.
  if (process.env.E2E_THROTTLE) await (await page.context().newCDPSession(page)).send("Emulation.setCPUThrottlingRate", { rate: Number(process.env.E2E_THROTTLE) });
  for (const [request, ms] of Object.entries(delays)) await fetch(`${MOCK}/delay?request=${request}&ms=${ms}`);
  await page.goto("/");
  await page.evaluate((prefs) => {
    localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }]));
    // The tests of the project tree start there; By state, the default, is a pref away (`listBy`).
    localStorage.setItem("vendetta.listBy", JSON.stringify("project"));
    // The follow-the-screen project tree is set where a spec tests it.
    for (const [k, v] of Object.entries({ followProjects: "false", ...prefs })) localStorage.setItem(`vendetta.${k}`, v);
  }, prefs);
  await page.goto("/" + route);
  await page.reload();
  await online(page);
  // A chat opens on its newest messages and lays out the rest of its first page after.
  await expect(page.locator(".chat__scroll[data-growing]")).toHaveCount(0);
}

/** How long a page's link may take to come online: a fresh load fetches every module from the
 * dev server and connects, which a busy host slows. VENDETTA_TEST_LINK_MS sets it. */
export const LINK_MS = Number(process.env.VENDETTA_TEST_LINK_MS) || 30_000;

/** The app's link is up, after a load or a reconnect. The wait adds its bound to the test's
 * limit, so a slow load never takes the time the test's own steps have. */
export async function online(page: Page) {
  const info = test.info();
  if (info.timeout > 0) info.setTimeout(info.timeout + LINK_MS);
  await expect(page.locator('[data-link="online"]')).toBeAttached({ timeout: LINK_MS });
}

/**
 * The page has handled what came before and drawn it: two animation frames on, with its
 * finite animations (a fade, a slide) finished. What a test waits on before it looks for
 * something that must not have happened, or before a screenshot.
 */
export async function settled(page: Page) {
  await page.evaluate(async () => {
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    await Promise.allSettled(document.getAnimations().filter((a) => a.effect?.getComputedTiming().iterations !== Infinity).map((a) => a.finished));
  });
}

/**
 * A page in `within` is shown and takes clicks. Until the page is drawn and says how tall it is,
 * a cover over its frame takes them, though the button inside looks clickable from the page's
 * own document.
 */
export async function pageShown(within: Locator) {
  await expect(within.locator("iframe")).toHaveCount(1);
  await expect(within.locator(".page-frame__loading")).toHaveCount(0);
}

/** `count` of the page's animation frames go by: a finger's moves land one a frame, as a hand's do. */
export async function frames(page: Page, count = 1) {
  await page.evaluate(async (count) => {
    for (let i = 0; i < count; i++) await new Promise((done) => requestAnimationFrame(done));
  }, count);
}

/** Waits until `read` gives the same value twice, 200 ms apart: what the page asked for as it opened has all gone. */
export async function steady(read: () => number | Promise<number>) {
  let last = Number.NaN;
  await expect.poll(async () => {
    const now = await read();
    const same = now === last;
    last = now;
    return same;
  }, { intervals: [200] }).toBe(true);
}

/** The open chat has stopped moving: its photos loaded, its height and place the same 100 ms apart. */
export async function chatAtRest(page: Page) {
  await page.waitForFunction(() => {
    const el = document.querySelector<HTMLElement>(".chat__scroll");
    if (!el || el.hasAttribute("data-growing") || [...el.querySelectorAll("img")].some((img) => !img.complete)) return false;
    const w = window as unknown as { chatSize?: string };
    const size = `${el.scrollHeight}:${el.scrollTop}`;
    const same = w.chatSize === size;
    w.chatSize = size;
    return same;
  }, null, { polling: 100 });
}

/** Whether a press lands on a control `reach` pixels to the left, right, top and bottom of its middle, drawn that large or not. */
export const pressed = (control: Locator, reach: number) =>
  control.evaluate((el, reach) => {
    const box = el.getBoundingClientRect();
    const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
    return [[-reach, 0], [reach, 0], [0, -reach], [0, reach]].map(([dx, dy]) => el.contains(document.elementFromPoint(x + dx, y + dy)));
  }, reach);
/** All four of `pressed`'s. */
export const ALL_AROUND = [true, true, true, true];

/** A sidebar row by its title, never by a preview that names another chat. */
export const row = (page: Page, title: string) =>
  page.locator(".sidebar .row", { has: page.locator(".row__title", { hasText: new RegExp(`^\\s*${title.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*$`) }) });

/** The running agent's tool calls in flight, as the server's next topic event lists them. */
export async function inFlight(topic: string, tools: { name: string; detail?: string; done?: boolean }[]) {
  const response = await fetch(`${MOCK}/tools?topic=${topic}&tools=${encodeURIComponent(JSON.stringify(tools))}`);
  expect(response.ok).toBe(true);
}

/** Holds the microphone until the recording's clock reads at least `ms` (whole seconds, up; a voice note needs one), then lets go. */
export async function holdToRecord(page: Page, ms = 1200) {
  const seconds = Math.max(1, Math.ceil(ms / 1000));
  const mic = page.getByRole("button", { name: "Record a voice message" });
  const box = (await mic.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  // Starting the recorder (microphone, MediaRecorder) is slow on a loaded host.
  const recording = page.getByRole("status", { name: "Recording" });
  await expect(recording).toBeVisible({ timeout: 30_000 });
  await expect(recording.locator(".recording__time")).toHaveText(`0:${String(seconds).padStart(2, "0")}`);
  await page.mouse.up();
}

/** Records the tones Web Audio starts, by frequency, and lets a test hide the tab and see notifications. */
export async function watchAlerts(page: Page) {
  await page.addInitScript(() => {
    const seen = { tones: [] as number[], notes: [] as { title: string; body?: string }[], hidden: false };
    (window as unknown as { seen: typeof seen }).seen = seen;
    const start = OscillatorNode.prototype.start;
    OscillatorNode.prototype.start = function (when?: number) {
      seen.tones.push(Math.round(this.frequency.value));
      return start.call(this, when);
    };
    Object.defineProperty(document, "visibilityState", { get: () => (seen.hidden ? "hidden" : "visible") });
    class FakeNotification {
      static permission = "granted";
      static requestPermission = async () => "granted";
      onclick: (() => void) | null = null;
      constructor(title: string, options?: { body?: string }) {
        seen.notes.push({ title, body: options?.body });
      }
      close() {}
    }
    (window as unknown as { Notification: unknown }).Notification = FakeNotification;
  });
  type Seen = { tones: number[]; notes: { title: string; body?: string }[] };
  return {
    seen: () => page.evaluate(() => (window as unknown as { seen: Seen }).seen),
    clear: () => page.evaluate(() => ((window as unknown as { seen: Seen }).seen.tones.length = 0)),
    hide: (hidden: boolean) => page.evaluate((value) => ((window as unknown as { seen: { hidden: boolean } }).seen.hidden = value), hidden),
  };
}

/** The title of the open chat, `name`'s where several are: the button that opens the chat's menu. */
export const chatTitle = (page: Page, name?: string) => page.getByRole("main", name === undefined ? {} : { name }).locator(".chat__about");

/** Reloads the full state from the open chat's menu, as a snapshot. */
export async function refresh(page: Page) {
  // Its "Up to date" shows for a moment once the snapshot is in: watched for from before
  // the click, so a busy host's slow refresh and late look still see it.
  await page.evaluate(() => {
    const w = window as unknown as { pills: string[] };
    w.pills = [];
    const observer = new MutationObserver(() => {
      for (const pill of document.querySelectorAll(".pull-up--pill")) w.pills.push(pill.textContent ?? "");
    });
    observer.observe(document.body, { subtree: true, childList: true, characterData: true });
  });
  await chatTitle(page).click();
  await page.getByRole("menuitem", { name: "Refresh" }).click();
  await expect.poll(() => page.evaluate(() => (window as unknown as { pills: string[] }).pills), { timeout: 20_000 }).toContain("Up to date");
}

/** An agent's alert falls due (`topic` "" in the root chat, from `origin`): live now, `age` ms after it was raised, or only in the next snapshot. */
export async function fireAlert(topic: string, text: string, options: { sound?: string; age?: number; quiet?: boolean; origin?: { kind: string; name: string } } = {}) {
  const query = new URLSearchParams({ topic, text, sound: options.sound ?? "ping", age: String(options.age ?? 0) });
  if (options.quiet) query.set("quiet", "1");
  if (options.origin) query.set("origin_kind", options.origin.kind), query.set("origin_name", options.origin.name);
  expect((await fetch(`${MOCK}/alert?${query}`)).ok).toBe(true);
}

/** The number in the page's title, the unread total of unmuted chats. */
export async function titleCount(page: Page): Promise<number> {
  return Number(/^\((\d+)\)/.exec(await page.title())?.[1] ?? 0);
}

/** Records the frames of the given types that the page sends. */
export function sentFrames(page: Page, types: string[]) {
  const frames: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (types.includes(frame.type)) frames.push(frame);
      } catch {}
    }),
  );
  return frames;
}

/** The arguments of each `agents` request of this action the page sends. */
export function agentsSent(page: Page, action: string): Record<string, any>[] {
  const sent: Record<string, any>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "agents" && frame.action === action) sent.push(frame.args ?? {});
      } catch {}
    }),
  );
  return sent;
}

/** The chat list's selection bar. */
export const selectionBar = (page: Page) => page.getByRole("toolbar", { name: "Selected agents" });

export const projectGroup = (page: Page, name: string) => page.locator(".sidebar").getByRole("region", { name, exact: true });

/** A chat's row by its exact title, not by a preview that mentions it. */
export const titled = (scope: ReturnType<typeof projectGroup>, title: string) => scope.locator(".row").filter({ has: scope.page().locator(".row__title", { hasText: new RegExp(`^${title}$`) }) });

/** The `create` arguments the mock took, in order. */
export async function launched(): Promise<Record<string, unknown>[]> {
  return (await fetch(`${MOCK}/launches`)).json();
}

/** The new chat screen. */
export const newChatScreen = (page: Page) => page.getByRole("dialog", { name: /^New (agent|manager)$/ });

/**
 * On the open new chat screen: picks a provider and a project when named, types the
 * first message (a manager's request), and starts it.
 */
export async function startNewChat(page: Page, { project, provider, text = "Hello" }: { project?: string; provider?: string; text?: string } = {}) {
  const screen = newChatScreen(page);
  await expect(screen).toBeVisible();
  if (provider) {
    await screen.getByRole("button", { name: /^Harness: / }).click();
    await page.getByRole("menuitemradio", { name: provider, exact: true }).click();
  }
  if (project) {
    await screen.getByRole("button", { name: /^Project: / }).click();
    const find = screen.getByRole("textbox", { name: "Find a project" });
    if (await find.count()) await find.fill(project);
    await screen.getByRole("option", { name: new RegExp(`^${project.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`) }).first().click();
  }
  await screen.getByRole("textbox", { name: /^(First message|Request)$/ }).fill(text);
  await screen.getByRole("button", { name: /^Start the (agent|manager) in / }).click();
}

/**
 * Records, from before the page loads and across navigations, the text of each
 * element matching `selectors` as it appears: a highlight or toast that lasts a
 * moment is seen even when the page shows it before a slow test looks.
 */
export async function recordShown(page: Page, selectors: string[]) {
  await page.addInitScript((selectors: string[]) => {
    const shown: Record<string, string[]> = Object.fromEntries(selectors.map((s) => [s, []]));
    (window as unknown as { shown: typeof shown }).shown = shown;
    const look = (node: Node) => {
      if (!(node instanceof Element)) return;
      for (const selector of selectors) {
        for (const el of [node, ...node.querySelectorAll(selector)]) {
          if (el.matches(selector)) shown[selector].push((el as HTMLElement).innerText || el.textContent || "");
        }
      }
    };
    new MutationObserver((changes) => {
      for (const change of changes) {
        if (change.type === "attributes") look(change.target);
        else change.addedNodes.forEach(look);
      }
    }).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: ["class"] });
  }, selectors);
}

/** What `recordShown` saw of `selector` on the current page. */
export async function shown(page: Page, selector: string): Promise<string[]> {
  return page.evaluate((selector) => (window as unknown as { shown?: Record<string, string[]> }).shown?.[selector] ?? [], selector);
}

/** A mock project's record id, which `agents create` names it by (mock/projects.ts). */
export const recordId = (name: string): string => `git:https://forge.example/me/${name}`;

/** How the app writes a key where the tests run: a Mac has its own signs. */
export const keyShown = (elsewhere: string, mac: string) => (process.platform === "darwin" ? mac : elsewhere);

/** Runs an action from the palette: Ctrl+K (⌘K on a Mac), `>` and the action's name, then its row. */
export async function action(page: Page, name: string) {
  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByRole("dialog", { name: "Search" });
  await palette.getByRole("combobox").fill(`>${name}`);
  await palette.getByRole("option", { name: new RegExp(`^${name}`, "i") }).first().click();
  await expect(palette).toHaveCount(0);
}

/** Shows History in the chat list, and back to the chats. */
export const showHistory = (page: Page) => action(page, "History");
export const showChats = (page: Page) => page.locator(".list-head").getByRole("button", { name: "Back to chats" }).click();

/** Opens the new agent flow from the chat list's header, else, with a screen over the list, the palette's action. */
export async function newAgent(page: Page) {
  const compose = page.locator(".list-head").getByRole("button", { name: "New agent" });
  if (await compose.isVisible()) await compose.click();
  else await action(page, "New agent");
}

/** Opens Command mode from the palette. */
export const commandMode = (page: Page) => action(page, "Command mode");

/** A screen's button in the sidebar's foot. */
export const screenButton = (page: Page, name: string | RegExp) => page.getByRole("navigation", { name: "Screens" }).getByRole("button", { name });

/** Opens the palette on `>name` and returns the action's option, to read its status or click it. */
export async function actionOption(page: Page, name: string) {
  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByRole("dialog", { name: "Search" });
  await palette.getByRole("combobox").fill(`>${name}`);
  return palette.getByRole("option", { name: new RegExp(`^${name}`, "i") }).first();
}

/** Each line of code that says something: how many rows its first word takes, how far below the line's top it starts, how much
    of the line's width stands before it, and how far the line runs past its own box. */
export function codeLines(lines: Locator) {
  return lines.evaluateAll((all) =>
    all.flatMap((line) => {
      const said = [...line.childNodes].find((node) => node.nodeType === Node.TEXT_NODE && node.textContent!.trim());
      if (!said) return [];
      const range = document.createRange();
      range.setStart(said, 0);
      range.setEnd(said, /^\S+/.exec(said.textContent!)![0].length);
      const word = [...range.getClientRects()].filter((rect) => rect.width > 0);
      const box = line.getBoundingClientRect();
      const row = word[0].height;
      return [{ rows: word.length, below: Math.round((word[0].top - box.top) / row), before: (word[0].left - box.left) / box.width, past: line.scrollWidth - line.clientWidth }];
    }),
  );
}
