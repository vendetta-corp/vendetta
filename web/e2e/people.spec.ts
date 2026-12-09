import { test, online } from "./helpers";
// People against the shared fixture (fixtures/kit/people_overview.json, through
// mock/people.ts): Ana live with a project shared each way, Boris whose address
// needs fixing, Cleo offline and behind, Dana being set up. The list, Everyone,
// a person, Connect a device, the Fix sheet, and adding someone; on a desktop
// and at phone width, in Chrome and WebKit. PEOPLE_SHOTS names a folder for pictures.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const SHOTS = process.env.PEOPLE_SHOTS;

async function open(page: Page, route = "#/people", setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/sharing?on`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

const list = (page: Page) => page.getByRole("navigation", { name: "People" });
const rowOf = (page: Page, name: string) => list(page).getByRole("button", { name: new RegExp(`^${name}\\b`) });
const sheet = (page: Page) => page.locator("dialog[open]").last();
const shot = (page: Page, name: string) => (SHOTS ? page.screenshot({ path: `${SHOTS}/${name}-${page.viewportSize()!.width}.png` }) : undefined);

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
});

for (const phone of [false, true]) {
  test.describe(phone ? "at phone width" : "on a desktop", () => {
    if (phone) test.use({ viewport: { width: 390, height: 844 } });

    test("People sits in the sidebar; You and Everyone on top, then each person's dot and line", async ({ page }) => {
      await open(page, "#/");
      // A phone's Advanced dock is full: People is in the home's ⋯ menu.
      if (phone) {
        await page.locator(".sidebar__head").getByRole("button", { name: "More" }).click();
        await page.getByRole("menuitem", { name: "Sharing" }).click();
      }
      else await page.locator(".sidebar__nav").getByRole("button", { name: "Sharing" }).click();
      await expect(page).toHaveURL(/#\/people$/);
      await expect(rowOf(page, "You")).toContainText("3 projects · 1 shared with Ana");
      await expect(rowOf(page, "Everyone")).toContainText("writing-plans");
      await expect(rowOf(page, "Ana")).toContainText("Claude · Git · Voice · 4 more · 2 projects");
      await expect(rowOf(page, "Boris")).toContainText("Address not live yet");
      await expect(rowOf(page, "Cleo")).toContainText("Offline");
      await expect(rowOf(page, "Dana")).toContainText("Setting up");
      // Their state is a dot: green for Ana, yellow for the address to fix, grey offline.
      await expect(rowOf(page, "Ana").locator(".people-dot")).toHaveClass(/is-live/);
      await expect(rowOf(page, "Boris").locator(".people-dot")).toHaveClass(/is-ask/);
      await expect(rowOf(page, "Cleo").locator(".people-dot")).toHaveClass(/is-off/);
      await shot(page, "people");
    });

    test("a person: status, account, the address with Copy and Connect, projects both ways, Sharing, and their settings", async ({ page }) => {
      await open(page, "#/people/ana");
      const ana = page.getByRole("article", { name: "Ana" });
      await expect(ana.locator(".person-head__status")).toHaveText("Online · GitHub ana-k");
      await expect(ana.locator(".person-address__url")).toHaveText("vendetta-ana.example.ts.net");
      await ana.getByRole("button", { name: "Copy", exact: true }).click();
      if (page.context().browser()?.browserType().name() === "chromium") expect(await page.evaluate(() => navigator.clipboard.readText())).toBe("https://vendetta-ana.example.ts.net/");
      // No port address and no tailnet notes on a live person.
      await expect(ana.getByText(/:8745|tailnet|policy/i)).toHaveCount(0);
      await expect(ana.getByRole("button", { name: "Update" })).toHaveCount(0);
      const projects = ana.locator(".person-projects");
      await expect(projects.getByRole("button", { name: /pinebox/ })).toContainText("Ana’s · shared with you");
      await expect(projects.getByRole("button", { name: /groceries/ })).toContainText("Ana’s");
      await expect(projects.getByRole("button", { name: /vendetta/ })).toContainText("Yours · Ana can open it");
      const sharing = ana.getByRole("region", { name: "Sharing" });
      for (const name of ["Claude", "Git", "Voice"]) await expect(sharing.getByRole("switch", { name })).toBeChecked();
      await expect(sharing.getByRole("button", { name: "Skills: 2" })).toContainText("humanizer · 1 from Everyone");
      await expect(sharing.getByRole("button", { name: "Passwords: 2" })).toContainText("Team, GitHub PAT");
      await expect(ana.getByRole("switch", { name: "Their own Master" })).toBeChecked();
      await expect(ana.getByRole("button", { name: "Remove Ana" })).toBeVisible();
      if (phone) {
        // Stacked as iOS: Projects, then Sharing, then their settings.
        const top = async (selector: string) => (await ana.locator(selector).first().boundingBox())!.y;
        expect(await top(".person-projects")).toBeLessThan(await top(".person-sharing"));
        expect(await top(".person-sharing")).toBeLessThan(await top(".person-settings"));
        await page.locator(".back-link").click();
        await expect(page).toHaveURL(/#\/people$/);
      } else {
        // Two columns: Sharing beside Projects.
        const [left, right] = [await ana.locator(".person-projects").boundingBox(), await ana.locator(".person-sharing").boundingBox()];
        expect(right!.x).toBeGreaterThan(left!.x + left!.width - 1);
        await expect(list(page)).toBeVisible();
      }
      await shot(page, "person");
    });

    test("Connect a device: the address, a code, its QR, New code, and Copy invite", async ({ page }) => {
      const sent: Record<string, unknown>[] = [];
      page.on("websocket", (ws) => ws.on("framesent", (f) => typeof f.payload === "string" && sent.push(JSON.parse(f.payload))));
      await open(page, "#/people/ana");
      await page.getByRole("button", { name: "Connect a device" }).click();
      const card = sheet(page);
      await expect(card.getByLabel("Code", { exact: true })).toHaveText("K7Q-2MX");
      await expect(card.getByText("vendetta-ana.example.ts.net", { exact: true })).toBeVisible();
      await expect(card.getByRole("img", { name: "Pairing QR code" })).toBeVisible();
      await card.getByRole("button", { name: "Copy invite" }).click();
      await expect(page.getByText("Invite copied")).toBeVisible();
      // WebKit lets no page read the clipboard back.
      if (page.context().browser()?.browserType().name() === "chromium") expect(await page.evaluate(() => navigator.clipboard.readText())).toBe("Open https://vendetta-ana.example.ts.net/ and enter K7Q-2MX.");
      const connects = () => sent.filter((f) => f.type === "people" && f.action === "connect").length;
      const before = connects();
      expect(before).toBeGreaterThan(0);
      await card.getByRole("button", { name: "New code" }).click();
      await expect.poll(connects).toBe(before + 1);
      // The QR sits in the middle of its sheet.
      const qr = (await card.getByRole("img", { name: "Pairing QR code" }).boundingBox())!;
      const body = (await card.locator(".dialog__body").boundingBox())!;
      expect(Math.abs(qr.x + qr.width / 2 - (body.x + body.width / 2))).toBeLessThanOrEqual(2);
      await shot(page, "connect");
    });

    test("an address to fix is one row; its sheet lists the steps unnumbered, with Open and Copy", async ({ page }) => {
      await open(page, "#/people/boris");
      const boris = page.getByRole("article", { name: "Boris" });
      await expect(boris.locator(".person-head__status")).toHaveText("Address not live yet");
      await boris.locator(".person-fix").getByRole("button", { name: "Fix" }).click();
      const fix = sheet(page);
      await expect(fix.getByRole("heading", { name: "Fix Boris's address" })).toBeVisible();
      await expect(fix.locator(".q-grow__title")).toHaveText(["Define the service in Tailscale", "Approve this computer as its host", "Or approve every name at once"]);
      await expect(fix.getByRole("link", { name: "Open" }).first()).toHaveAttribute("href", "https://login.tailscale.com/admin/services/new?name=vendetta-boris");
      await expect(fix.getByText(/^\d|Step \d/)).toHaveCount(0);
      await fix.getByRole("button", { name: "Copy" }).click();
      await expect(page.getByText("Policy snippet copied")).toBeVisible();
      await expect(fix.getByText("Boris can use host.example.ts.net:8745 until then; Connect a device shows it.")).toBeVisible();
      await shot(page, "fix");
      // Approved: the row goes.
      await fetch(`${MOCK}/people/address?name=boris&state=live`);
      await page.keyboard.press("Escape");
      await expect(boris.locator(".person-fix")).toHaveCount(0);
      await expect(boris.locator(".person-head__status")).toHaveText("Online");
    });

    test("an offline person who runs an old build offers Update, and no Connect", async ({ page }) => {
      await open(page, "#/people/cleo");
      const cleo = page.getByRole("article", { name: "Cleo" });
      await expect(cleo.locator(".person-head__status")).toHaveText("Offline");
      await expect(cleo.getByRole("button", { name: "Connect a device" })).toBeDisabled();
      await cleo.getByRole("button", { name: "Update" }).click();
      await expect(cleo.getByRole("button", { name: "Update" })).toHaveCount(0, { timeout: 15_000 });
    });

    test("Add person: a name, one progress line, then the Connect card; they're on the list", async ({ page }) => {
      test.setTimeout(60_000);
      await open(page);
      await page.getByRole("button", { name: "Add person" }).click();
      const add = sheet(page).getByRole("button", { name: "Add", exact: true });
      const name = sheet(page).getByLabel("Name", { exact: true });
      // A name only; someone already here is refused whatever the case.
      await expect(sheet(page).locator("input")).toHaveCount(1);
      await name.fill("ANA");
      await expect(sheet(page).getByText("Someone is already called that.")).toBeVisible();
      await expect(add).toBeDisabled();
      await name.fill("Eve Lin");
      await add.click();
      await expect(sheet(page).getByRole("heading", { name: "Setting up Eve Lin" })).toBeVisible();
      await expect(sheet(page).locator(".add-progress__bar")).toBeVisible();
      await expect(sheet(page).getByRole("heading", { name: "Eve Lin is ready" })).toBeVisible({ timeout: 30_000 });
      await expect(sheet(page).getByLabel("Code", { exact: true })).toBeVisible();
      await expect(sheet(page).getByText("vendetta-eve-lin.example.ts.net", { exact: true })).toBeVisible();
      await expect(page.locator(".toast--error")).toHaveCount(0);
      await shot(page, "added");
      await sheet(page).getByRole("button", { name: "Done" }).click();
      await expect(page).toHaveURL(/#\/people\/eve-lin$/);
      const eve = page.getByRole("article", { name: "Eve Lin" });
      for (const name of ["Claude", "Git", "Voice"]) await expect(eve.getByRole("switch", { name })).toBeChecked();
    });
  });
}

test("a failing add says where it stopped, with Retry and the details behind a tap", async ({ page }) => {
  test.setTimeout(60_000);
  await open(page, "#/people", ["/sharing/job-fail?step=image"]);
  await page.getByRole("button", { name: "Add person" }).click();
  await sheet(page).getByLabel("Name", { exact: true }).fill("Fay");
  await sheet(page).getByRole("button", { name: "Add", exact: true }).click();
  await expect(sheet(page).getByText(/^Stopped at:/)).toBeVisible({ timeout: 30_000 });
  await expect(sheet(page).locator(".job__error")).toHaveCount(0);
  await sheet(page).getByRole("button", { name: "Details" }).click();
  await expect(sheet(page).getByText("podman build: no space left on device")).toBeVisible();
  await sheet(page).getByRole("button", { name: "Retry" }).click();
  await expect(sheet(page).getByRole("heading", { name: "Fay is ready" })).toBeVisible({ timeout: 30_000 });
});

test("Everyone: one Sharing list for every person and sandbox project", async ({ page }) => {
  await open(page, "#/people/everyone");
  const everyone = page.getByRole("article", { name: "Everyone" });
  await expect(everyone.getByText("4 people now, and anyone you add later")).toBeVisible();
  const sharing = everyone.getByRole("region", { name: "Sharing" });
  await expect(sharing.getByRole("switch", { name: "Claude" })).not.toBeChecked();
  await expect(sharing.getByRole("button", { name: "Skills: 1" })).toContainText("writing-plans");
});

test("removing a person shows the plan and needs their name typed; they leave the list", async ({ page }) => {
  test.setTimeout(60_000);
  await open(page, "#/people/cleo");
  await page.getByRole("button", { name: "Remove Cleo" }).click();
  const remove = sheet(page).getByRole("button", { name: "Remove Cleo" });
  await expect(sheet(page).getByText(/Cleo's folder goes/)).toBeVisible();
  await expect(remove).toBeDisabled();
  await sheet(page).getByLabel("Type Cleo to confirm").fill("Cleo");
  await remove.click();
  await expect(page).toHaveURL(/#\/people$/, { timeout: 30_000 });
  await expect(rowOf(page, "Cleo")).toHaveCount(0);
});

test("turning off their own Master asks first with the worker's words; Cancel leaves it on", async ({ page }) => {
  await open(page, "#/people/ana");
  const master = page.getByRole("switch", { name: "Their own Master" });
  await master.click();
  const ask = page.locator(".dialog--confirm");
  await expect(ask.getByText(/Their Master stops and goes from their chats/)).toBeVisible();
  await ask.getByRole("button", { name: "Cancel" }).click();
  await expect(master).toBeChecked();
  await master.click();
  await ask.getByRole("button", { name: "Turn off" }).click();
  await expect(master).not.toBeChecked();
});

test("renaming a person changes their name everywhere People shows it", async ({ page }) => {
  await open(page, "#/people/ana");
  await page.getByRole("button", { name: "Rename" }).click();
  await sheet(page).getByLabel("Name").fill("Anna");
  await sheet(page).getByRole("button", { name: "Rename" }).click();
  await expect(rowOf(page, "Anna")).toBeVisible();
  await expect(page.getByRole("article", { name: "Anna" })).toBeVisible();
});

test("Claude's login source: pick Coordinator for Ana and it sticks; own agents and projects show only the menu", async ({ page }) => {
  const sent: Record<string, any>[] = [];
  page.on("websocket", (ws) => ws.on("framesent", (f) => typeof f.payload === "string" && sent.push(JSON.parse(f.payload))));
  await open(page, "#/people/ana");
  const sharing = page.getByRole("article", { name: "Ana" }).getByRole("region", { name: "Sharing" });
  const claude = sharing.getByTestId("share-claude");
  await expect(claude.getByRole("switch", { name: "Claude" })).toBeChecked();
  await expect(claude).toContainText("Login from");
  const menu = claude.getByTestId("share-claude-login");
  await expect(menu).toHaveText("This worker");
  await menu.click();
  const items = page.getByRole("menu", { name: "Claude login" }).getByRole("menuitem");
  await expect(items).toHaveText(["This worker", "Coordinator", "Default (Coordinator)"]);
  await shot(page, "claude-login-menu");
  // Re-picking the current one sends nothing.
  await items.filter({ hasText: /^This worker$/ }).click();
  await menu.click();
  await items.filter({ hasText: /^Coordinator$/ }).click();
  await expect(menu).toHaveText("Coordinator");
  // The menu says where the login comes from; the row does not say it again.
  await expect(claude).not.toContainText("from the coordinator");
  await expect(claude).toContainText("Your login, through you");
  expect(sent.filter((f) => f.type === "sharing" && f.action === "login").map((f) => f.args)).toEqual([{ to: "person:ana", login: "coordinator" }]);
  await page.reload();
  await online(page);
  await expect(page.getByRole("article", { name: "Ana" }).getByTestId("share-claude-login")).toHaveText("Coordinator");

  // Her project has Claude from her: dimmed, no switch to turn, the menu its own.
  await page.goto("/#/people/ana/pinebox");
  const pinebox = page.getByRole("article", { name: "pinebox sharing" });
  await expect(pinebox.getByTestId("share-claude")).toContainText("From Ana · Your login, through you");
  await expect(pinebox.getByRole("switch", { name: "Claude" })).toBeDisabled();
  await expect(pinebox.getByTestId("share-claude-login")).toHaveText("Default · Coordinator");

  // My sandbox project: Claude first, the menu where a switch would be; Codex and Google are grants.
  await page.goto("/#/project/vendetta/sharing");
  const mine = page.getByRole("article", { name: "vendetta sharing" });
  await expect(mine.getByRole("region", { name: "Sharing" }).locator(".q-grow__title").first()).toHaveText("Claude");
  await expect(mine.getByRole("switch")).toHaveCount(2);
  await expect(mine.getByRole("switch", { name: "Claude" })).toHaveCount(0);
  await expect(mine.getByTestId("share-claude-login")).toHaveText("Default · Coordinator");

  // Your agents here, after the people: the host's source.
  const host = page.getByRole("region", { name: "Your agents here" });
  await expect(host.getByText("Agents this worker starts on its own host.")).toBeVisible();
  // Its detail wraps in the narrow column, never cut short.
  const detail = host.locator(".q-grow__sub").first();
  expect(await detail.evaluate((el) => el.scrollWidth <= el.clientWidth && getComputedStyle(el).textOverflow !== "ellipsis")).toBe(true);
  await host.getByTestId("share-claude-login").click();
  await page.getByRole("menu", { name: "Claude login" }).getByRole("menuitem", { name: "Default (Coordinator)" }).click();
  await expect(host.getByTestId("share-claude-login")).toHaveText("Default · Coordinator");
  expect(sent.filter((f) => f.type === "sharing" && f.action === "login").at(-1)?.args).toEqual({ to: "host", login: "default" });
  await shot(page, "claude-login");
});

test("Codex and Google are grants of their own: off for Ana though she has Claude, on with their switch", async ({ page }) => {
  const sent: Record<string, any>[] = [];
  page.on("websocket", (ws) => ws.on("framesent", (f) => typeof f.payload === "string" && sent.push(JSON.parse(f.payload))));
  await open(page, "#/people/ana");
  const sharing = page.getByRole("article", { name: "Ana" }).getByRole("region", { name: "Sharing" });
  await expect(sharing.getByRole("switch", { name: "Claude" })).toBeChecked();
  const codex = sharing.getByRole("switch", { name: "Codex" });
  const agy = sharing.getByRole("switch", { name: "Antigravity" });
  await expect(codex).not.toBeChecked();
  await expect(agy).not.toBeChecked();
  await codex.click();
  await expect(codex).toBeChecked();
  await expect(sharing.getByTestId("share-codex")).toContainText("Your ChatGPT login");
  await expect(agy).not.toBeChecked();
  expect(sent.filter((f) => f.type === "sharing" && f.action === "set").map((f) => f.args)).toEqual([{ to: "person:ana", what: "codex", on: true }]);
  await page.reload();
  await online(page);
  await expect(page.getByRole("article", { name: "Ana" }).getByRole("switch", { name: "Codex" })).toBeChecked();
});

test("a device that is not the admin's sees what the admin gives, read-only, and no Add person", async ({ page }) => {
  await open(page, "#/people", ["/features?admin=false"]);
  await expect(page.getByRole("button", { name: "Add person" })).toHaveCount(0);
  await rowOf(page, "Georgi").click();
  const georgi = page.getByRole("article", { name: "Georgi" });
  await expect(georgi.locator(".q-chip", { hasText: "humanizer" }).first()).toBeVisible();
  await expect(georgi.getByRole("switch")).toHaveCount(0);
});
