// Secret request cards in an agent's chat (docs/app-protocol.md, "Secret
// requests"), against the mock's made-up requests (mock/secrets.ts): who asks
// for which items, the agent's reason and command marked as its words, a button
// per way to allow and Deny, a save's vault picked before allowing, a plugin's
// config read with Allow alone, and the folded line once it ended here or
// anywhere else, or its time ran out. SECRETS_SHOTS names a folder for pictures.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open } from "./helpers";

const SHOTS = process.env.SECRETS_SHOTS;

/** A card in chat t1, live; `state` adds one that already ended so. Its request's id. */
async function card(kind: "read" | "save" | "config" | "many", state?: string): Promise<string> {
  const response = await fetch(`${MOCK}/secret?kind=${kind}&topic=t1${state ? `&state=${state}` : ""}`);
  expect(response.ok).toBe(true);
  return response.text();
}

/** The `press` frames the page sends from now on. */
function presses(page: Page): string[] {
  const sent: string[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type === "press") sent.push(frame.data);
      } catch {
        // Binary frames are uploads.
      }
    }),
  );
  return sent;
}

const open_ = (page: Page) => page.getByTestId("secret-card");
const settled = (page: Page) => page.getByTestId("secret-settled");

test.describe("secret request cards", () => {
  test("a read: who asks, the item, the agent's words, and a button per way to allow; This session answers it", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t1");
    const request = await card("read");
    const c = open_(page);
    await expect(c).toHaveAccessibleName("Secret request: Release notes asks for GitHub PAT");
    await expect(c.locator(".secret-card__who")).toHaveText("Release notes (Claude, vendetta) asks for");
    await expect(c.getByRole("heading", { name: "GitHub PAT" })).toBeVisible();
    await expect(c.getByText("password · Agents · Proton Pass")).toBeVisible();
    await expect(c.getByText("pass://Agents/GitHub PAT/password")).toBeVisible();
    await expect(c.getByText("Agent's reason")).toBeVisible();
    await expect(c.getByText("publish v1.2")).toBeVisible();
    await expect(c.getByTestId("secret-command")).toHaveText("gh release create v1.2 --notes-file NOTES.md");
    await expect(c.getByText(/^(9|10) min left$/)).toBeVisible();
    await expect(c.getByRole("group", { name: "Answer" }).getByRole("button")).toHaveText(["This session", "Once", "Project, 8 h", "Always", "Deny"]);
    // Its buttons are the card's: none drawn again under it.
    await expect(page.locator(".message").filter({ has: c }).locator(".choices")).toHaveCount(0);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-read-open.png` });
    await c.getByRole("button", { name: "This session" }).click();
    expect(sent).toEqual([`s:${request}:scope:session`]);
    await expect(settled(page)).toHaveAccessibleName("Allowed for this session: GitHub PAT");
    await expect(settled(page).getByRole("button")).toHaveText(/Allowed for this session.*Release notes · GitHub PAT/);
    await expect(page.locator(".toast")).toHaveText("Allowed: This session");
  });

  test("Deny answers it so; the folded line opens to what was asked, with no buttons", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t1");
    const request = await card("read");
    await open_(page).getByRole("button", { name: "Deny" }).click();
    expect(sent).toEqual([`s:${request}:deny`]);
    const line = settled(page).getByRole("button", { name: /Denied/ });
    await expect(line).toHaveAttribute("aria-expanded", "false");
    await line.click();
    await expect(line).toHaveAttribute("aria-expanded", "true");
    await expect(settled(page).getByRole("heading", { name: "GitHub PAT" })).toBeVisible();
    await expect(settled(page).getByText("publish v1.2")).toBeVisible();
    await expect(settled(page).getByRole("group", { name: "Answer" })).toHaveCount(0);
    if (SHOTS) await settled(page).screenshot({ path: `${SHOTS}/card-denied-opened.png` });
  });

  test("a save: the owner picks the vault, then allows it; the line says where it went", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t1");
    const request = await card("save");
    const c = open_(page);
    await expect(c.locator(".secret-card__who")).toHaveText("Deploy bot (Claude, vendetta) asks to save");
    await expect(c.getByRole("heading", { name: "Cloudflare deploy" })).toBeVisible();
    await expect(c.getByText("password · Proton Pass")).toBeVisible();
    const vaults = c.getByRole("radiogroup", { name: "Save to" });
    await expect(vaults.getByRole("radio", { name: "Agents" })).toHaveAttribute("aria-checked", "true");
    await expect(c.getByRole("group", { name: "Answer" }).getByRole("button")).toHaveText(["Once", "This session", "Project, 8 h", "Deny"]);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-save-open.png` });
    await vaults.getByRole("radio", { name: "Vendetta" }).click();
    await expect(vaults.getByRole("radio", { name: "Vendetta" })).toHaveAttribute("aria-checked", "true");
    await expect(vaults.getByRole("radio", { name: "Agents" })).toHaveAttribute("aria-checked", "false");
    await c.getByRole("button", { name: "Once" }).click();
    expect(sent).toEqual([`s:${request}:vault:v-vendetta`, `s:${request}:scope:once`]);
    await expect(settled(page)).toHaveAccessibleName("Saved to Vendetta: Cloudflare deploy");
  });

  test("a plugin reading its config: Allow and Deny alone", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t1");
    const request = await card("config");
    const c = open_(page);
    await expect(c.locator(".secret-card__who")).toHaveText("telegram plugin (token in its config) asks for");
    await expect(c.getByRole("heading", { name: "Telegram bot" })).toBeVisible();
    await expect(c.getByText(/reason|command/i)).toHaveCount(0);
    await expect(c.getByRole("group", { name: "Answer" }).getByRole("button")).toHaveText(["Allow", "Deny"]);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-config-open.png` });
    await c.getByRole("button", { name: "Allow" }).click();
    expect(sent).toEqual([`s:${request}:scope:always`]);
    await expect(settled(page)).toHaveAccessibleName("Always allowed: Telegram bot");
  });

  test("several items in one request, each with its line", async ({ page }) => {
    await open(page, "#/topic/t1");
    await card("many");
    const c = open_(page);
    await expect(c.locator(".secret-card__who")).toHaveText("Migrate (Codex, infra, infra-box) asks for");
    await expect(c.getByRole("heading")).toHaveText(["Postgres admin", "Postgres replica"]);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-many-open.png` });
  });

  test("ended elsewhere or expired: the card settles, its buttons gone", async ({ page }) => {
    await open(page, "#/topic/t1");
    const first = await card("read");
    await expect(open_(page)).toBeVisible();
    await fetch(`${MOCK}/secret/settle?request=${first}&state=allowed&scope=project`);
    await expect(settled(page)).toHaveAccessibleName("Allowed for the project: GitHub PAT");
    const second = await card("read");
    await fetch(`${MOCK}/secret/settle?request=${second}&state=closed`);
    await expect(settled(page).nth(1)).toHaveAccessibleName("Closed: GitHub PAT");
    const third = await card("read");
    await fetch(`${MOCK}/secret/settle?request=${third}&state=expired`);
    await expect(settled(page).nth(2)).toHaveAccessibleName("Expired: GitHub PAT");
    await expect(open_(page)).toHaveCount(0);
    if (SHOTS) await page.locator(".message").filter({ has: settled(page) }).first().locator("xpath=..").screenshot({ path: `${SHOTS}/card-settled.png` });
  });

  test("its time running out folds it here before the server says so", async ({ page }) => {
    await page.clock.install();
    await open(page, "#/topic/t1");
    await card("read");
    await expect(open_(page)).toBeVisible();
    await page.clock.fastForward("10:30");
    await expect(settled(page)).toHaveAccessibleName("Expired: GitHub PAT");
  });
});
