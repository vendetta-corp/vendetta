// Permission dialogs as approval cards against the mock: Release notes' run of three, the tool,
// title, command and edit, the provider's reason, and Allow once answering in place.
// APPROVAL_SHOTS names a folder for pictures.
import { type Page, expect } from "@playwright/test";
import { MOCK, chatAtRest, codeLines, open, row, sentFrames, settled, test } from "./helpers";

const SHOTS = process.env.APPROVAL_SHOTS;

test("approvals are cards that fold, open, and answer in place", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/topic/t3");
  const chat = page.locator(".chat__column");
  const settled = chat.getByTestId("approval-settled");
  const open_ = chat.getByTestId("approval-card");
  // Two answered dialogs fold to one quiet line each, then the open one, a whole card.
  await expect(settled).toHaveCount(2);
  await expect(open_).toHaveCount(1);
  await expect(chat.locator(".approval-card")).toHaveClass([/is-settled/, /is-settled/, /chat-card is-full/]);
  await expect(settled.nth(0).locator(".approval-card__line")).toHaveText("Allowed · runs onceBash · List the release's merged changes");
  await expect(settled.nth(1).locator(".approval-card__line")).toHaveText("DeniedEdit · CHANGELOG.md");
  // No sentence repeats what the cards say, and their plain text never shows.
  await expect(chat).not.toContainText("Approval needed");
  await expect(chat).not.toContainText("makes the call again");

  // The open dialog: tool, title, command in mono, why, and the dialog's own buttons.
  await expect(open_.locator(".ask-head")).toHaveText("Needs your approvalBash");
  await expect(open_.locator(".approval-card__title")).toHaveText("Push the release notes");
  await expect(open_.getByTestId("approval-code")).toHaveText("git push origin main");
  await expect(open_.getByTestId("approval-code")).toHaveCSS("font-family", /Mono|mono/);
  await expect(open_.locator(".approval-card__reason")).toHaveText("Pushing to a remote needs approval.");
  await expect(open_.getByRole("button")).toHaveText(["Allow once", "Deny"]);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-open.png` });

  // An answered one opens on a click, with its command of six lines whole.
  await settled.nth(0).locator(".approval-card__line").click();
  const survey = settled.nth(0);
  await expect(survey.locator(".approval-card__line")).toHaveAttribute("aria-expanded", "true");
  await expect(survey.locator(".approval-card__title")).toHaveText("List the release's merged changes");
  await expect(survey.getByTestId("approval-code")).toHaveText("cd ~/projects/notes &&\nF=(src/*.md docs/*.md)\nF=(${F:#*draft*})\ngit log --merges --format='%s' v2.3.0..HEAD -- \"${F[@]}\" |\n  sort |\n  uniq -c");
  await expect(survey.locator(".approval-card__fold")).toHaveCount(0);
  await expect(survey.locator(".approval-card__reason")).toContainText("could not be checked for dangerous rm operations");
  await expect(survey.getByRole("button", { name: "Allow once" })).toHaveCount(0);
  // The edit shows its file and the lines it changes.
  await settled.nth(1).locator(".approval-card__line").click();
  const edit = settled.nth(1);
  await expect(edit.locator(".approval-card__path")).toHaveText("/home/me/notes/CHANGELOG.md");
  await expect(edit.locator(".approval-card__diff-line.is-removed")).toHaveText("−Removed## Unreleased");
  await expect(edit.locator(".approval-card__diff-line.is-added")).toHaveText("+Added## 2.4.0");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-opened.png` });
  await survey.locator(".approval-card__line").click();
  await edit.locator(".approval-card__line").click();

  // Allow once sends that dialog's own button; the card folds in place to how it ended.
  await open_.getByRole("button", { name: "Allow once" }).click();
  await expect.poll(() => presses.map((p) => p.data)).toEqual(["a:t3dialog:allow"]);
  await expect(chat.getByTestId("approval-card")).toHaveCount(0);
  await expect(settled).toHaveCount(3);
  await expect(settled.nth(2).locator(".approval-card__line")).toHaveText("Allowed · runs onceBash · Push the release notes");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-answered.png` });
});

test("two subagents' dialogs open at once each have a card naming its subagent, answered on its own", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/topic/t4");
  const chat = page.locator(".chat__scroll");
  const cards = chat.getByTestId("approval-card");
  for (const [n, call] of ["deploy", "review", "links"].entries()) {
    await fetch(`${MOCK}/command-approval?topic=t4&call=${call}`);
    await expect(cards).toHaveCount(n + 1);
  }
  await expect(chat.getByTestId("approval-agent")).toHaveText(["Subagent: Release notes review", "Subagent: Link check"]);
  await expect(cards.getByRole("button", { name: "Deny" })).toHaveCount(3);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-subagents.png` });
  const review = cards.filter({ hasText: "Release notes review" });
  await expect(review.getByRole("button", { name: "Deny" })).not.toHaveAttribute("aria-disabled");
  await expect(review).toHaveAccessibleName("Approval needed: subagent Release notes review, Bash, Clear the old draft");
  const links = cards.filter({ hasText: "Link check" }).getByRole("button", { name: "Deny" });
  const stood = (await links.boundingBox())!.y;
  await review.getByRole("button", { name: "Deny" }).click();
  await expect.poll(() => presses.length).toBe(1);
  // The main loop's and the other subagent's stay open.
  await expect(cards).toHaveCount(2);
  await expect(chat.getByTestId("approval-agent")).toHaveText(["Subagent: Link check"]);
  await expect(page.getByText(/^Working/)).toHaveCount(0);
  await expect(chat.locator(".approval-card__line").last()).toHaveText("DeniedBash · Clear the old draft · Release notes review");
  // The one beneath keeps its place on the screen.
  await chatAtRest(page);
  expect(Math.abs((await links.boundingBox())!.y - stood)).toBeLessThan(2);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-subagents-answered.png` });
});

test("Home shows each of one agent's approvals as a card naming its subagent, and counts the agent once", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page, "#/");
  const home = page.getByRole("main", { name: "Home" });
  const needs = home.getByRole("region", { name: "Needs you" }).getByRole("heading").first();
  await expect(needs).toHaveText("Needs you 3");
  for (const call of ["review", "links"]) await fetch(`${MOCK}/command-approval?topic=t4&call=${call}`);
  const cards = home.locator(".ask-card", { hasText: "Checkout copy" });
  await expect(cards.getByTestId("approval-agent")).toHaveText(["Subagent: Release notes review", "Subagent: Link check"]);
  await expect(needs).toHaveText("Needs you 4");
  await expect(home.locator(".screen__sub")).toContainText("4 need you");
  if (SHOTS) {
    await cards.last().scrollIntoViewIfNeeded();
    await page.screenshot({ path: `${SHOTS}/web-home.png` });
  }
});

test("on the Overview the oldest approval shows first, and its answer brings the card back for the next", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/p/dashboard/overview");
  const card = page.getByRole("group", { name: "Checkout copy" });
  for (const call of ["review", "links"]) await fetch(`${MOCK}/command-approval?topic=t4&call=${call}`);
  const says = card.locator(".dash-card__line.is-ask");
  await expect(says).toHaveText("2 approvals · Subagent “Release notes review” wants to run rm -rf notes/draft && mkdir -p notes/draft");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-overview.png` });
  await expect(card.locator('[data-answer="deny"]')).not.toHaveAttribute("aria-disabled");
  await card.locator('[data-answer="deny"]').click();
  await expect(says).toHaveText("Subagent “Link check” wants to run npx linkinator notes --recurse", { timeout: 4000 });
  await expect(card.locator('[data-answer="deny"]')).not.toHaveAttribute("aria-disabled");
  await card.locator('[data-answer="deny"]').click();
  await expect(card.locator('[data-answer="deny"]')).toHaveCount(0);
  expect(presses).toHaveLength(2);
});

/** Presses the first Allow once in `within` on the frame that shows it moved by `change`: the earliest a hand could. Says what the press landed on. */
async function pressAsItMoves(page: Page, within: string, change: () => Promise<unknown>) {
  // Watching begins before the change does.
  const pressed = await page.evaluateHandle((within) => {
    const allow = [...document.querySelectorAll<HTMLElement>(`${within} button`)].find((b) => b.textContent === "Allow once")!;
    const stood = allow.getBoundingClientRect().y;
    const on = new Promise<string | undefined>((done) => {
      const look = () => {
        const { x, y, width, height } = allow.getBoundingClientRect();
        if (Math.abs(y - stood) < 8) return requestAnimationFrame(look);
        const under = document.elementFromPoint(x + width / 2, y + height / 2)?.closest("button");
        under?.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
        done(under?.textContent ?? undefined);
      };
      look();
    });
    return { on };
  }, within);
  await change();
  return pressed.evaluate(({ on }) => on);
}

test("a request that slides down as the one below it is answered takes no press at once; the reader's own scrolling holds nothing", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/topic/t4");
  const cards = page.locator(".chat__scroll").getByTestId("approval-card");
  for (const count of [1, 2]) {
    await fetch(`${MOCK}/command-approval?topic=t4`);
    await expect(cards).toHaveCount(count);
  }
  const [upper, lower] = [0, 1].map((n) => cards.nth(n).getByRole("button", { name: "Allow once" }));
  await expect(upper).not.toHaveAttribute("aria-disabled");
  await expect(lower).not.toHaveAttribute("aria-disabled");
  expect(await pressAsItMoves(page, ".chat__scroll", () => lower.click())).toBe("Allow once");
  await expect(cards).toHaveCount(1);
  // The line of a turn that goes on comes and goes, and moves the card.
  const working = page.locator(".strip__text", { hasText: "Working" });
  await fetch(`${MOCK}/state?topic=t4&state=running`);
  await expect(working).toBeVisible();
  await fetch(`${MOCK}/state?topic=t4&state=approval`);
  await expect(working).toHaveCount(0);
  await settled(page);
  expect(presses).toHaveLength(1);

  // It stands still again, and the reader's wheel leaves it so.
  await expect(upper).not.toHaveAttribute("aria-disabled");
  await chatAtRest(page);
  const holds = await upper.evaluateHandle((el) => {
    const seen: string[] = [];
    new MutationObserver(() => seen.push(String(el.getAttribute("aria-disabled")))).observe(el, { attributes: true, attributeFilter: ["aria-disabled"] });
    return seen;
  });
  const rest = (await upper.boundingBox())!.y;
  const over = (await upper.boundingBox())!;
  await page.mouse.move(over.x + over.width / 2, over.y);
  await page.mouse.wheel(0, -50);
  await expect.poll(async () => (await upper.boundingBox())!.y - rest).toBeGreaterThan(40);
  await chatAtRest(page);
  expect(await holds.jsonValue()).toEqual([]);
  const at = (await upper.boundingBox())!;
  await page.mouse.click(at.x + at.width / 2, at.y + at.height / 2);
  await expect.poll(() => presses.length).toBe(2);
});

test("Home: a notice coming in above the cards moves their answers, which take no press at once", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/");
  const home = page.getByRole("main", { name: "Home" });
  const allow = home.getByRole("button", { name: "Allow once" });
  const notices = home.getByRole("status", { name: "Notices" }).getByRole("listitem");
  await expect(notices).toHaveCount(2);
  await fetch(`${MOCK}/project-files?none=1`);
  await expect(notices).toHaveCount(1);
  await settled(page);
  await expect(allow).not.toHaveAttribute("aria-disabled");
  expect(await pressAsItMoves(page, ".home", () => fetch(`${MOCK}/project-files`))).toBe("Allow once");
  await expect(notices).toHaveCount(2);
  await settled(page);
  await expect(allow).not.toHaveAttribute("aria-disabled");
  expect(presses).toHaveLength(0);
  await allow.click();
  await expect.poll(() => presses.length).toBe(1);
});

test("an answered approval leaves the chat's row within a second, without a reload", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page, "#/topic/t3");
  const notes = row(page, "Release notes");
  await expect(notes.locator(".row__glyph .state-dot")).toHaveAttribute("aria-label", "Approval required");
  // Its card asks for it: the strip doesn't say it again.
  await expect(page.locator(".strip", { hasText: "Waiting for" })).toHaveCount(0);
  const loads: string[] = [];
  page.on("framenavigated", (frame) => frame === page.mainFrame() && loads.push(frame.url()));

  await page.getByTestId("approval-card").getByRole("button", { name: "Allow once" }).click();
  const fast = { timeout: 1000 };
  await expect(notes.locator(".row__glyph .state-dot")).not.toHaveAttribute("aria-label", "Approval required", fast);
  expect(loads).toEqual([]);
});

test("an approval card fits a phone", async ({ page }) => {
  // The phone's chat hides the link dot that opening waits for: open first, then narrow.
  await open(page, "#/topic/t3");
  await page.setViewportSize({ width: 390, height: 844 });
  const card = page.getByTestId("approval-card");
  await expect(card).toBeVisible();
  const box = await card.boundingBox();
  expect(box!.width).toBeLessThanOrEqual(390);
  await expect(card.getByRole("button", { name: "Allow once" })).toBeInViewport();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-phone.png` });
});

test("lines set in deeper than a phone's card is wide keep half of it for their words", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 1400 });
  await open(page, "#/topic/t4");
  await fetch(`${MOCK}/command-approval?topic=t4&call=deep`);
  const card = page.locator(".chat__column").getByTestId("approval-card");
  await expect(card).toHaveCount(1);
  for (const part of ["approval-diff", "approval-args"]) {
    const block = card.getByTestId(part);
    const lines = await codeLines(block.locator(".code-line"));
    expect(lines.length).toBeGreaterThan(2);
    // Each starts on its first row, in the row's first half or so, and stays inside the card.
    expect(lines.filter((line) => line.below > 0 || line.before > 0.6 || line.past > 0), part).toEqual([]);
    expect(await block.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(0);
  }
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-deep.png` });
});
