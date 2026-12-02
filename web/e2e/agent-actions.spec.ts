// The web client against the mock endpoint: the connection, refresh, status, stop, restart, interrupt, and delete.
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

test("refreshes a chat to bring back a reply it missed", async ({ page }) => {
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/missed?topic=t4&text=${encodeURIComponent("The reply that got lost")}`);
  await expect(page.getByText("The reply that got lost")).toHaveCount(0);
  // The pill says how it went for 1.4 s: note every word it shows, so a slow check misses none.
  await page.evaluate(() => {
    const seen: string[] = ((window as unknown as { pill: string[] }).pill = []);
    new MutationObserver(() => {
      const text = document.querySelector(".pull-up--pill")?.textContent;
      if (text && seen.at(-1) !== text) seen.push(text);
    }).observe(document.body, { childList: true, subtree: true, characterData: true });
  });
  await page.getByRole("main", { name: "Checkout copy" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Refresh" }).click();
  await expect(page.getByRole("main", { name: "Checkout copy" }).getByText("The reply that got lost")).toBeVisible();
  await expect.poll(() => page.evaluate(() => (window as unknown as { pill: string[] }).pill)).toContain("Up to date");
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

test("refreshes with what it holds, so a snapshot leaves out history it has", async ({ page }) => {
  await page.addInitScript(() => {
    const sent = window.WebSocket.prototype.send;
    const hellos: Record<string, unknown>[] = [];
    (window as unknown as { hellos: typeof hellos }).hellos = hellos;
    window.WebSocket.prototype.send = function (data) {
      try {
        const frame = JSON.parse(String(data));
        if (frame.type === "hello") hellos.push(frame);
      } catch {}
      return sent.call(this, data);
    };
  });
  await open(page, "#/topic/master");
  const chat = page.getByRole("main", { name: "Master" });
  await expect(chat.getByText("What needs my attention today?")).toBeVisible();
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Refresh" }).click();
  await expect(page.locator(".pull-up--pill")).toHaveText("Up to date");
  const hello = await page.evaluate(() => (window as unknown as { hellos: { epoch: string; known?: string[] }[] }).hellos.at(-1));
  expect(hello?.epoch).toBe("");
  expect(hello?.known?.length).toBeGreaterThan(0);
  // Left out of the snapshot, the history it held is still shown.
  await expect(chat.getByText("What needs my attention today?")).toBeVisible();
});

test("previews a chat's end beside its menu", async ({ page }) => {
  await open(page);
  await row(page, "Checkout copy").click({ button: "right" });
  await expect(page.locator(".preview")).toContainText("Almost yours");
});

test("reads the terminal without posting in the chat; the inspector has no Status, its state already at its top", async ({ page }) => {
  await open(page, "#/topic/t4");
  const before = await page.locator(".message").count();
  await expect(page.locator(".inspector").getByRole("button", { name: "Status" })).toHaveCount(0);
  await page.locator(".inspector").getByRole("button", { name: "Terminal" }).click();
  await expect(page.locator(".inspector .terminal pre")).toContainText("33 pass");
  expect(await page.locator(".message").count()).toBe(before);
});

test("shows the terminal in a dialog on a narrower window, and offers no status check", async ({ page }) => {
  // Below 1280 pixels there is no inspector beside the chat.
  await page.setViewportSize({ width: 1200, height: 800 });
  await open(page, "#/topic/t4");
  await expect(page.getByRole("button", { name: "Check status" })).toHaveCount(0);
  await page.getByRole("button", { name: "View terminal" }).click();
  await expect(page.getByRole("dialog", { name: "Terminal" }).locator(".terminal pre")).toContainText("33 pass");
});

test("stops an agent after confirming, without a message in its chat", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "send" || frame.type === "agents") sent.push(frame);
      } catch {}
    }),
  );
  await open(page, "#/topic/t4", {}, { "agents.stop": 1200 });
  const before = await page.locator(".message").count();
  await page.getByRole("button", { name: "More", exact: true }).last().click();
  await page.getByRole("menuitem", { name: "Stop agent" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Stop agent" }).click();
  await expect(page.locator(".chat__head").getByRole("status", { name: "Stopping" })).toBeVisible();
  await expect(row(page, "Checkout copy").getByRole("status", { name: "Stopping" })).toBeVisible();
  await expect(page.locator(".chat__title")).toContainText("Exited");
  await expect(page.getByRole("status", { name: "Stopping" })).toHaveCount(0);
  expect(await page.locator(".message").count()).toBe(before);
  expect(sent.filter((f) => f.type === "send")).toEqual([]);
  expect(sent.filter((f) => f.action === "stop").map((f) => f.args)).toEqual([{ topic: "t4" }]);
  await expect(page.locator(".toast")).toHaveCount(0);
  // A refusal is shown as is, and the agent keeps running.
  await fetch(`${MOCK}/fail?request=agents.stop&message=${encodeURIComponent("Nothing was stopped: answer its question first.")}`);
  await row(page, "Web client parity").click();
  await page.getByRole("main", { name: "Web client parity" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Stop agent" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Stop agent" }).click();
  await expect(page.locator(".toast--error")).toHaveText("Nothing was stopped: answer its question first.");
  await expect(page.locator(".chat__title")).toContainText("Running");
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

test("an agent on an older build says so and restarts; a busy one restarts after confirming", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "agents" && frame.action === "restart") sent.push(frame.args);
      } catch {}
    }),
  );
  await open(page, "#/topic/t9");
  const label = "Claude 2.1.330 · update available";
  await expect(page.locator(".chat__head")).toContainText(label);
  await expect(row(page, "Pantry sync")).toContainText(label);
  await page.locator(".chat__actions").getByRole("button", { name: "Restart", exact: true }).click();
  await expect(page.locator(".toast")).toHaveText("Restarted");
  await expect(page.locator(".chat__head")).not.toContainText("update available");
  await expect(page.locator(".chat__actions").getByRole("button", { name: "Restart", exact: true })).toHaveCount(0);
  // Working, it asks first, then restarts it anyway.
  await open(page, "#/topic/t14");
  await page.getByRole("main", { name: "Endpoint examples" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Restart agent" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByRole("heading")).toHaveText("Restart this agent?");
  await expect(dialog).toContainText("It is working or waiting on a question. Restart it anyway? Its current turn stops.");
  await expect(page.locator(".toast--error")).toHaveCount(0);
  await dialog.getByRole("button", { name: "Restart" }).click();
  await expect(page.locator(".toast")).toHaveText("Restarted");
  await expect(page.locator(".chat__title")).toContainText("Ready");
  expect(sent).toEqual([{ topic: "t9" }, { topic: "t14" }, { topic: "t14", force: true }]);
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

test("interrupts a running agent's turn once, without a message in its chat", async ({ page }) => {
  const sent: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "send" || frame.type === "agents") sent.push(frame);
      } catch {}
    }),
  );
  await open(page, "#/topic/t1", {}, { "agents.interrupt": 1200 });
  const chat = page.getByRole("main", { name: "Web client parity" });
  const before = await page.locator(".message").count();
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Interrupt" }).click();
  await expect(page.locator(".chat__head").getByRole("status", { name: "Interrupting" })).toBeVisible();
  // While it is on its way, another cannot be sent.
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(page.locator(".chat__title")).toContainText("Ready");
  await expect(page.getByRole("status", { name: "Interrupting" })).toHaveCount(0);
  expect(await page.locator(".message").count()).toBe(before);
  expect(sent.filter((f) => f.type === "send")).toEqual([]);
  expect(sent.filter((f) => f.action === "interrupt").map((f) => f.args)).toEqual([{ topic: "t1" }]);
  await expect(page.locator(".toast")).toHaveCount(0);
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
});

test("shows why an interrupt was refused, and the turn goes on", async ({ page }) => {
  // The turn ends on its own before the interrupt reaches the agent.
  await open(page, "#/topic/t4", {}, { "agents.interrupt": 4000 });
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  await expect(page.locator(".chat__title")).toContainText("Running");
  await page.getByRole("main", { name: "Checkout copy" }).getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Interrupt" }).click();
  await expect(page.locator(".message--agent", { hasText: "Here is my answer" })).toBeVisible({ timeout: 8000 });
  await expect(page.locator(".toast--error")).toHaveText("The agent isn't working on a turn. Nothing was interrupted.", { timeout: 8000 });
  await expect(page.locator(".chat__title")).toContainText("Ready");
});
