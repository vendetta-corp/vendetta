// Diff elements on plugin pages against the mock's diff plugin: the Changes nav and
// its list, a change's files drawn unified or side by side, a collapsed lockfile
// loaded on request, the file tree (in parts when long), page marks drafted and
// sent to the change's chat, threads, web links, and a change's three views
// (Branch vs main, Commits and each commit, Uncommitted) joined by a segmented control,
// and the revision picker that opens an earlier revision's in the page's place.
import { inflateRawSync } from "node:zlib";
import { type Page, expect } from "@playwright/test";
import { MOCK, open, row, sentFrames, test } from "./helpers";

const TITLE = "Reconnect the app link with backoff";
const list = (page: Page) => page.getByRole("main", { name: "Changes" });
const change = (page: Page) => page.getByRole("main", { name: TITLE });
const file = (page: Page, path: string) => change(page).getByRole("region", { name: path, exact: true });
const changeRows = (page: Page) => list(page).locator(".ui-row");
const views = (page: Page) => page.getByRole("main").getByRole("navigation", { name: "Views" });
const option = (page: Page, name: string) => views(page).getByRole("button", { name: new RegExp(`^${name}`) });
const work = (page: Page) => page.getByRole("main", { name: `Uncommitted · ${TITLE}` });
const picker = (page: Page) => page.getByRole("main").getByRole("button", { name: /^Revision: / });
const revisions = (page: Page) => page.getByRole("main").getByRole("listbox", { name: "Revision" });

/** The plugin UI frames the page receives; long ones come deflated. */
function receivedUi(page: Page) {
  const frames: Record<string, any>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framereceived", ({ payload }) => {
      try {
        const frame = JSON.parse(typeof payload === "string" ? payload : inflateRawSync(payload).toString());
        if (String(frame.type).startsWith("ui")) frames.push(frame);
      } catch {}
    }),
  );
  return frames;
}

test.use({ viewport: { width: 1280, height: 800 } });

test("the Changes nav shows its badge, and the list filters and searches", async ({ page }) => {
  await open(page, "#/");
  const nav = page.locator(".sidebar .nav-item", { hasText: "Changes" });
  await expect(nav.locator(".nav-item__count")).toHaveText("2");
  await nav.click();
  await expect(changeRows(page)).toHaveCount(5);
  // Its title over project, branch, state, counts, comments, and age.
  await expect(changeRows(page).first().locator(".ui-row__title")).toHaveText(TITLE);
  await expect(changeRows(page).first().locator(".ui-row__spans")).toHaveText(/^vendetta\s*link-backoff\s*Open\s*\+38 −12\s*1 comment\s*\d+m$/);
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
  const made = session.getByRole("group", { name: /^Comment \d+$/ }).filter({ hasText: "Name the timer after what it waits for" });
  await expect(made).toContainText("On it");
});

test("a web link opens in a new tab, without a way back to the app", async ({ page }) => {
  await open(page, "#/p/diff/change-c7f3a");
  const pr = change(page).getByRole("link", { name: "PR #412" });
  await expect(pr).toHaveAttribute("href", "https://forge.example/acme/vendetta/pulls/412");
  await expect(pr).toHaveAttribute("target", "_blank");
  await expect(pr).toHaveAttribute("rel", /noopener/);
  // Nothing leaves the machine: the tab's request is answered here.
  await page.context().route("https://forge.example/**", (route) => route.fulfill({ body: "<title>PR</title>", contentType: "text/html" }));
  const [tab] = await Promise.all([page.context().waitForEvent("page"), pr.click()]);
  await tab.waitForLoadState();
  expect(tab.url()).toBe("https://forge.example/acme/vendetta/pulls/412");
  expect(await tab.evaluate(() => window.opener)).toBeNull();
  await tab.close();
});

test("vendetta://page links in a reply open that plugin page", async ({ page }) => {
  await open(page, "#/topic/t1");
  await fetch(`${MOCK}/say?topic=t1&text=${encodeURIComponent("Done: [the change](vendetta://page/diff/change-c91be)")}`);
  await page.getByRole("main").getByRole("link", { name: "the change" }).click();
  await expect(page).toHaveURL(/#\/p\/diff\/change-c91be$/);
  await expect(page.getByRole("main", { name: "Keep the HUD card on screen after a resize" })).toBeVisible();
});

test("a vendetta:// link quoted as code still opens, drawn as code", async ({ page }) => {
  await open(page, "#/topic/t1");
  await fetch(`${MOCK}/say?topic=t1&text=${encodeURIComponent("I opened a change (at `vendetta://page/diff/change-c91be`).")}`);
  const link = page.getByRole("main").getByRole("link", { name: "vendetta://page/diff/change-c91be" });
  await expect(link.locator("code")).toHaveCount(1);
  await link.click();
  await expect(page).toHaveURL(/#\/p\/diff\/change-c91be$/);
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

test("the segmented control switches between a change's views, and back", async ({ page }) => {
  await open(page, "#/p/diff/change-c7f3a");
  await expect(option(page, "Branch vs main")).toHaveAttribute("aria-current", "page");
  await expect(change(page).locator(".dash-verdict")).toHaveText("link-backoff → main · Open · main is 12 ahead");
  // The commits are a view of their own now.
  await expect(change(page).getByRole("region", { name: "3 commits" })).toHaveCount(0);
  await expect(option(page, "Commits")).toContainText("3");
  await expect(option(page, "Uncommitted")).toContainText("3");
  await option(page, "Commits").click();
  await expect(page).toHaveURL(/#\/p\/diff\/commits-c7f3a$/);
  const commits = page.getByRole("main", { name: `Commits · ${TITLE}` });
  await expect(commits.locator(".ui-row")).toHaveCount(3);
  // Newest first: the subject over short sha, counts, and age.
  await expect(commits.locator(".ui-row").first().locator(".ui-row__title")).toHaveText("Docs: the retry cap");
  await expect(commits.locator(".ui-row").first().locator(".ui-row__spans")).toHaveText(/^c51e7a00\s*\+6 −1\s*\d+m$/);
  await expect(commits.locator(".ui-row").last()).toContainText("3f2a1c9");
  await expect(option(page, "Commits")).toHaveAttribute("aria-current", "page");
  // By keyboard: the arrows move between the options, Enter opens one.
  await option(page, "Commits").focus();
  await page.keyboard.press("ArrowRight");
  await expect(option(page, "Uncommitted")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#\/p\/diff\/work-c7f3a$/);
  await expect(option(page, "Uncommitted")).toHaveAttribute("aria-current", "page");
  await option(page, "Branch vs main").click();
  await expect(page).toHaveURL(/#\/p\/diff\/change-c7f3a$/);
  await expect(change(page).getByRole("heading", { name: TITLE })).toBeVisible();
});

test("a commit opens from its row, with its own files, marks, and thread", async ({ page }) => {
  await open(page, "#/p/diff/commits-c7f3a");
  const subject = "Link: retry with exponential backoff and jitter";
  await page.getByRole("main").locator(".ui-row", { hasText: subject }).click();
  await expect(page).toHaveURL(/#\/p\/diff\/commit-c7f3a-3f2a1c9[0-9a-f]{5}$/);
  const commit = page.getByRole("main", { name: subject });
  await expect(commit.getByRole("heading", { name: subject })).toBeVisible();
  await expect(commit.locator(".dash-verdict")).toHaveText("3f2a1c94 · Claude · +22 −5");
  // A page of its own, reached from Commits: no views' control.
  await expect(views(page)).toHaveCount(0);
  const tree = commit.getByRole("navigation", { name: "Files" });
  await expect(tree.getByRole("button")).toHaveCount(2);
  const link = commit.getByRole("region", { name: "plugins/messaging/src/link.rs", exact: true });
  await expect(link.getByRole("group", { name: "Comment 6" })).toContainText("Does reset() also clear the jitter?");
  await expect(link.getByRole("group", { name: "Comment 6" })).toContainText("jitter and all");
  await expect(link.getByRole("button", { name: "Mark new 41" })).toBeVisible();
  // Its way back is drawn: the web has no back of its own to the page it came from.
  await commit.getByRole("button", { name: "Back to commits" }).click();
  await expect(page).toHaveURL(/#\/p\/diff\/commits-c7f3a$/);
});

test("the revision picker lists a change's revisions as rows and opens another in the page's place", async ({ page }) => {
  await open(page, "#/p/diff/changes");
  await changeRows(page).filter({ hasText: TITLE }).click();
  await expect(page).toHaveURL(/#\/p\/diff\/change-c7f3a$/);
  // Closed, it says the revision shown; open, every revision newest first, each its label over its counts.
  await expect(picker(page)).toHaveText("Revision 3 · latest");
  await expect(picker(page)).toHaveAttribute("aria-expanded", "false");
  await picker(page).click();
  const rows = revisions(page).getByRole("option");
  await expect(rows).toHaveCount(3);
  await expect(rows.locator(".ui-picker__label")).toHaveText(["Revision 3 · latest", "Revision 2", "Revision 1"]);
  await expect(rows.nth(0)).toHaveAttribute("aria-selected", "true");
  await expect(rows.nth(0)).toBeFocused();
  await expect(rows.nth(1).locator(".ui-picker__spans")).toHaveText(/^2 commits\s*\+32 −11\s*\d+m$/);
  await expect(rows.nth(2).locator(".ui-picker__spans")).toHaveText(/^1 commit\s*\+8 −5\s*\d+h$/);
  // Escape closes it, back on the button.
  await page.keyboard.press("Escape");
  await expect(revisions(page)).toHaveCount(0);
  await expect(picker(page)).toBeFocused();
  await expect(page).toHaveURL(/#\/p\/diff\/change-c7f3a$/);
  await picker(page).click();
  await rows.nth(1).click();
  await expect(page).toHaveURL(/#\/p\/diff\/change-c7f3a-r2$/);
  await expect(picker(page)).toHaveText("Revision 2");
  const newer = change(page).getByRole("link", { name: /^r3 is newer/ });
  await expect(newer).toContainText("This is an earlier revision of the change");
  // r2 has no docs change, only the first two commits'.
  await expect(file(page, "docs/app-protocol.md")).toHaveCount(0);
  await expect(option(page, "Commits")).toContainText("2");
  // In the page's place: back goes to the list it was opened from.
  await page.goBack();
  await expect(page).toHaveURL(/#\/p\/diff\/changes$/);
});

test("the revision picker works from the keyboard, and Commits picks the revision's commits", async ({ page }) => {
  await open(page, "#/p/diff/commits-c7f3a");
  const commits = page.getByRole("main", { name: `Commits · ${TITLE}` });
  await expect(commits.locator(".ui-row")).toHaveCount(3);
  await picker(page).focus();
  await page.keyboard.press("ArrowDown");
  const rows = revisions(page).getByRole("option");
  await expect(rows.nth(0)).toBeFocused();
  await page.keyboard.press("End");
  await expect(rows.nth(2)).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(rows.nth(1)).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#\/p\/diff\/commits-c7f3a-r2$/);
  await expect(commits.locator(".ui-row")).toHaveCount(2);
  await expect(picker(page)).toHaveText("Revision 2");
  // An earlier revision's Commits says which is newer, as its Branch does.
  await expect(commits.getByText("r3 is newer")).toBeVisible();
  // The views keep to that revision: Branch opens r2's.
  await option(page, "Branch vs main").click();
  await expect(page).toHaveURL(/#\/p\/diff\/change-c7f3a-r2$/);
  // Back to the latest, in place.
  await picker(page).click();
  await revisions(page).getByRole("option", { name: /Revision 3/ }).click();
  await expect(page).toHaveURL(/#\/p\/diff\/change-c7f3a-r3$/);
  await expect(picker(page)).toHaveText("Revision 3 · latest");
  await expect(change(page).getByRole("link", { name: /is newer/ })).toHaveCount(0);
});

test("on a phone the views read short, and the views, the picker, its rows, and the way back are a finger's size", async ({ page }) => {
  await open(page, "#/p/diff/change-c7f3a");
  await page.setViewportSize({ width: 402, height: 874 });
  await expect(option(page, "Branch")).toHaveAccessibleName("Branch");
  await expect(option(page, "Branch").locator(".segmented__full")).toBeHidden();
  await expect(option(page, "Branch")).toHaveAttribute("aria-current", "page");
  // The header's subtitle shows whole, on its own line under the title, as iOS draws it.
  const subtitle = page.getByRole("main").locator(".dash-top .dash-verdict");
  await expect(subtitle).toHaveText(/^link-backoff → main · Open/);
  const [title, sub] = [(await page.getByRole("main").locator(".dash-top h1").boundingBox())!, (await subtitle.boundingBox())!];
  expect(sub.y).toBeGreaterThanOrEqual(title.y + title.height - 1);
  expect(await subtitle.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(true);
  const height = async (locator: ReturnType<Page["locator"]>) => (await locator.boundingBox())!.height;
  for (const name of ["Branch", "Commits", "Uncommitted"]) expect(await height(option(page, name))).toBeGreaterThanOrEqual(44);
  expect(await height(picker(page))).toBeGreaterThanOrEqual(44);
  // The picker is a whole row; its list as wide.
  const box = (await picker(page).boundingBox())!;
  expect(box.width).toBeGreaterThan(300);
  await picker(page).click();
  for (const row of await revisions(page).getByRole("option").all()) expect(await height(row)).toBeGreaterThanOrEqual(44);
  // Nothing on the page is wider than the screen.
  expect(await page.evaluate(() => document.querySelector("main .ui-scroll")!.scrollWidth <= document.querySelector("main .ui-scroll")!.clientWidth)).toBe(true);
  await page.keyboard.press("Escape");
  await option(page, "Commits").click();
  await page.getByRole("main").locator(".ui-row", { hasText: "Docs: the retry cap" }).click();
  expect(await height(page.getByRole("main").getByRole("button", { name: "Back to commits" }))).toBeGreaterThanOrEqual(44);
});

test("a lazy file asks for its hunks when expanded, and only its new nodes arrive by patch", async ({ page }) => {
  const frames = receivedUi(page);
  const actions = sentFrames(page, ["ui_action"]);
  await open(page, "#/p/diff/change-c7f3a");
  const lock = file(page, "Cargo.lock");
  await expect(lock).toHaveClass(/is-collapsed/);
  expect(actions).toHaveLength(0);
  await lock.getByRole("button", { name: "Expand Cargo.lock" }).click();
  await expect(lock.getByRole("status")).toHaveText("Loading the diff…");
  await expect(lock.locator(".ui-hunk")).toContainText('name = "backon"');
  await expect(lock.getByRole("status")).toHaveCount(0);
  expect(actions).toEqual([expect.objectContaining({ type: "ui_action", plugin: "diff", page: "change-c7f3a", node: "f:3", item: 0 })]);
  const patches = frames.filter((f) => f.type === "ui_patch" && f.page === "change-c7f3a");
  expect(patches).toHaveLength(1);
  expect(Object.keys(patches[0].set).sort()).toEqual(["f:3", "h:3:0"]);
  expect(patches[0].set["f:3"]).toMatchObject({ kind: "diff_file", children: ["h:3:0"] });
  expect(patches[0].set["f:3"].lazy).toBeUndefined();
  // Loaded: folding and opening it again asks for nothing.
  await lock.getByRole("button", { name: "Collapse Cargo.lock" }).click();
  await lock.getByRole("button", { name: "Expand Cargo.lock" }).click();
  await expect(lock.locator(".ui-hunk")).toBeVisible();
  expect(actions).toHaveLength(1);
});

test("a file tree sent in parts draws as one tree, and its last file opens from it", async ({ page }) => {
  const frames = receivedUi(page);
  await open(page, "#/p/diff/change-cbig1");
  // Plain selectors: this page is big, and finding by role walks all of it.
  const tree = page.locator("main nav.ui-tree");
  await expect(tree).toHaveCount(1);
  const sent = frames.find((f) => f.type === "ui_page" && f.page === "change-cbig1")!;
  const parts: string[] = sent.nodes.tree.parts;
  expect(parts.length).toBeGreaterThan(5);
  const entries = [sent.nodes.tree, ...parts.map((k) => sent.nodes[k])].reduce((n, node) => n + node.entries.length, 0);
  expect(entries).toBe(2501);
  // One list of every row, in one box that scrolls: folders and all 2,501 files.
  const setsize = Number(await tree.locator("li[aria-setsize]").first().getAttribute("aria-setsize"));
  expect(setsize).toBeGreaterThan(2501);
  await expect(tree.locator("li[aria-posinset='1']")).toContainText("packages");
  await tree.locator("ul").evaluate((el) => (el.scrollTop = el.scrollHeight));
  const last = tree.locator(`li[aria-posinset='${setsize}'] button`);
  await expect(last).toContainText("format.ts");
  await last.click();
  const target = page.locator('main section.ui-file[aria-label="packages/web/src/util/format.ts"]');
  await expect(target).toBeInViewport();
  await expect(target.locator(".ui-line").first()).toBeVisible();
});

test("Uncommitted says what it is, its tree's states, and its threads; a machine's says only where it is", async ({ page }) => {
  await open(page, "#/p/diff/work-c7f3a");
  const note = work(page).getByRole("note");
  await expect(note).toContainText("Not committed yet");
  await expect(note).toContainText(/Staged, unstaged and untracked changes in \/home\/owner\/projects\/vendetta-wt\/link-backoff, read at \d\d:\d\d\./);
  await expect(note).toContainText("They are never part of a revision or merged state.");
  const tree = work(page).getByRole("navigation", { name: "Files" });
  for (const state of ["staged", "unstaged", "untracked"]) await expect(tree.getByLabel(state, { exact: true })).toHaveCount(1);
  const asked = work(page).getByRole("group", { name: "Comment 4" });
  await expect(asked).toContainText("Say how long it was offline");
  await expect(asked).toContainText("back after 12 s");
  const outdated = work(page).getByRole("group", { name: "Comment 5, outdated" });
  await expect(outdated).toContainText("on an earlier read");
  await expect(outdated).toHaveCSS("opacity", "0.6");
  // The thread made here before the agent committed is on the branch, saying so.
  await option(page, "Branch vs main").click();
  const carried = change(page).getByRole("group", { name: "Comment 3, addressed" });
  await expect(carried).toContainText("from uncommitted");
  await expect(file(page, "web/src/model/backoff.ts").getByRole("group", { name: "Comment 3, addressed" })).toBeVisible();

  await page.evaluate(() => (location.hash = "#/p/diff/work-c0e55"));
  const machine = page.getByRole("main", { name: "Uncommitted · Ledger test fixtures from one builder" });
  await expect(machine.getByRole("note")).toContainText("This work tree is on the machine build-box, not on this computer");
  await expect(machine.locator(".ui-tree, .ui-file")).toHaveCount(0);
  await expect(option(page, "Uncommitted")).toHaveText("Uncommitted");
});

test("a mark drafted on Uncommitted goes to the change's chat, naming the work tree's page", async ({ page }) => {
  const sent = sentFrames(page, ["send"]);
  await open(page, "#/p/diff/work-c7f3a");
  const session = work(page).getByRole("region", { name: "web/src/model/session.ts", exact: true });
  await session.getByRole("button", { name: "Mark new 98" }).click();
  await work(page).getByRole("textbox", { name: "Note", exact: true }).fill("Say it once the link is back, not before");
  await work(page).getByRole("button", { name: "Add mark" }).click();
  const tray = page.getByRole("region", { name: "Marks to send" });
  await expect(tray.getByTestId("page-mark-1")).toContainText("web/src/model/session.ts · new 98");
  await tray.getByRole("button", { name: "Send 1 mark" }).click();
  await expect(page).toHaveURL(/#\/topic\/t1$/);
  await expect.poll(() => sent.filter((f) => "page_marks" in f).length).toBe(1);
  expect(sent.find((f) => "page_marks" in f)).toMatchObject({
    topic: "t1",
    page_marks: [{ number: 1, plugin: "diff", page: "work-c7f3a", node: "h:1:0", line: 3, note: "Say it once the link is back, not before" }],
  });
  await page.getByRole("main").getByRole("link", { name: "Open the page" }).last().click();
  const made = work(page).getByRole("group", { name: /^Comment \d+$/ }).filter({ hasText: "Say it once the link is back" });
  await expect(made).toContainText("On it");
});

test("jump mode gives the segmented options letters that open their views", async ({ page }) => {
  await open(page, "#/p/diff/change-c7f3a");
  await expect(option(page, "Commits")).toBeVisible();
  await page.keyboard.press("Alt+g");
  await expect(option(page, "Commits")).toHaveAttribute("data-jump-label", /^\w{1,2}$/);
  await expect(option(page, "Uncommitted")).toHaveAttribute("data-jump-label", /^\w{1,2}$/);
  const letters = (await option(page, "Commits").getAttribute("data-jump-label"))!.toLowerCase();
  for (const key of letters) await page.keyboard.press(key);
  await expect(page).toHaveURL(/#\/p\/diff\/commits-c7f3a$/);
});
