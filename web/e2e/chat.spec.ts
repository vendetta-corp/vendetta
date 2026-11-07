// The web client against the mock endpoint: wp-chat's parity items (Share, Resend, and the home's).
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

/** Opens the app on fresh fixtures. */
async function open(page: Page, route = "#/", prefs: Record<string, string> = {}) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate((prefs) => {
    localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" }));
    for (const [k, v] of Object.entries(prefs)) localStorage.setItem(`muxscope.${k}`, v);
  }, prefs);
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
}

function sentFrames(page: Page, types: string[]) {
  const frames: Record<string, unknown>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (types.includes(frame.type)) frames.push(frame);
      } catch {}
    }),
  );
  return frames;
}

/** A stand-in system share sheet that records what it was given. */
async function shareSheet(page: Page) {
  await page.addInitScript(() => {
    (window as unknown as { shared: unknown[] }).shared = [];
    Object.defineProperty(navigator, "share", {
      configurable: true,
      value: (data: unknown) => {
        (window as unknown as { shared: unknown[] }).shared.push(data);
        return Promise.resolve();
      },
    });
  });
}
const shared = (page: Page) => page.evaluate(() => (window as unknown as { shared: unknown[] }).shared);

test("shares a message's text and the Reader's through the system sheet", async ({ page }) => {
  await shareSheet(page);
  await open(page, "#/topic/t4");
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Share" }).click();
  const text = await message.locator(".bubble").first().innerText();
  expect((await shared(page)) as { text: string }[]).toHaveLength(1);
  expect(((await shared(page)) as { text: string }[])[0].text).toContain("Almost yours");
  await message.hover();
  await message.getByRole("button", { name: "More actions" }).click();
  await page.getByRole("menuitem", { name: "Open in reader" }).click();
  const reader = page.getByRole("dialog", { name: "Message" });
  await reader.getByRole("button", { name: "Share" }).click();
  expect(await shared(page)).toHaveLength(2);
  expect(((await shared(page)) as { text: string }[])[1]).toEqual(((await shared(page)) as { text: string }[])[0]);
  expect(text).toContain("Almost yours");
});

test("offers no Share where the browser has no share sheet", async ({ page }) => {
  await page.addInitScript(() => Object.defineProperty(navigator, "share", { configurable: true, value: undefined }));
  await open(page, "#/topic/t4");
  const message = page.locator(".message--agent", { hasText: "Almost yours" });
  await message.hover();
  await message.getByRole("button", { name: "More actions" }).click();
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Share" })).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Open in reader" }).click();
  await expect(page.getByRole("dialog", { name: "Message" }).getByRole("button", { name: "Share" })).toHaveCount(0);
});

test("resends a dropped prompt from the message menu, only while the chat takes one", async ({ page }) => {
  const frames = sentFrames(page, ["send"]);
  await open(page, "#/topic/t4");
  await page.getByLabel("Message", { exact: true }).fill("Shorter please");
  await page.keyboard.press("Enter");
  const mine = page.locator(".message--owner", { hasText: "Shorter please" });
  await expect(mine.locator(".receipt")).toHaveText("Read");
  const menu = async () => {
    await mine.hover();
    await mine.getByRole("button", { name: "More actions" }).click();
  };
  // Read: nothing to resend.
  await menu();
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Resend" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await fetch(`${MOCK}/receipt?topic=t4&receipt=dropped`);
  await expect(mine.locator(".receipt--dropped")).toContainText("Not delivered");
  // A question open takes no prompt: the menu offers no Resend.
  await fetch(`${MOCK}/ask?topic=t4`);
  await expect(mine.locator(".receipt__resend")).toBeDisabled();
  await menu();
  await expect(page.getByRole("menuitem", { name: "Copy text" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Resend" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.getByRole("main", { name: "Checkout copy" }).getByRole("button", { name: "Cancel" }).first().click();
  await expect(mine.locator(".receipt__resend")).toBeEnabled();
  await menu();
  await page.getByRole("menuitem", { name: "Resend" }).click();
  await expect(page.locator(".message--owner", { hasText: "Shorter please" })).toHaveCount(2);
  expect(frames.filter((f) => f.text === "Shorter please")).toHaveLength(2);
});
