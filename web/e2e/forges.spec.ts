// The forges plugin's pages against the mock's (docs/dev/forges.md): the Issues
// page with its badge, filters, and search; an item's page and its way back; Copy link on the
// clipboard; its description and comments; New agent with the item's draft in its project; and Send to agent,
// a dialog of live chats whose pick opens with the draft after its own; and the
// same three from a row's own menu, without opening the item.
import { type Page, expect } from "@playwright/test";
import { MOCK, test, recordId } from "./helpers";

/** Opens the app on fresh fixtures; a phone hides the link's dot, so it is waited for attached. */
async function open(page: Page, route: string, prefs: Record<string, string> = {}) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate((prefs) => {
    localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" }));
    for (const [k, v] of Object.entries(prefs)) localStorage.setItem(`vendetta.${k}`, v);
  }, prefs);
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
}

const issues = (page: Page) => page.getByRole("main", { name: "Issues" });
const item = (page: Page) => page.getByRole("main", { name: "Issue #412" });
const DRAFT_HEAD = "Issue #412 in me/vendetta: Composer loses the draft when the link drops mid-send";
const URL_412 = "https://git.example.dev/me/vendetta/issues/412";

/** With `FORGES_SHOTS=DIR`, keeps a picture for review. */
async function shot(page: Page, name: string) {
  const dir = process.env.FORGES_SHOTS;
  if (!dir) return;
  await page.waitForTimeout(300);
  await page.screenshot({ path: `${dir}/${name}.png` });
}

for (const size of [
  { name: "wide", viewport: { width: 1600, height: 1000 } },
  { name: "narrow", viewport: { width: 390, height: 844 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });
    const narrow = size.name === "narrow";

    async function openIssues(page: Page, prefs: Record<string, string> = {}) {
      await open(page, "#/p/forges/forges", prefs);
      await expect(issues(page).getByRole("heading", { name: "Issues and pull requests" })).toBeVisible();
    }

    async function openItem(page: Page, prefs: Record<string, string> = {}) {
      await openIssues(page, prefs);
      await issues(page).locator(".ui-row__main", { hasText: "Composer loses the draft" }).click();
      await expect(item(page).getByRole("heading", { name: "Composer loses the draft when the link drops mid-send" })).toBeVisible();
    }

    test(`the Issues page lists open and closed items, narrowed by its filter and search (${size.name})`, async ({ page }) => {
      await openIssues(page);
      if (!narrow) {
        await expect(page.locator(".sidebar .nav-item", { hasText: "Issues" }).locator(".nav-item__count")).toHaveText("5");
        await expect(issues(page).getByText("7 open · 5 yours")).toBeVisible();
      }
      const open = issues(page).getByRole("region", { name: "Open", exact: true });
      const closed = issues(page).getByRole("region", { name: "Closed in the last 30 days" });
      await expect(open.locator(".ui-row")).toHaveCount(7);
      await expect(closed.locator(".ui-row")).toHaveCount(3);
      await expect(open.locator(".ui-row").first()).toContainText("me/vendetta #412");
      await shot(page, `issues-${size.name}`);

      if (narrow) {
        await issues(page).getByRole("button", { name: "Filter" }).click();
        await page.getByRole("dialog", { name: "Filter" }).getByRole("button", { name: "Pull requests", exact: true }).click();
        await page.getByRole("dialog", { name: "Filter" }).getByRole("button", { name: "Close", exact: true }).click();
      } else {
        await issues(page).getByRole("toolbar", { name: "Filters" }).getByRole("button", { name: "Pull requests", exact: true }).click();
      }
      await expect(open.locator(".ui-row")).toHaveCount(3);
      await expect(closed.locator(".ui-row")).toHaveCount(1);
      await expect(closed).toContainText("Merged");
      await issues(page).getByRole("searchbox", { name: "Search issues and pull requests" }).fill("backups");
      await expect(open.locator(".ui-row")).toHaveCount(1);
      await expect(open).toContainText("Draft");
      await expect(closed).toHaveCount(0);

      // Refresh is the plugin's action, and says so.
      if (!narrow) {
        await issues(page).getByRole("button", { name: "Refresh" }).click();
        await expect(page.locator(".toast")).toHaveText("Refreshing");
      }
    });

    test(`a row's menu copies its link and starts or sends to an agent without opening the item (${size.name})`, async ({ page }) => {
      await openIssues(page);
      const more = issues(page).getByRole("button", { name: "Actions for Composer loses the draft when the link drops mid-send" });
      const menu = page.getByRole("menu", { name: "Composer loses the draft when the link drops mid-send" });
      await more.click();
      await expect(menu.getByRole("menuitem")).toHaveText(["New agent", "Send to agent", "Copy link"]);
      await shot(page, `row-menu-${size.name}`);
      await menu.getByRole("menuitem", { name: "Copy link" }).click();
      await expect(page.locator(".toast")).toHaveText("Copied");
      expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(URL_412);
      await expect(issues(page).getByRole("heading", { name: "Issues and pull requests" })).toBeVisible();
      const actions = (await (await fetch(`${MOCK}/ui-actions`)).json()) as { plugin: string }[];
      expect(actions.filter((a) => a.plugin === "forges")).toEqual([]);

      await more.click();
      await menu.getByRole("menuitem", { name: "New agent" }).click();
      const dialog = page.getByRole("dialog", { name: "New chat" });
      await expect(dialog.getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: vendetta");
      await expect(dialog.getByRole("textbox", { name: "First message" })).toContainText(DRAFT_HEAD);
      await page.keyboard.press("Escape");
      await expect(dialog).toHaveCount(0);

      await more.click();
      await menu.getByRole("menuitem", { name: "Send to agent" }).click();
      await expect(page.getByRole("dialog", { name: "Send to agent" })).toBeVisible();
    });

    test(`an item's page copies its link (${size.name})`, async ({ page }) => {
      await openItem(page);
      await expect(item(page)).toContainText("Issue #412 in me/vendetta · Open");
      await expect(item(page)).toContainText("Opened by ana · assigned to me · bug, web");
      await expect(item(page).getByRole("link", { name: "Open" })).toHaveAttribute("href", URL_412);
      // The description a line a node, the code fence's line mono; the latest comments, newest last.
      await expect(item(page).getByText("2. Turn on airplane mode and press Send")).toBeVisible();
      await expect(item(page).getByText("send failed: connection reset")).toHaveClass(/is-mono/);
      await expect(item(page)).toContainText("The latest 2 of 5");
      await expect(item(page)).toContainText("Will open a PR today.");
      await shot(page, `item-${size.name}`);
      await item(page).getByRole("button", { name: "Copy link" }).click();
      await expect(page.locator(".toast")).toHaveText("Copied");
      expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(URL_412);
      // The app follows it itself: nothing went to the plugin.
      const actions = (await (await fetch(`${MOCK}/ui-actions`)).json()) as { plugin: string }[];
      expect(actions.filter((a) => a.plugin === "forges")).toEqual([]);
      // The way back to the list it came from: the web draws one wide; a phone has its own.
      if (narrow) await page.goBack();
      else await item(page).getByRole("button", { name: "Back to Issues" }).click();
      await expect(issues(page).getByRole("heading", { name: "Issues and pull requests" })).toBeVisible();
    });

    test(`New agent opens with the item's draft in its project (${size.name})`, async ({ page }) => {
      await openItem(page);
      await item(page).getByRole("button", { name: "New agent" }).click();
      const dialog = page.getByRole("dialog", { name: "New chat" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: vendetta");
      const field = dialog.getByRole("textbox", { name: "First message" });
      await expect(field).toContainText(DRAFT_HEAD);
      await expect(field).toContainText(URL_412);
      await shot(page, `new-agent-${size.name}`);
      await field.press("ControlOrMeta+End");
      await page.keyboard.type("Find the cause");
      await dialog.getByRole("button", { name: /^Start in / }).click();
      await expect(dialog).toHaveCount(0);
      const launches = (await (await fetch(`${MOCK}/launches`)).json()) as { project_id?: string; prompt?: string }[];
      const last = launches.at(-1)!;
      expect(last.project_id).toBe(recordId("vendetta"));
      expect(last.prompt).toContain(DRAFT_HEAD);
      expect(last.prompt).toContain(URL_412);
      expect(last.prompt).toContain("Find the cause");
    });

    test(`Send to agent picks a live chat, which opens with the draft after its own (${size.name})`, async ({ page }) => {
      await openItem(page, { drafts: JSON.stringify({ t1: "Also look at this:" }) });
      await item(page).getByRole("button", { name: "Send to agent" }).click();
      const dialog = page.getByRole("dialog", { name: "Send to agent" });
      await expect(dialog).toBeVisible();
      const chats = dialog.getByRole("list", { name: "Live chats" });
      await expect(chats.getByRole("listitem").first()).toContainText("Master");
      // Exited chats are not offered.
      await expect(chats.getByRole("listitem", { name: /Health check/ })).toHaveCount(0);
      await shot(page, `forward-${size.name}`);
      await dialog.getByRole("textbox", { name: "Find a chat" }).fill("parity");
      await expect(chats.getByRole("listitem")).toHaveCount(1);
      await chats.getByRole("listitem").click();
      await expect(dialog).toHaveCount(0);
      await expect(page).toHaveURL(/#\/topic\/t1$/);
      const field = page.getByRole("textbox", { name: "Message" });
      await expect(field).toContainText("Also look at this:");
      await expect(field).toContainText(DRAFT_HEAD);
      const draft = await page.evaluate(() => JSON.parse(localStorage.getItem("vendetta.drafts")!).t1 as string);
      expect(draft.indexOf("Also look at this:")).toBe(0);
      expect(draft).toContain(`\n\n${DRAFT_HEAD}\n${URL_412}`);
      await shot(page, `forward-chat-${size.name}`);
    });
  });
}

test("a failed host shows as a notice leading to Settings", async ({ page }) => {
  await open(page, "#/p/forges/forges");
  await fetch(`${MOCK}/forges?problem=1`);
  const notice = issues(page).getByRole("link", { name: /The token was refused/ });
  await expect(notice).toBeVisible();
  await notice.click();
  await expect(page).toHaveURL(/#\/settings/);
});
