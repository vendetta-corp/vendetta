// Diff elements on plugin pages against the mock's diff plugin: the Changes nav and
// its list, a change's files drawn unified or side by side, a collapsed lockfile,
// the file tree, page marks drafted and sent to the change's chat, threads, and
// web links.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open, row, sentFrames } from "./helpers";

const TITLE = "Reconnect the app link with backoff";
const list = (page: Page) => page.getByRole("main", { name: "Changes" });
const change = (page: Page) => page.getByRole("main", { name: TITLE });
const file = (page: Page, path: string) => change(page).getByRole("region", { name: path, exact: true });
const changeRows = (page: Page) => list(page).locator(".ui-row");

test.use({ viewport: { width: 1280, height: 800 } });

test("the Changes nav shows its badge, and the list filters and searches", async ({ page }) => {
  await open(page, "#/");
  const nav = page.locator(".sidebar .nav-item", { hasText: "Changes" });
  await expect(nav.locator(".nav-item__count")).toHaveText("2");
  await nav.click();
  await expect(changeRows(page)).toHaveCount(5);
  await expect(changeRows(page).first()).toContainText("muxscope / link-backoff");
  await expect(changeRows(page).first()).toContainText("1 comment");
  const filters = list(page).getByRole("toolbar", { name: "Filters" });
  await filters.getByRole("button", { name: "billing", exact: true }).click();
  await expect(changeRows(page)).toHaveCount(2);
  await filters.getByRole("button", { name: "Open", exact: true }).click();
  await expect(changeRows(page)).toHaveCount(1);
  await expect(changeRows(page)).toContainText("Ledger test fixtures");
  await filters.getByRole("button", { name: "All states", exact: true }).click();
  await list(page).getByRole("searchbox", { name: "Search changes" }).fill("minor");
  await expect(changeRows(page)).toHaveCount(1);
  await expect(changeRows(page)).toContainText("Invoice totals in minor units");
  // Opening a change, built on request.
  await list(page).getByRole("searchbox", { name: "Search changes" }).fill("");
  await filters.getByRole("button", { name: "All projects", exact: true }).click();
  await changeRows(page).filter({ hasText: TITLE }).click();
  await expect(page).toHaveURL(/#\/p\/diff\/change-c7f3a$/);
  await expect(change(page).getByRole("heading", { name: TITLE })).toBeVisible();
  await expect(file(page, "web/src/model/backoff.ts")).toContainText("web/src/model/retry.ts");
});

test("a chat's menu opens its agent's changes", async ({ page }) => {
  await open(page, "#/topic/t1");
  await row(page, "Web client parity").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Changes" }).click();
  await expect(page).toHaveURL(/#\/p\/diff\/agent-t1$/);
  await expect(page.getByRole("main").locator(".ui-row")).toHaveCount(1);
});

test("hunks are side by side when wide, unified when narrow, numbered from their starts", async ({ page }) => {
  await open(page, "#/p/diff/change-c7f3a");
  const link = file(page, "plugins/messaging/src/link.rs");
  await expect(link.locator(".ui-hunk.is-split").first()).toBeVisible();
  await expect(link.locator(".ui-hunk.is-unified")).toHaveCount(0);
  // The headerless part goes on from the one before, drawn as one hunk.
  await expect(link.locator(".ui-hunk.is-continued")).toHaveCount(1);
  await expect(link.locator(".ui-hunk__head").first()).toHaveText("@@ -40,12 +40,21 @@ impl Link {");
  await expect(link.locator(".ui-hunk").first().locator(".ui-line__n").first()).toHaveText("40");
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(link.locator(".ui-hunk.is-unified").first()).toBeVisible();
  await expect(link.locator(".ui-hunk.is-split")).toHaveCount(0);
  // No highlighting: the text is the line as given.
  await expect(link.locator(".ui-hunk").first().locator(".ui-line__code span:not(.ui-line__sign)")).toHaveCount(0);
});

test("a collapsed lockfile shows its stats until expanded, and the file tree scrolls to a file", async ({ page }) => {
  await open(page, "#/p/diff/change-c7f3a");
  const lock = file(page, "Cargo.lock");
  await expect(lock).toHaveClass(/is-collapsed/);
  await expect(lock.locator(".ui-reason")).toHaveText("Lockfile");
  await expect(lock.locator(".ui-hunk")).toHaveCount(0);
  await lock.getByRole("button", { name: "Expand Cargo.lock" }).click();
  await expect(lock.locator(".ui-hunk")).toContainText('name = "backon"');
  await lock.getByRole("button", { name: "Collapse Cargo.lock" }).click();
  await expect(lock.locator(".ui-hunk")).toHaveCount(0);
  // The binary has nothing inline.
  await file(page, "web/public/offline.png").getByRole("button", { name: "Expand web/public/offline.png" }).click();
  await expect(file(page, "web/public/offline.png")).toContainText("Binary file");

  const docs = file(page, "docs/app-protocol.md");
  await change(page)
    .locator(".ui-scroll")
    .evaluate((el) => el.scrollTo(0, 0));
  await expect(docs).not.toBeInViewport();
  const tree = change(page).getByRole("navigation", { name: "Files" });
  await expect(tree).toContainText("plugins/messaging/src");
  await tree.getByRole("button", { name: /app-protocol\.md/ }).click();
  await expect(docs).toBeInViewport();
  // A collapsed file opens when the tree goes to it.
  await lock.getByRole("button", { name: "Expand Cargo.lock" }).click();
  await lock.getByRole("button", { name: "Collapse Cargo.lock" }).click();
  await tree.getByRole("button", { name: /Cargo\.lock/ }).click();
  await expect(lock).not.toHaveClass(/is-collapsed/);
  await expect(lock).toBeInViewport();
});

test("threads draw under their lines, an outdated one dimmed with where it was", async ({ page }) => {
  await open(page, "#/p/diff/change-c7f3a");
  const open1 = change(page).getByRole("group", { name: "Comment 1" });
  await expect(open1).toContainText("Take the cap from the config");
  await expect(open1).toContainText("Moving it to [app] retry_max_ms");
  await expect(open1).toHaveCSS("opacity", "1");
  const outdated = change(page).getByRole("group", { name: "Comment 2, outdated" });
  await expect(outdated).toContainText("on r1");
  await expect(outdated).toHaveCSS("opacity", "0.6");
  // Under its anchor line, in its file.
  await expect(file(page, "web/src/model/session.ts").getByRole("group", { name: "Comment 2, outdated" })).toBeVisible();
});

test("two page marks, a range and a file, go in one send to the change's chat and show there", async ({ page }) => {
  const sent = sentFrames(page, ["send"]);
  await open(page, "#/p/diff/change-c7f3a");
  const session = file(page, "web/src/model/session.ts");
  const hunk = session.locator(".ui-hunk").first();
  // A range: the first line, then shift-click its last.
  await hunk.getByRole("button", { name: "Mark old 90" }).click();
  await hunk.getByRole("button", { name: "Mark new 91" }).click({ modifiers: ["Shift"] });
  const note = change(page).getByRole("textbox", { name: "Note", exact: true });
  await expect(change(page).getByRole("group", { name: "Mark 1" })).toContainText("old 90 to new 91");
  await note.fill("Name the timer after what it waits for");
  await change(page).getByRole("button", { name: "Add mark" }).click();
  // The whole file, from its header.
  await file(page, "Cargo.lock").getByRole("button", { name: "Comment on Cargo.lock" }).click();
  await note.fill("Drop this dependency");
  await change(page).getByRole("button", { name: "Add mark" }).click();

  const tray = page.getByRole("region", { name: "Marks to send" });
  await expect(tray.getByTestId("page-mark-1")).toContainText("web/src/model/session.ts · old 90 to new 91");
  await expect(tray.getByTestId("page-mark-2")).toContainText("Cargo.lock · Whole file");
  // Pinned on its lines.
  await expect(hunk.getByRole("button", { name: "Mark old 90, mark 1" })).toBeVisible();
  // Kept on this device until sent.
  await page.reload();
  await expect(tray.getByTestId("page-mark-2")).toBeVisible();

  await tray.getByRole("textbox", { name: "Message with the marks" }).fill("Two things first.");
  await tray.getByRole("button", { name: "Send 2 marks" }).click();
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  await expect.poll(() => sent.filter((f) => "page_marks" in f).length).toBe(1);
  const frame = sent.find((f) => "page_marks" in f)!;
  expect(frame).toMatchObject({
    type: "send",
    topic: "t1",
    text: "Two things first.",
    page_marks: [
      { number: 1, plugin: "diff", page: "change-c7f3a", node: "h:1:0", line: 2, end_line: 4, note: "Name the timer after what it waits for" },
      { number: 2, plugin: "diff", page: "change-c7f3a", node: "f:3", note: "Drop this dependency" },
    ],
  });
  expect(Object.keys(frame).sort()).toEqual(["client_id", "page_marks", "text", "topic", "type"]);
  expect(await (await fetch(`${MOCK}/page-marks`)).json()).toHaveLength(1);

  const chat = page.getByRole("main");
  await expect(chat.getByTestId("page-mark-note-1")).toContainText("web/src/model/session.ts");
  await expect(chat.getByTestId("page-mark-note-1")).toContainText("old 90 to new 91");
  await expect(chat.getByTestId("page-mark-note-1")).toContainText("Name the timer after what it waits for");
  await expect(chat.getByTestId("page-mark-note-2")).toContainText("Drop this dependency");
  // Sent: the drafts are gone, and the page shows the marks as threads.
  await chat.getByRole("link", { name: "Open the page" }).last().click();
  await expect(change(page).getByRole("heading", { name: TITLE })).toBeVisible();
  await expect(page.getByRole("region", { name: "Marks to send" })).toHaveCount(0);
  await expect(session.getByRole("group", { name: "Comment 3" })).toContainText("Name the timer after what it waits for");
  await expect(session.getByRole("group", { name: "Comment 3" })).toContainText("On it");
});

test("a web link opens in a new tab, without a way back to the app", async ({ page }) => {
  await open(page, "#/p/diff/change-c7f3a");
  const pr = change(page).getByRole("link", { name: "Pull request #412" });
  await expect(pr).toHaveAttribute("href", "https://forge.example/acme/muxscope/pulls/412");
  await expect(pr).toHaveAttribute("target", "_blank");
  await expect(pr).toHaveAttribute("rel", /noopener/);
  // Nothing leaves the machine: the tab's request is answered here.
  await page.context().route("https://forge.example/**", (route) => route.fulfill({ body: "<title>PR</title>", contentType: "text/html" }));
  const [tab] = await Promise.all([page.context().waitForEvent("page"), pr.click()]);
  await tab.waitForLoadState();
  expect(tab.url()).toBe("https://forge.example/acme/muxscope/pulls/412");
  expect(await tab.evaluate(() => window.opener)).toBeNull();
  await tab.close();
});

test("muxscope://page links in a reply open that plugin page", async ({ page }) => {
  await open(page, "#/topic/t1");
  await fetch(`${MOCK}/say?topic=t1&text=${encodeURIComponent("Done: [the change](muxscope://page/diff/change-c91be)")}`);
  await page.getByRole("main").getByRole("link", { name: "the change" }).click();
  await expect(page).toHaveURL(/#\/p\/diff\/change-c91be$/);
  await expect(page.getByRole("main", { name: "Keep the HUD card on screen after a resize" })).toBeVisible();
});

test("jump mode gives the Changes nav entry a letter that opens it", async ({ page }) => {
  await open(page, "#/topic/t4");
  await page.keyboard.press("Alt+g");
  const hint = page.locator('.sidebar .nav-item[data-jump-key="nav:diff/changes"] .jump-hint');
  await expect(hint).toHaveText(/^[A-Z]{1,2}$/);
  const letters = (await hint.textContent())!.toLowerCase();
  for (const key of letters) await page.keyboard.press(key);
  await expect(page.locator(".jump-hint:not(.is-out)")).toHaveCount(0);
  await expect(changeRows(page)).toHaveCount(5);
});
