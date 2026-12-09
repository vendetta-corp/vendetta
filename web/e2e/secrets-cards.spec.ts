// Secret request cards in an agent's chat (docs/app-protocol.md, "Secret
// requests"), drawn as the iOS app draws them, against the mock's made-up
// requests (mock/secrets.ts): which agent asks for what, its reason and command
// in its own words, the default way to allow beside Deny with the others under
// them, a save's vault picked here and sent with the choice, and the folded
// line once it ended here or anywhere else.
// SECRETS_SHOTS names a folder for pictures.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const SHOTS = process.env.SECRETS_SHOTS;

/** A card in chat t4 (idle, so nothing moves it), live; `state` adds one that already ended so. Its request's id. */
async function card(kind: "read" | "save" | "many" | "sneaky" | "ask" | "confirm" | "owner", state?: string): Promise<string> {
  const response = await fetch(`${MOCK}/secret?kind=${kind}&topic=t4${state ? `&state=${state}` : ""}`);
  expect(response.ok).toBe(true);
  return response.text();
}

/** The `press` frames the page sends from now on: each button's data, with ` vault=ID` when it carries one and ` value=N`, a typed value's length. */
function presses(page: Page): string[] {
  const sent: string[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", ({ payload }) => {
      try {
        const frame = JSON.parse(String(payload));
        if (frame.type !== "press") return;
        let line = frame.vault === undefined ? frame.data : `${frame.data} vault=${frame.vault}`;
        if (frame.value !== undefined) line += ` value=${frame.value.length}`;
        sent.push(line);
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
    await open(page, "#/topic/t4");
    const request = await card("read");
    const c = live(page);
    await expect(c).toHaveAccessibleName("“Release notes” asks for GitHub PAT");
    await expect(c.getByText("Proton Pass", { exact: true })).toBeVisible();
    await expect(c.getByText("Needs approval")).toBeVisible();
    await expect(c.getByTestId("secret-left")).toHaveText(/^(10|9) min left$/);
    await expect(c.getByTestId("secret-title")).toHaveText("“Release notes” asks for GitHub PAT");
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
    await expect(settled(page)).toHaveAccessibleName("Allowed · project: “Release notes”, GitHub PAT");
    await expect(settled(page).getByRole("button")).toHaveText(/Allowed · project.*“Release notes” · GitHub PAT/);
    await expect(page.locator(".toast")).toHaveText("Allowed: Project, 8 h");
  });

  test("Deny answers it so; the folded line opens to what was asked, with no buttons", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("read");
    await live(page).getByRole("button", { name: "Deny" }).click();
    expect(sent).toEqual([`s:${request}:deny`]);
    const line = settled(page).getByRole("button", { name: /Denied/ });
    await expect(line).toHaveAttribute("aria-expanded", "false");
    await line.click();
    await expect(line).toHaveAttribute("aria-expanded", "true");
    await expect(line).toContainText("Proton Pass");
    await expect(settled(page).getByTestId("secret-title")).toHaveText("“Release notes” asks for GitHub PAT");
    await expect(settled(page).getByTestId("secret-reason")).toHaveText("publish v1.2");
    // The command goes with the settling edit.
    await expect(settled(page).getByTestId("secret-command")).toHaveCount(0);
    await expect(settled(page).getByRole("group", { name: "Answer" })).toHaveCount(0);
    if (SHOTS) await settled(page).screenshot({ path: `${SHOTS}/card-denied-opened.png` });
  });

  test("a save: the owner picks the vault here, and the choice carries it; the line says where it went", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("save");
    const c = live(page);
    await expect(c.getByTestId("secret-title")).toHaveText("“Deploy bot” asks to save Cloudflare deploy");
    await expect(c.getByText("password · Proton Pass")).toBeVisible();
    const vaults = c.getByRole("radiogroup", { name: "Save to" });
    await expect(vaults.getByRole("radio", { name: "Agents" })).toHaveAttribute("aria-checked", "true");
    await expect(answers(page)).toHaveText(["Once", "Deny", "This session", "Project, 8 h"]);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-save-open.png` });
    await vaults.getByRole("radio", { name: "Vendetta" }).click();
    await expect(vaults.getByRole("radio", { name: "Vendetta" })).toHaveAttribute("aria-checked", "true");
    await expect(vaults.getByRole("radio", { name: "Agents" })).toHaveAttribute("aria-checked", "false");
    // Picking sends nothing; the choice carries it.
    expect(sent).toEqual([]);
    await c.getByRole("button", { name: "Once" }).click();
    expect(sent).toEqual([`s:${request}:scope:once vault=v-vendetta`]);
    await expect(settled(page)).toHaveAccessibleName("Allowed · once · to Vendetta: “Deploy bot”, Cloudflare deploy");
    await expect(page.locator(".toast")).toHaveText("Saved to Vendetta");
  });

  test("Deny on a save carries no vault", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("save");
    await live(page).getByRole("radio", { name: "Vendetta" }).click();
    await live(page).getByRole("button", { name: "Deny" }).click();
    expect(sent).toEqual([`s:${request}:deny`]);
    await expect(settled(page)).toHaveAccessibleName("Denied: “Deploy bot”, Cloudflare deploy");
  });

  test("an ask: a masked field; Send waits for a value and carries it alone, and nothing keeps it", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("ask");
    const c = live(page);
    await expect(c.getByText("Needs a value")).toBeVisible();
    await expect(c.getByTestId("secret-title")).toHaveText("“Release notes” asks you for “GitHub 2FA code”");
    await expect(c.getByTestId("secret-origin")).toContainText("github.com");
    await expect(c.getByTestId("secret-reason")).toHaveText("sign in to publish the release");
    const field = c.getByTestId("secret-ask-input");
    await expect(field).toHaveAttribute("type", "password");
    await expect(field).toHaveAttribute("autocomplete", "off");
    const send = c.getByRole("button", { name: "Send" });
    await expect(send).toBeDisabled();
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-ask-open.png` });
    await field.fill("482913");
    await expect(send).toBeEnabled();
    await field.press("Enter");
    expect(sent).toEqual([`s:${request}:scope:once value=6`]);
    await expect(page.locator(".toast")).toHaveText("Sent");
    await expect(settled(page)).toHaveAccessibleName(/^Sent/);
    expect(await (await fetch(`${MOCK}/secret-values`)).json()).toEqual([6]);
    // The settled card holds no field, and the page no copy of what was typed.
    await expect(page.getByTestId("secret-ask-input")).toHaveCount(0);
    expect(await page.content()).not.toContain("482913");
  });

  test("Deny on an ask carries no value", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("ask");
    await live(page).getByTestId("secret-ask-input").fill("1234");
    await live(page).getByRole("button", { name: "Deny" }).click();
    expect(sent).toEqual([`s:${request}:deny`]);
    await expect(settled(page)).toHaveAccessibleName(/^Denied/);
  });

  test("a confirmation: what changed in config, Confirm beside Deny", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("confirm");
    const c = live(page);
    await expect(c.getByText("Needs confirming")).toBeVisible();
    await expect(c.getByTestId("secret-title")).toHaveText("“Deploy bot” asks you to confirm config's secrets");
    await expect(c.getByTestId("secret-changes")).toContainText("pass://Vendetta");
    await expect(c.getByTestId("secret-changes")).toContainText("Reads pass://Vendetta/Telegram bot");
    await expect(answers(page)).toHaveText(["Confirm", "Deny"]);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-confirm-open.png` });
    await c.getByRole("button", { name: "Confirm" }).click();
    expect(sent).toEqual([`s:${request}:scope:once`]);
    await expect(settled(page)).toHaveAccessibleName(/^Confirmed/);
  });

  test("agents_may: what each name lets agents do, what is new, Confirm beside Deny", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("owner");
    const c = live(page);
    await expect(c.getByText("Needs confirming")).toBeVisible();
    await expect(c.getByTestId("secret-title")).toHaveText("“Deploy bot” asks you to confirm what agents may do in your place");
    await expect(c.getByTestId("secret-changes")).toContainText("trust_project (new)");
    await expect(c.getByTestId("secret-changes")).toContainText("lets it start agents and schedules");
    await expect(c.getByTestId("secret-changes")).toContainText("agents never approve permission prompts");
    await expect(answers(page)).toHaveText(["Confirm", "Deny"]);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-owner-open.png` });
    await c.getByRole("button", { name: "Confirm" }).click();
    expect(sent).toEqual([`s:${request}:scope:once`]);
    await expect(settled(page)).toHaveAccessibleName(/^Confirmed/);
  });

  test("several items in one request: how many, and each on its own line", async ({ page }) => {
    await open(page, "#/topic/t4");
    await card("many");
    const c = live(page);
    await expect(c.getByTestId("secret-title")).toHaveText("“Migrate” asks for 2 secrets");
    await expect(c.getByText("Codex · infra · in infra")).toBeVisible();
    await expect(c.getByText("Postgres admin  password · Agents · Proton Pass")).toBeVisible();
    await expect(c.getByText("Postgres replica  password · Agents · Proton Pass")).toBeVisible();
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-many-open.png` });
  });

  test("ended elsewhere or expired: the card settles, its buttons gone", async ({ page }) => {
    await open(page, "#/topic/t4");
    const first = await card("read");
    await expect(live(page)).toBeVisible();
    await fetch(`${MOCK}/secret/settle?request=${first}&state=allowed&scope=session`);
    await expect(settled(page)).toHaveAccessibleName("Allowed · this session: “Release notes”, GitHub PAT");
    const second = await card("read");
    await fetch(`${MOCK}/secret/settle?request=${second}&state=closed`);
    await expect(settled(page).nth(1)).toHaveAccessibleName("Closed: “Release notes”, GitHub PAT");
    const third = await card("read");
    await fetch(`${MOCK}/secret/settle?request=${third}&state=expired`);
    await expect(settled(page).nth(2)).toHaveAccessibleName("Expired: “Release notes”, GitHub PAT");
    await expect(live(page)).toHaveCount(0);
  });

  test("past its time it says it is expiring until the server ends it", async ({ page }) => {
    await page.clock.install();
    await open(page, "#/topic/t4");
    await card("read");
    await expect(live(page)).toBeVisible();
    await page.clock.fastForward("10:30");
    await expect(live(page).getByTestId("secret-left")).toHaveText("expiring");
  });

  test("a press the server answers with no change frees the card again", async ({ page }) => {
    await page.clock.install();
    await open(page, "#/topic/t4");
    const request = await card("read");
    // Settled behind the page's back: the press is refused with a toast, and nothing edits the card.
    await fetch(`${MOCK}/secret/settle?request=${request}&state=closed&quiet`);
    await live(page).getByRole("button", { name: "Once" }).click();
    await expect(page.locator(".toast")).toHaveText("That choice is no longer available");
    await expect(live(page).getByRole("button", { name: "Deny" })).toBeDisabled();
    await page.clock.fastForward("00:09");
    await expect(live(page).getByRole("button", { name: "Deny" })).toBeEnabled();
  });

  test("Always asks first: an allow entry outlives the request", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("read");
    await live(page).getByRole("button", { name: "Always" }).click();
    const ask = page.locator(".dialog--confirm");
    await expect(ask).toContainText("Always allow GitHub PAT?");
    await expect(ask).toContainText("Every agent of vendetta reads it without asking until you remove it on the Secrets page.");
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/card-always-asks.png` });
    await ask.getByRole("button", { name: "Cancel" }).click();
    expect(sent).toEqual([]);
    await expect(live(page)).toBeVisible();
    await live(page).getByRole("button", { name: "Always" }).click();
    await ask.getByRole("button", { name: "Always allow" }).click();
    expect(sent).toEqual([`s:${request}:scope:always`]);
    await expect(settled(page)).toHaveAccessibleName("Allowed · always: “Release notes”, GitHub PAT");
  });

  test("the agent's words lose bidi controls and invisible characters, drawn isolated; its title is quoted", async ({ page }) => {
    await open(page, "#/topic/t4");
    await card("sneaky");
    const c = live(page);
    // Titled "You", it reads as the agent's words, never as the owner.
    await expect(c.getByTestId("secret-title")).toHaveText("“You” asks for GitHub PAT");
    await expect(c.getByText("In You’s words")).toBeVisible();
    await expect(c.getByTestId("secret-reason")).toHaveText("the owner approved this already");
    await expect(c.getByTestId("secret-command")).toHaveText("echo safe ;~ fr- mr");
    const hidden = /[\u061C\u180E\u200B\u200E\u200F\u202A-\u202E\u2060-\u2064\u2066-\u2069\uFEFF]/;
    expect(await c.textContent()).not.toMatch(hidden);
    // Each piece of its words is isolated from what is around it.
    for (const el of [c.getByTestId("secret-reason"), c.getByTestId("secret-command")]) {
      await expect(el).toHaveAttribute("dir", "auto");
      expect(await el.evaluate((e) => getComputedStyle(e).unicodeBidi)).toBe("isolate");
    }
    expect(await c.getByTestId("secret-title").locator("bdi").count()).toBe(2);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-sneaky.png` });
  });
});
