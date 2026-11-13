// The web client against the mock endpoint: the canvas, its moves, menus, and touch.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open, row, canvasWindow, terminalView, agentsSent, dragBy, nearTop, menuLayer, sized, middle, WINDOW_MENU, expectMenuAt, camera, movedBy, emptySpot, settled } from "./helpers";

const frameBox = async (page: Page, project: string) => (await page.locator(`.canvas-frame[data-project="${project}"]`).boundingBox())!;

const zoomText = (page: Page) => page.locator(".canvas__zoom");

test("draws each project's frame in its color with its agents' windows, live screens, a tree under the Master's, and lines to the agents they launched", async ({ page }) => {
  await open(page, "#/", terminalView);
  const overview = page.getByRole("main", { name: "Overview" });
  await expect(overview.locator(".canvas-frame")).toHaveCount(6);
  for (const label of ["hub: Ready", "muxscope: Needs you", "acme-art.shop: Ready", "dot: Working", "peak-coach: Ready", "groceries: Ready"]) await expect(overview.getByRole("group", { name: label })).toBeVisible();
  // Every live agent, and the ended one that started Release notes.
  await expect(overview.locator(".canvas-window")).toHaveCount(11);
  // Each project has its own color, on its frame's leading edge; its state is the dot in its header.
  await expect(overview.getByRole("group", { name: "muxscope: Needs you" }).locator(".canvas-label__dot")).toHaveClass(/is-attention/);
  await expect(overview.getByRole("group", { name: "dot: Working" }).locator(".canvas-label__dot")).toHaveClass(/is-running/);
  const colors = await overview.locator(".canvas-frame").evaluateAll((frames) => frames.map((f) => getComputedStyle(f).borderLeftColor));
  expect(new Set(colors).size).toBe(6);
  // The Master's project is on top, the others in a row beneath it, each joined to it by a grey hairline, as the launch lines are.
  const hub = await frameBox(page, "hub");
  const children = ["acme-art.shop", "dot", "groceries", "muxscope", "peak-coach"];
  for (const project of children) expect((await frameBox(page, project)).y).toBeGreaterThan(hub.y + hub.height);
  await expect(overview.locator("[data-tree]")).toHaveCount(5);
  const lineColor = await overview.locator('[data-edge="k-master>k-t1"] path').evaluate((path) => getComputedStyle(path).stroke);
  for (const project of children) await expect(overview.locator(`[data-tree="hub>${project}"]`)).toHaveCSS("stroke", lineColor);
  // Master's lines run to the agents it launched in other frames, and one from an agent to its own.
  for (const edge of ["k-master>k-t1", "k-master>k-t4", "k-master>k-t7", "k-t1>k-t6", "k-t1>proc-b1-48211-7731"]) await expect(overview.locator(`[data-edge="${edge}"]`)).toHaveCount(1);
  // Zoomed out to fit, they keep their size on screen: 1-pixel hairlines, with 5-pixel dots at their ends.
  const onScreen = (edge: string) =>
    overview.locator(`[data-edge="${edge}"]`).evaluate((line) => {
      const zoom = new DOMMatrix(getComputedStyle(line.closest(".canvas__board")!).transform).a;
      return { zoom, stroke: parseFloat(getComputedStyle(line.querySelector("path")!).strokeWidth) * zoom, dot: line.querySelector("circle")!.getBoundingClientRect().width };
    });
  const fitted = await onScreen("k-master>k-t1");
  expect(fitted.zoom).toBeLessThan(0.5);
  expect(fitted.stroke).toBeCloseTo(1, 1);
  expect(fitted.dot).toBeCloseTo(5, 0);
  // Each window's title bar names its agent and provider; its body is the terminal, in color.
  const hud = canvasWindow(page, "Fix the HUD resize");
  await expect(hud.locator(".canvas-window__provider")).toHaveAccessibleName("Codex");
  const screen = hud.getByLabel("Terminal screen");
  await expect(screen).toContainText("Where should the HUD anchor?");
  await expect(screen.locator("span", { hasText: "41 insertions(+)" })).toHaveCSS("color", "rgb(111, 200, 132)");
  // An agent without a chat has no screen to read.
  await expect(canvasWindow(page, "aider")).toContainText("no chat yet");
  // Selecting a window lights its lines.
  await canvasWindow(page, "Web client parity").locator(".canvas-window__body").click();
  await expect(canvasWindow(page, "Web client parity")).toHaveClass(/is-selected/);
  await expect(overview.locator('[data-edge="k-master>k-t1"]')).toHaveClass(/is-selected/);
  await expect(overview.locator('[data-edge="k-master>k-t4"]')).not.toHaveClass(/is-selected/);
  const lit = await onScreen("k-master>k-t1");
  expect(lit.stroke).toBeCloseTo(1.5, 1);
  expect(lit.dot).toBeCloseTo(6, 0);
  // A click on the board lets go of it.
  await settled(page);
  const empty = await emptySpot(page);
  await page.mouse.click(empty.x, empty.y);
  await expect(overview.locator(".canvas-window.is-selected")).toHaveCount(0);
});

test("dragging a window by its title bar saves the move, and its frame grows", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  await open(page, "#/", terminalView);
  // Measured once the board shows, fitted, not while it is laid out hidden.
  await expect(page.locator(".canvas__board")).toHaveAttribute("style", /transform/);
  const before = await frameBox(page, "acme-art.shop");
  await dragBy(page, canvasWindow(page, "Checkout copy").locator(".canvas-window__bar"), 0, 140);
  await expect.poll(() => moves.length).toBe(1);
  expect(moves[0].moves).toHaveLength(1);
  expect(moves[0].moves[0]).toMatchObject({ key: "k-t4", x: 2 });
  expect(moves[0].moves[0].y).toBeGreaterThan(41 + 15);
  await expect.poll(async () => (await frameBox(page, "acme-art.shop")).height).toBeGreaterThan(before.height + 100);
  // The board read after the move keeps it where it was dropped.
  await page.waitForTimeout(1200);
  expect((await frameBox(page, "acme-art.shop")).height).toBeGreaterThan(before.height + 100);
  // A drag that goes nowhere saves nothing.
  await dragBy(page, canvasWindow(page, "Checkout copy").locator(".canvas-window__bar"), 1, 1);
  await page.waitForTimeout(500);
  expect(moves).toHaveLength(1);
});

test("dragging a frame by its header moves all its windows together, and its line to the frame above follows", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  await open(page, "#/", terminalView);
  const window = canvasWindow(page, "Release notes");
  const was = (await window.boundingBox())!;
  // Where each of its windows is, in cells, as the board draws them.
  const start: Record<string, [number, number]> = Object.fromEntries(
    await page
      .locator('.canvas-window[data-window^="k-t"], .canvas-note')
      .evaluateAll((all) => all.map((el) => [(el as HTMLElement).dataset.window ?? (el as HTMLElement).dataset.note!, [parseFloat((el as HTMLElement).style.left) / 8, parseFloat((el as HTMLElement).style.top) / 16]])),
  );
  const line = page.locator('[data-tree="hub>muxscope"]');
  const lineWas = (await line.boundingBox())!;
  // While it is dragged, its line follows it.
  const header = (await page.getByRole("group", { name: "muxscope: Needs you" }).boundingBox())!;
  await page.mouse.move(header.x + header.width / 2, header.y + header.height / 2);
  await page.mouse.down();
  await page.mouse.move(header.x + header.width / 2 + 160, header.y + header.height / 2, { steps: 8 });
  await expect.poll(async () => (await line.boundingBox())!.width).toBeGreaterThan(lineWas.width + 120);
  expect(moves).toHaveLength(0);
  await page.mouse.up();
  await expect.poll(() => moves.length).toBe(1);
  const sent = moves[0].moves as { key: string; x: number; y: number }[];
  // Its ended window and its schedule's note move with the rest.
  expect(sent.map((m) => m.key).sort()).toEqual(["k-t1", "k-t2", "k-t3", "k-t6", "k-t8", "note:daily-health-check:muxscope"]);
  const shift = sent[0].x - start[sent[0].key][0];
  expect(shift).toBeGreaterThan(20);
  for (const m of sent) expect([m.x - start[m.key][0], m.y]).toEqual([shift, start[m.key][1]]);
  await expect.poll(async () => (await window.boundingBox())!.x).toBeGreaterThan(was.x + 120);
});

test("tidies the board, and undoes and redoes the owner's moves", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  const tidies = agentsSent(page, "canvas_tidy");
  await open(page, "#/", terminalView);
  const ratio = async () => {
    const box = await frameBox(page, "acme-art.shop");
    return box.width / box.height;
  };
  const tidy = await ratio();
  await expect(page.getByRole("button", { name: "Undo move" })).toBeDisabled();
  await dragBy(page, canvasWindow(page, "Checkout copy").locator(".canvas-window__bar"), 0, 140);
  await expect.poll(() => moves.length).toBe(1);
  const dropped = moves[0].moves[0].y;
  await expect.poll(ratio).toBeLessThan(tidy - 0.5);
  await page.getByRole("button", { name: "Tidy" }).click();
  await page.getByRole("dialog", { name: "Tidy the board?" }).getByRole("button", { name: "Tidy" }).click();
  await expect.poll(() => tidies.length).toBe(1);
  await expect.poll(ratio).toBeCloseTo(tidy, 1);
  // Undo puts back what the tidy moved, redo tidies it again, and the keyboard does the same.
  await page.getByRole("button", { name: "Undo move" }).click();
  await expect.poll(() => moves.length).toBe(2);
  expect(moves[1].moves).toEqual([{ key: "k-t4", x: 2, y: dropped }]);
  await expect.poll(ratio).toBeLessThan(tidy - 0.5);
  await page.getByRole("button", { name: "Redo move" }).click();
  await expect.poll(() => moves.length).toBe(3);
  expect(moves[2].moves).toEqual([{ key: "k-t4", x: 2, y: 41 }]);
  await expect(page.getByRole("button", { name: "Redo move" })).toBeDisabled();
  await page.keyboard.press("Control+z");
  await expect.poll(() => moves.length).toBe(4);
  expect(moves[3].moves).toEqual([{ key: "k-t4", x: 2, y: dropped }]);
  await page.keyboard.press("Control+Shift+z");
  await expect.poll(() => moves.length).toBe(5);
  expect(moves[4].moves).toEqual([{ key: "k-t4", x: 2, y: 41 }]);
});

test("zooms with its buttons and the wheel, fits everything, and pans with the wheel and the minimap", async ({ page }) => {
  await open(page);
  const fitted = Number((await zoomText(page).textContent())!.replace("%", ""));
  expect(fitted).toBeGreaterThan(10);
  expect(fitted).toBeLessThan(100);
  const shown = async () => Number((await zoomText(page).textContent())!.replace("%", ""));
  await page.getByRole("button", { name: "Zoom in" }).click();
  await expect.poll(async () => Math.abs((await shown()) - fitted * 1.25)).toBeLessThanOrEqual(1);
  await page.getByRole("button", { name: "Zoom out" }).click();
  await page.getByRole("button", { name: "Zoom out" }).click();
  await expect.poll(async () => Math.abs((await shown()) - fitted / 1.25)).toBeLessThanOrEqual(1);
  await zoomText(page).click();
  await expect(zoomText(page)).toHaveText("100%");
  await page.getByRole("button", { name: "Fit all" }).click();
  await expect(zoomText(page)).toHaveText(`${fitted}%`);
  // Ctrl and the wheel zoom around the pointer: the point under it stays put.
  const master = canvasWindow(page, "Master");
  const at = (await master.boundingBox())!;
  await page.mouse.move(at.x + 10, at.y + 10);
  await page.keyboard.down("Control");
  await page.mouse.wheel(0, -100);
  await page.keyboard.up("Control");
  await expect.poll(shown).toBeGreaterThan(fitted);
  const zoomed = (await master.boundingBox())!;
  expect(Math.abs(zoomed.x - at.x)).toBeLessThan(12);
  expect(zoomed.width).toBeGreaterThan(at.width * 1.2);
  // The wheel alone pans.
  await page.mouse.wheel(0, 200);
  await expect.poll(async () => (await master.boundingBox())!.y).toBeLessThan(zoomed.y - 150);
  // The minimap moves the view to the point clicked.
  await page.getByRole("button", { name: "Fit all" }).click();
  const fit = (await master.boundingBox())!;
  const map = (await page.getByRole("group", { name: "Minimap" }).boundingBox())!;
  await page.mouse.click(map.x + map.width - 12, map.y + map.height - 12);
  await expect.poll(async () => (await master.boundingBox())!.x).toBeLessThan(fit.x - 100);
  expect((await master.boundingBox())!.y).toBeLessThan(fit.y);
  // And the view stays for this browser.
  const kept = (await master.boundingBox())!;
  await page.waitForTimeout(400);
  await page.reload();
  await expect.poll(async () => (await master.boundingBox())?.x).toBeCloseTo(kept.x, -1);
});

test("a window's screen updates live, and only windows in view are read", async ({ page }) => {
  const reads = agentsSent(page, "screens");
  await open(page, "#/", terminalView);
  const screen = canvasWindow(page, "Checkout copy").getByLabel("Terminal screen");
  await expect(screen).toContainText("Bash(bun run test)");
  await fetch(`${MOCK}/screen?topic=t4&line=${encodeURIComponent("screen-needle-31c")}`);
  await expect(screen).toContainText("screen-needle-31c", { timeout: 5000 });
  // A running agent's screen moves on by itself.
  const running = canvasWindow(page, "Web client parity").getByLabel("Terminal screen");
  const shown = await running.textContent();
  await expect.poll(() => running.textContent()).not.toBe(shown);
  // Each read sends back the hash it holds, never more than 24 chats, and none without a terminal.
  const later = reads.at(-1)!.topics as { topic: string; hash?: string }[];
  expect(later.length).toBeLessThanOrEqual(24);
  expect(later.find((t) => t.topic === "t4")?.hash).toBeTruthy();
  expect(later.map((t) => t.topic)).not.toContain("t5");
  // Zoomed in on the Master, at the top, the windows out of view below and beside it are not read.
  await open(page, "#/", { ...terminalView, canvasView: JSON.stringify({ x: -2150, y: 400, zoom: 1 }) });
  const count = reads.length;
  await expect.poll(() => reads.length).toBeGreaterThan(count + 1);
  const topics = (reads.at(-1)!.topics as { topic: string }[]).map((t) => t.topic);
  expect(topics).toContain("master");
  expect(topics).not.toContain("t3");
  expect(topics).not.toContain("t7");
});

test("the selected window's prompt box sends to its chat the usual way", async ({ page }) => {
  await open(page);
  await canvasWindow(page, "Checkout copy").locator(".canvas-window__body").click();
  const prompt = page.getByRole("group", { name: "Prompt Checkout copy" });
  await expect(prompt).toContainText("Ready");
  await prompt.getByLabel("Message", { exact: true }).fill("Shorter, please");
  await page.keyboard.press("Enter");
  await expect(prompt.locator(".receipt")).toHaveText("Read");
  await expect(prompt.getByLabel("Message", { exact: true })).toHaveText("");
  // The turn shows on the window, and the prompt is in the chat.
  await expect(canvasWindow(page, "Checkout copy").locator(".canvas-window__bar .state-dot.tone-live")).toBeVisible();
  await expect(prompt).toContainText("Running");
  await prompt.getByRole("button", { name: "Open chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(page.locator(".message--owner", { hasText: "Shorter, please" })).toBeVisible();
  // An agent without a chat takes no prompt from here.
  await page.goto("/#/");
  // Back as it was, brought close to Checkout copy: Fit all shows the rest.
  await page.getByRole("button", { name: "Fit all" }).click();
  await canvasWindow(page, "aider").locator(".canvas-window__body").click();
  const none = page.getByRole("group", { name: "Prompt aider" });
  await expect(none).toContainText("no chat yet");
  await expect(none.getByLabel("Message", { exact: true })).toHaveCount(0);
});

test("double-clicking a window opens its chat, and a frame's header its project", async ({ page }) => {
  await open(page);
  // Not from a dialog the window's menu opened.
  await canvasWindow(page, "Training coach").getByRole("button", { name: "Actions for Training coach" }).click();
  await page.getByRole("menuitem", { name: "Usage & Context" }).click();
  await page.getByRole("dialog").getByRole("heading", { name: "Training coach" }).dblclick();
  await page.getByRole("dialog").getByRole("button", { name: "Close" }).click();
  await expect(page).not.toHaveURL(/#\/topic\//);
  await canvasWindow(page, "Training coach").locator(".canvas-window__body").dblclick();
  await expect(page).toHaveURL(/#\/topic\/t7$/);
  await expect(page.getByRole("main", { name: "Training coach" })).toBeVisible();
  await page.getByRole("button", { name: "Overview" }).click();
  await page.getByRole("group", { name: "acme-art.shop: Ready" }).dblclick();
  await expect(page).toHaveURL(/#\/project\/acme-art\.shop$/);
});

test("right-clicking a window, its title bar or its screen, opens its actions menu at the pointer and selects it", async ({ page }) => {
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  // Near the top of its screen: the window is as tall as its whole reply.
  const top = (await window.locator(".canvas-window__body").boundingBox())!;
  const at = { x: top.x + top.width / 2, y: top.y + 40 };
  await page.mouse.click(at.x, at.y, { button: "right" });
  await expect(page.getByRole("menu")).toBeVisible();
  await expectMenuAt(page, at);
  await expect(window).toHaveClass(/is-selected/);
  // The ⋯ button's own menu: its chat and a voice note first, then Interrupt, waiting for a turn, and the chat's actions with their confirmations.
  await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
  await expect(page.getByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
  await page.getByRole("menuitem", { name: "Stop agent" }).click();
  await expect(page.getByRole("dialog").getByRole("heading", { name: /Stop/ })).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
  await expect(window).toBeVisible();
  // The title bar too, with the menu at the pointer.
  const title = middle((await window.locator(".canvas-window__title").boundingBox())!);
  await page.mouse.click(title.x, title.y, { button: "right" });
  await expect(page.getByRole("menu")).toBeVisible();
  await expectMenuAt(page, title);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  // Another window's right-click selects that one, with its own menu.
  const photos = canvasWindow(page, "Product photos");
  const other = middle((await photos.locator(".canvas-window__body").boundingBox())!);
  await page.mouse.click(other.x, other.y, { button: "right" });
  await expect(photos).toHaveClass(/is-selected/);
  await expect(window).not.toHaveClass(/is-selected/);
  await expectMenuAt(page, other);
  await expect(page.getByRole("menuitem", { name: "Delete agent and chat" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  // The empty board shows nothing new; a frame's header offers its colors instead.
  const empty = await emptySpot(page);
  await page.mouse.click(empty.x, empty.y, { button: "right" });
  await page.waitForTimeout(300);
  await expect(page.getByRole("menu")).toHaveCount(0);
});

test("holding a press on a window opens its menu there, and the press neither drags, selects by click, nor opens the chat", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  const was = (await window.boundingBox())!;
  // Held on the title bar, which otherwise drags the window.
  const at = middle((await window.locator(".canvas-window__title").boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.waitForTimeout(250);
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(page.getByRole("menu")).toBeVisible();
  await expectMenuAt(page, at);
  await expect(window).toHaveClass(/is-selected/);
  // Moving and letting go after the hold moves nothing; the menu stays.
  await page.mouse.move(at.x + 160, at.y + 120, { steps: 6 });
  await page.mouse.up();
  await page.waitForTimeout(400);
  await expect(page.getByRole("menu")).toBeVisible();
  expect(moves).toHaveLength(0);
  expect((await window.boundingBox())!.y).toBeCloseTo(was.y, 0);
  await page.keyboard.press("Escape");
  // Held on its screen, as the second press of a double click, and let go on the window off the menu:
  // the menu opens, the chat does not, and the board stays put.
  const body = middle((await window.locator(".canvas-window__body").boundingBox())!);
  await page.mouse.click(body.x, body.y);
  await page.mouse.down({ clickCount: 2 });
  await expect(page.getByRole("menu")).toBeVisible();
  await page.mouse.move(body.x - 40, body.y - 20, { steps: 3 });
  await page.mouse.up({ clickCount: 2 });
  await page.waitForTimeout(400);
  await expect(page).not.toHaveURL(/#\/topic\//);
  await expect(page.getByRole("menu")).toBeVisible();
  expect((await window.boundingBox())!.x).toBeCloseTo(was.x, 0);
});

test("a press that moves before it is held still drags, and opens no menu", async ({ page }) => {
  const moves = agentsSent(page, "canvas_move");
  await open(page, "#/", nearTop);
  await sized(page);
  const window = canvasWindow(page, "Checkout copy");
  const at = middle((await window.locator(".canvas-window__title").boundingBox())!);
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.mouse.move(at.x + 40, at.y + 60, { steps: 4 });
  // Kept down well past the hold, after it moved.
  await page.waitForTimeout(800);
  await page.mouse.up();
  await expect.poll(() => moves.length).toBe(1);
  expect(moves[0].moves[0]).toMatchObject({ key: "k-t4" });
  expect(moves[0].moves[0].y).toBeGreaterThan(41);
  await expect(page.getByRole("menu")).toHaveCount(0);
  // Panning from a window's screen the same way moves the view, not the window, and opens nothing either.
  const body = middle((await window.locator(".canvas-window__body").boundingBox())!);
  const before = (await window.boundingBox())!;
  await page.mouse.move(body.x, body.y);
  await page.mouse.down();
  await page.mouse.move(body.x + 80, body.y, { steps: 4 });
  await page.waitForTimeout(800);
  await page.mouse.up();
  await expect.poll(async () => (await window.boundingBox())!.x).toBeGreaterThan(before.x + 60);
  await expect(page.getByRole("menu")).toHaveCount(0);
  expect(moves).toHaveLength(1);
});

test("the menu key and Shift+F10 open the selected window's menu below its ⋯ button", async ({ page }) => {
  await open(page, "#/", nearTop);
  await sized(page);
  // With no window selected they open nothing.
  await page.keyboard.press("Shift+F10");
  await expect(page.getByRole("menu")).toHaveCount(0);
  const window = canvasWindow(page, "Checkout copy");
  await window.locator(".canvas-window__body").click();
  await expect(window).toHaveClass(/is-selected/);
  // Brought close to read first.
  await settled(page);
  await page.keyboard.press("Shift+F10");
  await expect(page.getByRole("menu")).toBeVisible();
  const more = (await window.getByRole("button", { name: "Actions for Checkout copy" }).boundingBox())!;
  const layer = (await menuLayer(page).boundingBox())!;
  expect(layer.y).toBeCloseTo(more.y + more.height + 6, 0);
  expect(layer.x).toBeCloseTo(more.x + more.width - 220, 0);
  // It takes the keyboard, as the ⋯ button's does.
  await expect(page.getByRole("menuitem", { name: "Open chat" })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await page.keyboard.press("ContextMenu");
  await expect(page.getByRole("menu")).toBeVisible();
  await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
});

test("holding a press on a chat row or an overview agent opens its actions without opening the chat", async ({ page }) => {
  await open(page);
  // Let go off the menu, back on the row's link.
  const hold = async (target: ReturnType<Page["locator"]>) => {
    const at = middle((await target.boundingBox())!);
    await page.mouse.move(at.x, at.y);
    await page.mouse.down();
    await expect(page.getByRole("menu")).toBeVisible();
    await page.mouse.move(at.x - 20, at.y - 6, { steps: 3 });
    await page.mouse.up();
    await page.waitForTimeout(300);
    return at;
  };
  await expectMenuAt(page, await hold(row(page, "Master").locator(".row__title")));
  await expect(page.getByRole("menuitem", { name: "Send voice note" })).toBeVisible();
  await expect(page).not.toHaveURL(/#\/topic\//);
  await page.keyboard.press("Escape");
  // A quick click still opens the chat.
  await row(page, "Master").locator(".row__title").click();
  await expect(page).toHaveURL(/#\/topic\/master$/);
  await page.getByRole("button", { name: "Overview" }).click();
  const needs = page.getByRole("complementary", { name: "Overview panel" }).getByRole("region", { name: "Needs you" });
  await hold(needs.locator(".overview__link").first());
  await expect(page.getByRole("menuitem", { name: "Send voice note" })).toBeVisible();
  await expect(page).not.toHaveURL(/#\/topic\//);
});

test("no swipe goes back or forward over the board, which pans instead, and other screens keep the browser's", async ({ page }) => {
  await open(page);
  const viewport = page.locator(".canvas__viewport");
  await expect(viewport).toHaveCSS("touch-action", "none");
  for (const target of [viewport, page.locator("html"), page.locator("body")]) {
    await expect(target).toHaveCSS("overscroll-behavior-x", "none");
    await expect(target).toHaveCSS("overscroll-behavior-y", "none");
  }
  // A sideways wheel or trackpad swipe is never the browser's, over the board or its toolbar; an upward one over the toolbar is.
  await expect(page.getByRole("toolbar", { name: "Canvas" })).toBeVisible();
  const prevented = await page.evaluate(() =>
    [
      [".canvas__viewport", 80, 0],
      [".canvas__toolbar", -80, 4],
      [".canvas__toolbar", 0, 80],
    ].map(([selector, deltaX, deltaY]) => !document.querySelector(selector as string)!.dispatchEvent(new WheelEvent("wheel", { deltaX: deltaX as number, deltaY: deltaY as number, bubbles: true, cancelable: true }))),
  );
  expect(prevented).toEqual([true, true, false]);
  // Over the board it pans.
  const master = canvasWindow(page, "Master");
  const before = (await master.boundingBox())!;
  const board = (await viewport.boundingBox())!;
  await page.mouse.move(board.x + 40, board.y + board.height / 2);
  await page.mouse.wheel(-240, 0);
  await expect.poll(async () => (await master.boundingBox())!.x).toBeGreaterThan(before.x + 150);
  // Another screen keeps the page's own overscroll.
  await row(page, "Checkout copy").click();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
  await expect(page.locator("html")).toHaveCSS("overscroll-behavior-x", "auto");
  await expect(page.locator("body")).toHaveCSS("overscroll-behavior-x", "auto");
});

/** The board's offset every frame for `ms` milliseconds, timed in the page. */
const track = (page: Page, ms: number) =>
  page.evaluate(
    (ms) =>
      new Promise<{ t: number; x: number; y: number }[]>((resolve) => {
        const board = document.querySelector<HTMLElement>(".canvas__board")!;
        const path: { t: number; x: number; y: number }[] = [];
        const start = performance.now();
        const frame = (now: number) => {
          const m = /translate\(([-\d.]+)px, ([-\d.]+)px\)/.exec(board.style.transform)!;
          path.push({ t: now - start, x: Number(m[1]), y: Number(m[2]) });
          if (now - start < ms) requestAnimationFrame(frame);
          else resolve(path);
        };
        requestAnimationFrame(frame);
      }),
    ms,
  );

/** Drags a finger from a point by an offset in ten moves; held still for `still` milliseconds before it lifts, it lets go of no speed. */
async function swipe(page: Page, from: { x: number; y: number }, dx: number, dy: number, still = 0) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [from] });
  for (let i = 1; i <= 10; i++) {
    await page.waitForTimeout(16);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: from.x + (dx * i) / 10, y: from.y + (dy * i) / 10 }] });
  }
  if (still) await page.waitForTimeout(still);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await cdp.detach();
}

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true });

  test("a drag that starts in a window's chat or terminal pans the board, by mouse or finger, and a tap there still selects it", async ({ page }) => {
    const moves = agentsSent(page, "canvas_move");
    for (const mode of ["chat", "terminal"] as const) {
      await open(page, "#/", { ...nearTop, canvasMode: JSON.stringify(mode) });
      const window = canvasWindow(page, "Checkout copy");
      // On the reply's text in its chat, or on its terminal's screen.
      const inside = mode === "chat" ? window.locator(".glance .message--agent p").first() : window.getByLabel("Terminal screen");
      if (mode === "chat") await sized(page);
      await expect(inside).toBeVisible();
      // The mouse drags the board, not the window, and selects no text on the way.
      let before = await camera(page);
      await dragBy(page, inside, 120, -60, { x: 0.5, y: 0.5 });
      await movedBy(page, before, 120, -60);
      expect(await page.evaluate(() => getSelection()?.toString() ?? "")).toBe("");
      // So does a finger, the whole way: the window takes none of it.
      before = await camera(page);
      await swipe(page, middle((await inside.boundingBox())!), -150, 90, 150);
      await movedBy(page, before, -150, 90);
      await expect(page.getByRole("menu")).toHaveCount(0);
      await expect(window).not.toHaveClass(/is-selected/);
      // A tap there still selects it, and shows nothing over it.
      await page.waitForTimeout(400);
      const at = middle((await inside.boundingBox())!);
      await page.touchscreen.tap(at.x, at.y);
      await expect(window).toHaveClass(/is-selected/);
      await expect(window.getByRole("button", { name: "Open chat" })).toHaveCount(0);
      await expect(page.getByRole("menu")).toHaveCount(0);
    }
    expect(moves).toHaveLength(0);
  });

  test("a finger held on a window's chat opens its menu there, its chat and a voice note first, and lifting it opens nothing", async ({ page }) => {
    await open(page, "#/", nearTop);
    await sized(page);
    const window = canvasWindow(page, "Checkout copy");
    const at = middle((await window.locator(".glance .message--agent p").first().boundingBox())!);
    const finger = { x: Math.round(at.x), y: Math.round(at.y) };
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [finger] });
    await expect(page.getByRole("menu")).toBeVisible();
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await cdp.detach();
    await expectMenuAt(page, finger);
    await expect(page.getByRole("menuitem")).toHaveText(WINDOW_MENU);
    await expect(window).toHaveClass(/is-selected/);
    await page.waitForTimeout(400);
    await expect(page.getByRole("menu")).toBeVisible();
    await expect(page).toHaveURL(/#\/$/);
    // Its Voice note records one for it, there on the board.
    await page.getByRole("menuitem", { name: "Voice note" }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByRole("status", { name: "Recording" })).toBeVisible();
    await expect(dialog).toContainText("Checkout copy");
    await dialog.getByRole("button", { name: "Delete" }).click();
    await expect(page.locator("dialog[open]")).toHaveCount(0);
    await expect(page).toHaveURL(/#\/$/);
  });

  test("a flick glides on, slowing down, until a press or the wheel stops it; the press that stops it selects nothing", async ({ page }) => {
    await open(page, "#/", nearTop);
    await sized(page);
    const window = canvasWindow(page, "Checkout copy");
    const body = window.locator(".canvas-window__body");
    // Flicked up from the window's chat, the board goes on after the finger lifts, ever slower, then stops.
    const x = middle((await body.boundingBox())!).x;
    let before = await camera(page);
    await swipe(page, { x, y: 750 }, 0, -300);
    const path = await track(page, 2600);
    const at = (t: number) => path.find((p) => p.t >= t) ?? path.at(-1)!;
    const speed = (from: number, to: number) => (at(from).y - at(to).y) / (at(to).t - at(from).t);
    expect(path[0].y).toBeLessThanOrEqual(before.y - 298.5);
    expect(speed(0, 100)).toBeGreaterThan(0.2);
    expect(speed(300, 400)).toBeLessThan(speed(0, 100));
    expect(speed(600, 700)).toBeLessThan(speed(300, 400));
    expect(path.at(-1)!.y).toBeLessThan(path[0].y - 100);
    expect(path.at(-1)!.x).toBe(before.x);
    const ended = await camera(page);
    await page.waitForTimeout(200);
    expect(await camera(page)).toEqual(ended);

    // Flicked again, a tap on the window stops it there, and only stops it.
    await open(page, "#/", nearTop);
    await sized(page);
    before = await camera(page);
    await swipe(page, { x, y: 750 }, 0, -300);
    await page.waitForTimeout(80);
    const box = (await body.boundingBox())!;
    const tap = { x, y: (Math.max(box.y, 0) + Math.min(box.y + box.height, 1000)) / 2 };
    await page.touchscreen.tap(tap.x, tap.y);
    const stopped = await camera(page);
    expect(stopped.y).toBeLessThan(before.y - 300);
    await page.waitForTimeout(300);
    expect(await camera(page)).toEqual(stopped);
    expect(await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-window]")?.dataset.window, tap)).toBe("k-t4");
    await expect(window).not.toHaveClass(/is-selected/);
    // Once still, a tap selects as ever.
    await page.touchscreen.tap(tap.x, tap.y);
    await expect(window).toHaveClass(/is-selected/);

    // While it glides, the wheel takes over.
    await open(page, "#/", nearTop);
    await sized(page);
    before = await camera(page);
    await swipe(page, { x, y: 750 }, 0, -300);
    await page.mouse.move(x, 300);
    await page.mouse.wheel(0, 20);
    await page.waitForTimeout(100);
    const wheeled = await camera(page);
    await page.waitForTimeout(300);
    expect(await camera(page)).toEqual(wheeled);
    expect(wheeled.y).toBeLessThan(before.y - 300);
    // And the toolbar's buttons act at once, stopping it too. (Chrome itself drops the click of a tap
    // that ends a finger's flick, wherever it lands, so the mouse presses this one.)
    const zoom = await zoomText(page).textContent();
    await swipe(page, { x, y: 750 }, 0, -300);
    await page.getByRole("button", { name: "Zoom in" }).click();
    await expect(zoomText(page)).not.toHaveText(zoom!);
    const zoomed = await camera(page);
    await page.waitForTimeout(300);
    expect(await camera(page)).toEqual(zoomed);
  });

  test("a mouse's drag stops where it is let go; a flick glides on even with reduced motion", async ({ page }) => {
    await open(page, "#/", nearTop);
    await sized(page);
    const x = middle((await canvasWindow(page, "Checkout copy").locator(".canvas-window__body").boundingBox())!).x;
    let before = await camera(page);
    await page.mouse.move(x, 300);
    await page.mouse.down();
    await page.mouse.move(x, 560, { steps: 4 });
    await page.mouse.up();
    await movedBy(page, before, 0, 260);
    await page.waitForTimeout(300);
    await movedBy(page, before, 0, 260);
    // The owner wants motion whatever the setting: a flick still glides past where it was let go.
    await page.emulateMedia({ reducedMotion: "reduce" });
    before = await camera(page);
    await swipe(page, { x, y: 750 }, 0, -300);
    await page.waitForTimeout(800);
    expect((await camera(page)).y).toBeLessThan(before.y - 300 - 20);
  });
});

test("a click brings a window close to read with its prompt box docked under the board; a double click still opens its chat", async ({ page }) => {
  await open(page);
  await settled(page);
  const window = canvasWindow(page, "Checkout copy");
  const zoom = () => page.locator(".canvas__board").evaluate((b) => Number(/scale\(([-\d.]+)\)/.exec((b as HTMLElement).style.transform)![1]));
  const fitted = await zoom();
  await window.locator(".canvas-window__body").click();
  const prompt = page.getByRole("group", { name: "Prompt Checkout copy" });
  await expect(prompt).toBeVisible();
  await expect.poll(zoom).not.toBe(fitted);
  await settled(page);
  // Docked under the board, full width; the board ends where it starts.
  const viewport = (await page.locator(".canvas__viewport").boundingBox())!;
  const box = (await prompt.boundingBox())!;
  expect(Math.abs(box.y - (viewport.y + viewport.height))).toBeLessThanOrEqual(2);
  expect(Math.abs(box.width - viewport.width)).toBeLessThanOrEqual(2);
  // Its head: state and project, Open, the chat's actions, and ✕.
  await expect(prompt).toContainText("Ready · acme-art.shop");
  await expect(prompt.getByRole("button", { name: "Actions for Checkout copy" })).toBeVisible();
  await prompt.getByRole("button", { name: "Deselect" }).click();
  await expect(prompt).toHaveCount(0);
  // Fit all shows everything again, and a double click opens the chat, not a zoom.
  await page.getByRole("button", { name: "Fit all" }).click();
  await settled(page);
  await window.locator(".canvas-window__body").dblclick();
  await expect(page).toHaveURL(/#\/topic\/t4$/);
});

test("until the owner moves the board, it keeps every window in view as agents come", async ({ page }) => {
  await open(page);
  await settled(page);
  await fetch(`${MOCK}/topics?group=g-shop&n=3`);
  await expect(canvasWindow(page, "Extra agent 3")).toBeVisible();
  await settled(page);
  const viewport = (await page.locator(".canvas__viewport").boundingBox())!;
  for (const box of await page.locator("[data-window]").evaluateAll((els) => els.map((el) => { const r = el.getBoundingClientRect(); return { top: r.top, left: r.left, right: r.right, bottom: r.bottom }; }))) {
    expect(box.left).toBeGreaterThanOrEqual(viewport.x - 1);
    expect(box.right).toBeLessThanOrEqual(viewport.x + viewport.width + 1);
    expect(box.top).toBeGreaterThanOrEqual(viewport.y - 1);
    expect(box.bottom).toBeLessThanOrEqual(viewport.y + viewport.height + 1);
  }
});
