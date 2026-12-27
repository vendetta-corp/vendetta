import { ALL_AROUND, online, pressed, test } from "./helpers";
// The composer in a browser: where its buttons sit as a turn runs, and the strip on it. What each shows and does: src/ui/composer.test.tsx.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page, route: string, setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

/** With `COMPOSER_SHOTS=DIR`, keeps a picture of the composer for review. */
async function shot(page: Page, name: string) {
  const dir = process.env.COMPOSER_SHOTS;
  if (dir) await page.screenshot({ path: `${dir}/${name}.png` });
}

const row = (page: Page) => page.locator(".composer__row");
/** The row's buttons, without its model and context figures. */
const buttons = async (page: Page) => (await row(page).locator("button:not(.composer__setting)").evaluateAll((els) => els.map((el) => el.getAttribute("aria-label") ?? el.textContent?.trim())));

for (const size of [
  { name: "desktop", viewport: { width: 1600, height: 1000 } },
  { name: "phone", viewport: { width: 390, height: 844 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });

    test(`a running chat: voice, the mic and Stop, then Queue beside Send (${size.name})`, async ({ page }) => {
      await open(page, "#/topic/t1");
      await expect(page.locator(".strip")).toBeVisible();
      expect(await buttons(page)).toEqual(["Attach", "Voice mode", "Record a voice message", "Stop"]);
      // The slot at the row's end, which Send takes.
      const stopBox = (await row(page).getByRole("button", { name: "Stop" }).boundingBox())!;
      await shot(page, `running-empty-${size.name}`);

      const field = page.getByLabel("Message", { exact: true });
      await field.fill("after this");
      expect(await buttons(page)).toEqual(["Attach", "Queue for after this turn", "Send"]);
      const send = row(page).getByRole("button", { name: "Send", exact: true });
      const queue = row(page).getByRole("button", { name: "Queue for after this turn" });
      // Send takes Stop's place, under the same thumb; Queue is right beside it, and quieter.
      const sendBox = (await send.boundingBox())!;
      expect(sendBox).toEqual(stopBox);
      const queueBox = (await queue.boundingBox())!;
      if (size.name === "desktop") expect({ width: queueBox.width, height: queueBox.height }).toEqual({ width: sendBox.width, height: sendBox.height });
      // Under a finger, a press anywhere in 44 pixels is Send's.
      else expect(await pressed(send, 21)).toEqual(ALL_AROUND);
      expect(sendBox.x - (queueBox.x + queueBox.width)).toBeLessThan(16);
      const colors = async (el: typeof send) => el.evaluate((b) => getComputedStyle(b).backgroundColor);
      expect(await colors(queue)).not.toEqual(await colors(send));
      await expect(queue).toHaveAttribute("title", /Queue for after this turn \((Ctrl|⌘)\+Enter\)/);
      await shot(page, `running-typed-${size.name}`);

      // Send has no hidden menu: held or right-clicked, nothing opens.
      await send.click({ button: "right" });
      await expect(page.getByRole("menuitem")).toHaveCount(0);

      await queue.click();
      await expect(field).toHaveText("");
      await expect(page.locator(".queued__card")).toHaveCount(1);
      // With the text gone, Stop and the mic are back.
      expect(await buttons(page)).toEqual(["Attach", "Voice mode", "Record a voice message", "Stop"]);

      // Ctrl+Enter still queues.
      await field.fill("and this");
      await field.press("Control+Enter");
      // The newest shows; the strip counts them all.
      await expect(page.locator(".strip")).toContainText("2 queued");
      await expect(page.locator(".queued__card")).toHaveCount(1);
      await expect(page.locator(".queued__card")).toContainText("and this");

      if (size.name === "desktop") {
        // Its key shows beneath it.
        await field.fill("by its key");
        await expect(row(page).locator(".composer__hints--queue .key-hint")).toHaveText(/^(Ctrl|⌘)\+Enter$/);
      }
    });

    test(`an idle chat is as before: Send alone, with no menu (${size.name})`, async ({ page }) => {
      await open(page, "#/topic/t4");
      await expect(row(page).getByRole("button", { name: "Stop" })).toHaveCount(0);
      // Its buttons sit in one row beneath the field, voice before the mic at its end.
      expect(await buttons(page)).toEqual(["Attach", "Voice mode", "Record a voice message"]);
      const voice = (await row(page).getByRole("button", { name: "Voice mode" }).boundingBox())!;
      const mic = (await row(page).getByRole("button", { name: "Record a voice message" }).boundingBox())!;
      const box = (await page.locator(".composer__write").boundingBox())!;
      expect(voice.y).toBeGreaterThanOrEqual(box.y + box.height - 1);
      expect(voice.x + voice.width).toBeLessThanOrEqual(mic.x + 1);
      expect(Math.abs(voice.y + voice.height / 2 - (mic.y + mic.height / 2))).toBeLessThanOrEqual(1);
      await shot(page, `idle-${size.name}`);
      await page.getByLabel("Message", { exact: true }).fill("hello");
      // Idle, Queue has nothing to wait for: Send alone, with no hidden menu.
      expect(await buttons(page)).toEqual(["Attach", "Send"]);
      await row(page).getByRole("button", { name: "Send", exact: true }).click({ button: "right" });
      await expect(page.getByRole("menuitem")).toHaveCount(0);
    });
  });
}

// The strip is the message box's own top edge: one line, a hairline beneath it, as wide as the box;
// on a touch screen it and the box's buttons are tall enough for a finger.
for (const touch of [false, true]) {
  test.describe(touch ? "the strip on a touch screen" : "the strip with a mouse", () => {
    if (touch) test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

    test("is one line at the top of the message box", async ({ page }) => {
      await open(page, "#/");
      await page.evaluate(() => (location.hash = "#/topic/t1"));
      const strip = page.locator(".chat .strip");
      await expect(strip).toBeVisible();
      const at = (await strip.boundingBox())!;
      const box = (await page.locator(".chat .box").boundingBox())!;
      expect(Math.abs(at.y - box.y)).toBeLessThanOrEqual(1);
      expect(Math.abs(at.width - box.width)).toBeLessThanOrEqual(2);
      expect(at.height).toBeGreaterThanOrEqual(touch ? 44 : 32);
      expect(at.height).toBeLessThanOrEqual(touch ? 46 : 38);
      const voice = (await row(page).getByRole("button", { name: "Voice mode" }).boundingBox())!;
      if (!touch) return;
      expect(voice.width).toBeGreaterThanOrEqual(40);
      expect(voice.height).toBeGreaterThanOrEqual(44);
      expect(await pressed(row(page).getByRole("button", { name: "Stop" }), 21)).toEqual(ALL_AROUND);
    });
  });
}
