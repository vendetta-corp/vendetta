// Secret request cards in an agent's chat (docs/app-protocol.md, "Secret
// requests"), drawn as the iOS app draws them, against the mock's made-up
// requests (mock/secrets.ts): who asks for what, the agent's reason and command
// in its own words, the default way to allow beside Deny with the others under
// them, a save's vault picked before allowing, a plugin's config read with Allow
// alone, and the folded line once it ended here or anywhere else.
// SECRETS_SHOTS names a folder for pictures.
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

const live = (page: Page) => page.getByTestId("secret-card");
const settled = (page: Page) => page.getByTestId("secret-settled");
const answers = (page: Page) => live(page).getByRole("group", { name: "Answer" }).getByRole("button");

test.describe("secret request cards", () => {
  test("a read: who asks for what, its words, the default way beside Deny and the others under them; a press answers it", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t1");
    const request = await card("read");
    const c = live(page);
    await expect(c).toHaveAccessibleName("Release notes asks for GitHub PAT");
    await expect(c.getByText("Proton Pass", { exact: true })).toBeVisible();
    await expect(c.getByText("Needs approval")).toBeVisible();
    await expect(c.getByTestId("secret-left")).toHaveText(/^(10|9) min left$/);
    await expect(c.getByTestId("secret-title")).toHaveText("Release notes asks for GitHub PAT");
    await expect(c.getByText("Claude · vendetta")).toBeVisible();
    await expect(c.getByText("password · Agents · Proton Pass")).toBeVisible();
    await expect(c.getByText("In Release notes’s words")).toBeVisible();
    await expect(c.getByTestId("secret-reason")).toHaveText("publish v1.2");
    await expect(c.getByTestId("secret-command")).toHaveText("gh release create v1.2 --notes-file NOTES.md");
    await expect(answers(page)).toHaveText(["This session", "Deny", "Once", "Project, 8 h", "Always"]);
    // Its buttons are the card's: none drawn again under it.
    await expect(page.locator(".message").filter({ has: c }).locator(".choices")).toHaveCount(0);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-read-open.png` });
    await c.getByRole("button", { name: "Project, 8 h" }).click();
    expect(sent).toEqual([`s:${request}:scope:project`]);
    await expect(settled(page)).toHaveAccessibleName("Allowed · project, 8 h: Release notes, GitHub PAT");
    await expect(settled(page).getByRole("button")).toHaveText(/Allowed · project, 8 h.*Release notes · GitHub PAT/);
    await expect(page.locator(".toast")).toHaveText("Allowed: Project, 8 h");
  });

  test("Deny answers it so; the folded line opens to what was asked, with no buttons", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t1");
    const request = await card("read");
    await live(page).getByRole("button", { name: "Deny" }).click();
    expect(sent).toEqual([`s:${request}:deny`]);
    const line = settled(page).getByRole("button", { name: /Denied/ });
    await expect(line).toHaveAttribute("aria-expanded", "false");
    await line.click();
    await expect(line).toHaveAttribute("aria-expanded", "true");
    await expect(line).toContainText("Proton Pass");
    await expect(settled(page).getByTestId("secret-title")).toHaveText("Release notes asks for GitHub PAT");
    await expect(settled(page).getByTestId("secret-reason")).toHaveText("publish v1.2");
    await expect(settled(page).getByRole("group", { name: "Answer" })).toHaveCount(0);
    if (SHOTS) await settled(page).screenshot({ path: `${SHOTS}/card-denied-opened.png` });
  });

  test("a save: the owner picks the vault, then allows it; the line says where it went", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t1");
    const request = await card("save");
    const c = live(page);
    await expect(c.getByTestId("secret-title")).toHaveText("Deploy bot asks to save Cloudflare deploy");
    await expect(c.getByText("password · Proton Pass")).toBeVisible();
    const vault = c.getByTestId("secret-vault");
    await expect(vault).toHaveValue("v-agents");
    await expect(answers(page)).toHaveText(["Once", "Deny", "This session", "Project, 8 h"]);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-save-open.png` });
    await vault.selectOption("v-vendetta");
    await expect(vault).toHaveAccessibleName("Save to Vendetta");
    await c.getByRole("button", { name: "Once" }).click();
    expect(sent).toEqual([`s:${request}:vault:v-vendetta`, `s:${request}:scope:once`]);
    await expect(settled(page)).toHaveAccessibleName("Allowed · once · to Vendetta: Deploy bot, Cloudflare deploy");
    await expect(page.locator(".toast")).toHaveText("Saved to Vendetta");
  });

  test("a plugin reading its config: Allow and Deny alone", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t1");
    const request = await card("config");
    const c = live(page);
    await expect(c.getByTestId("secret-title")).toHaveText("telegram reads Telegram bot");
    await expect(c.getByText("Plugin · config token")).toBeVisible();
    await expect(c.getByText(/words/)).toHaveCount(0);
    await expect(answers(page)).toHaveText(["Allow", "Deny"]);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-config-open.png` });
    await c.getByRole("button", { name: "Allow" }).click();
    expect(sent).toEqual([`s:${request}:scope:always`]);
    await expect(settled(page)).toHaveAccessibleName("Allowed · always: telegram, Telegram bot");
  });

  test("several items in one request: how many, and each on its own line", async ({ page }) => {
    await open(page, "#/topic/t1");
    await card("many");
    const c = live(page);
    await expect(c.getByTestId("secret-title")).toHaveText("Migrate asks for 2 secrets");
    await expect(c.getByText("Codex · infra · in infra-box")).toBeVisible();
    await expect(c.getByText("Postgres admin  password · Agents · Proton Pass")).toBeVisible();
    await expect(c.getByText("Postgres replica  password · Agents · Proton Pass")).toBeVisible();
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-many-open.png` });
  });

  test("ended elsewhere or expired: the card settles, its buttons gone", async ({ page }) => {
    await open(page, "#/topic/t1");
    const first = await card("read");
    await expect(live(page)).toBeVisible();
    await fetch(`${MOCK}/secret/settle?request=${first}&state=allowed&scope=session`);
    await expect(settled(page)).toHaveAccessibleName("Allowed · this session: Release notes, GitHub PAT");
    const second = await card("read");
    await fetch(`${MOCK}/secret/settle?request=${second}&state=closed`);
    await expect(settled(page).nth(1)).toHaveAccessibleName("Closed: Release notes, GitHub PAT");
    const third = await card("read");
    await fetch(`${MOCK}/secret/settle?request=${third}&state=expired`);
    await expect(settled(page).nth(2)).toHaveAccessibleName("Expired: Release notes, GitHub PAT");
    await expect(live(page)).toHaveCount(0);
  });

  test("past its time it says it is expiring until the server ends it", async ({ page }) => {
    await page.clock.install();
    await open(page, "#/topic/t1");
    await card("read");
    await expect(live(page)).toBeVisible();
    await page.clock.fastForward("10:30");
    await expect(live(page).getByTestId("secret-left")).toHaveText("expiring");
  });

  test("a press the server answers with no change frees the card again", async ({ page }) => {
    await page.clock.install();
    await open(page, "#/topic/t1");
    const request = await card("read");
    // Settled behind the page's back: the press is refused with a toast, and nothing edits the card.
    await fetch(`${MOCK}/secret/settle?request=${request}&state=closed&quiet`);
    await live(page).getByRole("button", { name: "Once" }).click();
    await expect(page.locator(".toast")).toHaveText("That choice is no longer available");
    await expect(live(page).getByRole("button", { name: "Deny" })).toBeDisabled();
    await page.clock.fastForward("00:09");
    await expect(live(page).getByRole("button", { name: "Deny" })).toBeEnabled();
  });
});
