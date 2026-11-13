// What the end-to-end specs split from app.spec.ts share: the mock's address, opening the app on fresh fixtures, and common locators.
import { type Page, expect } from "@playwright/test";

export const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

/** Opens the app on fresh fixtures; `delays` holds the mock's replies to those requests, as "<type>.<action>" or "launch". */
export async function open(page: Page, route = "#/", prefs: Record<string, string> = {}, delays: Record<string, number> = {}) {
  await fetch(`${MOCK}/reset`);
  for (const [request, ms] of Object.entries(delays)) await fetch(`${MOCK}/delay?request=${request}&ms=${ms}`);
  await page.goto("/");
  await page.evaluate((prefs) => {
    localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" }));
    for (const [k, v] of Object.entries(prefs)) localStorage.setItem(`muxscope.${k}`, v);
  }, prefs);
  await page.goto("/" + route);
  await page.reload();
  // A fresh load fetches every module from the dev server and connects: give it time on a busy machine.
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
}

export const row = (page: Page, title: string) => page.locator(".sidebar .row", { hasText: title });

/** An agent's window on the canvas, by its title. */
export const canvasWindow = (page: Page, title: string) => page.getByRole("main", { name: "Overview" }).getByRole("group", { name: title, exact: true });

/** The canvas with its windows showing their terminals instead of their chats. */
export const terminalView = { canvasMode: JSON.stringify("terminal") };

/** The running agent's tool calls in flight, as the server's next topic event lists them. */
export async function inFlight(topic: string, tools: { name: string; detail?: string; done?: boolean }[]) {
  const response = await fetch(`${MOCK}/tools?topic=${topic}&tools=${encodeURIComponent(JSON.stringify(tools))}`);
  expect(response.ok).toBe(true);
}

/** Holds the microphone long enough for a voice note, then lets go. */
export async function holdToRecord(page: Page, ms = 1200) {
  const mic = page.getByRole("button", { name: "Record a voice message" });
  const box = (await mic.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await expect(page.getByRole("status", { name: "Recording" })).toBeVisible();
  await page.waitForTimeout(ms);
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

/** Reloads the full state from the open chat's menu, as a snapshot. */
export async function refresh(page: Page) {
  await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Refresh" }).click();
  await expect(page.locator(".pull-up--pill")).toHaveText("Up to date");
}

/** An agent's alert falls due: live now, `age` ms after it was raised, or only in the next snapshot. */
export async function fireAlert(topic: string, text: string, options: { sound?: string; age?: number; quiet?: boolean } = {}) {
  const query = new URLSearchParams({ topic, text, sound: options.sound ?? "ping", age: String(options.age ?? 0) });
  if (options.quiet) query.set("quiet", "1");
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

/** Drags with the mouse from a point of the element (fractions of its box) by an offset, in steps. */
export async function dragBy(page: Page, target: ReturnType<Page["locator"]>, dx: number, dy: number, at = { x: 0.3, y: 0.5 }) {
  const box = (await target.boundingBox())!;
  const x = box.x + box.width * at.x;
  const y = box.y + box.height * at.y;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x + dx / 2, y + dy / 2, { steps: 4 });
  await page.mouse.move(x + dx, y + dy, { steps: 4 });
  await page.mouse.up();
}

/** The board with Checkout copy's window near the top left at half size, so a menu opened on it has room to show where it opened. */
export const nearTop = { canvasView: JSON.stringify({ x: 100, y: -178, zoom: 0.5 }) };

export const menuLayer = (page: Page) => page.locator(".menu-layer");

/** Waits for Chat view windows to take their chats' heights, which the board reads back once and lays out again. */
export const sized = (page: Page) => expect.poll(() => page.locator('[data-window="k-t4"]').evaluate((el) => parseFloat((el as HTMLElement).style.height))).toBeGreaterThan(24 * 16);

export const middle = (box: { x: number; y: number; width: number; height: number }) => ({ x: box.x + box.width / 2, y: box.y + box.height / 2 });

/** Checkout copy's window menu: its chat and a voice note first, then its chat's actions in their order. */
export const WINDOW_MENU = ["Open chat", "Voice note", "Interrupt", "Pin", "Mute", "Keep", "Make Ephemeral", "Mark as read", "Check status", "Usage & Context", "View terminal", "Voice mode", "Rename", "Change picture…", "Managers…", "Stop agent", "Delete agent and chat"];

/** A menu opened where the pointer was: pointer events come in whole pixels. */
export async function expectMenuAt(page: Page, at: { x: number; y: number }) {
  const layer = (await menuLayer(page).boundingBox())!;
  expect(Math.abs(layer.x - at.x)).toBeLessThanOrEqual(1);
  expect(Math.abs(layer.y - at.y)).toBeLessThanOrEqual(1);
}

/** Where the board is on screen: the offset of its origin. */
export const camera = (page: Page) =>
  page.locator(".canvas__board").evaluate((board) => {
    const m = /translate\(([-\d.]+)px, ([-\d.]+)px\)/.exec((board as HTMLElement).style.transform)!;
    return { x: Number(m[1]), y: Number(m[2]) };
  });

/** Waits for the board to have moved this far from where it was, to a pixel or so. */
export const movedBy = (page: Page, from: { x: number; y: number }, dx: number, dy: number) =>
  expect
    .poll(async () => {
      const now = await camera(page);
      return Math.max(Math.abs(now.x - from.x - dx), Math.abs(now.y - from.y - dy));
    })
    .toBeLessThanOrEqual(1.5);

/** The chat list's selection bar. */
export const selectionBar = (page: Page) => page.getByRole("toolbar", { name: "Selected agents" });

export const projectGroup = (page: Page, name: string) => page.locator(".sidebar").getByRole("region", { name, exact: true });

/** A chat's row by its exact title, not by a preview that mentions it. */
export const titled = (scope: ReturnType<typeof projectGroup>, title: string) => scope.locator(".row").filter({ has: scope.page().locator(".row__title", { hasText: new RegExp(`^${title}$`) }) });

/** The `create` arguments the mock took, in order. */
export async function launched(): Promise<Record<string, unknown>[]> {
  return (await fetch(`${MOCK}/launches`)).json();
}

export const projectRow = (page: Page, name: string) => page.locator(".sidebar .project-row").filter({ has: page.locator(".row__title", { hasText: new RegExp(`^${name.replace(".", "\\.")}$`) }) });

/** Waits for the board's camera to stop moving, as after a window is brought close to read. */
export async function settled(page: Page) {
  let last = "";
  await expect
    .poll(async () => {
      const now = await page.locator(".canvas__board").evaluate((board) => (board as HTMLElement).style.transform);
      const still = !!now && now === last;
      last = now;
      return still;
    }, { intervals: [150] })
    .toBe(true);
}

/** A point on the board's viewport with nothing on it: no window, frame header, note, or control. */
export async function emptySpot(page: Page): Promise<{ x: number; y: number }> {
  const spot = await page.locator(".canvas__viewport").evaluate((viewport) => {
    const r = viewport.getBoundingClientRect();
    for (let y = r.top + 30; y < r.bottom - 90; y += 23) {
      for (let x = r.left + 20; x < r.right - 20; x += 31) {
        const hit = document.elementFromPoint(x, y);
        if (hit && viewport.contains(hit) && !hit.closest("[data-window], [data-handle], .canvas__overlay, .canvas-note, .canvas-label, button, a")) return { x, y };
      }
    }
    return undefined;
  });
  expect(spot).toBeTruthy();
  return spot!;
}

/** The new chat screen. */
export const newChatScreen = (page: Page) => page.getByRole("dialog", { name: "New chat" });

/**
 * On the open new chat screen: picks a provider and a project when named, types the
 * first message (a manager's request), and starts it.
 */
export async function startNewChat(page: Page, { project, provider, text = "Hello" }: { project?: string; provider?: string; text?: string } = {}) {
  const screen = newChatScreen(page);
  await expect(screen).toBeVisible();
  if (provider) {
    await screen.getByRole("button", { name: /^Provider: / }).click();
    await page.getByRole("menuitemradio", { name: provider, exact: true }).click();
  }
  if (project) {
    await screen.getByRole("button", { name: /^Project: / }).click();
    const find = screen.getByRole("textbox", { name: "Find a project" });
    if (await find.count()) await find.fill(project);
    await screen.getByRole("option", { name: new RegExp(`^${project.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`) }).first().click();
  }
  await screen.getByRole("textbox", { name: /^(First message|Request)$/ }).fill(text);
  await screen.getByRole("button", { name: /^Start in / }).click();
}
