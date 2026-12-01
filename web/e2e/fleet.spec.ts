// A coordinator that stops answering: the app connects to one of its workers
// directly with the same token, says so quietly, and moves back once the
// coordinator answers again (docs/app-protocol.md, "Workers").
import { type Page, expect } from "@playwright/test";
import { MOCK, online, row, test } from "./helpers";

/** Drives the mock's coordinator: `on&url=…`, `down`, `up`; answers how many sockets each endpoint has open. */
const fleet = async (...what: string[]): Promise<{ coordinator: number; worker: number }> =>
  (await fetch(`${MOCK}/fleet?${what.join("&")}`)).json();

/** Moves the page's clock a second at a time, letting real connections run between, until `done`. */
async function advanceUntil(page: Page, done: () => Promise<boolean>, what: string, seconds = 60) {
  for (let second = 0; second < seconds; second++) {
    if (await done()) return;
    await page.clock.runFor(1000);
    await page.waitForTimeout(100);
  }
  if (!(await done())) throw new Error(`Not within ${seconds} s of the page's clock: ${what}`);
}

test.setTimeout(90_000);

/** Pairs the page with the coordinator, which names worker desk on the mock's own origin, another than
 * the page's, and serves the page with the app plugin's policy naming `workers` (vite.config.ts). */
async function pairWithFleet(page: Page, workers: string[]) {
  await page.clock.install();
  await fetch(`${MOCK}/reset`);
  await page.goto(`/?policy=${encodeURIComponent(workers.join(","))}`);
  await fleet("on", `url=${encodeURIComponent(`${MOCK.replace(/^http/, "ws")}/v1?worker=desk`)}`);
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.reload();
  await online(page);
}

test("the page's policy lets it fall back to a worker on another origin, and only to one it names", async ({ page }) => {
  const worker = MOCK.replace(/^http/, "ws");
  const refused: string[] = [];
  page.on("console", (message) => { if (/Content Security Policy/.test(message.text())) refused.push(message.text()); });
  await pairWithFleet(page, [worker, MOCK]);
  await fleet("down");
  const direct = page.getByRole("status").filter({ hasText: "Direct to desk" });
  await advanceUntil(page, async () => (await direct.count()) > 0, "the worker on another origin to serve");
  await online(page);
  expect(await fleet()).toEqual({ coordinator: 0, worker: 1 });
  await expect(row(page, "Release notes").first()).toBeVisible();
  expect(refused).toEqual([]);
  await fleet("up");
});

test("a policy without the worker's origin refuses the fallback", async ({ page }) => {
  const refused: string[] = [];
  page.on("console", (message) => { if (/Content Security Policy/.test(message.text())) refused.push(message.text()); });
  await pairWithFleet(page, []);
  await fleet("down");
  await advanceUntil(page, async () => refused.some((text) => text.includes("connect-src")), "the browser to refuse the worker", 30);
  expect((await fleet()).worker).toBe(0);
  await expect(page.getByRole("status").filter({ hasText: "Direct to" })).toHaveCount(0);
  await fleet("up");
});

test("a silent coordinator hands over to its worker, shown as Direct to desk, and the app moves back once it answers", async ({ page }) => {
  await page.clock.install();
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  const host = await page.evaluate(() => location.host);
  await fleet("on", `url=${encodeURIComponent(`ws://${host}/v1?worker=desk`)}`);
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.reload();
  await online(page);
  const direct = page.getByRole("status").filter({ hasText: "Direct to desk" });
  await expect(direct).toHaveCount(0);
  expect(await fleet()).toEqual({ coordinator: 1, worker: 0 });

  // Silent for a few seconds, it is still the coordinator the app waits for.
  await fleet("down");
  await page.clock.runFor(4000);
  expect((await fleet()).worker).toBe(0);
  // Past 10 s, the worker serves: the same chats, from a fresh snapshot.
  await advanceUntil(page, async () => (await direct.count()) > 0, "the worker to serve");
  await online(page);
  expect(await fleet()).toEqual({ coordinator: 0, worker: 1 });
  await expect(row(page, "Release notes").first()).toBeVisible();
  // Tapped, it says why.
  await direct.click();
  await expect(page.getByRole("dialog", { name: "Direct to desk" })).toContainText(
    "Your coordinator isn’t answering, so this browser talks to desk directly. It moves back once the coordinator answers.",
  );
  await page.keyboard.press("Escape");

  // Back, it is tried within 30 s and the app moves to it again.
  await fleet("up");
  await advanceUntil(page, async () => (await direct.count()) === 0 && (await fleet()).coordinator === 1, "the move back", 45);
  await online(page);
  await expect.poll(async () => (await fleet()).worker).toBe(0);
});

test("a pairing whose server names no workers stays with it, however long it is silent", async ({ page }) => {
  await page.clock.install();
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.reload();
  await online(page);
  await fleet("down");
  for (let second = 0; second < 15; second++) {
    await page.clock.runFor(1000);
    await page.waitForTimeout(50);
  }
  expect((await fleet()).worker).toBe(0);
  await expect(page.getByRole("status").filter({ hasText: "Direct to" })).toHaveCount(0);
  await fleet("up");
  await advanceUntil(page, async () => (await page.locator(".link-dot.link-online").count()) > 0, "the reconnect");
  expect(await fleet()).toEqual({ coordinator: 1, worker: 0 });
});

test("while direct to desk, another worker's chat reads unreachable, its row and its chat, until the coordinator is back", async ({ page }) => {
  await page.clock.install();
  await fetch(`${MOCK}/reset`);
  // Checkout copy runs on worker vm, which desk cannot reach without the coordinator.
  await fetch(`${MOCK}/on-workers`);
  await page.goto("/");
  const host = await page.evaluate(() => location.host);
  await fleet("on", `url=${encodeURIComponent(`ws://${host}/v1?worker=desk`)}`);
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.reload();
  await online(page);
  const away = row(page, "Checkout copy").first();
  // Its project runs on vm alone: the header names vm, the row nothing while it is reachable.
  await expect(away).toBeVisible();
  await expect(away.locator(".worker-mark")).toHaveCount(0);

  await fleet("down");
  const direct = page.getByRole("status").filter({ hasText: "Direct to desk" });
  await advanceUntil(page, async () => (await direct.count()) > 0, "the worker to serve");
  await online(page);
  await expect(away.getByRole("img", { name: "On vm, unreachable" })).toBeVisible();
  await expect(row(page, "Release notes").first().getByText("unreachable")).toHaveCount(0);
  await away.click();
  const note = page.getByRole("status").filter({ hasText: "vm can't be reached while the coordinator is down" });
  await expect(note).toBeVisible();
  await expect(page.locator(".chat__head .chat__state")).toHaveText("Unreachable");
  await expect(page.getByRole("textbox", { name: "Message" })).toHaveCount(0);
  // Nothing reaches the agent: no terminal to read, no agent to stop.
  await expect(page.locator(".inspector__actions").getByRole("button", { name: "Terminal" })).toHaveCount(0);
  await expect(page.locator(".inspector__actions").getByRole("button", { name: "Stop" })).toHaveCount(0);
  await expect(page.locator(".inspector__actions").getByRole("button", { name: "Team" })).toBeVisible();
  await page.screenshot({ path: `test-results/worker-unreachable-${test.info().project.name}.png` });

  await fleet("up");
  await advanceUntil(page, async () => (await direct.count()) === 0 && (await fleet()).coordinator === 1, "the move back", 45);
  await online(page);
  await expect(note).toHaveCount(0);
  await expect(page.getByRole("textbox", { name: "Message" })).toHaveCount(1);
  await expect(page.locator(".inspector__actions").getByRole("button", { name: "Stop" })).toBeVisible();
  // Its project runs on vm alone: the header names vm, the row nothing while it is reachable.
  await expect(away).toBeVisible();
  await expect(away.locator(".worker-mark")).toHaveCount(0);
});

test("an open chat and its draft survive a switch to the worker and back, though each endpoint numbers its chats itself", async ({ page }) => {
  await page.clock.install();
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  const host = await page.evaluate(() => location.host);
  await fleet("on", `url=${encodeURIComponent(`ws://${host}/v1?worker=desk`)}`, "renumber");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.reload();
  await online(page);
  await row(page, "Release notes").first().click();
  const open = await page.evaluate(() => location.hash);
  expect(open).toMatch(/^#\/topic\//);
  const composer = page.getByRole("textbox", { name: "Message" });
  await composer.fill("half a thought");
  const head = page.locator(".chat__head");
  await expect(head).toContainText("Release notes");

  // Direct to desk: its snapshot names the chat `w…`; the chat stays open, its draft with it.
  await fleet("down");
  const direct = page.getByRole("status").filter({ hasText: "Direct to desk" });
  await advanceUntil(page, async () => (await direct.count()) > 0, "the worker to serve");
  await online(page);
  await expect.poll(() => page.evaluate(() => location.hash)).toBe(open.replace("#/topic/", "#/topic/w"));
  await expect(head).toContainText("Release notes");
  await expect(page.getByText("This chat is gone")).toHaveCount(0);
  await expect(composer).toHaveText("half a thought");

  // Back on the coordinator: the coordinator's id again, the draft still there.
  await fleet("up");
  await advanceUntil(page, async () => (await direct.count()) === 0 && (await fleet()).coordinator === 1, "the move back", 45);
  await online(page);
  await expect.poll(() => page.evaluate(() => location.hash)).toBe(open);
  await expect(head).toContainText("Release notes");
  await expect(composer).toHaveText("half a thought");
});

test("a vm chat open across a switch to the worker and back keeps its messages, its draft, and the page", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.clock.install();
  await fetch(`${MOCK}/reset`);
  // Checkout copy runs on worker vm; each endpoint numbers its chats itself.
  await fetch(`${MOCK}/on-workers`);
  await page.goto("/");
  const host = await page.evaluate(() => location.host);
  // desk's own transcript holds an older message than the coordinator sent: the carried ones then reorder.
  await fleet("on", `url=${encodeURIComponent(`ws://${host}/v1?worker=desk`)}`, "renumber", "early");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.reload();
  await online(page);
  await row(page, "Checkout copy").first().click();
  const open = await page.evaluate(() => location.hash);
  expect(open).toMatch(/^#\/topic\//);
  const head = page.locator(".chat__head");
  await expect(head).toContainText("Checkout copy");
  const messages = page.locator(".message");
  await expect(messages.first()).toBeVisible();
  const shown = await messages.count();
  const composer = page.getByRole("textbox", { name: "Message" });
  await composer.fill("half a thought");

  await fleet("down");
  const direct = page.getByRole("status").filter({ hasText: "Direct to desk" });
  await advanceUntil(page, async () => (await direct.count()) > 0, "the worker to serve");
  await online(page);
  await expect.poll(() => page.evaluate(() => location.hash)).toBe(open.replace("#/topic/", "#/topic/w"));
  await expect(head).toContainText("Checkout copy");
  // Out of reach while direct, though desk names no worker for it: the coordinator named vm. No composer; the draft waits.
  await expect(page.locator(".chat__head .chat__state")).toHaveText("Unreachable");
  await expect(composer).toHaveCount(0);
  await expect.poll(() => messages.count()).toBeGreaterThanOrEqual(shown);

  // The coordinator, just started, names the chat's conversation only after its snapshot.
  await fleet("late", "up");
  await advanceUntil(page, async () => (await direct.count()) === 0 && (await fleet()).coordinator === 1, "the move back", 45);
  await online(page);
  // Until it names the conversation, the chat waits open: never the list, never gone.
  await expect(page.locator(".chat--empty")).toContainText("Loading the chat");
  expect(await page.evaluate(() => location.hash)).toBe(open.replace("#/topic/", "#/topic/w"));
  await fleet("named");
  await expect.poll(() => page.evaluate(() => location.hash)).toBe(open);
  await expect(head).toContainText("Checkout copy");
  await expect.poll(() => messages.count()).toBeGreaterThanOrEqual(shown);
  // desk's own older message, which the coordinator never sends, waited for the late key.
  await expect(page.getByText("From desk's own transcript.")).toBeVisible();
  await expect(composer).toHaveText("half a thought");
  expect(errors).toEqual([]);
});

test("on the coordinator, a worker that drops off reads unreachable on its chats until it links again", async ({ page }) => {
  await page.clock.install();
  await fetch(`${MOCK}/reset`);
  // Checkout copy runs on worker vm.
  await fetch(`${MOCK}/on-workers`);
  await page.goto("/");
  const host = await page.evaluate(() => location.host);
  await fleet("on", `url=${encodeURIComponent(`ws://${host}/v1?worker=desk`)}`);
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.reload();
  await online(page);
  const away = row(page, "Checkout copy").first();
  // Its project runs on vm alone: the header names vm, the row nothing while it is reachable.
  await expect(away).toBeVisible();
  await expect(away.locator(".worker-mark")).toHaveCount(0);
  await away.click();
  await expect(page.getByRole("textbox", { name: "Message" })).toBeVisible();

  // vm drops off; the coordinator still answers.
  await fleet("vm=unreachable");
  await expect(away.getByRole("img", { name: "On vm, unreachable" })).toBeVisible();
  await expect(row(page, "Release notes").first().getByText("unreachable")).toHaveCount(0);
  const note = page.getByRole("status").filter({ hasText: "vm isn't linked to the coordinator" });
  await expect(note).toBeVisible();
  await expect(page.locator(".chat__head .chat__state")).toHaveText("Unreachable");
  await expect(page.getByRole("textbox", { name: "Message" })).toHaveCount(0);
  await expect(page.locator(".inspector__actions").getByRole("button", { name: "Stop" })).toHaveCount(0);
  await expect(page.getByRole("status").filter({ hasText: "Direct to" })).toHaveCount(0);
  expect(await fleet()).toEqual({ coordinator: 1, worker: 0 });
  await page.screenshot({ path: `test-results/worker-dropped-${test.info().project.name}.png` });

  // It links again.
  await fleet("vm=linked");
  await expect(note).toHaveCount(0);
  await expect(page.getByRole("textbox", { name: "Message" })).toBeVisible();
  // Its project runs on vm alone: the header names vm, the row nothing while it is reachable.
  await expect(away).toBeVisible();
  await expect(away.locator(".worker-mark")).toHaveCount(0);
});
