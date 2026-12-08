// The `settings` slot and the worker's Secrets page (docs/dev/plugin-ui.md,
// "Settings"; docs/dev/plugin-ui-secrets.md), against the mock's made-up
// secret_* data (mock/secrets.ts): Settings has a row per contribution with its
// badge, opening its page; the page's switches, asks, and row actions call the
// worker's actions with the arguments it published. SECRETS_SHOTS names a
// folder for pictures.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test, online } from "./helpers";

const SHOTS = process.env.SECRETS_SHOTS;

const actions = async () => (await (await fetch(`${MOCK}/secrets-actions`)).json()) as { action: string; args: Record<string, unknown> }[];
const secrets = (page: Page) => page.getByRole("main", { name: "Secrets" });
const entry = (page: Page, title: string) => secrets(page).getByRole("listitem", { name: title, exact: true });
const section = (page: Page, title: string) => secrets(page).getByRole("region", { name: title, exact: true });
const ask = (page: Page) => page.locator(".dialog--confirm");

test.afterEach(async () => {
  await fetch(`${MOCK}/secrets/reset`);
});

test.describe("the settings slot", () => {
  test("Settings lists Secrets after the app's own entries, with what waits there, and opens its page", async ({ page }) => {
    await open(page, "#/settings");
    const row = page.getByTestId("settings-ui-vendetta-secrets");
    await expect(row).toContainText("Secrets");
    await expect(row.getByLabel("1 waiting")).toHaveText("1");
    // After Sharing, before Appearance.
    const labels = await page.locator(".settings > .panel").evaluateAll((panels) => panels.map((p) => p.getAttribute("aria-label") ?? p.querySelector("h2")?.textContent ?? ""));
    expect(labels.indexOf("More settings")).toBeGreaterThan(labels.indexOf("Sharing"));
    expect(labels.indexOf("More settings")).toBeLessThan(labels.indexOf("Appearance"));
    if (SHOTS) {
      await row.scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${SHOTS}/settings-row-1600x1000.png` });
    }
    await row.getByRole("button", { name: "Open Secrets" }).click();
    await expect(page).toHaveURL(/#\/p\/vendetta\/secrets$/);
    await expect(secrets(page).getByRole("heading", { name: "Secrets", level: 1 })).toBeVisible();
    await expect(secrets(page).getByText("Config changes wait for you")).toBeVisible();
    for (const title of ["Waiting for you", "Password managers", "Vaults agents see", "Saves without asking", "Without asking", "Grants", "Approve from", "Activity"]) {
      await expect(secrets(page).getByRole("region", { name: title, exact: true })).toBeVisible();
    }
    await expect(entry(page, "Proton Pass").getByText("Ready")).toBeVisible();
    // Activity in the page's words, who first, an agent's title and reason quoted as its words.
    const read = secrets(page).getByRole("region", { name: "Activity" }).locator(".ui-row").first();
    await expect(read).toContainText("Read GitHub PAT");
    await expect(read).toContainText("“Release notes”");
    await expect(read).toContainText("“publish v1.2”");
    // A refusal's outcome in words, never its code.
    const activity = secrets(page).getByRole("region", { name: "Activity" });
    await expect(activity.locator(".ui-row", { hasText: "Denied Personal email" })).toContainText("denied");
    await expect(activity).not.toContainText("secrets_");
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/secrets-page-1600x1000.png`, fullPage: true });
  });

  test("another plugin's settings row says whose it is; the worker's own does not", async ({ page }) => {
    await open(page, "#/settings");
    await fetch(`${MOCK}/secrets/other`);
    const other = page.getByTestId("settings-ui-backup-backups");
    await expect(other).toContainText("Backups");
    await expect(other).toContainText("from backup");
    await expect(page.getByTestId("settings-ui-vendetta-secrets")).not.toContainText("from");
    // Its page's ask has a multi-line field: it starts with the plugin's text, Enter adds a line, and the lines are sent.
    await other.getByRole("button", { name: "Open Backups" }).click();
    await page.getByRole("button", { name: "Edit what to skip" }).click();
    const skipped = ask(page).getByRole("textbox", { name: "Skipped" });
    await expect(skipped).toHaveValue("node_modules\ntarget");
    await skipped.press("Control+End");
    await skipped.pressSequentially("\n.cache");
    await skipped.press("Enter");
    await skipped.pressSequentially("*.log");
    await expect(ask(page)).toBeVisible();
    await ask(page).getByRole("button", { name: "Save" }).click();
    const sent = async () => ((await (await fetch(`${MOCK}/ui-actions`)).json()) as { plugin: string }[]).filter((call) => call.plugin === "backup");
    await expect.poll(sent).toEqual([{ plugin: "backup", page: "backups", node: "skip", choice: 0, context: { fields: { skip: "node_modules\ntarget\n.cache\n*.log" } } }]);
  });

  test("a vault's switch calls agents_see with the vault; config's is locked, saying so", async ({ page }) => {
    await open(page, "#/p/vendetta/secrets");
    const vaults = section(page, "Vaults agents see");
    const personal = vaults.getByRole("listitem", { name: "Personal" }).getByRole("switch");
    await expect(personal).not.toBeChecked();
    await personal.click();
    await expect(personal).toBeChecked();
    expect(await actions()).toContainEqual({ action: "agents_see", args: { scheme: "pass", vault: "v-personal", name: "Personal", on: true } });
    const config = vaults.getByRole("listitem", { name: "Vendetta" });
    await expect(config.getByText("in config")).toBeVisible();
    await expect(config.getByRole("switch")).toBeDisabled();
    // A vault agents now see takes saves without asking too.
    await expect(section(page, "Saves without asking").getByRole("listitem", { name: "Personal" })).toBeVisible();
  });

  test("YOLO asks first, then turns on; off needs no question", async ({ page }) => {
    await open(page, "#/p/vendetta/secrets");
    const yolo = entry(page, "YOLO").getByRole("switch");
    await yolo.click();
    await expect(ask(page)).toContainText("Turn on YOLO?");
    await ask(page).getByRole("button", { name: "Cancel" }).click();
    await expect(yolo).not.toBeChecked();
    expect(await actions()).toEqual([]);
    await yolo.click();
    await ask(page).getByRole("button", { name: "Turn on YOLO" }).click();
    await expect(yolo).toBeChecked();
    await yolo.click();
    await expect(ask(page)).toHaveCount(0);
    await expect(yolo).not.toBeChecked();
    expect(await actions()).toEqual([
      { action: "yolo", args: { on: true } },
      { action: "yolo", args: { on: false } },
    ]);
  });

  test("a grant says when it ends: a time the app words, this call, or until revoked", async ({ page }) => {
    await open(page, "#/p/vendetta/secrets");
    // Six hours on: a clock time, today or tomorrow, as the app words a run.
    await expect(entry(page, "Cloudflare deploy · password").locator(".entry__spans")).toHaveText(/^until\s?.*\d/);
    await expect(entry(page, "Postgres admin · password").getByText("this call")).toBeVisible();
    await expect(entry(page, "GitHub PAT · password").getByText("until revoked")).toBeVisible();
  });

  test("Revoke and Remove ask, then call with the row's arguments; config's entries have no Remove", async ({ page }) => {
    await open(page, "#/p/vendetta/secrets");
    await entry(page, "GitHub PAT · password").getByRole("button", { name: "Revoke GitHub PAT · password" }).click();
    await ask(page).getByRole("button", { name: "Revoke" }).click();
    await expect(entry(page, "GitHub PAT · password")).toHaveCount(0);
    await entry(page, "npm token").getByRole("button", { name: "Remove npm token" }).click();
    await ask(page).getByRole("button", { name: "Remove" }).click();
    await expect(entry(page, "npm token")).toHaveCount(0);
    await expect(entry(page, "Telegram bot").getByText("in config")).toBeVisible();
    await expect(entry(page, "Telegram bot").getByRole("button")).toHaveCount(0);
    expect(await actions()).toEqual([
      { action: "revoke", args: { grant: "g-1" } },
      { action: "allow_remove", args: { item: "pass://Agents/npm token", projects: ["vendetta"] } },
    ]);
  });

  test("Confirm applies the config change: the section goes, and Settings' count with it", async ({ page }) => {
    await open(page, "#/p/vendetta/secrets");
    await secrets(page).getByRole("button", { name: "Confirm" }).click();
    await expect(ask(page)).toContainText("Confirm config.toml?");
    await ask(page).getByRole("button", { name: "Confirm" }).click();
    await expect(section(page, "Waiting for you")).toHaveCount(0);
    expect(await actions()).toEqual([{ action: "confirm", args: { hash: "h-1" } }]);
    await page.goto("/#/settings");
    await expect(page.getByTestId("settings-ui-vendetta-secrets")).toBeVisible();
    await expect(page.getByTestId("settings-ui-vendetta-secrets").getByLabel(/waiting/)).toHaveCount(0);
  });

  test("Telegram and Discord approvals switch from Settings", async ({ page }) => {
    await open(page, "#/p/vendetta/secrets");
    const discord = entry(page, "Discord").getByRole("switch");
    await discord.click();
    await expect(discord).toBeChecked();
    expect(await actions()).toEqual([{ action: "approvals", args: { platform: "discord", on: true } }]);
  });

  test("no password manager: the section says so", async ({ page }) => {
    await open(page, "#/p/vendetta/secrets");
    await fetch(`${MOCK}/secrets/provider?state=none`);
    await expect(secrets(page).getByText("No password manager", { exact: true })).toBeVisible();
    await expect(section(page, "Vaults agents see")).toHaveCount(0);
  });

  test("on a phone, the page goes back to Settings", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    // A phone hides the link's dot: it is there, not shown.
    await fetch(`${MOCK}/reset`);
    await page.goto("/");
    await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
    await page.goto("/#/p/vendetta/secrets");
    await page.reload();
    await online(page);
    await expect(section(page, "Grants")).toBeVisible();
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/secrets-page-390x844.png`, fullPage: true });
    await page.getByRole("link", { name: "Settings" }).click();
    await expect(page).toHaveURL(/#\/settings$/);
    await expect(page.getByTestId("settings-ui-vendetta-secrets")).toBeVisible();
  });
});
