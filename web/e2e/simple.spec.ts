import { test, recordId, online } from "./helpers";
// Simple mode, the default on every device: chats by project, a project and a first message
// for a new agent, and none of models, managers, history, the overview, tasks, or schedules.
// At iPhone size in Chrome and WebKit, and on a desktop.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1";
const SHOTS = process.env.SIMPLE_SHOTS;

// A fresh device: nothing stored, so Simple.
test.use({ storageState: { cookies: [], origins: [] } });

/** Opens the app paired, after the mock paths in `setup` (`/reset` first). */
async function open(page: Page, route = "#/", setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

async function shot(page: Page, name: string) {
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/${test.info().project.name}-${page.viewportSize()!.width}-${name}.png` });
}

const sizes = [
  { name: "phone", use: { hasTouch: true, isMobile: true, viewport: { width: 390, height: 844 }, userAgent: IPHONE, deviceScaleFactor: 3 } },
  { name: "desktop", use: { viewport: { width: 1280, height: 800 } } },
];

for (const size of sizes) {
  test.describe(size.name, () => {
    test.use(size.use);
    const phone = size.name === "phone";
    const press = (l: ReturnType<Page["locator"]>) => (phone ? l.tap() : l.click());
    /** The project's Sandbox sheet: on a phone, from its Project actions menu. */
    const sandboxSheet = async (page: Page) => {
      if (phone) {
        await press(page.getByRole("button", { name: "Project actions" }));
        await press(page.getByRole("menuitem", { name: "Sandbox…" }));
      } else await press(page.getByRole("button", { name: "Sandbox…" }));
    };

    test(`home is chats by project, nothing else (${size.name})`, async ({ page }) => {
      await open(page, "#/", ["/sharing?on"]);
      const home = page.locator(".sidebar");
      await expect(home.getByRole("region", { name: "vendetta", exact: true })).toBeVisible();
      for (const gone of ["Chats", "History"]) await expect(home.getByRole("radio", { name: gone })).toHaveCount(0);
      await expect(home.getByRole("radiogroup", { name: "Layout" })).toHaveCount(0);
      await expect(home.getByRole("button", { name: /Overview|Tasks|Schedules|Calendar/ })).toHaveCount(0);
      await expect(home.getByRole("button", { name: "Select agents" })).toHaveCount(0);
      // A manager's members are chats of their own in their project: no team tags or nesting.
      await expect(home.locator(".row--member, .team-tag--manager, .manager-mark")).toHaveCount(0);
      await expect(home.getByText("Manager", { exact: true })).toHaveCount(0);
      // A chat in a stopped sandbox looks like any other: its sandbox is not said to be stopped.
      const watering = home.locator(".row", { hasText: "Watering plan" });
      await expect(watering).toBeVisible();
      await expect(watering).not.toContainText(/stopped|Ended|Exited/);
      await expect(watering.locator(".q-mark")).not.toHaveClass(/is-dim/);
      // A sandbox project always wears its sandbox's mark; its state is named only when not running.
      const groceries = home.getByRole("region", { name: "groceries", exact: true }).locator(".project");
      await expect(groceries.getByRole("img", { name: "Sandbox groceries" })).toBeVisible();
      await expect(groceries).not.toContainText("running");
      const garden = home.getByRole("region", { name: "garden", exact: true }).locator(".project");
      await expect(garden.getByRole("img", { name: /^Sandbox garden/ })).toBeVisible();
      await expect(garden).toContainText("stopped");
      // Every project's name shows whole.
      const cut = await home.locator(".project__name").evaluateAll((names) => names.filter((n) => n.scrollWidth > n.clientWidth + 1).map((n) => n.textContent));
      expect(cut).toEqual([]);
      await shot(page, "home");
    });

    test(`a worker an install left on its old build asks for a restart over the chats (${size.name})`, async ({ page }) => {
      await open(page, "#/", ["/ui?replaced=1"]);
      const banner = page.getByRole("status").filter({ hasText: "Restart the worker: it runs the old build" });
      await expect(banner).toBeVisible();
      await press(banner);
      await expect(page.getByRole("dialog", { name: "Restart the worker" })).toContainText("systemctl --user restart vendetta-notify");
      await page.keyboard.press("Escape");
      await shot(page, "worker-outdated");
      // Restarted: the server's next features take it away, with no reconnect.
      expect((await fetch(`${MOCK}/ui?replaced=0`)).ok).toBe(true);
      await expect(banner).toHaveCount(0);
    });

    test(`a chat whose agent is not running looks like any other, opens, and takes a message (${size.name})`, async ({ page }) => {
      await open(page);
      const home = page.locator(".sidebar");
      const asleep = home.locator(".row", { hasText: "Health check" });
      const ready = home.locator(".row", { hasText: "Checkout copy" });
      await expect(asleep).toBeVisible();
      // No "Ended" or "Exited", and the same mark as a ready agent's.
      await expect(asleep).not.toContainText(/Ended|Exited/);
      await expect(asleep.locator(".row__subtitle")).toHaveText(/^All nodes are healthy/);
      const mark = (row: typeof asleep) => row.locator(".q-mark").evaluate((el) => el.className + "|" + el.innerHTML);
      expect(await mark(asleep)).toBe(await mark(ready));
      // No auto-delete countdown, no counts, and a running sandbox is not named in its header.
      await expect(home.locator(".deletes-in")).toHaveCount(0);
      await expect(home.locator(".project__counts")).toHaveCount(0);
      // Its menu has no Stop while it does not work; Delete stays.
      await press(asleep.getByRole("button", { name: "Actions for Health check" }));
      const items = (await page.getByRole("menuitem").allInnerTexts()).map((t) => t.split("\n")[0].trim());
      expect(items).toContain("Delete agent and chat");
      expect(items).not.toContain("Stop agent");
      await page.keyboard.press("Escape");
      if (await page.getByRole("menu").count()) await page.mouse.click(5, 5);
      // A tap opens it, with nothing to confirm.
      await press(asleep.locator(".row__link"));
      await expect(page).toHaveURL(/#\/topic\/t8/);
      await expect(page.getByRole("dialog")).toHaveCount(0);
      const chat = page.getByRole("main", { name: "Health check" });
      await expect(chat.locator(".chat__state")).toHaveCount(0);
      await press(chat.getByRole("button", { name: "More" }).first());
      expect((await page.getByRole("menuitem").allInnerTexts()).map((t) => t.split("\n")[0].trim())).not.toContain("Stop agent");
      await page.keyboard.press("Escape");
      // Writing to it resumes it quietly: Starting…, then the reply.
      await chat.getByLabel("Message", { exact: true }).fill("Are the nodes still healthy?");
      await chat.getByLabel("Message", { exact: true }).press("Enter");
      await expect(chat.locator(".working__label")).toHaveText("Starting…");
      await shot(page, "resuming");
      await expect(chat.locator(".message--agent", { hasText: "Here is my answer to Are the nodes still healthy?" })).toBeVisible({ timeout: 15_000 });
      await expect(chat.locator(".working")).toHaveCount(0);
    });

    test(`writing to a chat in a stopped sandbox starts it and answers (${size.name})`, async ({ page }) => {
      await open(page, "#/topic/t10", ["/sharing?on"]);
      const chat = page.getByRole("main", { name: "Watering plan" });
      await expect(chat.locator(".chat__head")).not.toContainText(/stopped|Exited/);
      await chat.getByLabel("Message", { exact: true }).fill("Water the tomatoes?");
      await chat.getByLabel("Message", { exact: true }).press("Enter");
      await expect(chat.locator(".working__label")).toHaveText("Starting…");
      await expect(chat.locator(".message--agent", { hasText: "Here is my answer to Water the tomatoes?" })).toBeVisible({ timeout: 15_000 });
      await expect(chat.locator(".message--owner", { hasText: "Water the tomatoes?" }).getByRole("status")).toHaveCount(0);
    });

    test(`a refused send says why in the worker's words (${size.name})`, async ({ page }) => {
      await open(page, "#/topic/t8");
      const why = "This conversation's project was removed; delete it or start a new chat";
      await fetch(`${MOCK}/fail?request=prompt&message=${encodeURIComponent(why)}`);
      const chat = page.getByRole("main", { name: "Health check" });
      await chat.getByLabel("Message", { exact: true }).fill("Are you there?");
      await chat.getByLabel("Message", { exact: true }).press("Enter");
      const mine = chat.locator(".message--owner", { hasText: "Are you there?" });
      await expect(mine.getByRole("status")).toHaveText(`Not sent: ${why}`);
      // Nothing starts.
      await expect(chat.locator(".working")).toHaveCount(0);
      await shot(page, "refused");
    });

    test(`New agent asks only for a project and what to do (${size.name})`, async ({ page }) => {
      const creates: Record<string, unknown>[] = [];
      page.on("websocket", (ws) =>
        ws.on("framesent", ({ payload }) => {
          try {
            const frame = JSON.parse(String(payload));
            if (frame.type === "agents" && frame.action === "create") creates.push(frame.args);
          } catch {}
        }),
      );
      await open(page);
      await press(page.getByRole("button", { name: "New agent" }).first());
      const screen = page.getByRole("dialog", { name: "New chat" });
      // No provider, model, effort, or type: the project and the message.
      await expect(screen.getByRole("group", { name: "Agent" })).toHaveCount(0);
      for (const gone of ["Provider", "Model", "Effort", "Manager"]) await expect(screen.getByText(gone, { exact: true })).toHaveCount(0);
      await expect(screen.getByRole("textbox", { name: "First message" })).toBeVisible();
      // Its projects, their folders left out, end with a way to make a new one.
      await press(screen.getByRole("button", { name: /^Project: / }));
      await expect(screen.getByRole("option", { name: /^acme-art\.shop/ })).toBeVisible();
      await expect(screen.getByText("~/projects/acme-art.shop")).toHaveCount(0);
      await shot(page, "new-agent-projects");
      await press(screen.getByRole("button", { name: "New project…" }));
      const made = page.getByRole("dialog", { name: "New project" });
      await expect(made.getByRole("textbox", { name: "Project name" })).toBeVisible();
      await press(made.getByRole("button", { name: "Cancel" }));
      await expect(made).toHaveCount(0);
      await press(screen.getByRole("button", { name: /^Project: / }));
      await press(screen.getByRole("option", { name: /^acme-art\.shop/ }));
      await expect(screen.getByRole("listbox", { name: "Projects" })).toHaveCount(0);
      await screen.getByRole("textbox", { name: "First message" }).fill("Tidy the checkout copy");
      await shot(page, "new-agent");
      await press(screen.getByRole("button", { name: "Start in acme-art.shop" }));
      await expect.poll(() => creates[0]).toMatchObject({ project_id: recordId("acme-art.shop"), prompt: "Tidy the checkout copy" });
      expect(creates[0]).not.toHaveProperty("provider");
      expect(creates[0]).not.toHaveProperty("model");
    });

    test(`a running chat shows messages, not tools or thinking; Stop, no Queue (${size.name})`, async ({ page }) => {
      await open(page, "#/topic/t1");
      const chat = page.getByRole("main", { name: "Web client parity" });
      await expect(chat.locator(".message").first()).toBeVisible();
      await expect(chat.locator(".tool-line")).toHaveCount(0);
      // The working line says how long the turn has run.
      await expect(chat.locator(".working__elapsed")).toHaveText(/^(\d+s|\d+m \d+s|\d+h \d+m)$/);
      await expect(chat.locator(".message--thinking, .is-thinking")).toHaveCount(0);
      await expect(chat.locator(".composer").getByRole("button", { name: "Stop" })).toBeVisible();
      await chat.getByRole("textbox").first().fill("And the footer");
      // Typed, the one button is Send, with no Queue in Simple and no hidden menu; Stop is in the chat's menu.
      await expect(chat.locator(".composer").getByRole("button", { name: "Stop" })).toHaveCount(0);
      await expect(chat.getByRole("button", { name: "Queue for after this turn" })).toHaveCount(0);
      await chat.getByRole("button", { name: "Send", exact: true }).click({ button: "right" });
      await expect(page.getByRole("menuitem")).toHaveCount(0);
      await shot(page, "chat-running");
      await press(chat.getByRole("button", { name: "More" }).first());
      const items = await page.getByRole("menuitem").allInnerTexts();
      const labels = items.map((t) => t.split("\n")[0].trim());
      expect(labels).toContain("Search in chat");
      // It works: Stop is there, as in the composer.
      expect(labels).toContain("Stop agent");
      for (const gone of ["Interrupt", "Voice mode", "Usage & Context", "View terminal", "Change picture…", "Keep", "Team model & effort…", "Remove from manager", "Refresh", "Show in-between responses"])
        expect(labels).not.toContain(gone);
      await shot(page, "chat-menu");
    });

    test(`Stop leaves "Interrupted" under the turn, there after a reload too (${size.name})`, async ({ page }) => {
      await open(page, "#/topic/t1");
      const chat = page.getByRole("main", { name: "Web client parity" });
      await press(chat.getByRole("button", { name: "Stop" }));
      const mark = chat.getByRole("status").filter({ hasText: "Interrupted" });
      await expect(mark).toHaveCount(1);
      await page.reload();
      await online(page);
      await expect(page.getByRole("main", { name: "Web client parity" }).getByRole("status").filter({ hasText: "Interrupted" })).toHaveCount(1);
      await shot(page, "interrupted");
    });

    test(`New project is a name, or a Git URL (${size.name})`, async ({ page }) => {
      await open(page, "#/", ["/sharing?on"]);
      await press(page.locator(".sidebar").getByRole("button", { name: "More" }).first());
      await press(page.getByRole("menuitem", { name: "New project" }));
      const sheet = page.locator("dialog[open]").last();
      await expect(sheet.getByRole("textbox", { name: "Name" })).toBeVisible();
      await expect(sheet.getByRole("radio", { name: "Existing folder" })).toHaveCount(0);
      await expect(sheet.getByText("Whose", { exact: true })).toHaveCount(0);
      await shot(page, "new-project");
      await press(sheet.getByRole("button", { name: "Copy from a Git URL instead" }));
      await expect(sheet.getByRole("textbox", { name: /URL/ })).toBeVisible();
    });

    test(`a failed clone says so plainly, its log behind Details (${size.name})`, async ({ page }) => {
      await open(page, "#/", ["/sharing?on", "/sharing/job-fail?step=clone"]);
      await press(page.locator(".sidebar").getByRole("button", { name: "More" }).first());
      await press(page.getByRole("menuitem", { name: "New project" }));
      const sheet = page.locator("dialog[open]").last();
      await press(sheet.getByRole("button", { name: "Copy from a Git URL instead" }));
      await sheet.getByRole("textbox", { name: /URL/ }).fill("https://git.example.com/me/nowhere.git");
      await press(sheet.getByRole("button", { name: "Create" }));
      await expect(sheet.getByText("That repository wasn't found, or you can't reach it.")).toBeVisible({ timeout: 15_000 });
      const log = sheet.locator(".job__error");
      await expect(log).toBeHidden();
      await press(sheet.getByText("Details", { exact: true }));
      await expect(log).toContainText("not found");
      await shot(page, "clone-failed");
    });

    test(`the Sandbox sheet is its state, Start or Stop, and Remove (${size.name})`, async ({ page }) => {
      await open(page, "#/project/groceries", ["/sharing?on"]);
      const main = page.getByRole("main", { name: "groceries" });
      await expect(main.getByRole("link", { name: /Tasks|Schedules/ })).toHaveCount(0);
      await sandboxSheet(page);
      const sheet = page.locator("dialog[open]").last();
      await expect(sheet.getByRole("button", { name: "Remove project" })).toBeVisible();
      await expect(sheet.getByRole("button", { name: /Stop|Start/ }).first()).toBeVisible();
      for (const gone of ["Fetch", "Repository", "Began", "Memory"]) await expect(sheet.getByText(gone, { exact: true })).toHaveCount(0);
      await shot(page, "sandbox");
    });

    test(`Remove project says first what would be lost (${size.name})`, async ({ page }) => {
      await open(page, "#/project/garden", ["/sharing?on"]);
      await sandboxSheet(page);
      const sheet = page.locator("dialog[open]").last();
      await press(sheet.getByRole("button", { name: "Remove project" }));
      const remove = page.getByRole("dialog", { name: /Remove garden/ });
      await expect(remove.getByRole("alert").filter({ hasText: "aren't pushed anywhere and will be lost" }).first()).toBeVisible();
      await expect(remove.getByText("Its folder /home/georgi/projects/garden, which Vendetta made")).toBeVisible();
      await shot(page, "remove-lost");
      await press(remove.getByRole("button", { name: "Cancel" }));
    });

    test(`Update the sandbox asks "Update {name}?" in plain words (${size.name})`, async ({ page }) => {
      await open(page, "#/project/garden", ["/sharing?on"]);
      await sandboxSheet(page);
      const sheet = page.locator("dialog[open]").last();
      await press(sheet.getByRole("button", { name: "Update the sandbox" }));
      const confirm = page.getByRole("dialog", { name: "Update garden?" });
      await expect(confirm).toContainText("It starts again with the new version, keeping its conversations and files.");
      await expect(confirm).not.toContainText(/recreate/i);
      await shot(page, "update-confirm");
      await expect(confirm.getByRole("button", { name: "Update", exact: true })).toBeVisible();
      await press(confirm.getByRole("button", { name: "Cancel" }));
    });

    test(`an Advanced screen by link says so and offers the switch (${size.name})`, async ({ page }) => {
      await open(page, "#/tasks");
      await expect(page.getByText("This is in Advanced mode.")).toBeVisible();
      await press(page.getByRole("button", { name: "Switch to Advanced" }));
      await expect(page.getByText("This is in Advanced mode.")).toHaveCount(0);
    });

    test(`Settings' first switch brings Advanced back, and it holds after a reload (${size.name})`, async ({ page }) => {
      await open(page, "#/settings");
      const toggle = page.getByRole("switch", { name: "Advanced" });
      await expect(toggle).not.toBeChecked();
      await expect(page.getByRole("switch", { name: "Show thinking" })).toHaveCount(0);
      await shot(page, "settings");
      await press(toggle);
      await expect(page.getByRole("switch", { name: "Show thinking" })).toBeVisible();
      await page.reload();
      await expect(page.getByRole("switch", { name: "Advanced" })).toBeChecked();
      await page.goto("/#/");
      await expect(page.locator(".sidebar").getByRole("radio", { name: "History" })).toBeVisible();
      await shot(page, "advanced-home");
    });
  });
}
