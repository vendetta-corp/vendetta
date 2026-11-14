// The composer while a turn runs: Stop and the mic with nothing typed, then Send alone, held for Queue and Stop.
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page, route: string, setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
}

/** With `COMPOSER_SHOTS=DIR`, keeps a picture of the composer for review. */
async function shot(page: Page, name: string) {
  const dir = process.env.COMPOSER_SHOTS;
  if (dir) await page.screenshot({ path: `${dir}/${name}.png` });
}

const row = (page: Page) => page.locator(".composer__row");
const buttons = async (page: Page) => (await row(page).getByRole("button").evaluateAll((els) => els.map((el) => el.getAttribute("aria-label") ?? el.textContent?.trim())));

for (const size of [
  { name: "desktop", viewport: { width: 1600, height: 1000 } },
  { name: "phone", viewport: { width: 390, height: 844 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });

    test(`a running chat: Stop and the mic, then Send alone held for Queue and Stop (${size.name})`, async ({ page }) => {
      await open(page, "#/topic/t1");
      await expect(page.locator(".working")).toBeVisible();
      expect(await buttons(page)).toEqual(["Attach", "Stop", "Record a voice message"]);
      // The mic's slot (its wrapper), which Send takes.
      const micBox = (await row(page).locator(".voice-button").boundingBox())!;
      const empty = (await row(page).locator(".composer__field").boundingBox())!;
      await expect(page.locator(".composer").getByRole("button", { name: "Voice", exact: true })).toHaveCount(0);
      await shot(page, `running-empty-${size.name}`);

      const field = page.getByLabel("Message", { exact: true });
      await field.fill("after this");
      expect(await buttons(page)).toEqual(["Attach", "Send"]);
      const send = row(page).getByRole("button", { name: "Send", exact: true });
      // Send takes the mic's place, under the same thumb; the field takes Stop's width and keeps its place.
      expect(await send.boundingBox()).toEqual(micBox);
      const typed = (await row(page).locator(".composer__field").boundingBox())!;
      expect(typed.x).toBe(empty.x);
      expect(typed.width).toBeGreaterThan(empty.width);
      await shot(page, `running-typed-${size.name}`);

      await send.click({ button: "right" });
      expect((await page.getByRole("menuitem").allInnerTexts()).map((t) => t.trim())).toEqual(["Queue for after this turn", "Stop"]);
      // The picture after the menu's entrance has settled.
      if (process.env.COMPOSER_SHOTS) await page.waitForTimeout(400);
      await shot(page, `running-menu-${size.name}`);
      await page.getByRole("menuitem", { name: "Queue for after this turn" }).click();
      await expect(field).toHaveText("");
      await expect(page.locator(".working__queue")).toContainText("1 queued");

      // Ctrl+Enter still queues.
      await field.fill("and this");
      await field.press("Control+Enter");
      await expect(page.locator(".working__queue")).toContainText("2 queued");

      // Held, Send's menu stops the turn, and the typed text stays.
      await field.fill("not yet");
      const box = (await send.boundingBox())!;
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      await page.mouse.down();
      await expect(page.getByRole("menuitem", { name: "Stop" })).toBeVisible();
      await page.mouse.up();
      await page.getByRole("menuitem", { name: "Stop" }).click();
      await expect(page.getByRole("status").filter({ hasText: "Interrupted" })).toBeVisible();
      await expect(field).toHaveText("not yet");
      await expect(page.locator(".message--owner", { hasText: "not yet" })).toHaveCount(0);
    });

    test(`a running chat's Send sends at once; with a photo its menu is Stop alone (${size.name})`, async ({ page }) => {
      await open(page, "#/topic/t1");
      const field = page.getByLabel("Message", { exact: true });
      await field.fill("now, please");
      await row(page).getByRole("button", { name: "Send", exact: true }).click();
      await expect(page.locator(".message--owner").last()).toContainText("now, please");
      expect(await buttons(page)).toEqual(["Attach", "Stop", "Record a voice message"]);
      const png = await page.evaluate(() => {
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 8;
        return canvas.toDataURL("image/png").split(",")[1];
      });
      await page.locator("input[type=file][accept='image/*,video/*']:not([capture])").setInputFiles({ name: "a.png", mimeType: "image/png", buffer: Buffer.from(png, "base64") });
      await expect(page.getByLabel("Attachments").locator(".tray__item")).toHaveCount(1);
      await row(page).getByRole("button", { name: "Send", exact: true }).click({ button: "right" });
      expect((await page.getByRole("menuitem").allInnerTexts()).map((t) => t.trim())).toEqual(["Stop"]);
    });

    test(`without transcription, a running chat's empty composer has Stop alone (${size.name})`, async ({ page }) => {
      await open(page, "#/topic/t1", ["/features?transcription=false"]);
      expect(await buttons(page)).toEqual(["Attach", "Stop"]);
    });

    test(`an idle chat is as before: Send with a menu to send now or queue (${size.name})`, async ({ page }) => {
      await open(page, "#/topic/t4");
      await expect(row(page).getByRole("button", { name: "Stop" })).toHaveCount(0);
      // Voice is a chip above the field, at its left, not a button inside it.
      const voice = page.locator(".composer").getByRole("button", { name: "Voice", exact: true });
      await expect(voice).toBeVisible();
      expect(await buttons(page)).toEqual(["Attach", "Record a voice message"]);
      const chip = (await voice.boundingBox())!;
      const box = (await row(page).boundingBox())!;
      expect(chip.y + chip.height).toBeLessThanOrEqual(box.y);
      expect(Math.abs(chip.x - box.x)).toBeLessThanOrEqual(1);
      await shot(page, `idle-${size.name}`);
      await page.getByLabel("Message", { exact: true }).fill("hello");
      await row(page).getByRole("button", { name: "Send", exact: true }).click({ button: "right" });
      expect((await page.getByRole("menuitem").allInnerTexts()).map((t) => t.trim())).toEqual(["Send now", "Queue for after this turn"]);
    });
  });
}

test("a mouse's attach menu has no camera entry", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.getByRole("button", { name: "Attach" }).click();
  await expect(page.getByRole("menuitem")).toHaveText(["Photos", "File"]);
});

// The working line sits on the message box as part of it: one short line, no rule above it or
// the box, Voice a bare icon; on a touch screen both are the 44 pixels a finger needs, no more.
for (const touch of [false, true]) {
  test.describe(touch ? "the working line on a touch screen" : "the working line with a mouse", () => {
    if (touch) test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 } });

    test("is one line on the message box, with no rules around it", async ({ page }) => {
      await open(page, "#/");
      await page.evaluate(() => (location.hash = "#/topic/t1"));
      const line = page.locator(".chat .working");
      await expect(line).toBeVisible();
      const bottom = page.locator(".chat__bottom");
      expect(await bottom.evaluate((el) => getComputedStyle(el).borderTopColor)).toBe("rgba(0, 0, 0, 0)");
      expect(await line.evaluate((el) => getComputedStyle(el).borderTopStyle + getComputedStyle(el).borderBottomStyle)).toBe("nonenone");
      const height = (await line.boundingBox())!.height;
      expect(height).toBeLessThanOrEqual(touch ? 44 : 32);
      const voice = (await line.getByRole("button", { name: "Voice mode" }).boundingBox())!;
      if (touch) expect([voice.width, voice.height]).toEqual([44, 44]);
      expect(await line.getByRole("button", { name: "Voice mode" }).evaluate((el) => getComputedStyle(el).borderTopStyle === "none" || getComputedStyle(el).borderTopColor === "rgba(0, 0, 0, 0)")).toBe(true);
      // Without the line the box keeps its rule.
      await page.evaluate(() => (location.hash = "#/topic/t4"));
      await expect(page.locator(".chat .working")).toHaveCount(0);
      expect(await page.locator(".chat__bottom").evaluate((el) => getComputedStyle(el).borderTopColor)).not.toBe("rgba(0, 0, 0, 0)");
    });
  });
}
