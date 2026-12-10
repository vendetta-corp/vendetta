// What needs a browser: the link replaced after the page was hidden, deflated frames, the terminal
// in a dialog below the inspector's width, Stopping's clock, and the menu's place at each size.
// Refresh, the terminal, stop, restart, and interrupt: src/ui/agent-actions.test.tsx.
import { expect } from "@playwright/test";
import { MOCK, open, row, online, test } from "./helpers";

test("replaces the connection when the page returns after a while hidden", async ({ page }) => {
  await page.addInitScript(() => {
    const Native = window.WebSocket;
    const counted = window as unknown as { sockets: number };
    counted.sockets = 0;
    window.WebSocket = class extends Native {
      constructor(url: string | URL, protocols?: string | string[]) {
        super(url, protocols);
        counted.sockets++;
      }
    };
    let state: DocumentVisibilityState = "visible";
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
    (window as unknown as { show: (shown: boolean) => void }).show = (shown) => {
      state = shown ? "visible" : "hidden";
      document.dispatchEvent(new Event("visibilitychange"));
    };
  });
  await page.clock.install();
  await open(page);
  const sockets = () => page.evaluate(() => (window as unknown as { sockets: number }).sockets);
  const show = (shown: boolean) => page.evaluate((shown) => (window as unknown as { show: (s: boolean) => void }).show(shown), shown);
  const before = await sockets();
  // A short look elsewhere keeps the connection.
  await show(false);
  await page.clock.fastForward(4_500);
  await show(true);
  expect(await sockets()).toBe(before);
  // Over 5 s away, as iOS counts it, the link is replaced.
  await show(false);
  await page.clock.fastForward(5_500);
  await show(true);
  await expect.poll(sockets).toBe(before + 1);
  await online(page);
});

test("takes long frames deflated and shows what they carry", async ({ page }) => {
  await page.addInitScript(() => {
    const Native = window.WebSocket;
    const counted = window as unknown as { binary: number };
    counted.binary = 0;
    window.WebSocket = class extends Native {
      constructor(url: string | URL, protocols?: string | string[]) {
        super(url, protocols);
        this.addEventListener("message", (event) => {
          if (event.data instanceof ArrayBuffer) counted.binary++;
        });
      }
    };
  });
  await open(page);
  // The snapshot is long enough to come deflated; the chat list is drawn from it.
  expect(await page.evaluate(() => (window as unknown as { binary: number }).binary)).toBeGreaterThan(0);
  await expect(row(page, "Checkout copy")).toBeVisible();
});

test("shows the terminal in a dialog on a narrower window, and offers no status check", async ({ page }) => {
  // Below 1280 pixels there is no inspector beside the chat.
  await page.setViewportSize({ width: 1200, height: 800 });
  await open(page, "#/topic/t4");
  await expect(page.getByRole("button", { name: "Check status" })).toHaveCount(0);
  await page.getByRole("button", { name: "View terminal" }).click();
  await expect(page.getByRole("dialog", { name: "Terminal" }).locator(".terminal pre")).toContainText("33 pass");
});

test("a Stop the agent outlives reads Stopping with its time, then Force stop ends it after confirming", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "agents") sent.push(frame);
      } catch {}
    }),
  );
  await page.clock.install();
  await open(page, "#/topic/t5");
  const more = () => page.getByRole("main", { name: "Product photos" }).getByRole("button", { name: "More", exact: true }).click();
  await more();
  await page.getByRole("menuitem", { name: "Stop agent" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Stop agent" }).click();
  // Its process runs on: the header reads Stopping, and the control counts from the Stop.
  await expect(page.locator(".chat__head").getByRole("status", { name: "Stopping" })).toBeVisible();
  await expect(row(page, "Product photos").getByRole("status", { name: "Stopping" })).toBeVisible();
  const control = page.locator(".inspector__actions").getByRole("button", { name: /^Stopping 0:0\d$/ });
  await expect(control).toBeDisabled();
  const first = await control.textContent();
  await page.clock.runFor(2000);
  await expect(control).not.toHaveText(first!);
  await more();
  await expect(page.getByRole("menuitem", { name: /^Stopping 0:0\d$/ })).toBeDisabled();
  await expect(page.getByRole("menuitem", { name: "Stop agent" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  // Past ten seconds, Force stop, which asks first.
  await page.clock.runFor(10_000);
  await expect(page.locator(".inspector__actions").getByRole("button", { name: "Force stop" })).toBeEnabled();
  await more();
  await page.getByRole("menuitem", { name: "Force stop" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading")).toHaveText("Force stop this agent?");
  await expect(dialog).toContainText("It didn't exit when stopped. Force stop ends its process now; what it was doing is lost. Its conversation is kept and resumes with your next prompt.");
  await dialog.getByRole("button", { name: "Force stop" }).click();
  await expect(page.locator(".chat__title")).toContainText("Exited");
  await expect(page.getByRole("status", { name: "Stopping" })).toHaveCount(0);
  expect(sent.filter((f) => f.action === "stop" || f.action === "force_stop").map((f) => [f.action, f.args])).toEqual([
    ["stop", { topic: "t5" }],
    ["force_stop", { topic: "t5" }],
  ]);
  await expect(page.locator(".toast")).toHaveCount(0);
});

test("puts Interrupt first in an agent chat's menu, usable only mid-turn", async ({ page }) => {
  const menu = page.getByRole("menu");
  for (const size of [{ width: 1280, height: 800 }, { width: 1920, height: 1080 }, { width: 5120, height: 2160 }, { width: 390, height: 844 }]) {
    await open(page, "#/topic/t1");
    await page.setViewportSize(size);
    await page.getByRole("main", { name: "Web client parity" }).getByRole("button", { name: "More", exact: true }).click();
    await expect(menu.getByRole("menuitem").first()).toHaveText("Interrupt");
    await expect(menu.getByRole("menuitem", { name: "Interrupt" })).toBeEnabled();
    await expect(menu.getByRole("menuitem", { name: "Interrupt" })).toBeInViewport();
    await page.keyboard.press("Escape");
  }
  // On a phone too, it ends the turn.
  await page.getByRole("main", { name: "Web client parity" }).getByRole("button", { name: "More", exact: true }).click();
  await menu.getByRole("menuitem", { name: "Interrupt" }).click();
  await expect(page.locator(".chat__title")).toContainText("Ready");
  // Its place stays put where there is no turn to end.
  await page.setViewportSize({ width: 1600, height: 1000 });
  await open(page, "#/topic/t2");
  await page.getByRole("main", { name: "Fix the HUD resize" }).getByRole("button", { name: "More", exact: true }).click();
  await expect(menu.getByRole("menuitem").first()).toHaveText("Interrupt");
  await expect(menu.getByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
  await page.keyboard.press("Escape");
  // Vendetta's own chat has no agent to interrupt.
  await page.goto("/#/root");
  await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
  await expect(menu.getByRole("menuitem").first()).toHaveText("Voice mode");
  await expect(menu.getByRole("menuitem", { name: "Interrupt" })).toHaveCount(0);
});
