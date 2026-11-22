// Plugin UI against the mock's plugins: the dashboard's page kept current by patches
// (a card moving lanes under its key), its filter and counts, a chat menu contribution's
// action, home without the dashboard plugin, and nodes of kinds this client does not know.
import { inflateRawSync } from "node:zlib";
import { type Page, expect } from "@playwright/test";
import { MOCK, open, row, sentFrames, test } from "./helpers";

const dash = (page: Page) => page.getByRole("main", { name: "Overview" });
const lane = (page: Page, name: string) => dash(page).getByRole("region", { name, exact: true });
const card = (page: Page, title: string) => dash(page).getByRole("group", { name: title, exact: true });
const count = (page: Page, name: string) => lane(page, name).locator(".dash-lane__head .dash-count__in");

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

test("the page's filter and search narrow every lane and its count, and the nav shows the badge", async ({ page }) => {
  await open(page, "#/");
  await expect(page.locator(".sidebar .nav-item", { hasText: "Overview" }).locator(".nav-item__count")).toHaveText("2");
  await expect(count(page, "Needs you")).toHaveText("2");
  const filters = dash(page).getByRole("toolbar", { name: "Filters" });
  await filters.getByRole("button", { name: "vendetta", exact: true }).click();
  await expect(card(page, "Checkout copy")).toHaveCount(0);
  await expect(card(page, "Web client parity")).toBeVisible();
  const working = await lane(page, "Working").getByRole("group").count();
  await expect(count(page, "Working")).toHaveText(String(working));
  await dash(page).getByRole("searchbox", { name: "Search agents" }).fill("parity");
  await expect(lane(page, "Working").getByRole("group")).toHaveCount(1);
  await expect(count(page, "Working")).toHaveText("1");
  await expect(count(page, "Needs you")).toHaveText("0");
  await expect(lane(page, "Needs you")).toContainText("Nothing waiting");
  // The header stays while searching.
  await expect(dash(page).getByRole("heading", { name: "Overview" })).toBeVisible();
  // Kept for this page on this device.
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem("vendetta.ui:dashboard:overview")!))).toEqual({ facets: { project: ["vendetta"] }, query: "parity" });
});

test("a chat menu contribution calls its plugin with the chat and shows its notice", async ({ page }) => {
  await open(page, "#/topic/t4");
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Add note" }).click();
  await expect(page.getByRole("status").filter({ hasText: "Noted" })).toBeVisible();
  // The notes plugin's calls; the inspector asks the diff plugin for the chat's changes on its own.
  const notes = async () => ((await (await fetch(`${MOCK}/ui-actions`)).json()) as { plugin: string }[]).filter((call) => call.plugin === "notes");
  await expect.poll(notes).toEqual([{ plugin: "notes", node: "note", context: { topic: "t4" } }]);
  // The chat's own menu has it too.
  await page.getByRole("main").getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Add note" })).toBeVisible();
});

test("without the dashboard plugin, the desktop's home is the chat list and Overview leaves the nav", async ({ page }) => {
  await open(page, "#/");
  await expect(dash(page)).toBeVisible();
  await fetch(`${MOCK}/ui?dashboard=off`);
  await expect(dash(page)).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Pick a chat" })).toBeVisible();
  await expect(page.locator(".sidebar .nav-item", { hasText: "Overview" })).toHaveCount(0);
  await fetch(`${MOCK}/ui?dashboard=on`);
  await expect(dash(page).getByRole("region", { name: "Needs you" })).toBeVisible();
});

test("a node of an unknown kind is skipped with its subtree; marked required, the page asks for an update", async ({ page }) => {
  await open(page, "#/");
  await expect(card(page, "Checkout copy")).toBeVisible();
  await fetch(`${MOCK}/ui?extra=1`);
  await expect.poll(() => page.evaluate(() => [...document.querySelectorAll("main")].some((m) => m.getAttribute("aria-label") === "Overview"))).toBe(true);
  // Wait for the patch to land: the page asks for nothing, so check a moment after another change.
  await fetch(`${MOCK}/state?topic=t4&state=running`);
  await expect(lane(page, "Working").getByRole("group", { name: "Checkout copy" })).toBeVisible();
  await expect(dash(page).getByText("From the future")).toHaveCount(0);
  await fetch(`${MOCK}/ui?extra=1&required=1`);
  await expect(dash(page).getByRole("heading", { name: "Update the app to see this page" })).toBeVisible();
  await expect(card(page, "Checkout copy")).toHaveCount(0);
});
