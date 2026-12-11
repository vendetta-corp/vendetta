// The new chat's Login chip and what a place's rules deny, in a browser at phone width: each login the harness runs on,
// a denied harness or login grayed with its reason on a line of its own inside the menu, and a place change re-graying.
// What the screen offers and sends, in more cases: src/ui/places.test.tsx.
import { type Locator, type Page, expect } from "@playwright/test";
import { MOCK, launched, newChatScreen, open, test } from "./helpers";

test.use({ viewport: { width: 390, height: 844 } });

/** acme-art.shop's new chat, with the fleet's places: `mac` denies Claude, and omp's Claude from this worker. */
async function newAgent(page: Page) {
  await open(page, "#/project/acme-art.shop");
  await fetch(`${MOCK}/fleet-places`);
  await page.getByRole("navigation", { name: "Project shortcuts" }).getByRole("button", { name: "New agent" }).click();
  const chat = newChatScreen(page);
  await expect(chat.getByRole("button", { name: "Place: gpu-rig" })).toBeVisible();
  return chat;
}

async function toPlace(page: Page, chat: Locator, from: string, to: string) {
  await chat.getByRole("button", { name: `Place: ${from}` }).click();
  await page.getByRole("dialog", { name: "Start acme-art.shop on" }).getByRole("option", { name: new RegExp(`^${to}(?![\\w-])`) }).first().click();
  await expect(chat.getByRole("button", { name: `Place: ${to}` })).toBeVisible();
}

/** A grayed item's reason: inside its menu item, below its label, whole. */
async function reasonInside(item: Locator, reason: string) {
  await expect(item).toBeDisabled();
  const detail = item.locator(".menu__detail");
  await expect(detail).toHaveText(reason);
  const box = (await item.boundingBox())!;
  const line = (await detail.boundingBox())!;
  const label = (await item.locator(".menu__label").boundingBox())!;
  expect(line.y + line.height).toBeLessThanOrEqual(box.y + box.height + 0.5);
  expect(line.x + line.width).toBeLessThanOrEqual(box.x + box.width + 0.5);
  expect(line.y).toBeGreaterThan(label.y);
  expect(Number(await item.evaluate((el) => getComputedStyle(el).opacity))).toBeLessThan(1);
}

test("the Login chip lists each login omp runs on, its default picked", async ({ page }) => {
  const chat = await newAgent(page);
  await chat.getByRole("button", { name: /^Provider: / }).click();
  await page.getByRole("menuitemradio", { name: "OMP", exact: true }).click();
  await chat.getByRole("button", { name: "Login: Claude · This worker" }).click();
  const menu = page.getByRole("menu", { name: "Login" });
  await expect(menu.getByRole("menuitemradio")).toHaveText(["Claude · This worker", "Claude · Coordinator", "ChatGPT · This worker", "ChatGPT · Coordinator", "omp's own login"]);
  await expect(menu.getByRole("menuitemradio", { name: "Claude · This worker" })).toHaveAttribute("aria-checked", "true");
  await menu.getByRole("menuitemradio", { name: "omp's own login" }).click();
  await expect(chat.getByRole("button", { name: "Login: omp's own login" })).toBeVisible();
  // The chips stay on one scrolling row inside the screen.
  const row = (await chat.getByRole("group", { name: "Agent" }).boundingBox())!;
  const screenBox = (await chat.boundingBox())!;
  expect(row.x + row.width).toBeLessThanOrEqual(screenBox.x + screenBox.width + 0.5);
});

test("a place that denies a harness grays it with the reason and moves the pick", async ({ page }) => {
  const chat = await newAgent(page);
  await expect(chat.getByRole("button", { name: "Provider: Claude" })).toBeVisible();
  await toPlace(page, chat, "gpu-rig", "mac");
  await expect(chat.getByRole("button", { name: "Provider: Claude" })).toHaveCount(0);
  await chat.getByRole("button", { name: /^Provider: / }).click();
  await reasonInside(page.getByRole("menuitemradio", { name: /^Claude/ }), "Claude stays off the Mac");
  await expect(page.getByRole("menuitemradio", { name: /^Default/ })).toBeDisabled();
});

test("a place change re-grays the logins and moves a denied pick to the place's default", async ({ page }) => {
  const chat = await newAgent(page);
  await chat.getByRole("button", { name: /^Provider: / }).click();
  await page.getByRole("menuitemradio", { name: "OMP", exact: true }).click();
  await expect(chat.getByRole("button", { name: "Login: Claude · This worker" })).toBeVisible();
  await toPlace(page, chat, "gpu-rig", "mac");
  // Under the place line, one muted line each, inside the screen: the refused harness, then omp's refused login.
  const lines = chat.getByTestId("new-chat-placement").locator("p");
  await expect(lines).toHaveText(["Claude can't start here: Claude stays off the Mac", "Claude · This worker can't be used here: The Mac uses the coordinator's Claude"]);
  const placeBox = (await chat.locator(".place-line").boundingBox())!;
  const linesBox = (await chat.getByTestId("new-chat-placement").boundingBox())!;
  expect(linesBox.y).toBeGreaterThanOrEqual(placeBox.y + placeBox.height - 0.5);
  const screenBox = (await chat.boundingBox())!;
  for (const line of await lines.all()) {
    const b = (await line.boundingBox())!;
    expect(b.x + b.width).toBeLessThanOrEqual(screenBox.x + screenBox.width + 0.5);
  }
  await chat.getByRole("button", { name: "Login: Claude · Coordinator" }).click();
  await reasonInside(page.getByRole("menuitemradio", { name: /^Claude · This worker/ }), "The Mac uses the coordinator's Claude");
  await page.keyboard.press("Escape");
  // Back on gpu-rig, nothing is denied.
  await toPlace(page, chat, "mac", "gpu-rig");
  await chat.getByRole("button", { name: /^Login: / }).click();
  await expect(page.getByRole("menu", { name: "Login" }).locator(".menu__detail")).toHaveCount(0);
  await expect(chat.getByTestId("new-chat-placement")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await toPlace(page, chat, "gpu-rig", "mac");
  await chat.getByRole("textbox", { name: "First message" }).fill("Build it on the Mac");
  await chat.getByRole("button", { name: "Start in acme-art.shop" }).click();
  await expect.poll(launched).toEqual([expect.objectContaining({ place: "mac", provider: "omp", login: { provider: "claude", source: "coordinator" } })]);
});
