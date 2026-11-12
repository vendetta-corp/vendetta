// The web client against the mock endpoint: the canvas's windows, layout, frames, and side panel.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open, canvasWindow, terminalView, agentsSent, dragBy, nearTop, sized, middle, WINDOW_MENU, expectMenuAt, camera, movedBy } from "./helpers";

test("windows show their chats by default, as the chat shows them, and never read terminal screens", async ({ page }) => {
  const reads = agentsSent(page, "screens");
  await open(page);
  await expect(page.getByRole("radio", { name: "Chat", exact: true })).toHaveAttribute("aria-checked", "true");
  // A running agent: the owner's newest message, the agent's newest thinking, and its working line with the call in flight.
  const parity = canvasWindow(page, "Web client parity");
  await expect(parity.locator(".glance .message--owner")).toContainText("Looks good. Keep going and show me the chat first.");
  const now = parity.locator(".glance .message--agent");
  await expect(now.locator(".thinking")).toContainText("The recorder already keeps the selected row");
  await expect(parity.locator(".glance .working__label")).toHaveText("Working");
  await expect(parity.locator(".glance .working__tool")).toContainText("Bash");
  // A finished reply under the owner's voice note.
  const checkout = canvasWindow(page, "Checkout copy");
  await expect(checkout.locator(".glance .message--owner")).toContainText("Make the checkout copy shorter and friendlier.");
  await expect(checkout.locator(".glance .message--owner .audio")).toHaveCount(1);
  await expect(checkout.locator(".glance .message--agent")).toContainText("Copy audit");
  await expect(checkout.locator(".glance .working")).toHaveCount(0);
  // A question waits to be answered in the chat; nothing in a window can be pressed.
  const hud = canvasWindow(page, "Fix the HUD resize");
  await expect(hud.locator(".glance .message--agent")).toContainText("Where should the HUD anchor?");
  await expect(hud.locator(".glance")).toHaveAttribute("inert", "");
  await expect(canvasWindow(page, "Resumed audit").locator(".glance")).toContainText("Starting…");
  // An agent without a chat shows what it can either way.
  await expect(canvasWindow(page, "aider")).toContainText("no chat yet");
  // No screen is read while chats show.
  await page.waitForTimeout(2500);
  expect(reads).toHaveLength(0);
  // With thinking hidden, the newest thing it said shows instead.
  await page.goto("/#/settings");
  await page.getByRole("switch", { name: "Show thinking" }).click();
  await page.goto("/#/");
  await expect(now).toContainText("Ported the ranking. Now wiring the composer.");
  await expect(parity.locator(".glance .message--thinking")).toHaveCount(0);
});

/** Whether two boxes on screen overlap. */
const overlap = (a: { x: number; y: number; width: number; height: number }, b: { x: number; y: number; width: number; height: number }) =>
  a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;

test("a window shows its whole exchange: a long reply is never cut, its window grows to hold it, and nothing overlaps", async ({ page }) => {
  const reads = agentsSent(page, "canvas");
  const moves = agentsSent(page, "canvas_move");
  await open(page);
  const checkout = canvasWindow(page, "Checkout copy");
  const photos = canvasWindow(page, "Product photos");
  // The 30-paragraph reply shows to its last line, inside its window, which grew past the others.
  const last = checkout.locator(".glance .message--agent p", { hasText: "Paragraph 30:" });
  await expect(last).toHaveCount(1);
  await expect.poll(async () => (await checkout.boundingBox())!.height).toBeGreaterThan((await photos.boundingBox())!.height * 3);
  const box = (await checkout.boundingBox())!;
  const end = (await last.boundingBox())!;
  expect(end.y + end.height).toBeLessThanOrEqual(box.y + box.height);
  const glance = (await checkout.locator(".glance").boundingBox())!;
  expect(glance.y + glance.height).toBeLessThanOrEqual(box.y + box.height + 1);
  // Its height went with the read, in rows: its title bar and its whole exchange.
  const rows = await checkout.locator(".glance").evaluate((el) => 2 + Math.ceil(el.scrollHeight / 16));
  await expect.poll(() => reads.flatMap((args) => args.sizes ?? []).find((size: { key: string }) => size.key === "k-t4")?.h).toBe(rows);
  expect(reads.at(-1)!.sizes.length).toBeLessThanOrEqual(500);
  // A short exchange stays short, and the frames and the windows in a frame never overlap.
  const frames = await page.locator(".canvas-frame").evaluateAll((all) => all.map((f) => f.getBoundingClientRect().toJSON()));
  for (let i = 0; i < frames.length; i++) for (let j = i + 1; j < frames.length; j++) expect(overlap(frames[i], frames[j])).toBe(false);
  const muxscope = await Promise.all(["Fix the HUD resize", "Release notes", "Web client parity", "Resumed audit"].map(async (title) => (await canvasWindow(page, title).boundingBox())!));
  for (let i = 0; i < muxscope.length; i++) for (let j = i + 1; j < muxscope.length; j++) expect(overlap(muxscope[i], muxscope[j])).toBe(false);
  // A move goes with the same heights.
  await dragBy(page, photos.locator(".canvas-window__bar"), 0, 60);
  await expect.poll(() => moves.length).toBe(1);
  expect(moves[0].sizes).toContainEqual({ key: "k-t4", h: rows });
  // Dropped onto its neighbour, a window moves the least it can to clear it.
  const before = (await checkout.boundingBox())!;
  const target = (await photos.boundingBox())!;
  await dragBy(page, photos.locator(".canvas-window__bar"), before.x - target.x + 20, before.y - target.y + 20);
  await expect.poll(() => moves.length).toBe(2);
  await expect.poll(async () => overlap((await checkout.boundingBox())!, (await photos.boundingBox())!)).toBe(false);
  // Terminal view windows are all the same height, and send none.
  const count = reads.length;
  await page.getByRole("radio", { name: "Terminal", exact: true }).click();
  await expect.poll(() => reads.length).toBeGreaterThan(count);
  expect(reads.at(-1)!.sizes).toBeUndefined();
  await expect.poll(async () => Math.round((await checkout.boundingBox())!.height - (await photos.boundingBox())!.height) || 0).toBe(0);
});

/** One frame of the page as drawn: when, whether the board shows and its loader, where the board is, and where its windows are and how tall. */
type BoardFrame = { t: number; board: boolean; shows: boolean; loading: boolean; camera: string; windows: string };

/** Logs every frame the page draws from its start, read with `boardFrames`. */
const logBoardFrames = (page: Page) =>
  page.addInitScript(() => {
    const frames: BoardFrame[] = [];
    Object.assign(window, { boardFrames: frames });
    const frame = (t: number) => {
      const board = document.querySelector<HTMLElement>(".canvas__board");
      frames.push({
        t,
        board: !!board,
        shows: !!board && getComputedStyle(board).visibility === "visible",
        loading: !!document.querySelector('.canvas [role="status"][aria-label="Reading the canvas"]'),
        camera: board?.style.transform ?? "",
        windows: [...document.querySelectorAll<HTMLElement>("[data-window]")].map((w) => `${w.dataset.window} ${w.style.left} ${w.style.top} ${w.style.height}`).join(" | "),
      });
      requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
  });

const boardFrames = (page: Page): Promise<BoardFrame[]> => page.evaluate(() => (window as unknown as { boardFrames: BoardFrame[] }).boardFrames);

test("the board shows once it is laid out with its chats' heights, fitted to them, and never resizes as it appears", async ({ page }) => {
  const reads = agentsSent(page, "canvas");
  await logBoardFrames(page);
  await open(page);
  await sized(page);
  await page.waitForTimeout(1200);
  const frames = await boardFrames(page);
  const first = frames.findIndex((f) => f.shows);
  expect(first).toBeGreaterThan(0);
  const shown = frames[first];
  // Until then a quiet loader shows, while the first read comes back without the chats' heights
  // and the board, hidden, is laid out again with them.
  const before = frames.slice(0, first);
  expect(before.some((f) => f.loading)).toBe(true);
  expect(before.some((f) => f.board && f.windows.includes("k-t4") && f.windows !== shown.windows)).toBe(true);
  expect(reads[0].sizes).toBeUndefined();
  expect(reads.at(-1)!.sizes).toContainEqual({ key: "k-t4", h: expect.any(Number) });
  // From its first frame on, nothing moves or resizes, and the loader is gone.
  for (const f of frames.slice(first)) expect(f).toMatchObject({ shows: true, loading: false, camera: shown.camera, windows: shown.windows });
  // Fitted to the board as laid out: every frame in view, the tall window's too.
  const viewport = (await page.locator(".canvas__viewport").boundingBox())!;
  const boxes = await page.locator(".canvas-frame").evaluateAll((all) => all.map((f) => f.getBoundingClientRect().toJSON()));
  for (const box of boxes) {
    expect(box.x).toBeGreaterThanOrEqual(viewport.x - 1);
    expect(box.y).toBeGreaterThanOrEqual(viewport.y - 1);
    expect(box.x + box.width).toBeLessThanOrEqual(viewport.x + viewport.width + 1);
    expect(box.y + box.height).toBeLessThanOrEqual(viewport.y + viewport.height + 1);
  }
  // Nothing hides it again: switching what windows show lays it out anew where it is.
  const count = frames.length;
  await page.getByRole("radio", { name: "Terminal", exact: true }).click();
  await expect.poll(() => reads.at(-1)?.sizes).toBeUndefined();
  await page.getByRole("radio", { name: "Chat", exact: true }).click();
  await sized(page);
  await page.waitForTimeout(600);
  for (const f of (await boardFrames(page)).slice(count)) expect(f).toMatchObject({ shows: true, loading: false });
});

test("a slow board still shows three seconds after its first read, laid out as it is, and is laid out again in view", async ({ page }) => {
  await logBoardFrames(page);
  // Every read takes four seconds, so the one with the chats' heights comes after the wait.
  await open(page, "#/", {}, { "agents.canvas": 4000 });
  const window = canvasWindow(page, "Checkout copy");
  await expect(page.locator(".canvas__state[role=status]")).toBeVisible();
  await expect(window).toBeVisible({ timeout: 15_000 });
  expect(await page.locator('[data-window="k-t4"]').evaluate((el) => parseFloat((el as HTMLElement).style.height))).toBe(24 * 16);
  await expect(page.locator(".canvas__state")).toHaveCount(0);
  const frames = await boardFrames(page);
  const read = frames.find((f) => f.board)!;
  const shown = frames.find((f) => f.shows)!;
  expect(shown.t - read.t).toBeGreaterThan(2700);
  expect(shown.t - read.t).toBeLessThan(4000);
  // Then that read lays it out with them, and it stays shown.
  await sized(page);
  await expect(window).toBeVisible();
  for (const f of (await boardFrames(page)).slice(frames.indexOf(shown))) expect(f.shows).toBe(true);
});

/** Opens the board at this zoom with a window's middle in the middle of the view, laid out with its chats' heights. */
async function centredOn(page: Page, key: string, zoom: number) {
  await open(page);
  await sized(page);
  const view = await page.locator(`[data-window="${key}"]`).evaluate((el, zoom) => {
    const { left, top, width, height } = (el as HTMLElement).style;
    const viewport = el.closest(".canvas__viewport")!;
    return { x: viewport.clientWidth / 2 - (parseFloat(left) + parseFloat(width) / 2) * zoom, y: viewport.clientHeight / 2 - (parseFloat(top) + parseFloat(height) / 2) * zoom, zoom };
  }, zoom);
  await page.evaluate((view) => localStorage.setItem("muxscope.canvasView", JSON.stringify(view)), view);
  await page.reload();
  await sized(page);
}

/** Logs where a window is on screen every frame the page draws from now, read with `watched`. */
const watch = (page: Page, key: string) =>
  page.evaluate((key) => {
    const seen: { x: number; y: number }[] = [];
    Object.assign(window, { watched: seen });
    const frame = () => {
      const box = document.querySelector(`[data-window="${key}"]`)?.getBoundingClientRect();
      if (box) seen.push({ x: box.x, y: box.y });
      requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
  }, key);

const watched = (page: Page): Promise<{ x: number; y: number }[]> => page.evaluate(() => (window as unknown as { watched: { x: number; y: number }[] }).watched);

/** A window's place or height on the board, in board pixels, as the worker laid it out. */
const laidAt = (page: Page, key: string, side: "left" | "top" | "height") => page.locator(`[data-window="${key}"]`).evaluate((el, side) => parseFloat((el as HTMLElement).style[side]), side);

test("laid out anew, as a reply grows a window or agents come and go, the board keeps the window in view where it is on screen", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  const reads = agentsSent(page, "canvas");
  await centredOn(page, "k-t2", 0.5);
  const hud = canvasWindow(page, "Fix the HUD resize");
  const at = (await hud.boundingBox())!;
  const start = await camera(page);
  const [left, top, tall] = [await laidAt(page, "k-t2", "left"), await laidAt(page, "k-t2", "top"), await laidAt(page, "k-master", "height")];
  await watch(page, "k-t2");
  // Master's long reply makes its window taller, and its frame pushes every frame under it down, this one too.
  const long = Array.from({ length: 12 }, (_, i) => `Paragraph ${i + 1} of a long answer.`).join("\n\n");
  await fetch(`${MOCK}/say?topic=master&text=${encodeURIComponent(long)}`);
  await expect.poll(() => laidAt(page, "k-master", "height")).toBeGreaterThan(tall + 100);
  await expect.poll(() => laidAt(page, "k-t2", "top")).toBeGreaterThan(top + 100);
  expect((await camera(page)).y).toBeLessThan(start.y - 50);
  // An agent that starts in a frame to its left pushes its frame right, and one that exits there brings it back.
  await fetch(`${MOCK}/topics?group=g-shop&n=1`);
  await expect.poll(() => laidAt(page, "k-t2", "left")).toBeGreaterThan(left + 300);
  await expect(canvasWindow(page, "Extra agent 1").locator(".glance")).toContainText("No messages yet.");
  await fetch(`${MOCK}/exit?topic=t5`);
  await expect(canvasWindow(page, "Product photos")).toHaveCount(0);
  await expect.poll(() => laidAt(page, "k-t2", "left")).toBe(left);
  await page.waitForTimeout(400);
  // Not once, not for a frame, did the window move on screen.
  const seen = await watched(page);
  expect(seen.length).toBeGreaterThan(30);
  for (const p of seen) expect(Math.max(Math.abs(p.x - at.x), Math.abs(p.y - at.y))).toBeLessThanOrEqual(1);

  // A pan the owner is making carries on from there, never snapping back.
  const grab = middle((await hud.locator(".canvas-window__body").boundingBox())!);
  const before = await camera(page);
  await page.mouse.move(grab.x, grab.y);
  await page.mouse.down();
  await page.mouse.move(grab.x + 60, grab.y + 40, { steps: 4 });
  await movedBy(page, before, 60, 40);
  const raised = await laidAt(page, "k-t2", "top");
  await fetch(`${MOCK}/say?topic=master&text=${encodeURIComponent("Done.")}`);
  await expect.poll(() => laidAt(page, "k-t2", "top")).toBeLessThan(raised - 100);
  const shifted = await camera(page);
  expect(shifted.y).toBeGreaterThan(before.y + 40 + 50);
  await page.mouse.move(grab.x + 120, grab.y + 80, { steps: 4 });
  await movedBy(page, shifted, 60, 40);
  await page.mouse.up();
  const panned = (await hud.boundingBox())!;
  expect(Math.abs(panned.x - at.x - 120)).toBeLessThanOrEqual(1);
  expect(Math.abs(panned.y - at.y - 80)).toBeLessThanOrEqual(1);
  // So does a drag on the minimap, from the part in view.
  const map = middle((await page.locator(".canvas-map__view").boundingBox())!);
  await page.mouse.move(map.x, map.y);
  await page.mouse.down();
  await page.mouse.move(map.x + 6, map.y, { steps: 3 });
  await expect.poll(async () => (await hud.boundingBox())!.x).toBeLessThan(panned.x - 40);
  const held = (await hud.boundingBox())!;
  const lowered = await laidAt(page, "k-t2", "top");
  await fetch(`${MOCK}/say?topic=master&text=${encodeURIComponent(long)}`);
  await expect.poll(() => laidAt(page, "k-t2", "top")).toBeGreaterThan(lowered + 100);
  expect(Math.abs((await hud.boundingBox())!.y - held.y)).toBeLessThanOrEqual(1);
  await page.mouse.move(map.x + 8, map.y);
  await expect.poll(async () => (await hud.boundingBox())!.x).toBeLessThan(held.x - 10);
  await page.mouse.up();
  expect(Math.abs((await hud.boundingBox())!.y - held.y)).toBeLessThanOrEqual(1);
  const dragged = (await hud.boundingBox())!;

  // The owner's own moves move only what they move: the window goes where it is dropped, and the view stays.
  const view = await camera(page);
  const count = reads.length;
  await dragBy(page, hud.locator(".canvas-window__bar"), 0, 120);
  await expect.poll(() => moves.length).toBe(1);
  await expect.poll(() => reads.length).toBeGreaterThan(count);
  await expect.poll(async () => (await hud.boundingBox())!.y).toBeGreaterThan(dragged.y + 100);
  await page.waitForTimeout(400);
  expect(await camera(page)).toEqual(view);
});

test("the toolbar switches every window between its chat and its terminal, and this browser keeps the choice", async ({ page }) => {
  const reads = agentsSent(page, "screens");
  await open(page);
  const parity = canvasWindow(page, "Web client parity");
  await expect(parity.locator(".glance")).toBeVisible();
  // Beside the side panel, the toolbar, the plan's limits, and the minimap never cover one another.
  await expect(page.getByRole("button", { name: /^Usage of / })).toContainText("wk");
  const boxes = await Promise.all([".canvas__toolbar", ".canvas-usage", ".canvas__minimap"].map(async (selector) => (await page.locator(selector).boundingBox())!));
  const apart = (a: (typeof boxes)[0], b: (typeof boxes)[0]) => a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y;
  expect([apart(boxes[0], boxes[1]), apart(boxes[0], boxes[2]), apart(boxes[1], boxes[2])]).toEqual([true, true, true]);
  await page.getByRole("radio", { name: "Terminal", exact: true }).click();
  await expect(page.getByRole("radio", { name: "Terminal", exact: true })).toHaveAttribute("aria-checked", "true");
  await expect(parity.getByLabel("Terminal screen")).toBeVisible();
  await expect(page.locator(".glance")).toHaveCount(0);
  await expect.poll(() => reads.length).toBeGreaterThan(0);
  await page.reload();
  await expect(parity.getByLabel("Terminal screen")).toBeVisible();
  await expect(page.getByRole("radio", { name: "Terminal", exact: true })).toHaveAttribute("aria-checked", "true");
  await page.getByRole("radio", { name: "Chat", exact: true }).click();
  await expect(parity.locator(".glance")).toBeVisible();
  const count = reads.length;
  await page.reload();
  await expect(parity.locator(".glance")).toBeVisible();
  await page.waitForTimeout(2000);
  expect(reads).toHaveLength(count);
  expect(await page.evaluate(() => localStorage.getItem("muxscope.canvasMode"))).toBe(JSON.stringify("chat"));
});

test("a press held on a window's chat opens its menu there: its chat, back to the board as it was, and a voice note", async ({ page }) => {
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  // On the reply's text in its chat, not its title bar.
  const at = middle((await window.locator(".glance .message--agent p").first().boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await expect(page.getByRole("menu")).toBeVisible();
  await expectMenuAt(page, at);
  await page.mouse.up();
  await expect(window).toHaveClass(/is-selected/);
  await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
  // Open chat opens it; back, the camera, the view, and the selection are as they were.
  const camera = await page.locator(".canvas__board").getAttribute("style");
  await page.getByRole("menuitem", { name: "Open chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(page.getByRole("main", { name: "Checkout copy" })).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/#\/$/);
  await expect(window).toHaveClass(/is-selected/);
  expect(await page.locator(".canvas__board").getAttribute("style")).toBe(camera);
  await expect(window.locator(".glance")).toBeVisible();
  // Voice note records one for it without leaving the board.
  const reply = middle((await window.locator(".glance .message--agent p").nth(2).boundingBox())!);
  await page.mouse.click(reply.x, reply.y, { button: "right" });
  await expectMenuAt(page, reply);
  await page.getByRole("menuitem", { name: "Voice note" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("status", { name: "Recording" })).toBeVisible();
  await expect(dialog).toContainText("Checkout copy");
  await expect(dialog.getByRole("button", { name: "Send" })).toBeEnabled();
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  await expect(page).toHaveURL(/#\/$/);
});

test("a click selects a window and shows nothing over it; the menu is a right-click or a held press away", async ({ page }) => {
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  // On the reply's text, well down the tall window.
  const at = middle((await window.locator(".glance .message--agent p", { hasText: "Paragraph 6:" }).boundingBox())!);
  await page.mouse.click(at.x, at.y);
  await expect(window).toHaveClass(/is-selected/);
  await page.waitForTimeout(600);
  await expect(window.getByRole("button", { name: /^(Open chat|Voice note|Resume)$/ })).toHaveCount(0);
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(page).toHaveURL(/#\/$/);
  // Its title bar too.
  await page.keyboard.press("Escape");
  await expect(window).not.toHaveClass(/is-selected/);
  await window.locator(".canvas-window__title").click();
  await expect(window).toHaveClass(/is-selected/);
  await expect(window.getByRole("button", { name: /^(Open chat|Voice note)$/ })).toHaveCount(0);
});

test("right-clicking a window's terminal opens its menu at the pointer, its chat and a voice note first", async ({ page }) => {
  await open(page, "#/", { ...nearTop, ...terminalView });
  const window = canvasWindow(page, "Checkout copy");
  const screen = window.getByLabel("Terminal screen");
  await expect(screen).toBeVisible();
  const box = (await screen.boundingBox())!;
  const at = { x: box.x + box.width / 2, y: box.y + Math.min(box.height / 2, 60) };
  await page.mouse.click(at.x, at.y, { button: "right" });
  await expect(page.getByRole("menu")).toBeVisible();
  await expectMenuAt(page, at);
  await expect(window).toHaveClass(/is-selected/);
  await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
  await page.keyboard.press("Escape");
  // Held there, the same menu.
  await page.mouse.move(at.x + 20, at.y);
  await page.mouse.down();
  await expect(page.getByRole("menu")).toBeVisible();
  await page.mouse.up();
  await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
  await page.getByRole("menuitem", { name: "Open chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
});

test("a double click opens the chat, and nothing else", async ({ page }) => {
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  const body = (await window.locator(".canvas-window__body").boundingBox())!;
  await page.mouse.dblclick(body.x + body.width * 0.75, body.y + body.height / 2);
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  // Two separate clicks only select it.
  await page.goBack();
  await page.keyboard.press("Escape");
  await expect(window).not.toHaveClass(/is-selected/);
  await page.mouse.click(body.x + body.width * 0.25, body.y + body.height / 2);
  await page.mouse.click(body.x + body.width * 0.25, body.y + body.height / 2, { delay: 0 });
  await page.waitForTimeout(300);
  await expect(page).toHaveURL(/#\/$/);
  await expect(window).toHaveClass(/is-selected/);
});

test("a frame's header offers the 12 project colors, its own checked, and picking one recolors the project", async ({ page }) => {
  const picks = agentsSent(page, "canvas_color");
  await open(page);
  const label = page.getByRole("group", { name: "hub: Ready" });
  const frame = page.locator('.canvas-frame[data-project="hub"]');
  const colorOf = (target: ReturnType<Page["locator"]>) => target.evaluate((el) => getComputedStyle(el).getPropertyValue("--project").trim());
  const amber = await colorOf(frame);
  await label.click({ button: "right" });
  const menu = page.getByRole("menu");
  await expect(menu.getByRole("menuitemradio")).toHaveCount(12);
  await expect(menu.getByRole("menuitemradio", { name: "Amber" })).toHaveAttribute("aria-checked", "true");
  await expect(menu.getByRole("menuitemradio", { name: "Sky" })).toHaveAttribute("aria-checked", "false");
  // Each swatch is that color as this theme draws it.
  expect(await menu.getByRole("menuitemradio", { name: "Amber" }).locator(".swatch-dot").evaluate((el) => getComputedStyle(el).getPropertyValue("--swatch").trim())).toBe(amber);
  await menu.getByRole("menuitemradio", { name: "Sky" }).click();
  await expect(menu).toHaveCount(0);
  await expect.poll(() => picks.length).toBe(1);
  expect(picks[0]).toEqual({ project: "hub", color: 5 });
  await expect.poll(() => colorOf(frame)).not.toBe(amber);
  const sky = await colorOf(frame);
  // Its header and the lines from it change with it.
  expect(await colorOf(label)).toBe(sky);
  expect(await colorOf(page.locator('[data-tree="hub>dot"]'))).toBe(sky);
  // A held press on the header opens them too, the new one checked, and the color holds after a reload.
  const at = middle((await label.boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await expect(menu.getByRole("menuitemradio", { name: "Sky" })).toHaveAttribute("aria-checked", "true");
  await page.mouse.up();
  await page.keyboard.press("Escape");
  expect(picks).toHaveLength(1);
  await page.reload();
  await expect.poll(() => colorOf(frame)).toBe(sky);
});

test("an ended agent that started a live one shows dimmed with its last exchange, and offers its chat and to resume it", async ({ page }) => {
  await open(page);
  await sized(page);
  const ended = canvasWindow(page, "Health check");
  await expect(ended).toHaveClass(/is-ended/);
  await expect(ended.locator(".canvas-window__ended")).toHaveText("Ended");
  await expect(ended.locator(".canvas-window__body")).toHaveCSS("opacity", "0.55");
  // Its last exchange, never a terminal; and a line to the live agent it started.
  await expect(ended.locator(".glance .message--owner")).toContainText("Check the cluster and report anything unusual.");
  await expect(ended.locator(".glance .message--agent")).toContainText("All nodes are healthy.");
  await expect(page.locator('[data-edge="k-t8>k-t3"]')).toHaveCount(1);
  // Its menu, from its title bar or held on its chat: its chat, and Resume, which asks first.
  await ended.locator(".canvas-window__title").click({ button: "right" });
  await expect(page.getByRole("menuitem")).toHaveText(["Open chat", "Resume"]);
  await expect(ended).toHaveClass(/is-selected/);
  await expect(ended.getByRole("button", { name: /^(Open chat|Resume)$/ })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Resume" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading", { name: "Resume Health check?" })).toBeVisible();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  const at = middle((await ended.locator(".glance .message--agent").boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await expect(page.getByRole("menu")).toBeVisible();
  await page.mouse.up();
  await expect(page.getByRole("menuitem")).toHaveText(["Open chat", "Resume"]);
  await page.getByRole("menuitem", { name: "Open chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/t8$/);
  await page.goBack();
  // In Terminal view it still has no screen.
  await page.getByRole("radio", { name: "Terminal", exact: true }).click();
  await expect(ended).toContainText("This conversation has ended.");
  await expect(ended.getByLabel("Terminal screen")).toHaveCount(0);
});

test("a toolbar toggle shows every recent ended agent too, kept for this browser and sent with reads, moves, and tidies", async ({ page }) => {
  const reads = agentsSent(page, "canvas");
  const moves = agentsSent(page, "canvas_move");
  const tidies = agentsSent(page, "canvas_tidy");
  await open(page, "#/", terminalView);
  const toggle = page.getByRole("button", { name: "Show ended agents" });
  await expect(toggle).toHaveAttribute("aria-pressed", "false");
  const coach = canvasWindow(page, "Personal coach");
  await expect(coach).toHaveCount(0);
  await expect(canvasWindow(page, "Health check")).toBeVisible();
  expect(reads.every((args) => args.exited === undefined)).toBe(true);
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  await expect.poll(() => reads.at(-1)?.exited).toBe(true);
  await expect(coach).toHaveClass(/is-ended/);
  await expect(canvasWindow(page, "Old pricing experiment")).toHaveClass(/is-ended/);
  // Without a chat it shows what it last said, and offers only to resume it.
  await expect(coach).toContainText("Plan this week's sessions.");
  await coach.locator(".canvas-window__title").click({ button: "right" });
  await expect(page.getByRole("menuitem")).toHaveText(["Resume"]);
  await page.keyboard.press("Escape");
  // Moves and tidies say so too. (The ended agents grew the board around the window in the middle of the view,
  // which stayed where it was, so it is fitted again first.)
  await page.getByRole("button", { name: "Fit all" }).click();
  await dragBy(page, canvasWindow(page, "Checkout copy").locator(".canvas-window__bar"), 0, 120);
  await expect.poll(() => moves.length).toBe(1);
  expect(moves[0].exited).toBe(true);
  await page.getByRole("button", { name: "Tidy" }).click();
  await page.getByRole("dialog", { name: "Tidy the board?" }).getByRole("button", { name: "Tidy" }).click();
  await expect.poll(() => tidies.length).toBe(1);
  expect(tidies[0]).toEqual({ exited: true });
  // The choice holds after a reload, and turned off, only the ended agents that started live ones stay.
  await page.reload();
  await expect(toggle).toHaveAttribute("aria-pressed", "true");
  await expect(coach).toBeVisible();
  await toggle.click();
  await expect(coach).toHaveCount(0);
  await expect(canvasWindow(page, "Health check")).toBeVisible();
  expect(await page.evaluate(() => localStorage.getItem("muxscope.canvasExited"))).toBe("false");
});

test("a schedule that started agents shows as a note above them, joined to them, that drags and opens the schedule", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  await open(page);
  await sized(page);
  const note = page.locator('[data-note="note:daily-health-check:muxscope"]');
  await expect(note.locator(".canvas-note__title")).toHaveText("daily-health-check");
  await expect(note.locator(".canvas-note__detail")).toHaveText("Check the cluster and report anything unusual.");
  // In its frame's color, above the ended agent it started, with a line to it.
  const colorOf = (target: ReturnType<Page["locator"]>) => target.evaluate((el) => getComputedStyle(el).getPropertyValue("--project").trim());
  expect(await colorOf(note)).toBe(await colorOf(page.locator('.canvas-frame[data-project="muxscope"]')));
  const ended = canvasWindow(page, "Health check");
  expect((await note.boundingBox())!.y).toBeLessThan((await ended.boundingBox())!.y);
  await expect(page.locator('[data-edge="note:daily-health-check:muxscope>k-t8"]')).toHaveCount(1);
  // A right-click or a held press offers its schedule.
  await note.click({ button: "right" });
  await expect(page.getByRole("menuitem")).toHaveText(["Open schedule"]);
  await page.keyboard.press("Escape");
  const at = middle((await note.boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await expect(page.getByRole("menuitem", { name: "Open schedule" })).toBeVisible();
  await page.mouse.up();
  await page.keyboard.press("Escape");
  await expect(page).toHaveURL(/#\/$/);
  // It drags like a window.
  await dragBy(page, note, 0, -30);
  await expect.poll(() => moves.length).toBe(1);
  expect(moves[0].moves.map((m: { key: string }) => m.key)).toEqual(["note:daily-health-check:muxscope"]);
  // A click opens the schedule; back from it, the board is as it was.
  await page.waitForTimeout(600);
  const camera = await page.locator(".canvas__board").getAttribute("style");
  await note.click();
  await expect(page).toHaveURL(/#\/schedule\/daily-health-check$/);
  await expect(page.getByRole("main").getByText("Check the cluster and report anything unusual.").first()).toBeVisible();
  await page.goBack();
  await expect(page).toHaveURL(/#\/$/);
  await expect(note).toBeVisible();
  expect(await page.locator(".canvas__board").getAttribute("style")).toBe(camera);
});

test("shows the plan's limits for Master, then for the selected agent, and opens its usage", async ({ page }) => {
  await open(page);
  const usage = page.getByRole("button", { name: /^Usage of / });
  await expect(usage).toHaveAccessibleName("Usage of Master");
  await expect(usage).toContainText("Claude");
  await expect(usage).toContainText("5%5h");
  await expect(usage).toContainText("61%wk");
  await canvasWindow(page, "Fix the HUD resize").locator(".canvas-window__body").click();
  await expect(usage).toHaveAccessibleName("Usage of Fix the HUD resize");
  await expect(usage).toContainText("37%5h");
  await expect(usage).toContainText("88%wk");
  await usage.click();
  await expect(page.getByRole("dialog").getByRole("heading", { name: "Fix the HUD resize" })).toBeVisible();
});

test("hides the overview panel and remembers it", async ({ page }) => {
  await open(page);
  const panel = page.getByRole("complementary", { name: "Overview panel" });
  await expect(panel).toBeVisible();
  await panel.getByRole("button", { name: "Hide the side panel" }).click();
  await expect(panel).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole("button", { name: "Show the side panel" })).toBeVisible();
  await expect(panel).toHaveCount(0);
  await page.getByRole("button", { name: "Show the side panel" }).click();
  await expect(panel.getByRole("region", { name: "Needs you" })).toBeVisible();
});

test("starts with the overview panel hidden where the board needs the room", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await open(page, "#/", terminalView);
  await expect(page.getByRole("complementary", { name: "Overview panel" })).toHaveCount(0);
  await expect(canvasWindow(page, "Master").getByLabel("Terminal screen")).toBeVisible();
});

// MARK: Managers and their teams
