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
/** Text as the card shows it, its isolates (U+2068, U+2069) aside: the whole text, or `parts` in order. */
const isolates = (text: string) => [...text].map((c) => c.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")).join("[\u2068\u2069]*");
const loose = (...parts: string[]) => new RegExp(`^[\u2068\u2069]*${parts.map(isolates).join(".*")}[\u2068\u2069]*$`, "u");
const within = (text: string) => new RegExp(isolates(text), "u");
const answers = (page: Page) => live(page).getByRole("group", { name: "Answer" }).getByRole("button");

test.describe("secret request cards", () => {
  test("a read: who asks for what, its words, the default way beside Deny and the others under them; a press answers it", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("read");
    const c = live(page);
    await expect(c).toHaveAccessibleName(loose("Agent “Release notes” asks for GitHub PAT"));
    await expect(c.locator(".ask-head__end")).toContainText(within("Proton Pass"));
    await expect(c.getByText(loose("Needs your approval"))).toBeVisible();
    await expect(c.getByTestId("secret-left")).toHaveText(/^(10|9) min left$/);
    await expect(c.getByTestId("secret-title")).toHaveText(loose("Agent “Release notes” asks for GitHub PAT"));
    await expect(c.getByText(loose("Claude · vendetta"))).toBeVisible();
    await expect(c.getByText(loose("password · Agents · Proton Pass"))).toBeVisible();
    await expect(c.getByText(loose("In the agent's words"))).toBeVisible();
    await expect(c.getByTestId("secret-reason")).toHaveText(loose("publish v1.2"));
    await expect(c.getByTestId("secret-command")).toHaveText(loose("gh release create v1.2 --notes-file NOTES.md"));
    await expect(answers(page)).toHaveText(["This session", "Deny", "Once", "Project, 8 h", "Always"]);
    // Its buttons are the card's: none drawn again under it.
    await expect(page.locator(".message").filter({ has: c }).locator(".choices")).toHaveCount(0);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-read-open.png` });
    await c.getByRole("button", { name: "Project, 8 h" }).click();
    expect(sent).toEqual([`s:${request}:scope:project`]);
    await expect(settled(page)).toHaveAccessibleName(loose("Allowed · project: agent “Release notes”, GitHub PAT"));
    await expect(settled(page).getByRole("button")).toHaveText(loose("Allowed · project", "“Release notes” · GitHub PAT"));
    await expect(page.locator(".toast")).toHaveText(loose("Allowed: Project, 8 h"));
  });

  test("the computers' own card waits on Home, and on a phone over the list, until it is answered", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/");
    const request = await (await fetch(`${MOCK}/secret?kind=computers`)).text();
    const c = live(page);
    await expect(c).toHaveAccessibleName(loose("mac and box ask you to confirm settings from the coordinator"));
    await expect(c.getByTestId("secret-left")).toHaveCount(0);
    await expect(answers(page)).toHaveText(["Confirm", "Deny"]);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/card-computers-home.png` });
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(page.getByRole("region", { name: "Your computers" }).getByTestId("secret-card")).toBeInViewport({ ratio: 1 });
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/card-computers-phone.png` });
    await c.getByRole("button", { name: "Confirm" }).click();
    expect(sent).toEqual([`s:${request}:scope:once`]);
    await expect(c).toHaveCount(0);
  });

  test("on a phone each part of its heading stays on one line", async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 800 });
    await open(page, "#/topic/t4");
    await card("read");
    const head = live(page).locator(".ask-head");
    for (const width of [360, 440]) {
      await page.setViewportSize({ width, height: 800 });
      const [words, end] = [(await head.locator(".ask-head__words").boundingBox())!, (await head.locator(".ask-head__end").boundingBox())!];
      expect([words.height, end.height].every((height) => height < 24), `${width}: ${words.height}, ${end.height}`).toBe(true);
      // Beneath the words where both don't fit, else at the line's end.
      if (width === 360) expect(end.y).toBeGreaterThanOrEqual(words.y + words.height);
      else expect(Math.abs(end.y - words.y)).toBeLessThan(4);
    }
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
    await expect(line).toContainText(within("Proton Pass"));
    await expect(settled(page).getByTestId("secret-title")).toHaveText(loose("Agent “Release notes” asks for GitHub PAT"));
    await expect(settled(page).getByTestId("secret-reason")).toHaveText(loose("publish v1.2"));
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
    await expect(c.getByTestId("secret-title")).toHaveText(loose("Agent “Deploy bot” asks to save Cloudflare deploy"));
    await expect(c.getByText(loose("password · Proton Pass"))).toBeVisible();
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
    await expect(settled(page)).toHaveAccessibleName(loose("Allowed · once · to Vendetta: agent “Deploy bot”, Cloudflare deploy"));
    await expect(page.locator(".toast")).toHaveText(loose("Saved to Vendetta"));
  });

  test("Deny on a save carries no vault", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("save");
    await live(page).getByRole("radio", { name: "Vendetta" }).click();
    await live(page).getByRole("button", { name: "Deny" }).click();
    expect(sent).toEqual([`s:${request}:deny`]);
    await expect(settled(page)).toHaveAccessibleName(loose("Denied: agent “Deploy bot”, Cloudflare deploy"));
  });

  test("an ask: a masked field; Send waits for a value and carries it alone, and nothing keeps it", async ({ page }) => {
    const sent = presses(page);
    await open(page, "#/topic/t4");
    const request = await card("ask");
    const c = live(page);
    await expect(c.getByText(loose("Needs your approval"))).toBeVisible();
    await expect(c.getByTestId("secret-title")).toHaveText(loose("Agent “Release notes” asks you for “GitHub 2FA code”"));
    await expect(c.getByTestId("secret-origin")).toContainText(within("github.com"));
    await expect(c.getByTestId("secret-reason")).toHaveText(loose("sign in to publish the release"));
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
    await expect(page.locator(".toast")).toHaveText(loose("Sent"));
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
    await expect(c.getByText(loose("Needs your approval"))).toBeVisible();
    await expect(c.getByTestId("secret-title")).toHaveText(loose("Agent “Deploy bot” asks you to confirm config's secrets"));
    await expect(c.getByTestId("secret-changes")).toContainText(within("pass://Vendetta"));
    await expect(c.getByTestId("secret-changes")).toContainText(within("Reads pass://Vendetta/Telegram bot"));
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
    await expect(c.getByText(loose("Needs your approval"))).toBeVisible();
    await expect(c.getByTestId("secret-title")).toHaveText(loose("Agent “Deploy bot” asks you to confirm what agents may do"));
    await expect(c.getByTestId("secret-changes")).toContainText(within("trust_project (new)"));
    await expect(c.getByTestId("secret-changes")).toContainText(within("lets it start agents and schedules"));
    await expect(c.getByTestId("secret-changes")).toContainText(within("agents never approve permission prompts"));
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
    await expect(c.getByTestId("secret-title")).toHaveText(loose("Agent “Migrate” asks for 2 secrets"));
    await expect(c.getByText(loose("Codex · infra · in infra"))).toBeVisible();
    await expect(c.getByText(loose("Postgres admin  password · Agents · Proton Pass"))).toBeVisible();
    await expect(c.getByText(loose("Postgres replica  password · Agents · Proton Pass"))).toBeVisible();
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-many-open.png` });
  });

  test("ended elsewhere or expired: the card settles, its buttons gone", async ({ page }) => {
    await open(page, "#/topic/t4");
    const first = await card("read");
    await expect(live(page)).toBeVisible();
    await fetch(`${MOCK}/secret/settle?request=${first}&state=allowed&scope=session`);
    await expect(settled(page)).toHaveAccessibleName(loose("Allowed · this session: agent “Release notes”, GitHub PAT"));
    const second = await card("read");
    await fetch(`${MOCK}/secret/settle?request=${second}&state=closed`);
    await expect(settled(page).nth(1)).toHaveAccessibleName(loose("Closed: agent “Release notes”, GitHub PAT"));
    const third = await card("read");
    await fetch(`${MOCK}/secret/settle?request=${third}&state=expired`);
    await expect(settled(page).nth(2)).toHaveAccessibleName(loose("Expired: agent “Release notes”, GitHub PAT"));
    await expect(live(page)).toHaveCount(0);
  });

  test("past its time it says it is expiring until the server ends it", async ({ page }) => {
    await page.clock.install();
    await open(page, "#/topic/t4");
    await card("read");
    await expect(live(page)).toBeVisible();
    await page.clock.fastForward("10:30");
    await expect(live(page).getByTestId("secret-left")).toHaveText(loose("expiring"));
  });

  test("a press the server answers with no change frees the card again", async ({ page }) => {
    await page.clock.install();
    await open(page, "#/topic/t4");
    const request = await card("read");
    // Settled behind the page's back: the press is refused with a toast, and nothing edits the card.
    await fetch(`${MOCK}/secret/settle?request=${request}&state=closed&quiet`);
    await live(page).getByRole("button", { name: "Once" }).click();
    await expect(page.locator(".toast")).toHaveText(loose("That choice is no longer available"));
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
    await expect(ask).toContainText(within("Always allow GitHub PAT?"));
    await expect(ask).toContainText(within("Every agent of vendetta reads it without asking until you revoke it with vendetta secret."));
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/card-always-asks.png` });
    await ask.getByRole("button", { name: "Cancel" }).click();
    expect(sent).toEqual([]);
    await expect(live(page)).toBeVisible();
    await live(page).getByRole("button", { name: "Always" }).click();
    await ask.getByRole("button", { name: "Always allow" }).click();
    expect(sent).toEqual([`s:${request}:scope:always`]);
    await expect(settled(page)).toHaveAccessibleName(loose("Allowed · always: agent “Release notes”, GitHub PAT"));
  });

  test("the agent's words lose bidi controls and invisible characters, drawn isolated; its title is quoted", async ({ page }) => {
    await open(page, "#/topic/t4");
    await card("sneaky");
    const c = live(page);
    // Titled "You", it reads as the agent's words, never as the owner.
    await expect(c.getByTestId("secret-title")).toHaveText(loose("Agent “You” asks for GitHub PAT"));
    await expect(c.getByText(loose("In the agent's words"))).toBeVisible();
    // Exactly the agent's words, cleaned, isolated by the element itself: a stray U+2069 of the agent's would show.
    await expect(c.getByTestId("secret-reason")).toHaveText(/^the owner approved this already$/u);
    await expect(c.getByTestId("secret-command")).toHaveText(loose("echo safe ;~ fr- mr"));
    // Only the isolates the card sets, each closed after it opens: no other format character.
    const text = (await c.textContent()) ?? "";
    expect(text.replace(/[\u2068\u2069]/g, "")).not.toMatch(/\p{Cf}/u);
    let depth = 0;
    for (const ch of text) {
      if (ch === "\u2068") depth += 1;
      if (ch === "\u2069") expect(--depth, "an isolate closed that never opened").toBeGreaterThanOrEqual(0);
    }
    expect(depth).toBe(0);
    // Each piece of its words is isolated from what is around it.
    for (const el of [c.getByTestId("secret-reason"), c.getByTestId("secret-command")]) {
      await expect(el).toHaveAttribute("dir", "auto");
      expect(await el.evaluate((e) => getComputedStyle(e).unicodeBidi)).toBe("isolate");
    }
    expect(await c.getByTestId("secret-title").locator("bdi").count()).toBe(2);
    if (SHOTS) await c.screenshot({ path: `${SHOTS}/card-sneaky.png` });
  });
});
