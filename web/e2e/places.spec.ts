// Projects across places, at phone width, as iOS shows them: a new agent offers its project's
// default place, with a sheet of every place and why one refuses; a project's settings set its
// name, colour, and default place; and a project in several checkouts lists each one's chats
// under its branch, each row naming its folder and branch (mock/projects.ts).
import { expect } from "@playwright/test";
import { MOCK, agentsSent, launched, open, recordId, test } from "./helpers";

test.use({ viewport: { width: 390, height: 844 } });

type Page = import("@playwright/test").Page;
const newChat = (page: Page) => page.getByRole("dialog", { name: "New chat" });
/** Waits for a sheet's slide-in, so its screenshot shows it whole. */
const settled = (dialog: import("@playwright/test").Locator) => dialog.evaluate((el) => Promise.allSettled(el.getAnimations({ subtree: true }).map((a) => a.finished)));
/** A project's page; a phone shows the connection on home only, where `open` waits for it. */
async function project(page: Page, name: string) {
  await open(page, "#/");
  await page.evaluate((hash) => (location.hash = hash), `#/project/${name}`);
  await expect(page.getByRole("heading", { level: 1, name })).toBeVisible();
}

test("a new agent starts on its project's default place, or another picked from its places", async ({ page }) => {
  await project(page, "acme-art.shop");
  await page.getByRole("navigation", { name: "Project shortcuts" }).getByRole("button", { name: "New agent" }).click();
  const screen = newChat(page);
  // Its default, gpu-box, has no checkout yet: it clones there first.
  await expect(screen.getByRole("button", { name: "Place: gpu-box" })).toBeVisible();
  await expect(screen.locator(".place-line__note")).toHaveText("Clones acme-art.shop there first");
  await page.screenshot({ path: `test-results/places-new-chat-${test.info().project.name}.png` });
  await screen.getByRole("button", { name: "Place: gpu-box" }).click();
  const sheet = page.getByRole("dialog", { name: "Start acme-art.shop on" });
  const places = sheet.getByRole("option");
  await expect(places).toHaveCount(3);
  await expect(places.nth(0)).toContainText("gpu-box");
  await expect(places.nth(0)).toContainText("Default");
  await expect(places.nth(0)).toContainText("Linux · gpu, big");
  await expect(places.nth(0)).toHaveAttribute("aria-selected", "true");
  await expect(places.nth(1)).toContainText("This computer");
  await expect(places.nth(1)).toContainText("In ~/projects/acme-art.shop");
  // mac-mini cannot reach its remote: it says why and cannot be picked.
  await expect(places.nth(2)).toContainText("forge.example does not answer from mac-mini");
  await expect(places.nth(2)).toBeDisabled();
  await settled(sheet);
  await page.screenshot({ path: `test-results/places-picker-${test.info().project.name}.png` });
  await places.nth(1).click();
  await expect(sheet).toHaveCount(0);
  await expect(screen.getByRole("button", { name: "Place: This computer" })).toBeVisible();
  await expect(screen.locator(".place-line__note")).toHaveText("In ~/projects/acme-art.shop");
  await screen.getByRole("textbox", { name: "First message" }).fill("Check the cart");
  await screen.getByRole("button", { name: "Start in acme-art.shop" }).click();
  await expect.poll(launched).toEqual([expect.objectContaining({ project_id: recordId("acme-art.shop"), place: "host", prompt: "Check the cart" })]);
});

test("a project whose default place refuses says why and waits for another", async ({ page }) => {
  await project(page, "kernel-notes");
  await page.getByRole("button", { name: "New agent" }).first().click();
  const screen = newChat(page);
  await expect(screen.getByRole("button", { name: "Place: mac-mini" })).toBeVisible();
  await expect(screen.getByRole("alert")).toHaveText("Can't start here: forge.example does not answer from mac-mini");
  await screen.getByRole("textbox", { name: "First message" }).fill("Read the notes");
  await expect(screen.getByRole("button", { name: "Start in kernel-notes" })).toBeDisabled();
  await page.screenshot({ path: `test-results/places-refused-${test.info().project.name}.png` });
  await screen.getByRole("button", { name: "Place: mac-mini" }).click();
  await page.getByRole("dialog", { name: "Start kernel-notes on" }).getByRole("option", { name: /This computer/ }).click();
  await screen.getByRole("button", { name: "Start in kernel-notes" }).click();
  await expect.poll(launched).toEqual([expect.objectContaining({ project_id: recordId("kernel-notes"), place: "host" })]);
});

test("a project's settings set its record's name, colour, and default place", async ({ page }) => {
  const sets = agentsSent(page, "project_set");
  await project(page, "peak-coach");
  await page.getByRole("button", { name: "Project actions" }).click();
  await page.getByRole("menuitem", { name: "Settings…" }).click();
  const dialog = page.getByRole("dialog", { name: "Project settings" });
  await expect(dialog.getByRole("textbox", { name: "Project name" })).toHaveValue("peak-coach");
  await expect(dialog.getByRole("radio")).toHaveCount(12);
  await expect(dialog.locator('[role="radio"][aria-checked="true"]')).toHaveCount(1);
  await expect(dialog.getByRole("option", { name: /This computer/ })).toHaveAttribute("aria-selected", "true");
  await expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  await settled(dialog);
  await page.screenshot({ path: `test-results/places-settings-${test.info().project.name}.png` });
  await dialog.getByRole("textbox", { name: "Project name" }).fill("coach");
  // Another colour than the one it has.
  const other = (await dialog.locator('[role="radio"][aria-checked="true"]').getAttribute("aria-label")) === "Teal" ? "Rose" : "Teal";
  await dialog.getByRole("radio", { name: other }).click();
  await dialog.getByRole("option", { name: /gpu-box/ }).click();
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog).toHaveCount(0);
  expect(sets).toEqual([{ id: recordId("peak-coach"), name: "coach", color: other === "Teal" ? 4 : 10, default_place: "gpu-box" }]);
  // The group follows its record, and the page its name.
  await expect(page).toHaveURL(/#\/project\/coach$/);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("coach");
  await page.getByRole("button", { name: "Project actions" }).click();
  await page.getByRole("menuitem", { name: "Settings…" }).click();
  await expect(page.getByRole("dialog", { name: "Project settings" }).getByRole("option", { name: /gpu-box/ })).toContainText("Default");
});

const SHOTS = process.env.E2E_SHOTS_DIR ?? "test-results";
/** Waits for the page's finite animations, a reload's fade-in among them, so its screenshot is at rest. */
const atRest = (page: Page) =>
  page.evaluate(() => Promise.allSettled(document.getAnimations().filter((a) => a.effect?.getComputedTiming().iterations !== Infinity).map((a) => a.finished)));

/** Home and vendetta's page with two of its chats in its worktree, on its branch, the rest in its own folder on main. */
async function checkouts(page: Page, width: string) {
  await open(page, "#/");
  // After open, which resets the mock: the reload's snapshot has them.
  await fetch(`${MOCK}/checkouts`);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible();
  // Home: a caption naming each checkout's branch above its chats; a project in one checkout has none.
  const home = page.locator(".sidebar");
  await expect(home.getByRole("heading", { name: "places" })).toBeInViewport();
  await expect(home.locator(".checkout-caption")).toHaveCount(2);
  await expect(home.locator(".checkout-caption", { hasText: "main" })).toBeVisible();
  // Each row: its folder and branch, the folder cut from its start on a narrow row, the branch whole.
  const where = home.locator(".row__where", { hasText: "places · places" }).first();
  await expect(where).toHaveAttribute("title", "~/projects/vendetta-wt/places · places");
  await expect(where.locator(".row__where-last")).toHaveText("places");
  await expect(where.locator(".row__where-branch")).toHaveText("places");
  await expect(home.locator(".row__where", { hasText: "vendetta · main" }).first()).toHaveAttribute("title", "~/projects/vendetta · main");
  await atRest(page);
  await page.screenshot({ path: `${SHOTS}/places-home-${width}-${test.info().project.name}.png` });
  // Its page: a section per checkout, by branch.
  await page.evaluate(() => (location.hash = "#/project/vendetta"));
  const places = page.getByRole("region", { name: "places" });
  await expect(places).toBeVisible();
  await expect(places.getByRole("heading")).toContainText("places");
  const main = page.getByRole("region", { name: "main", exact: true });
  await expect(main).toBeVisible();
  await expect(main.locator(".row__where").first()).toContainText("vendetta · main");
  await atRest(page);
  await page.screenshot({ path: `${SHOTS}/places-checkouts-${width}-${test.info().project.name}.png` });
  return { home, places };
}

test("a project in several checkouts lists each one's chats under its branch, each row with its folder and branch", async ({ page }) => {
  await checkouts(page, "phone");
  // At phone width the worktree's folder fits whole.
  const head = page.getByRole("region", { name: "places" }).locator(".row__where-head").first();
  expect(await head.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
});

test("a narrow row cuts its folder from its start, never its branch", async ({ page }) => {
  await page.setViewportSize({ width: 300, height: 700 });
  const { places } = await checkouts(page, "narrow");
  const where = places.locator(".row__where").first();
  // The folder's head is cut; its last folder, the dot, and the branch are whole and inside the row.
  const head = where.locator(".row__where-head");
  expect(await head.evaluate((el) => el.scrollWidth > el.clientWidth)).toBe(true);
  const box = (await where.boundingBox())!;
  const branch = (await where.locator(".row__where-branch").boundingBox())!;
  expect(branch.x + branch.width).toBeLessThanOrEqual(box.x + box.width + 0.5);
});

test("a wide window shows each row's folder and branch whole", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const { places } = await checkouts(page, "wide");
  const head = places.locator(".row__where-head").first();
  expect(await head.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
});

test("a new manager for chosen chats offers its project's places, its refusing default holding Start", async ({ page }) => {
  await open(page, "#/");
  // After open, which resets the mock; the dialog reads the projects as it opens.
  await fetch(`${MOCK}/default-place?project=peak-coach&place=mac-mini`);
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "Select agents" }).click();
  await page.getByRole("checkbox", { name: "Select Training coach" }).click();
  await page.getByRole("button", { name: "New Manager" }).click();
  const dialog = page.getByRole("dialog", { name: "New manager" });
  // It starts where its team runs: peak-coach, whose default is mac-mini now.
  await expect(dialog.getByRole("option", { name: /peak-coach/ })).toHaveAttribute("aria-selected", "true");
  await expect(dialog.getByRole("button", { name: "Place: mac-mini" })).toBeVisible();
  await expect(dialog.getByRole("alert")).toHaveText("Can't start here: forge.example does not answer from mac-mini");
  await expect(dialog.getByRole("button", { name: "Start manager" })).toBeDisabled();
  await settled(dialog);
  await dialog.getByRole("button", { name: "Place: mac-mini" }).scrollIntoViewIfNeeded();
  await page.screenshot({ path: `test-results/places-manager-${test.info().project.name}.png` });
  await dialog.getByRole("button", { name: "Place: mac-mini" }).click();
  await page.getByRole("dialog", { name: "Start peak-coach on" }).getByRole("option", { name: /This computer/ }).click();
  await expect(dialog.getByRole("button", { name: "Place: This computer" })).toBeVisible();
  await dialog.getByRole("button", { name: "Start manager" }).click();
  await expect.poll(launched).toEqual([expect.objectContaining({ project_id: recordId("peak-coach"), place: "host", manager: true })]);
});

test("a project's name stays in its header on a phone, its actions in one menu", async ({ page }) => {
  await open(page, "#/");
  await page.evaluate(() => (location.hash = "#/project/vendetta"));
  const title = page.getByRole("heading", { level: 1, name: "vendetta" });
  await expect(title).toBeVisible();
  // The whole name shows, not an ellipsis.
  await expect.poll(() => title.evaluate((el) => el.scrollWidth <= el.clientWidth && el.clientWidth > 40)).toBe(true);
  const head = page.locator(".screen__head");
  await expect(head.getByRole("button", { name: "Pin project" })).toBeVisible();
  await head.getByRole("button", { name: "Project actions" }).click();
  await expect(page.getByRole("menuitem", { name: "Settings…" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Run in a container" })).toBeVisible();
  await page.screenshot({ path: `test-results/places-header-${test.info().project.name}.png` });
});

test("computers first, then the project's sandbox: one with no checkout clones there first, one not linked says why quietly", async ({ page }) => {
  await project(page, "acme-art.shop");
  await fetch(`${MOCK}/fleet-places`);
  await page.getByRole("navigation", { name: "Project shortcuts" }).getByRole("button", { name: "New agent" }).click();
  const screen = newChat(page);
  await screen.getByRole("button", { name: "Place: gpu-box" }).click();
  const sheet = page.getByRole("dialog", { name: "Start acme-art.shop on" });
  const places = sheet.getByRole("option");
  await expect(places).toHaveCount(6);
  await expect(sheet.locator(".place-list__group")).toHaveText(["Computers", "Sandboxes"]);
  await expect(places.nth(3)).toContainText("mac");
  await expect(places.nth(3)).toContainText("macOS");
  await expect(places.nth(3)).toContainText("Clones it there first");
  await expect(places.nth(3)).toBeEnabled();
  await expect(places.nth(4)).toContainText("edge");
  await expect(places.nth(4)).toContainText("Not linked to the coordinator now");
  await expect(places.nth(4)).toBeDisabled();
  // Nothing to fix there: said quietly, not as an error.
  const quiet = await places.nth(4).locator(".place-row__status").evaluate((el) => getComputedStyle(el).color);
  const muted = await places.nth(3).locator(".place-row__status").evaluate((el) => getComputedStyle(el).color);
  expect(quiet).toBe(muted);
  // The sandbox comes last, as a new one, never as a computer named like the project.
  await expect(places.nth(5)).toContainText("New sandbox for acme-art.shop");
  await expect(places.nth(5)).toContainText("On this computer · Linux");
  await expect(places.nth(5)).toContainText("Made first, with its own clone");
  await settled(sheet);
  await page.screenshot({ path: `test-results/places-fleet-${test.info().project.name}.png` });
  await places.nth(5).click();
  await expect(screen.getByRole("button", { name: "Place: acme-art-shop" })).toContainText("In a new sandbox");
  await expect(screen.locator(".place-line__note")).toHaveText("Makes a sandbox for acme-art.shop on this computer first");
  await screen.getByRole("button", { name: "Place: acme-art-shop" }).click();
  await sheet.getByRole("option").nth(3).click();
  await expect(screen.getByRole("button", { name: "Place: mac" })).toBeVisible();
  await expect(screen.locator(".place-line__note")).toHaveText("Clones acme-art.shop there first");
  await screen.getByRole("textbox", { name: "First message" }).fill("Build it on the Mac");
  await screen.getByRole("button", { name: "Start in acme-art.shop" }).click();
  await expect.poll(launched).toEqual([expect.objectContaining({ project_id: recordId("acme-art.shop"), place: "mac", prompt: "Build it on the Mac" })]);
});

test("Chats offers each place of the fleet that does not refuse, and starts there by its id", async ({ page }) => {
  await open(page, "#/");
  await fetch(`${MOCK}/chats-places`);
  await page.evaluate(() => (location.hash = "#/project/Chats"));
  await expect(page.getByRole("heading", { level: 1, name: "Chats" })).toBeVisible();
  await page.getByRole("navigation", { name: "Project shortcuts" }).getByRole("button", { name: "New agent" }).click();
  const screen = newChat(page);
  await expect(screen.getByRole("button", { name: "Place: This computer" })).toBeVisible();
  await screen.getByRole("button", { name: "Place: This computer" }).click();
  const sheet = page.getByRole("dialog", { name: "Start Chats on" });
  const places = sheet.getByRole("option");
  // mac-mini refuses: Chats does not offer it.
  await expect(places).toHaveCount(2);
  await expect(places.nth(0)).toContainText("This computer");
  await expect(places.nth(1)).toContainText("vm");
  await expect(places.nth(1)).toContainText("Its own Chats");
  await expect(places.nth(1)).toBeEnabled();
  await settled(sheet);
  await page.screenshot({ path: `test-results/places-chats-picker-${test.info().project.name}.png` });
  await places.nth(1).click();
  await expect(screen.getByRole("button", { name: "Place: vm" })).toBeVisible();
  await expect(screen.locator(".place-line__note")).toHaveText("Its own Chats");
  await screen.getByRole("textbox", { name: "First message" }).fill("Hello vm");
  await screen.getByRole("button", { name: "Start in Chats" }).click();
  await expect.poll(launched).toEqual([expect.objectContaining({ project_id: "chats", place: "vm", prompt: "Hello vm" })]);
});

test("Chats on this computer names no place", async ({ page }) => {
  await open(page, "#/");
  await fetch(`${MOCK}/chats-places`);
  await page.evaluate(() => (location.hash = "#/project/Chats"));
  await page.getByRole("navigation", { name: "Project shortcuts" }).getByRole("button", { name: "New agent" }).click();
  const screen = newChat(page);
  await expect(screen.getByRole("button", { name: "Place: This computer" })).toBeVisible();
  await screen.getByRole("textbox", { name: "First message" }).fill("Hello here");
  await screen.getByRole("button", { name: "Start in Chats" }).click();
  await expect.poll(async () => (await launched()).length).toBe(1);
  const [launch] = await launched();
  expect(launch).not.toHaveProperty("place");
  expect(launch).not.toHaveProperty("project_id");
  expect(launch).toMatchObject({ prompt: "Hello here" });
});
