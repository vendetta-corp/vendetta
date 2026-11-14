// Permission dialogs as approval cards against the mock: Release notes' run of three, the tool,
// title, folded command and edit, the provider's reason, and Allow once answering in place.
// APPROVAL_SHOTS names a folder for pictures.
import { expect, test } from "@playwright/test";
import { open, row, sentFrames } from "./helpers";

const SHOTS = process.env.APPROVAL_SHOTS;

test("approvals are cards in one panel that fold, open, and answer in place", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  const presses = sentFrames(page, ["press"]);
  await open(page, "#/topic/t3");
  const chat = page.locator(".chat__column");
  const settled = chat.getByTestId("approval-settled");
  const open_ = chat.getByTestId("approval-card");
  // Two answered dialogs fold to one quiet line each, then the open one, in one panel.
  await expect(settled).toHaveCount(2);
  await expect(open_).toHaveCount(1);
  await expect(chat.locator(".approval-card")).toHaveClass([/approval-card--first/, /approval-card--middle/, /approval-card--last/]);
  await expect(settled.nth(0).locator(".approval-card__line")).toHaveText("Allowed · runs onceBash · List the release's merged changes");
  await expect(settled.nth(1).locator(".approval-card__line")).toHaveText("DeniedEdit · CHANGELOG.md");
  // No sentence repeats what the cards say, and their plain text never shows.
  await expect(chat).not.toContainText("Approval needed");
  await expect(chat).not.toContainText("makes the call again");

  // The open dialog: tool, title, command in mono, why, and the dialog's own buttons.
  await expect(open_.locator(".approval-card__head")).toHaveText("Bash·Needs approval");
  await expect(open_.locator(".approval-card__title")).toHaveText("Push the release notes");
  await expect(open_.getByTestId("approval-code")).toHaveText("git push origin main");
  await expect(open_.getByTestId("approval-code")).toHaveCSS("font-family", /Mono|mono/);
  await expect(open_.locator(".approval-card__reason")).toHaveText("Pushing to a remote needs approval.");
  await expect(open_.getByRole("button")).toHaveText(["Allow once", "Deny"]);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-open.png` });

  // An answered one opens on a click: its command folded to four lines until shown whole.
  await settled.nth(0).locator(".approval-card__line").click();
  const survey = settled.nth(0);
  await expect(survey.locator(".approval-card__line")).toHaveAttribute("aria-expanded", "true");
  await expect(survey.locator(".approval-card__title")).toHaveText("List the release's merged changes");
  await expect(survey.getByTestId("approval-code")).toHaveText("cd ~/projects/notes &&\nF=(src/*.md docs/*.md)\nF=(${F:#*draft*})\ngit log --merges --format='%s' v2.3.0..HEAD -- \"${F[@]}\" |");
  await survey.getByRole("button", { name: "Show all 6 lines" }).click();
  await expect(survey.getByTestId("approval-code")).toContainText("uniq -c");
  await expect(survey.locator(".approval-card__reason")).toContainText("could not be checked for dangerous rm operations");
  await expect(survey.getByRole("button", { name: "Allow once" })).toHaveCount(0);
  // The edit shows its file and the lines it changes.
  await settled.nth(1).locator(".approval-card__line").click();
  const edit = settled.nth(1);
  await expect(edit.locator(".approval-card__path")).toHaveText("/home/me/notes/CHANGELOG.md");
  await expect(edit.locator(".approval-card__diff-line.is-removed")).toHaveText("-## Unreleased");
  await expect(edit.locator(".approval-card__diff-line.is-added")).toHaveText("+## 2.4.0");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-opened.png` });
  await survey.locator(".approval-card__line").click();
  await edit.locator(".approval-card__line").click();

  // Allow once sends that dialog's own button; the card folds in place to how it ended.
  await open_.getByRole("button", { name: "Allow once" }).click();
  await expect.poll(() => presses.map((p) => p.data)).toEqual(["a:t3dialog:allow"]);
  await expect(chat.getByTestId("approval-card")).toHaveCount(0);
  await expect(settled).toHaveCount(3);
  await expect(settled.nth(2).locator(".approval-card__line")).toHaveText("Allowed · runs onceBash · Push the release notes");
  await expect(chat).not.toContainText("Allowed. The agent");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/web-answered.png` });
});

test("an answered approval leaves the chat's row, the counts, and the banner within a second, without a reload", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await open(page, "#/topic/t3");
  const notes = row(page, "Release notes");
  const summary = page.locator(".sidebar__summary");
  const banner = page.locator(".approval[role=alert]");
  await expect(notes.locator(".q-mark .state-dot")).toHaveAttribute("aria-label", "Approval required");
  await expect(notes).toContainText("Approval required");
  await expect(summary).toHaveAttribute("aria-label", /1 approval/);
  await expect(banner).toBeVisible();
  const loads: string[] = [];
  page.on("framenavigated", (frame) => frame === page.mainFrame() && loads.push(frame.url()));

  await page.getByTestId("approval-card").getByRole("button", { name: "Allow once" }).click();
  const fast = { timeout: 1000 };
  await expect(notes.locator(".q-mark .state-dot")).not.toHaveAttribute("aria-label", "Approval required", fast);
  await expect(notes).not.toContainText("Approval required", fast);
  await expect(summary).not.toHaveAttribute("aria-label", /approval/, fast);
  await expect(banner).toHaveCount(0, fast);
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
