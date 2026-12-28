// Usage & context kept current on the page's own clock while it shows, which needs a browser's
// clock and visibility. The queue, search, history, new agents, pins, renames, and usage read
// once: src/ui/chat-list.test.tsx.
import { expect } from "@playwright/test";
import { chatTitle, frames, MOCK, online, open, steady, test } from "./helpers";

test("keeps usage current while it shows, and says when its figures were read", async ({ page }) => {
  await page.addInitScript(() => {
    let state: DocumentVisibilityState = "visible";
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
    (window as unknown as { show: (shown: boolean) => void }).show = (shown) => {
      state = shown ? "visible" : "hidden";
      document.dispatchEvent(new Event("visibilitychange"));
    };
  });
  const reads = { count: 0 };
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(typeof payload === "string" ? payload : payload.toString());
        if (frame.type === "agents" && frame.action === "info" && frame.args?.topic === "t1") reads.count++;
      } catch {
        // Not a frame this test counts.
      }
    }),
  );
  const show = (shown: boolean) => page.evaluate((shown) => (window as unknown as { show: (s: boolean) => void }).show(shown), shown);
  await page.clock.install();
  // Opening the chat reads the agent's facts once, for its header and composer together; the inspector is hidden, as its Usage reads too.
  await open(page, "#/topic/t1", { inspectorOpen: "false" }, { "agents.info": 300 });
  await expect(page.getByRole("main", { name: "Web client parity" })).toContainText("Opus");
  expect(reads.count).toBe(1);
  await chatTitle(page, "Web client parity").click();
  await page.getByRole("menuitem", { name: "Usage & context" }).click();
  const dialog = page.getByRole("dialog", { name: "Web client parity" });
  const updated = dialog.locator(".usage__read");
  const refresh = dialog.getByRole("button", { name: "Refresh" });
  await expect(updated).toHaveText(/^Updated \d\d:\d\d:\d\d$/);
  await expect(dialog).toContainText("· From the agent's own records · as of 2 min ago");
  expect(reads.count).toBe(2);
  // Every 10 seconds on its own, saying when.
  const opened = (await updated.textContent())!;
  await page.clock.fastForward(10_000);
  await expect.poll(() => reads.count).toBe(3);
  await expect(updated).not.toHaveText(opened);
  await expect(updated).toHaveText(/^Updated \d\d:\d\d:\d\d$/);
  // Not while the page is hidden; at once when it shows again.
  const hidden = (await updated.textContent())!;
  await show(false);
  await page.clock.fastForward(20_000);
  expect(reads.count).toBe(3);
  await show(true);
  // Away over 5 s, the page replaces its link as it shows, and reads once it is back, the header and composer's facts too.
  await online(page);
  await expect.poll(() => reads.count).toBe(5);
  await expect(updated).toHaveText(/^Updated \d\d:\d\d:\d\d$/);
  await expect(updated).not.toHaveText(hidden);
  // Refresh shows it is reading, then when it read.
  const shown = (await updated.textContent())!;
  await page.clock.fastForward(2_000);
  await refresh.click();
  await expect(refresh).toBeDisabled();
  await expect(updated).toHaveText("Refreshing…");
  await expect.poll(() => reads.count).toBe(6);
  await expect(refresh).toBeEnabled();
  await expect(updated).toHaveText(/^Updated \d\d:\d\d:\d\d$/);
  await expect(updated).not.toHaveText(shown);
  // A failed refresh keeps the figures, with a toast, and says since when they are.
  const read = (await updated.textContent())!.replace("Updated ", "");
  await fetch(`${MOCK}/fail?request=agents.info&message=${encodeURIComponent("The agent's records are unreadable")}`);
  await refresh.click();
  await expect(page.locator(".toast")).toHaveCount(0);
  await expect(dialog.getByRole("alert")).toHaveText("Couldn't refresh: The agent's records are unreadable");
  await expect(updated).toHaveText(`Not updated since ${read}`);
  await expect(dialog.getByRole("region", { name: "Model" })).toContainText("Opus 5.5");
  expect(reads.count).toBe(7);
  // Its own rereads fail quietly.
  await page.clock.fastForward(10_000);
  await expect.poll(() => reads.count).toBe(8);
  await steady(() => page.locator(".toast").count());
  await expect(page.locator(".toast")).toHaveCount(0);
  await expect(updated).toHaveText(`Not updated since ${read}`);
  // Closed, it reads no more: the one read is the message box's, every 30 seconds while a turn runs.
  await dialog.getByRole("button", { name: "Close" }).click();
  await expect(dialog).toHaveCount(0);
  await page.clock.fastForward(30_000);
  await expect.poll(() => reads.count).toBe(9);
  await frames(page, 2);
  expect(reads.count).toBe(9);
});
