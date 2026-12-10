// Plugin UI in a browser: a patch moving a dashboard card animates it there.
// The page's logic: src/ui/plugin-ui.test.tsx.
import { inflateRawSync } from "node:zlib";
import { type Page, expect } from "@playwright/test";
import { MOCK, open, sentFrames, test } from "./helpers";

const dash = (page: Page) => page.getByRole("main", { name: "Overview" });
const lane = (page: Page, name: string) => dash(page).getByRole("region", { name, exact: true });

/** The plugin UI frames the page receives; long ones come deflated. */
function receivedUi(page: Page) {
  const frames: Record<string, any>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framereceived", ({ payload }) => {
      try {
        const frame = JSON.parse(typeof payload === "string" ? payload : inflateRawSync(payload).toString());
        if (String(frame.type).startsWith("ui")) frames.push(frame);
      } catch {}
    }),
  );
  return frames;
}

test.use({ viewport: { width: 1280, height: 800 } });

test("a patch moves a card to another lane under the same key, animated", async ({ page }) => {
  const frames = receivedUi(page);
  const opened = sentFrames(page, ["ui_open"]);
  await open(page, "#/");
  const copy = lane(page, "Ready").getByRole("group", { name: "Checkout copy" });
  await expect(copy).toBeVisible();
  const key = await copy.getAttribute("data-card");
  expect(key).toMatch(/^agent:/);
  await page.evaluate(() => {
    const seen = { moves: 0 };
    (window as unknown as { seen: typeof seen }).seen = seen;
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (...args: Parameters<typeof animate>) {
      if ((this as HTMLElement).classList?.contains("is-ghost")) seen.moves++;
      return animate.apply(this, args);
    };
  });
  const asked = opened.length;
  await fetch(`${MOCK}/state?topic=t4&state=running`);
  const moved = lane(page, "Working").getByRole("group", { name: "Checkout copy" });
  await expect(moved).toBeVisible();
  await expect(moved).toHaveAttribute("data-card", key!);
  await expect(lane(page, "Ready").getByRole("group", { name: "Checkout copy" })).toHaveCount(0);
  // It came as a patch that set the two lanes, not as a page asked for again.
  await expect.poll(() => frames.filter((f) => f.type === "ui_patch" && f.set?.["lane:working"]?.children?.includes(key)).length).toBeGreaterThan(0);
  expect(opened.length).toBe(asked);
  expect(await page.evaluate(() => (window as unknown as { seen: { moves: number } }).seen.moves)).toBeGreaterThan(0);
});
