// QA 2026-11-10's interface findings, at iPhone size in Chrome and WebKit (as QA ran them), and on a desktop where it differs.
import { type Locator, type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";

test.use({ hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, userAgent: IPHONE, deviceScaleFactor: 3 });

/** Opens the app paired, after the mock paths in `setup` (`/reset` first). */
async function open(page: Page, route = "#/", setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached();
}

const sheet = (page: Page) => page.locator("dialog[open]").last();

/** Holds a finger on an element for most of a second, then lifts it (a mouse press where touch can't be driven). */
async function hold(page: Page, target: Locator) {
  const box = (await target.boundingBox())!;
  const at = { x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height / 2) };
  if (page.context().browser()?.browserType().name() === "chromium") {
    const cdp = await page.context().newCDPSession(page);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [at] });
    await page.waitForTimeout(700);
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    await cdp.detach();
  } else {
    await page.mouse.move(at.x, at.y);
    await page.mouse.down();
    await page.waitForTimeout(700);
    await page.mouse.up();
  }
}

test("#4 an existing folder the worker refuses says why in the dialog", async ({ page }) => {
  await open(page, "#/", ["/sharing?on"]);
  await page.getByRole("button", { name: "More" }).first().tap();
  await page.getByRole("menuitem", { name: "New project" }).tap();
  await sheet(page).getByRole("radio", { name: "Existing folder" }).tap();
  await sheet(page).getByRole("textbox", { name: "Folder" }).fill("~/projects/missing-notes");
  await sheet(page).getByRole("button", { name: "Create" }).tap();
  await expect(sheet(page).getByRole("alert")).toHaveText("~/projects/missing-notes does not exist: No such file or directory");
  // Still the form, to put it right: a changed folder clears it.
  await sheet(page).getByRole("textbox", { name: "Folder" }).fill("~/projects/notes");
  await expect(sheet(page).getByRole("alert")).toHaveCount(0);
});

test("after removing a project, its Machine sheet closes and its page goes home", async ({ page }) => {
  await open(page, "#/project/groceries", ["/sharing?on"]);
  await page.getByRole("button", { name: "Machine" }).tap();
  await sheet(page).getByRole("button", { name: "Remove" }).tap();
  const plan = page.getByRole("dialog", { name: /Remove groceries/ });
  await expect(plan.locator(".confirm__items li").first()).toBeVisible();
  await plan.getByRole("button", { name: "Remove", exact: true }).tap();
  await expect(page.getByText("Removed groceries")).toBeVisible({ timeout: 15_000 });
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  await expect(page).toHaveURL(/#\/$/);
  await expect(page.getByText("isn’t a container project")).toHaveCount(0);
});

test("#7 the Machine sheet says Stopping… and Starting… plainly until the machine is so, never the link's error", async ({ page }) => {
  await open(page, "#/project/groceries", ["/sharing?on"]);
  await page.getByRole("button", { name: "Machine" }).tap();
  const state = sheet(page).locator(".facts dd").first();
  await expect(state).toHaveText("Running");
  await sheet(page).getByRole("button", { name: "Stop" }).tap();
  await expect(state).toHaveText("Stopping…");
  await expect(sheet(page).getByText("event channel closed")).toHaveCount(0);
  await expect(state).toHaveText("Stopped", { timeout: 10_000 });
  await sheet(page).getByRole("button", { name: "Start" }).tap();
  await expect(state).toHaveText("Starting…");
  // Its next action is already the started machine's.
  await expect(sheet(page).getByRole("button", { name: "Stop" })).toBeVisible();
  await expect(state).toHaveText("Running", { timeout: 10_000 });
});

test("#13 a new project reads ready on home once its job is done, not building", async ({ page }) => {
  await open(page, "#/", ["/sharing?on"]);
  await page.getByRole("button", { name: "More" }).first().tap();
  await page.getByRole("menuitem", { name: "New project" }).tap();
  await sheet(page).getByRole("textbox", { name: "Project name" }).fill("soup");
  await sheet(page).getByRole("button", { name: "Create" }).tap();
  await expect(sheet(page).getByRole("button", { name: "Done" })).toBeVisible({ timeout: 15_000 });
  await sheet(page).getByRole("button", { name: "Done" }).tap();
  const project = page.locator(".sidebar").getByRole("region", { name: "soup" });
  // At once, though the list says absent for a few seconds more.
  await expect(project.getByLabel("Machine running")).toBeVisible({ timeout: 1500 });
  await expect(project.getByLabel("Machine building")).toHaveCount(0);
});

test("#14 #15 a running chat: Send sends, Queue keeps one message for after the turn, Stop ends it and the chat says so", async ({ page }) => {
  await open(page, "#/topic/t1");
  const row = page.locator(".composer__row");
  // No mode to turn on: idle chats have no Queue at all.
  await expect(page.getByRole("button", { name: /Queue on/ })).toHaveCount(0);
  const field = row.locator("textarea");
  await field.fill("later, please");
  // One button: Send, held for Queue and Stop.
  await expect(row.getByRole("button", { name: "Stop" })).toHaveCount(0);
  await hold(page, row.getByRole("button", { name: "Send" }));
  await page.getByRole("menuitem", { name: "Queue for after this turn" }).tap();
  await expect(field).toHaveValue("");
  await expect(page.locator(".working__queue")).toContainText("1 queued");
  // Send while it runs sends at once, as before.
  await field.fill("now, please");
  await row.getByRole("button", { name: "Send" }).tap();
  await expect(page.locator(".message--owner").last()).toContainText("now, please");
  await row.getByRole("button", { name: "Stop" }).tap();
  await expect(page.getByRole("status").filter({ hasText: "Interrupted" })).toBeVisible();
  await expect(row.getByRole("button", { name: "Stop" })).toHaveCount(0);
});

test("#16 New agent in a container project offers Claude alone and says it starts in the machine; resuming says so plainly", async ({ page }) => {
  await open(page, "#/project/groceries", ["/sharing?on"]);
  await page.getByRole("button", { name: "New agent" }).first().tap();
  const dialog = sheet(page);
  await expect(dialog.getByRole("radiogroup", { name: "Provider" }).getByRole("radio")).toHaveText(["Claude"]);
  await expect(dialog.getByText("It starts in the project’s machine.")).toBeVisible();
  await expect(dialog.getByText(/Agents window|at the terminal/)).toHaveCount(0);
});

test("#16 for a person who uses only the apps, New agent says nothing of terminals", async ({ page }) => {
  await fetch(`${MOCK}/empty`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached();
  await page.getByRole("button", { name: "New agent" }).first().tap();
  await expect(sheet(page).getByText("It starts in the project.")).toBeVisible();
  await expect(sheet(page).getByText(/Agents window|at the terminal/)).toHaveCount(0);
});

test("#17 Fetch says what it did, above the open Machine sheet", async ({ page }) => {
  await open(page, "#/project/garden", ["/sharing?on"]);
  await page.getByRole("button", { name: "Machine" }).tap();
  await sheet(page).getByRole("button", { name: "Fetch" }).tap();
  const toast = page.locator(".toast");
  await expect(toast).toHaveText("Fetched 1 branches into refs/remotes/machine/");
  // Drawn in the open sheet, above its backdrop: the topmost thing where it is, and it can be tapped away.
  const box = (await toast.boundingBox())!;
  const top = await page.evaluate(({ x, y }) => document.elementFromPoint(x, y)?.closest(".toast") !== null, { x: box.x + box.width / 2, y: box.y + box.height / 2 });
  expect(top).toBe(true);
  await page.screenshot({ path: test.info().outputPath("fetch-toast.png") });
  await toast.tap();
  await expect(toast).toHaveCount(0);
});

test("#21 #22 Add person refuses a name already here, and ends with the code and no alarm", async ({ page }) => {
  test.setTimeout(60_000);
  await open(page, "#/people", ["/sharing?on"]);
  await page.getByRole("button", { name: "Add person" }).tap();
  const name = sheet(page).getByLabel("Name", { exact: true });
  const add = sheet(page).getByRole("button", { name: "Add", exact: true });
  // Their user's name or the one others see, whatever the case.
  for (const [field, typed] of [["Name", "ana"], ["Display name", "BORIS"]] as const) {
    await sheet(page).getByLabel(field, { exact: true }).fill(typed);
    await expect(sheet(page).getByText("Someone is already called that.")).toBeVisible();
    await expect(add).toBeDisabled();
    await sheet(page).getByLabel(field, { exact: true }).fill("");
  }
  await name.fill("cara");
  await expect(add).toBeEnabled();
  await add.tap();
  // Done brings their code, their Muxscope linked: never a red toast that it cannot be reached.
  await expect(sheet(page).getByText("Pairing code for cara")).toBeVisible({ timeout: 30_000 });
  await expect(page.locator(".toast--error")).toHaveCount(0);
});

test("the pairing code's QR sits in the middle of its sheet", async ({ page }) => {
  await open(page, "#/people", ["/sharing?on"]);
  await page.getByRole("region", { name: "Ana" }).getByRole("button", { name: "New pairing code" }).tap();
  const qr = sheet(page).getByRole("img", { name: "Pairing QR code" });
  await expect(qr).toBeVisible();
  const code = (await qr.boundingBox())!;
  const frame = (await sheet(page).locator(".dialog__body").boundingBox())!;
  expect(Math.abs(code.x + code.width / 2 - (frame.x + frame.width / 2))).toBeLessThanOrEqual(2);
});

test("the pairing page asks a person for a link or code, the command only behind Set it up yourself", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await expect(page.getByText("Ask whoever set up Muxscope for you for a pairing link or code.")).toBeVisible();
  await expect(page.getByText("muxscope-messaging app pair")).toBeHidden();
  await page.getByText("Set it up yourself").tap();
  await expect(page.getByText("muxscope-messaging app pair")).toBeVisible();
});

test.describe("a short phone screen", () => {
  // Safari's bars leave about this much of an iPhone's height.
  test.use({ viewport: { width: 390, height: 600 } });
  test("New agent from a project shows that project's whole row, Start and all", async ({ page }) => {
    await open(page, "#/project/groceries", ["/sharing?on"]);
    await page.getByRole("button", { name: "New agent" }).first().tap();
    const option = sheet(page).getByRole("option", { name: /groceries/ });
    await option.scrollIntoViewIfNeeded();
    // The sheet slides in: measured once it stands still.
    const measure = async () => ({
      row: (await option.boundingBox())!,
      picker: (await sheet(page).locator(".project-picker").boundingBox())!,
      start: (await option.getByText("Start").boundingBox())!,
    });
    let boxes = await measure();
    await expect
      .poll(async () => {
        const now = await measure();
        const still = JSON.stringify(now) === JSON.stringify(boxes);
        boxes = now;
        return still;
      })
      .toBe(true);
    const { row, picker, start } = boxes;
    expect(row.height).toBeGreaterThanOrEqual(40);
    expect(picker.height).toBeGreaterThanOrEqual(row.height);
    expect(start.y).toBeGreaterThanOrEqual(picker.y - 0.5);
    expect(start.y + start.height).toBeLessThanOrEqual(picker.y + picker.height + 0.5);
  });
});

test("a project page's Resume rows: on a phone nothing sits over the row's words; swiping offers Delete", async ({ page }) => {
  await open(page, "#/project/muxscope");
  const resume = page.getByRole("region", { name: "Resume" });
  const row = resume.locator(".row").first();
  await row.scrollIntoViewIfNeeded();
  await expect(row).toBeVisible();
  await expect(row.locator(".row__delete")).toBeHidden();
  // Every visible control in the row lies clear of its text.
  const words = (await row.locator(".row__deletes, .row__time, .num").last().boundingBox())!;
  for (const control of await row.locator("button:visible:not(.row__link)").all()) {
    const box = (await control.boundingBox())!;
    const overlaps = box.x < words.x + words.width && words.x < box.x + box.width && box.y < words.y + words.height && words.y < box.y + box.height;
    expect(overlaps).toBe(false);
  }
});

test("the Overview's Lists sheet starts its heading at the sheet's edge, as its rows", async ({ page }) => {
  await open(page, "#/overview");
  await page.getByRole("button", { name: /Lists/ }).tap();
  const heading = page.locator(".lists-sheet .overview__head h1");
  await expect(heading).toBeVisible();
  const title = (await heading.boundingBox())!;
  const section = (await page.locator(".lists-sheet .overview__section h2, .lists-sheet .overview__section").first().boundingBox())!;
  expect(Math.abs(title.x - section.x)).toBeLessThanOrEqual(2);
});

test("a tool call with no summary reads its name, then done, with no stray comma or brackets", async ({ page }) => {
  await open(page, "#/topic/t1");
  const tools = encodeURIComponent(JSON.stringify([{ name: "AskUserQuestion", detail: "", done: true }]));
  expect((await fetch(`${MOCK}/tools?topic=t1&tools=${tools}`)).ok).toBe(true);
  const line = page.locator(".working .tool-line").first();
  await expect(line).toHaveText("AskUserQuestion, done");
  await expect(line.locator(".tool-line__detail")).toHaveCount(0);
});

test("home's project headers keep their machine's mark when they have agents", async ({ page }) => {
  await open(page, "#/", ["/sharing?on"]);
  const groceries = page.locator(".sidebar").getByRole("region", { name: "groceries", exact: true });
  await expect(groceries.locator(".row").first()).toBeVisible();
  await expect(groceries.locator(".project").getByRole("img", { name: /Machine groceries/ })).toBeVisible();
});
