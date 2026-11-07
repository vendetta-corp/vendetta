// The web client on a phone's touch screen: swipe to reply, swipe actions,
// pull to refresh, the calendar's day swipe, dragging pins, and the board.
import { type Locator, type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

/** Opens the app on fresh fixtures, as the main spec does. */
async function open(page: Page, route = "#/", prefs: Record<string, string> = {}) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate((prefs) => {
    localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" }));
    for (const [k, v] of Object.entries(prefs)) localStorage.setItem(`muxscope.${k}`, v);
  }, prefs);
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached();
}

/** Requests of one type the page sends from now on, as `{ type, action, ... }`. */
function sent(page: Page, type: string): Record<string, unknown>[] {
  const frames: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === type) frames.push(frame);
      } catch {
        // Binary frames are uploads.
      }
    }),
  );
  return frames;
}

const middle = (box: { x: number; y: number; width: number; height: number }) => ({ x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height / 2) });

/** Drags a finger from a point by an offset in ten moves, then lifts it; `still` holds it before it lifts, so it lets go of no speed. */
async function swipe(page: Page, from: { x: number; y: number }, dx: number, dy: number, still = 60) {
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

/** The middle of the part of an element on screen. */
async function shown(page: Page, target: Locator) {
  await expect(target).toBeVisible();
  const box = (await target.boundingBox())!;
  const { height } = page.viewportSize()!;
  const top = Math.max(box.y, 0);
  const bottom = Math.min(box.y + box.height, height);
  return middle({ x: box.x, y: top, width: box.width, height: bottom - top });
}

/** Swipes across an element from the middle of its part on screen. */
async function swipeOn(page: Page, target: Locator, dx: number, dy = 0, still?: number) {
  await swipe(page, await shown(page, target), dx, dy, still);
}

test("swiping a message right past 60 replies to it; a shorter, slanted, or mouse drag does not", async ({ page }) => {
  await open(page, "#/topic/t4");
  const message = page.locator(".message--agent").last();
  const reply = page.locator(".composer__reply");
  await swipeOn(page, message.locator(".bubble"), 45);
  await expect(reply).toHaveCount(0);
  await swipeOn(page, message.locator(".bubble"), 100, 50);
  await expect(reply).toHaveCount(0);
  // A mouse drags no reply.
  const at = await shown(page, message.locator(".bubble"));
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  await page.mouse.move(at.x + 120, at.y, { steps: 6 });
  await page.mouse.up();
  await expect(reply).toHaveCount(0);
  await swipeOn(page, message.locator(".bubble"), 90, 10);
  await expect(reply).toBeVisible();
  // The message settles back where it was.
  await expect(message.locator(".message__stack")).not.toHaveAttribute("style", /translate/);
});
