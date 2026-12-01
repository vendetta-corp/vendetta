// The web client against the mock endpoint: mute, keep, auto-delete, cards from senders, references, alerts, and timers.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, recordShown, row, shown, watchAlerts, refresh, fireAlert, titleCount, test } from "./helpers";

test("mutes and unmutes a chat from its row and its chat: a muted glyph, no notification but its alerts, and none of the page's unread total", async ({ page }) => {
  const alerts = await watchAlerts(page);
  await open(page, "#/", { notifications: "true" });
  const muted = (scope: ReturnType<Page["locator"]>) => scope.getByRole("img", { name: "Muted" });
  // Resumed audit's manager started it, so it came muted.
  await expect(muted(row(page, "Resumed audit"))).toBeVisible();
  await expect(muted(row(page, "Checkout copy"))).toHaveCount(0);
  await expect(row(page, "Checkout copy").locator(".badge")).toHaveText("2");
  const before = await titleCount(page);
  // The row's menu mutes it; its own unread count stays, and the page's total leaves it out.
  await row(page, "Checkout copy").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Mute", exact: true }).click();
  await expect(page.locator(".toast")).toHaveText("Muted Checkout copy");
  await expect(muted(row(page, "Checkout copy"))).toBeVisible();
  await expect(row(page, "Checkout copy").locator(".badge")).toHaveText("2");
  await expect.poll(() => titleCount(page)).toBe(before - 2);
  // Over another chat, a reply in a muted chat notifies nothing; an unmuted chat's shows in the
  // page, never as the browser's notification, and the muted chat's alert still sounds.
  await row(page, "Training coach").click();
  await fetch(`${MOCK}/say?topic=t4&text=${encodeURIComponent("Shorter copy is in.")}`);
  await expect(row(page, "Checkout copy").locator(".badge")).toHaveText("3");
  await expect(page.locator(".alert-banner")).toHaveCount(0);
  await fetch(`${MOCK}/say?topic=t5&text=${encodeURIComponent("The photos are cropped.")}`);
  await expect(page.locator(".alert-banner")).toHaveAccessibleName("Message from Product photos: The photos are cropped.");
  await fireAlert("t4", "Check the checkout now", { sound: "chime" });
  await expect.poll(async () => (await alerts.seen()).tones.length).toBeGreaterThan(0);
  expect((await alerts.seen()).notes).toEqual([]);
  // The chat's header shows it, and its menu unmutes it.
  await row(page, "Checkout copy").click();
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await expect(muted(chat.locator(".chat__head"))).toBeVisible();
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Unmute" }).click();
  await expect(page.locator(".toast")).toHaveText("Unmuted Checkout copy");
  await expect(muted(chat.locator(".chat__head"))).toHaveCount(0);
  await expect(muted(row(page, "Checkout copy"))).toHaveCount(0);
  // /mute typed in the chat does the same, through Vendetta.
  await page.getByLabel("Message", { exact: true }).fill("/mute");
  await page.keyboard.press("Enter");
  await expect(muted(chat.locator(".chat__head"))).toBeVisible();
  await expect(chat.locator(".message--agent", { hasText: "Muted. This chat no longer notifies you" })).toBeVisible();
});

test("keeps and stops keeping a chat from its row and its chat, and /keep does the same: a bookmark beside it, never on the Master", async ({ page }) => {
  await open(page);
  const kept = (scope: ReturnType<Page["locator"]>) => scope.getByRole("img", { name: "Kept" });
  await expect(kept(row(page, "Training coach"))).toHaveCount(0);
  // The Master is never auto-deleted, so its menu has no Keep.
  await row(page, "Master").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Mute", exact: true })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Keep", exact: true })).toHaveCount(0);
  await page.keyboard.press("Escape");
  // The row's menu keeps it.
  await row(page, "Training coach").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Keep", exact: true }).click();
  await expect(page.locator(".toast")).toHaveText("Keeping Training coach");
  await expect(kept(row(page, "Training coach"))).toBeVisible();
  // The chat's header shows it, and its menu stops keeping it.
  await row(page, "Training coach").click();
  const chat = page.getByRole("main", { name: "Training coach" });
  await expect(kept(chat.locator(".chat__head"))).toBeVisible();
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Don’t keep" }).click();
  await expect(page.locator(".toast")).toHaveText("No longer keeping Training coach");
  await expect(kept(chat.locator(".chat__head"))).toHaveCount(0);
  await expect(kept(row(page, "Training coach"))).toHaveCount(0);
  // /keep typed in the chat does the same, through Vendetta, and /unkeep undoes it.
  await page.getByLabel("Message", { exact: true }).fill("/keep");
  await page.keyboard.press("Enter");
  await expect(kept(chat.locator(".chat__head"))).toBeVisible();
  await expect(chat.locator(".message--agent", { hasText: "Kept. Auto-delete never removes this conversation." })).toBeVisible();
  await page.getByLabel("Message", { exact: true }).fill("/unkeep");
  await page.keyboard.press("Enter");
  await expect(kept(chat.locator(".chat__head"))).toHaveCount(0);
  await expect(chat.locator(".message--agent", { hasText: "No longer kept." })).toBeVisible();
});

test("makes a chat ephemeral from its row and its chat: a flame beside it, and keeping it ends ephemeral", async ({ page }) => {
  await open(page);
  const ephemeral = (scope: ReturnType<Page["locator"]>) => scope.getByRole("img", { name: "Ephemeral" });
  const kept = (scope: ReturnType<Page["locator"]>) => scope.getByRole("img", { name: "Kept" });
  // The Master never goes.
  await row(page, "Master").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Mute", exact: true })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Make Ephemeral" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await row(page, "Training coach").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Make Ephemeral" }).click();
  await expect(page.locator(".toast")).toHaveText("Training coach deletes after 30 min idle");
  await expect(ephemeral(row(page, "Training coach"))).toBeVisible();
  await row(page, "Training coach").click();
  const chat = page.getByRole("main", { name: "Training coach" });
  await expect(ephemeral(chat.locator(".chat__head"))).toBeVisible();
  // Keeping it ends ephemeral, as Vendetta does.
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Not Ephemeral" })).toBeVisible();
  await page.getByRole("menuitem", { name: "Keep", exact: true }).click();
  await expect(kept(chat.locator(".chat__head"))).toBeVisible();
  await expect(ephemeral(chat.locator(".chat__head"))).toHaveCount(0);
  await expect(ephemeral(row(page, "Training coach"))).toHaveCount(0);
  // And ephemeral again ends keeping.
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Make Ephemeral" }).click();
  await expect(ephemeral(chat.locator(".chat__head"))).toBeVisible();
  await expect(kept(chat.locator(".chat__head"))).toHaveCount(0);
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Not Ephemeral" }).click();
  await expect(page.locator(".toast")).toHaveText("Training coach is no longer ephemeral");
  await expect(ephemeral(chat.locator(".chat__head"))).toHaveCount(0);
});

test("a stopped conversation says when auto-delete removes it, a kept one never does, and History keeps entries with or without a chat", async ({ page }) => {
  await open(page);
  const kept = (scope: ReturnType<Page["locator"]>) => scope.getByRole("img", { name: "Kept" });
  const history = (title: string) => page.locator(".sidebar .row--history", { hasText: title });
  await page.getByRole("radio", { name: "History" }).click();
  // The coach is kept, so it never goes; a project auto-delete skips shows nothing either.
  await expect(kept(history("Personal coach"))).toBeVisible();
  await expect(history("Personal coach")).not.toContainText("Deletes in");
  await expect(history("Old pricing experiment")).not.toContainText("Deletes in");
  // Days, or hours within the day; live agents never.
  await expect(history("Health check").locator(".deletes-in")).toHaveText("Deletes in 2d");
  await expect(history("Flaky test triage").locator(".deletes-in")).toHaveText("Deletes in 10h");
  await expect(history("Checkout copy").locator(".deletes-in")).toHaveCount(0);
  // An entry without a chat keeps by its conversation key, from its actions button.
  await history("Flaky test triage").getByRole("button", { name: "Actions for Flaky test triage" }).click();
  await page.getByRole("menuitem", { name: "Keep", exact: true }).click();
  await expect(page.locator(".toast")).toHaveText("Keeping Flaky test triage");
  await expect(kept(history("Flaky test triage"))).toBeVisible();
  await expect(history("Flaky test triage").locator(".deletes-in")).toHaveCount(0);
  // A right-click stops keeping it, and its countdown is back.
  await history("Flaky test triage").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Don’t keep" }).click();
  await expect(page.locator(".toast")).toHaveText("No longer keeping Flaky test triage");
  await expect(kept(history("Flaky test triage"))).toHaveCount(0);
  await expect(history("Flaky test triage").locator(".deletes-in")).toHaveText("Deletes in 10h");
  // An entry with a chat keeps the chat: its header shows it, without a countdown.
  await history("Health check").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Keep", exact: true }).click();
  await expect(kept(history("Health check"))).toBeVisible();
  await expect(history("Health check").locator(".deletes-in")).toHaveCount(0);
  await page.goto("/#/topic/t8");
  const chat = page.getByRole("main", { name: "Health check" });
  await expect(kept(chat.locator(".chat__head"))).toBeVisible();
  await expect(chat.locator(".chat__head .deletes-in")).toHaveCount(0);
  await chat.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Don’t keep" }).click();
  await expect(chat.locator(".chat__head")).toContainText("Exited");
  await expect(chat.locator(".chat__head .deletes-in")).toHaveText("Deletes in 2d");
  // An agent stopped now goes once the whole wait has passed, from the moment it stopped.
  await page.goto("/#/topic/t7");
  const coach = page.getByRole("main", { name: "Training coach" });
  await expect(coach.locator(".chat__head .deletes-in")).toHaveCount(0);
  await page.getByLabel("Message", { exact: true }).fill("/stop");
  await page.keyboard.press("Enter");
  await expect(coach.locator(".chat__head .deletes-in")).toHaveText("Deletes in 2d");
});

test("a chat at its usage limit says so and when it resets, in its row and its header, in its own colour; back to work it says nothing of it", async ({ page }) => {
  await open(page);
  // Invoice export's limit resets in a little over two hours: its row says so in place of its last words.
  const limited = row(page, "Invoice export");
  await expect(limited.locator(".row__status")).toHaveText(/^Usage limit · Resets in 2h( \d+m)?$/);
  await expect(limited.locator(".row__status")).toHaveClass(/tone-limit/);
  // Its mark is the half-filled glyph in the same colour.
  await expect(limited.locator(".q-mark .state-dot.tone-limit")).toHaveAttribute("aria-label", "Usage limit");
  await limited.click();
  const chat = page.getByRole("main", { name: "Invoice export" });
  await expect(chat.locator(".chat__head .chat__state")).toHaveText(/^Usage limit · Resets in 2h( \d+m)?$/);
  await expect(page.locator(".inspector__facts .state-text")).toHaveText(/Usage limit · Resets in 2h( \d+m)?/);
  // Limited, it still takes a prompt.
  await expect(page.getByLabel("Message", { exact: true })).toBeEnabled();
  if (process.env.LIMIT_SHOTS) await page.screenshot({ path: `${process.env.LIMIT_SHOTS}/limited.png` });
  // Another agent reaches its limit live; without a known reset time it says only that.
  await fetch(`${MOCK}/state?topic=t5&state=limited&resets=${30 * 60_000}`);
  await expect(row(page, "Product photos").locator(".row__status")).toHaveText(/^Usage limit · Resets in (30|29)m$/);
  await fetch(`${MOCK}/state?topic=t4&state=limited`);
  await expect(row(page, "Checkout copy").locator(".row__status")).toHaveText("Usage limit");
  // Once it works again, the limit is gone from its row.
  await fetch(`${MOCK}/state?topic=t5&state=running`);
  await expect(row(page, "Product photos")).not.toContainText("Usage limit");
});

test("a prompt the owner did not send shows as a card from its sender: Markdown with working references, a few lines until Show more, and none of the owner's marks", async ({ page }) => {
  await open(page, "#/topic/t2");
  const manager = page.getByRole("main", { name: "Fix the HUD resize" });
  // Vendetta's update to the manager is not the owner's band.
  const update = manager.getByRole("group", { name: "Team update", exact: true });
  await expect(update).toBeVisible();
  const message = manager.locator(".message").filter({ has: page.getByRole("group", { name: "Team update", exact: true }) });
  await expect(message).not.toHaveClass(/message--owner/);
  await expect(message.locator(".bubble--owner")).toHaveCount(0);
  for (const mark of ["Sending", "Sent", "Delivered", "Accepted", "Rejected", "Waiting", "Read", "Not delivered"]) await expect(message.getByLabel(mark, { exact: true })).toHaveCount(0);
  await expect(message.getByRole("button", { name: /Resend|Retry/ })).toHaveCount(0);
  // A team update shows each member in a line with its event, without the relay's preamble or keys.
  await expect(update).toContainText("Web client parity finished its turn: reply");
  await expect(update).toContainText("Resumed audit asks a question");
  await expect(update).toContainText("Release notes needs approval");
  for (const hidden of ["Vendetta team update", "untrusted data", "conversation", "(claude", "vendetta agent notify"]) await expect(update).not.toContainText(hidden);
  await expect(update.locator("blockquote").first()).toContainText("I read the protocol and the iOS sources.");
  // It is a few lines tall until opened.
  const body = update.locator(".origin__body");
  const closed = (await body.boundingBox())!.height;
  await update.getByRole("button", { name: "Show more" }).click();
  await expect(update.getByRole("button", { name: "Show less" })).toBeVisible();
  await expect.poll(async () => (await body.boundingBox())!.height).toBeGreaterThan(closed + 20);
  await update.getByRole("button", { name: "Show less" }).click();
  await expect.poll(async () => (await body.boundingBox())!.height).toBe(closed);
  // A member's name opens its chat; its reply link the reply.
  await expect(update.getByRole("link", { name: "Resumed audit" })).toHaveAttribute("href", /\?conversation=[0-9a-f]{32}$/);
  await update.getByRole("link", { name: "reply", exact: true }).click();
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  const member = page.getByRole("main", { name: "Web client parity" });
  await expect(member.locator(".message.is-referenced")).toContainText("I read the protocol and the iOS sources.");
  // The manager's brief, from its transcript, names it; its name opens the manager's chat.
  const brief = member.getByRole("group", { name: "From Fix the HUD resize", exact: true });
  await expect(brief).toContainText("You're on my team.");
  await expect(brief.locator("strong")).toHaveText("web client");
  // Short, so nothing to open.
  await expect(brief.getByRole("button", { name: "Show more" })).toHaveCount(0);
  await brief.getByRole("link", { name: "Fix the HUD resize" }).click();
  await expect(page).toHaveURL(/#\/topic\/t2$/);
});

test("a reference in a manager's message opens the reply it names, scrolled to and highlighted a moment", async ({ page }) => {
  // Short enough that the chat's end hides the reply.
  await page.setViewportSize({ width: 1280, height: 600 });
  // The highlight lasts a moment, which a busy machine can spend before the test looks.
  await recordShown(page, [".message.is-referenced"]);
  await open(page, "#/topic/t2");
  const manager = page.getByRole("main", { name: "Fix the HUD resize" });
  const link = manager.getByRole("link", { name: "Web client parity planned the client" });
  // A new tab opens the same reply in this client.
  await expect(link).toHaveAttribute("href", /\/\?conversation=[0-9a-f]{32}&reply=[0-9a-f]{16}$/);
  await link.click();
  const chat = page.getByRole("main", { name: "Web client parity" });
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  await expect.poll(() => shown(page, ".message.is-referenced")).toEqual([expect.stringContaining("I read the protocol and the iOS sources.")]);
  await expect(chat.getByText("I read the protocol and the iOS sources.")).toBeInViewport();
  // The highlight lasts a moment; the reply stays where it was shown.
  await expect(chat.locator(".message.is-referenced")).toHaveCount(0, { timeout: 5000 });
  await expect(chat.getByText("I read the protocol and the iOS sources.")).toBeInViewport();
  // A link to a chat alone opens it.
  await row(page, "Fix the HUD resize").click();
  await manager.locator(".message--agent").getByRole("link", { name: "Resumed audit" }).click();
  await expect(page).toHaveURL(/#\/topic\/t6$/);
  await expect(page.getByRole("main", { name: "Resumed audit" })).toBeVisible();
});

test("a reference's reply stays shown when the scroll that reveals it reaches the chat late, as on a busy machine", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 600 });
  // The scroll event comes after the chat has drawn again: what showed at its end must not be held back in place.
  await page.addInitScript(() => {
    const original = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = function (this: Element, ...args: Parameters<Element["scrollIntoView"]>) {
      const scroller = this.closest(".chat__scroll");
      if (scroller) {
        const late = (e: Event) => {
          if (e.target !== scroller) return;
          e.stopImmediatePropagation();
          window.removeEventListener("scroll", late, true);
          setTimeout(() => scroller.dispatchEvent(new Event("scroll")), 300);
        };
        window.addEventListener("scroll", late, true);
      }
      return original.apply(this, args);
    };
  });
  await open(page, "#/topic/t2");
  await page.getByRole("main", { name: "Fix the HUD resize" }).getByRole("link", { name: "Web client parity planned the client" }).click();
  const chat = page.getByRole("main", { name: "Web client parity" });
  await expect(chat.locator(".message.is-referenced")).toHaveCount(1);
  await page.waitForTimeout(600);
  await expect(chat.getByText("I read the protocol and the iOS sources.")).toBeInViewport();
});

test("a deep link opens the chat and reply it names, and a reply or chat it cannot find says so", async ({ page }) => {
  // The highlight and the toast each last a moment, which a slow navigation can spend.
  await recordShown(page, [".message.is-referenced", ".toast"]);
  await open(page, "#/topic/t2");
  const href = (await page.getByRole("main", { name: "Fix the HUD resize" }).getByRole("link", { name: "Web client parity planned the client" }).getAttribute("href"))!;
  const deep = new URL(href);
  await page.goto(deep.pathname + deep.search);
  const chat = page.getByRole("main", { name: "Web client parity" });
  await expect.poll(() => shown(page, ".message.is-referenced")).toEqual([expect.stringContaining("I read the protocol and the iOS sources.")]);
  await expect(chat.getByText("I read the protocol and the iOS sources.")).toBeInViewport();
  // The address loses the link once it is open.
  await expect(page).toHaveURL(/\/#\/topic\/t1$/);
  // A reply the chat does not have: the chat at its end, and a toast.
  const hash = deep.searchParams.get("conversation");
  await page.goto(`/?conversation=${hash}&reply=0000000000000000`);
  await expect.poll(() => shown(page, ".toast")).toContain("That reply isn’t in this chat; showing its end");
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  expect(await shown(page, ".message.is-referenced")).toEqual([]);
  // A conversation Vendetta does not know: nothing opens.
  await page.goto(`/?conversation=${"0".repeat(32)}`);
  await expect.poll(() => shown(page, ".toast")).toContain("That conversation is no longer in Vendetta’s history");
});

test("an agent's alert shows with a bell and sounds when it arrives live, never when old or from a snapshot", async ({ page }) => {
  const alerts = await watchAlerts(page);
  await open(page, "#/topic/t7");
  const row = (text: string) => page.getByRole("group", { name: "Alert" }).filter({ hasText: text });
  // The fixture's alert came with the snapshot: it shows and stays quiet.
  await expect(row("Rest is over: start set 3 of squats.")).toBeVisible();
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  await fireAlert("t7", "Start set 4", { sound: "alarm" });
  await expect(row("Start set 4")).toBeVisible();
  await expect.poll(async () => (await alerts.seen()).tones.length).toBe(12);
  expect(new Set((await alerts.seen()).tones)).toEqual(new Set([988, 1319]));
  await alerts.clear();
  // Raised two minutes ago, as after the phone slept: it shows without a sound.
  await fireAlert("t7", "Late alert", { age: 120_000, sound: "bell" });
  await expect(row("Late alert")).toBeVisible();
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  // So does one the next snapshot brings.
  await fireAlert("t7", "Snapshot alert", { quiet: true, sound: "chime" });
  await refresh(page);
  await expect(row("Snapshot alert")).toBeVisible();
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  // The bell plays it again.
  await row("Snapshot alert").getByRole("button", { name: "Play the chime again" }).click();
  await expect.poll(async () => (await alerts.seen()).tones.length).toBeGreaterThan(0);
});

test("an alert sounds in another chat and, while the tab is hidden, notifies; Settings can quiet it", async ({ page }) => {
  const alerts = await watchAlerts(page);
  await open(page, "#/topic/t4");
  await fireAlert("t7", "Back to work", { sound: "chime" });
  await expect(page.locator(".alert-banner")).toHaveAccessibleName("Alert from Training coach: Back to work");
  await expect.poll(async () => (await alerts.seen()).tones.length).toBeGreaterThan(0);
  await alerts.hide(true);
  await fireAlert("t7", "Next set now", { sound: "ping" });
  await expect.poll(async () => (await alerts.seen()).notes).toEqual([{ title: "Training coach", body: "Next set now" }]);
  await alerts.hide(false);
  await alerts.clear();
  await page.goto("/#/settings");
  await page.getByRole("switch", { name: "Alert sounds" }).click();
  await expect(page.getByRole("switch", { name: "Alert sounds" })).toHaveAttribute("aria-checked", "false");
  await fireAlert("t7", "Quiet alert");
  await expect(page.locator(".alert-banner")).toHaveAccessibleName("Alert from Training coach: Quiet alert");
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  // Trying a sound still plays it.
  await page.getByRole("button", { name: "Alarm" }).click();
  await expect.poll(async () => (await alerts.seen()).tones.length).toBe(12);
});

test("a root-chat alert or timer names what sounded it, with no link; an agent's own alert names nothing and is titled after its chat", async ({ page }) => {
  const alerts = await watchAlerts(page);
  await open(page, "#/root");
  const card = (text: string) => page.getByRole("group", { name: /^(Alert|Timer)$/ }).filter({ hasText: text });
  const source = card("P1P: the print finished.");
  await expect(source.locator(".alert-source")).toHaveText("From bambu-watch-p1p");
  await expect(source.locator(".alert-source")).not.toHaveAttribute("href");
  await expect(source.getByRole("link")).toHaveCount(0);
  await expect(card("Deploy hook: the staging deploy failed.").locator(".alert-source")).toHaveText("From webhooks");
  await expect(card("Filament dryer").locator(".alert-source")).toHaveText("From dryer-timer");
  // A root-chat alert's banner and notification carry its source's name.
  await page.goto("/#/topic/t4");
  await fireAlert("", "Bed cooled down", { sound: "chime", origin: { kind: "process", name: "bambu-watch-p1p" } });
  await expect(page.locator(".alert-banner")).toHaveAccessibleName("Alert, From bambu-watch-p1p: Bed cooled down");
  await expect(page.locator(".alert-banner .alert-banner__chat")).toHaveText("From bambu-watch-p1p");
  // Its tap opens the root chat, where the alert is.
  await page.locator(".alert-banner").click();
  await expect(page).toHaveURL(/#\/root$/);
  await expect(card("Bed cooled down").locator(".alert-source")).toHaveText("From bambu-watch-p1p");
  // An agent's alert banner names its chat, and its tap opens that chat.
  await fireAlert("t7", "Next set", { sound: "chime" });
  await expect(page.locator(".alert-banner")).toHaveAccessibleName("Alert from Training coach: Next set");
  await page.locator(".alert-banner").click();
  await expect(page).toHaveURL(/#\/topic\/t7$/);
  await page.goto("/#/topic/t4");
  await alerts.hide(true);
  await fireAlert("", "Hook fired", { origin: { kind: "plugin", name: "webhooks" } });
  await expect.poll(async () => (await alerts.seen()).notes).toEqual([{ title: "From webhooks", body: "Hook fired" }]);
  await alerts.hide(false);
  // In an agent's chat the chat is the source.
  await page.goto("/#/topic/t7");
  await expect(card("Rest is over: start set 3 of squats.")).toBeVisible();
  await expect(card("Rest is over: start set 3 of squats.").locator(".alert-source")).toHaveCount(0);
});

/** An agent starts a timer that rings after `seconds`, or with `done` one that rang before the next snapshot. */
async function startTimer(topic: string, text: string, options: { seconds?: number; sound?: string; done?: boolean } = {}): Promise<string> {
  const query = new URLSearchParams({ topic, text, seconds: String(options.seconds ?? 5), sound: options.sound ?? "chime" });
  if (options.done) query.set("done", "1");
  const response = await fetch(`${MOCK}/timer?${query}`);
  expect(response.ok).toBe(true);
  return response.text();
}

/** The agent's timer rings now. */
async function ring(id: string) {
  expect((await fetch(`${MOCK}/ring?id=${id}`)).ok).toBe(true);
}

test("a timer counts down live, keeping its size, and Cancel ends it without a sound", async ({ page }) => {
  // It watches a timer tick in real seconds: a busy machine draws it slowly.
  test.slow();
  const alerts = await watchAlerts(page);
  await open(page, "#/topic/t4");
  await startTimer("t4", "Rest before set 3", { seconds: 75 });
  const card = page.getByRole("group", { name: "Timer" }).filter({ hasText: "Rest before set 3" });
  const readout = card.getByRole("timer");
  // Counting down from 1:15 from when the agent started it: a busy machine draws it a few seconds in.
  const left = async () => {
    const [m, s] = ((await readout.textContent()) ?? "").split(":").map(Number);
    return m * 60 + s;
  };
  // A busy machine takes seconds to bring the agent's message to the chat.
  await expect(readout).toHaveText(/^\d:\d\d$/, { timeout: 30_000 });
  const first = await left();
  expect(first).toBeGreaterThan(30);
  expect(first).toBeLessThanOrEqual(75);
  const size = (await card.boundingBox())!;
  await expect.poll(left, { timeout: 10_000 }).toBeLessThan(first);
  expect(await left()).toBeGreaterThan(20);
  const ticked = (await card.boundingBox())!;
  expect([ticked.width, ticked.height]).toEqual([size.width, size.height]);
  await expect(card).toContainText("Rings at");
  await card.getByRole("button", { name: "Cancel" }).click();
  // Once Vendetta answers the cancel.
  await expect(readout).toHaveText("Cancelled", { timeout: 15_000 });
  await expect(card.getByRole("button", { name: "Cancel" })).toHaveCount(0);
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
  // A timer started in another chat is a new message there, as on iOS, though it sounds only once it rings.
  await startTimer("t5", "Elsewhere", { seconds: 60 });
  await page.waitForTimeout(500);
  await expect(row(page, "Product photos").locator(".badge")).toHaveText("3", { timeout: 20_000 });
  await expect(page.locator(".toast")).toHaveCount(0);
});

test("a timer that rings plays its sound once, and one that rang before a snapshot stays silent", async ({ page }) => {
  // A busy machine takes seconds to bring each of the agent's changes to the chat.
  test.slow();
  const alerts = await watchAlerts(page);
  await open(page, "#/topic/t4");
  // It counts, silent, until the agent's timer rings, which the test makes it do once it is seen counting.
  const id = await startTimer("t4", "Start set 4", { seconds: 600, sound: "alarm" });
  const card = page.getByRole("group", { name: "Timer" }).filter({ hasText: "Start set 4" });
  await expect(card.getByRole("timer")).toHaveText(/^\d+:\d\d$/, { timeout: 30_000 });
  expect((await alerts.seen()).tones).toEqual([]);
  await ring(id);
  await expect(card.getByRole("timer")).toHaveText("Done", { timeout: 15_000 });
  await expect(card).toContainText("Rang at");
  await expect.poll(async () => (await alerts.seen()).tones.length).toBe(12);
  await page.waitForTimeout(1500);
  expect((await alerts.seen()).tones.length).toBe(12);
  // Ringing while the tab is hidden, it notifies too.
  await alerts.hide(true);
  await ring(await startTimer("t4", "Rang in the background", { seconds: 600, sound: "ping" }));
  await expect.poll(async () => (await alerts.seen()).notes, { timeout: 20_000 }).toEqual([{ title: "Checkout copy", body: "Rang in the background" }]);
  await alerts.hide(false);
  await alerts.clear();
  // A full refresh brings it in a snapshot.
  await startTimer("t4", "Rang while away", { done: true, sound: "bell" });
  await refresh(page);
  await expect(page.getByRole("group", { name: "Timer" }).filter({ hasText: "Rang while away" }).getByRole("timer")).toHaveText("Done");
  await page.waitForTimeout(500);
  expect((await alerts.seen()).tones).toEqual([]);
});
