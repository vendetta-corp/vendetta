import { test, online } from "./helpers";
// Icons and placeholders centred by geometry, not by font metrics: measured in Chromium
// and WebKit (iOS Safari and Brave), whose fonts differ, at phone size.
import { type Locator, type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, userAgent: IPHONE, deviceScaleFactor: 3 });

async function open(page: Page, route: string) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

const centre = (b: { x: number; y: number; width: number; height: number }) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 });

/** The button's icon sits in its middle, within a pixel each way. */
async function expectCentred(button: Locator, name: string) {
  await expect(button, name).toBeVisible();
  const outer = (await button.boundingBox())!;
  const icon = (await button.locator("svg").first().boundingBox())!;
  const [a, b] = [centre(outer), centre(icon)];
  expect(Math.abs(a.x - b.x), `${name}: icon ${b.x.toFixed(1)} vs button ${a.x.toFixed(1)} across`).toBeLessThanOrEqual(1);
  expect(Math.abs(a.y - b.y), `${name}: icon ${b.y.toFixed(1)} vs button ${a.y.toFixed(1)} down`).toBeLessThanOrEqual(1);
}

test("a chat's header buttons, composer buttons, and placeholder are centred", async ({ page }) => {
  // An idle chat: Attach, voice and the mic in a row beneath the field.
  await open(page, "#/topic/t2");
  await expectCentred(page.getByRole("link", { name: "Chats" }), "back");
  await expectCentred(page.locator(".chat__head").getByRole("button", { name: "More" }), "more");
  const row = page.locator(".composer__row");
  await expectCentred(row.getByRole("button", { name: "Attach" }), "attach");
  await expectCentred(row.getByRole("button", { name: "Voice mode" }), "voice");
  await expectCentred(row.getByRole("button", { name: "Record a voice message" }), "mic");
  // The one line of the empty field: its line box in the middle of the field.
  const field = page.locator(".composer .composer__field");
  const line = await field.evaluate((el) => {
    const s = getComputedStyle(el);
    const r = el.getBoundingClientRect();
    const top = r.top + parseFloat(s.borderTopWidth) + parseFloat(s.paddingTop);
    const bottom = r.bottom - parseFloat(s.borderBottomWidth) - parseFloat(s.paddingBottom);
    return { line: parseFloat(s.lineHeight), centre: (top + bottom) / 2, box: r.top + r.height / 2, content: bottom - top, font: parseFloat(s.fontSize) };
  });
  expect(line.font, "16px or Safari zooms into it").toBeGreaterThanOrEqual(16);
  expect(Math.abs(line.content - line.line), "one line fills the field's content box").toBeLessThanOrEqual(1);
  expect(Math.abs(line.centre - line.box), "the line box is the field's middle").toBeLessThanOrEqual(1);
  // With text, the send button takes the mic's place.
  await field.fill("hello");
  await expectCentred(row.getByRole("button", { name: "Send", exact: true }), "send");
});

test("a running chat's Stop and mic, then Send in Stop's place, are centred", async ({ page }) => {
  await open(page, "#/topic/t1");
  const row = page.locator(".composer__row");
  await expectCentred(row.getByRole("button", { name: "Stop" }), "stop");
  const mic = row.getByRole("button", { name: "Record a voice message" });
  await expectCentred(mic, "mic");
  // What ends the turn or the message is at the row's end: Send takes Stop's place.
  const before = (await row.getByRole("button", { name: "Stop" }).boundingBox())!;
  await page.locator(".composer .composer__field").fill("after this");
  const send = row.getByRole("button", { name: "Send", exact: true });
  await expectCentred(send, "send");
  expect(await send.boundingBox(), "Send takes Stop's place exactly").toEqual(before);
});

test("the tab bar's buttons are centred", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "#/");
  const bar = page.locator(".tabbar");
  // Each button's icon is centred across it; its label sits beneath.
  for (const name of ["Inbox", "Tasks", "Voice", "More"]) {
    const button = bar.getByRole("button", { name: new RegExp(`^${name}`) });
    await expect(button, name).toBeVisible();
    const [outer, icon] = [(await button.boundingBox())!, (await button.locator("svg").first().boundingBox())!];
    expect(Math.abs(centre(outer).x - centre(icon).x), `${name}: icon across`).toBeLessThanOrEqual(1);
  }
});
