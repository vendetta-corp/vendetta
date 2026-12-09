import { online, test } from "./helpers";
// Sandbox projects, shares, and what is shared against the mock's sharing world
// (mock/sharing.ts): this device's person is the admin, Georgi; Ana shares
// "recipes", Boris is unreachable; groceries is shared out to Ana. Only whole
// projects are shared, in full. The Sharing lists, pickers, and project screens
// read the shared fixture (fixtures/kit/people_overview.json, mock/people.ts).
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
/** A folder for the sharing screens' pictures, when set. */
const SHOTS = process.env.PEOPLE_SHOTS;

async function open(page: Page, route = "#/", setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/sharing?on`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

const row = (page: Page, title: string) => page.locator(".sidebar .row", { hasText: title });
const dialog = (page: Page) => page.getByRole("dialog");

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
});

test.describe("a project shared before any agent ran in it", () => {
  test("is on home and in New agent, and an agent starts in it at the sharer's", async ({ page }) => {
    const creates: Record<string, unknown>[] = [];
    page.on("websocket", (ws) => ws.on("framesent", (f) => {
      const frame = JSON.parse(String(f.payload));
      if (frame.type === "agents" && frame.action === "create") creates.push(frame.args);
    }));
    await open(page);
    await expect(row(page, "qa-hello").or(page.locator(".sidebar").getByText("qa-hello")).first()).toBeVisible();
    await page.getByRole("button", { name: "New agent" }).first().click();
    const screen = page.getByRole("dialog", { name: "New chat" });
    await screen.getByRole("button", { name: /^Project: / }).click();
    const option = screen.getByRole("option", { name: /qa-hello/ });
    await expect(option).toContainText("Shared by Ana");
    await option.click();
    await screen.getByRole("textbox", { name: "First message" }).fill("Say hello");
    await screen.getByRole("button", { name: /^Start in qa-hello/ }).click();
    await expect.poll(() => creates[0]).toMatchObject({ project: "qa-hello", group: "g-peer-ana-qa-hello" });
  });
});

test.describe("a project shared with this person", () => {
  test("is one project in the projects view, its exited conversations history alone lists counted there", async ({ page }) => {
    await open(page);
    await page.getByRole("radiogroup", { name: "Layout" }).getByRole("radio", { name: "Projects" }).click();
    const names = page.locator(".sidebar .project-row .row__title");
    await expect(names.filter({ hasText: /^trip · Boris$/ })).toHaveCount(1);
    // History loaded: this person's own recipes, only history knows, stays apart from Ana's.
    await expect(names.filter({ hasText: /^recipes$/ })).toHaveCount(1);
    await expect(names.filter({ hasText: /^recipes · Ana$/ })).toHaveCount(1);
    await expect(names.filter({ hasText: /^trip$/ })).toHaveCount(0);
    const trip = page.locator(".sidebar .project-row").filter({ has: page.locator(".row__title", { hasText: /^trip · Boris$/ }) });
    await expect(trip.locator(".state-counts").first()).toHaveAttribute("aria-label", /1 exited$/);
    // Entered, its exited conversation is there to resume.
    await trip.locator(".row__link").click();
    await expect(page.locator(".sidebar").getByText("Book the hostel")).toBeVisible();
  });
});

test.describe("a sandbox project never finished", () => {
  test("reads not finished, and Finish creating makes its sandbox", async ({ page }) => {
    await open(page, "#/project/half-made");
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await expect(dialog(page).getByText("Not finished")).toBeVisible();
    await expect(dialog(page).getByText("Its sandbox was never finished")).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Start" })).toHaveCount(0);
    await expect(dialog(page).getByRole("button", { name: "Recreate" })).toHaveCount(0);
    await dialog(page).getByRole("button", { name: "Finish creating" }).click();
    await expect(dialog(page).locator(".job.is-done")).toBeVisible({ timeout: 15_000 });
    await expect(dialog(page).getByText("Running")).toBeVisible();
  });

  test("a refused removal says why in its dialog", async ({ page }) => {
    await open(page, "#/project/half-made", ["/fail?request=projects.remove&message=half-made%20is%20busy%20right%20now"]);
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await dialog(page).getByRole("button", { name: "Remove" }).click();
    const remove = page.getByRole("dialog", { name: /Remove half-made/ });
    await expect(remove.locator(".confirm__items li").first()).toBeVisible();
    await remove.getByRole("button", { name: "Remove", exact: true }).click();
    await expect(remove.getByRole("alert")).toHaveText("half-made is busy right now");
  });

  test("Run in a sandbox starts from the project's folder, as people type it", async ({ page }) => {
    await open(page, "#/project/shop");
    await page.getByRole("button", { name: "Run in a sandbox" }).click();
    await expect(dialog(page).getByLabel("Folder")).toHaveValue(/\/shop$/);
    await expect(dialog(page).getByLabel("Folder")).not.toHaveValue("shop");
  });
});

test.describe("sandbox projects", () => {
  test("the sandbox panel offers what its state allows, as on iOS: Stop and Update Vendetta inside while running, Start and Fetch branches once stopped", async ({ page }) => {
    await open(page, "#/project/groceries");
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await expect(dialog(page).getByText("Running")).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Stop" })).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Start" })).toHaveCount(0);
    await expect(dialog(page).getByRole("button", { name: "Fetch branches" })).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Update Vendetta inside" })).toBeVisible();
    await dialog(page).getByRole("button", { name: "Close" }).click();
    await open(page, "#/project/garden");
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await expect(dialog(page).getByRole("button", { name: "Start" })).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Stop" })).toHaveCount(0);
    await expect(dialog(page).getByRole("button", { name: "Fetch branches" })).toBeVisible();
  });

  test("a sandbox project's panel stops and starts it", async ({ page }) => {
    await open(page, "#/project/groceries");
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await expect(dialog(page).getByText("Running")).toBeVisible();
    await dialog(page).getByRole("button", { name: "Stop" }).click();
    await expect(dialog(page).getByText("Stopped", { exact: true })).toBeVisible();
    await dialog(page).getByRole("button", { name: "Start" }).click();
    await expect(dialog(page).getByText("Running")).toBeVisible();
  });

  test("recreating a running sandbox asks first, then stops and recreates it", async ({ page }) => {
    await open(page, "#/project/groceries");
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await dialog(page).getByRole("button", { name: "Recreate" }).click();
    const confirm = page.getByRole("dialog", { name: "Recreate groceries?" });
    await expect(confirm.getByText("It stops first, so its agents end.")).toBeVisible();
    await confirm.getByRole("button", { name: "Stop and recreate" }).click();
    await expect(page.locator(".job.is-done")).toBeVisible({ timeout: 15_000 });
    await expect(page.getByText(/pass --stop|stop it first/)).toHaveCount(0);
  });

  test("a sandbox being updated reads Updating and offers nothing until it runs again", async ({ page }) => {
    await open(page, "#/project/garden", ["/sharing/updating?name=garden&state=updating"]);
    await page.getByRole("button", { name: "Sandbox…" }).click();
    const state = dialog(page).locator(".facts dd").first();
    await expect(state).toHaveText("Updating");
    await expect(dialog(page).getByText("Its sandbox is being made again.")).toBeVisible();
    await expect(dialog(page).getByText("It moves to the new image; its volumes and clone stay. Its conversations resume once it runs.")).toBeVisible();
    for (const name of ["Start", "Stop", "Recreate", "Fetch branches", "Update Vendetta inside", "Finish creating", "Remove"]) await expect(dialog(page).getByRole("button", { name, exact: true })).toHaveCount(0);
    await expect(dialog(page).getByText("Not finished")).toHaveCount(0);
    await expect(dialog(page).getByText(/recreate the sandbox to run its new image/)).toHaveCount(0);
    expect((await fetch(`${MOCK}/sharing/updating?name=garden&state=running`)).ok).toBe(true);
    await expect(state).toHaveText("Running", { timeout: 10_000 });
    await expect(dialog(page).getByRole("button", { name: "Stop", exact: true })).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Remove", exact: true })).toBeVisible();
  });

  test("recreating reads Updating while its job runs, never Not finished", async ({ page }) => {
    await open(page, "#/project/garden");
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await dialog(page).getByRole("button", { name: "Recreate" }).click();
    await page.getByRole("dialog", { name: "Recreate garden?" }).getByRole("button", { name: "Recreate" }).click();
    const state = page.locator(".sandbox-panel .facts dd").first();
    await expect(state).toHaveText("Updating");
    await expect(page.locator(".sandbox-panel").getByRole("button", { name: "Start", exact: true })).toHaveCount(0);
    await expect(page.locator(".sandbox-panel .job.is-done")).toBeVisible({ timeout: 15_000 });
    await expect(state).toHaveText("Running", { timeout: 10_000 });
    await expect(page.locator(".sandbox-panel").getByText("Not finished")).toHaveCount(0);
  });

  test("the sheet says which host a sandbox runs on, and this host for one here once hosts are set up", async ({ page }) => {
    await open(page, "#/project/garden");
    await page.getByRole("button", { name: "Sandbox…" }).click();
    const runsOn = dialog(page).locator(".facts div", { hasText: "Runs on" });
    await expect(runsOn.locator("dd")).toHaveText("lab");
    await dialog(page).getByRole("button", { name: "Close" }).click();
    await open(page, "#/project/groceries");
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await expect(dialog(page).getByText("Running")).toBeVisible();
    await expect(dialog(page).locator(".facts div", { hasText: "Runs on" }).locator("dd")).toHaveText("This host");
  });

  test("a new project runs on this host unless another host is picked, and a person's has none", async ({ page }) => {
    const creates: Record<string, unknown>[] = [];
    page.on("websocket", (ws) => ws.on("framesent", (f) => {
      const frame = JSON.parse(String(f.payload));
      if (frame.type === "projects" && frame.action === "create") creates.push(frame.args);
    }));
    await open(page);
    await page.locator(".sidebar__head").getByRole("button", { name: "More" }).click();
    await page.getByRole("menuitem", { name: "New project" }).click();
    const runsOn = dialog(page).getByLabel("Runs on");
    await expect(runsOn.locator("option")).toHaveText(["This host", "lab", "studio"]);
    await expect(runsOn).toHaveValue("");
    // Another person's project runs on this host: no hosts to pick.
    await dialog(page).getByLabel("Whose project").selectOption("ana");
    await expect(dialog(page).getByLabel("Runs on")).toHaveCount(0);
    await dialog(page).getByLabel("Whose project").selectOption("");
    await runsOn.selectOption("lab");
    await expect(dialog(page).getByText("Its sandbox runs on the host lab, over SSH.")).toBeVisible();
    await dialog(page).getByLabel("Project name").fill("bench");
    await dialog(page).getByRole("button", { name: "Create" }).click();
    await expect(dialog(page).locator(".job.is-done")).toBeVisible({ timeout: 15_000 });
    expect(creates).toEqual([{ from: { new: "bench" }, host: "lab" }]);
    await dialog(page).getByRole("button", { name: "Done" }).click();
    // Its sheet says so, once its sandbox runs.
    await page.evaluate(() => (location.hash = "#/project/bench"));
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await expect(dialog(page).locator(".facts div", { hasText: "Runs on" }).locator("dd")).toHaveText("lab");
  });

  test("removing a project Vendetta made takes its folder, and says first what would be lost", async ({ page }) => {
    await open(page, "#/project/garden");
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await expect(dialog(page).getByText("watering-v2")).toBeVisible();
    await dialog(page).getByRole("button", { name: "Remove" }).click();
    const remove = page.getByRole("dialog", { name: /Remove garden/ });
    await expect(remove.getByText("Its folder /home/georgi/projects/garden, which Vendetta made")).toBeVisible();
    // Nothing to choose about a folder Vendetta made.
    await expect(remove.getByRole("switch")).toHaveCount(0);
    await expect(remove.getByRole("alert").filter({ hasText: "2 changes and 1 commit in /home/georgi/projects/garden aren't pushed anywhere and will be lost" })).toBeVisible();
    await expect(remove.getByRole("alert").filter({ hasText: "watering-v2" })).toBeVisible();
    await expect(remove.getByRole("button", { name: "Remove and lose it" })).toBeEnabled();
  });

  test("removing a project in a folder the person brought keeps it unless they say so", async ({ page }) => {
    await open(page, "#/project/groceries");
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await dialog(page).getByRole("button", { name: "Remove" }).click();
    const remove = page.getByRole("dialog", { name: /Remove groceries/ });
    await expect(remove.getByText("Your folder /home/georgi/projects/groceries stays")).toBeVisible();
    const keep = remove.getByRole("switch", { name: "Also delete ~/projects/groceries" });
    await expect(keep).toHaveAttribute("aria-checked", "false");
    // Its words toggle it, as the switch does; the plan follows.
    await remove.getByText("Also delete ~/projects/groceries", { exact: true }).click();
    await expect(keep).toHaveAttribute("aria-checked", "true");
    await expect(remove.getByText("Your folder /home/georgi/projects/groceries, as you asked")).toBeVisible();
  });

  test("removing a sandbox lists its conversations, the running one as stopping, and deletes them with their chats", async ({ page }) => {
    await open(page, "#/project/groceries");
    await expect(row(page, "Pantry sync")).toBeVisible();
    await page.getByRole("button", { name: "Sandbox…" }).click();
    await dialog(page).getByRole("button", { name: "Remove" }).click();
    const remove = page.getByRole("dialog", { name: /Remove groceries/ });
    await expect(remove.locator(".confirm__items li", { hasText: "Its conversation Pantry sync, which runs: it stops" })).toBeVisible();
    await remove.getByRole("button", { name: "Remove", exact: true }).click();
    // Once done, nothing of it stays open.
    await expect(page.locator("dialog[open]")).toHaveCount(0, { timeout: 15_000 });
    // Nothing dead is left listed: its chat went with the sandbox.
    await expect(row(page, "Pantry sync")).toHaveCount(0);
  });

  test("a host project offers Run in a sandbox; a folder that is not git asks first", async ({ page }) => {
    await open(page, "#/project/vendetta");
    await expect(page.getByRole("button", { name: "Share" })).toHaveCount(0);
    await page.getByRole("button", { name: "Run in a sandbox" }).click();
    await dialog(page).getByLabel("Folder").fill("/home/georgi/projects/plain-notes");
    await dialog(page).getByRole("button", { name: "Run in a sandbox" }).click();
    await expect(dialog(page).getByText("is not a git repository")).toBeVisible();
    await dialog(page).getByRole("button", { name: "Make it a git repository" }).click();
    await expect(dialog(page).locator(".job")).toBeVisible();
    await expect(dialog(page).locator(".job.is-done")).toBeVisible({ timeout: 15_000 });
  });

  test("a new sandbox project's failing step shows its output, and Retry runs it again", async ({ page }) => {
    await open(page, "#/", ["/sharing/job-fail?step=image"]);
    await page.locator(".sidebar__head").getByRole("button", { name: "More" }).click();
    await page.getByRole("menuitem", { name: "New project" }).click();
    await dialog(page).getByRole("radio", { name: "Clone URL" }).click();
    await dialog(page).getByLabel("Repository URL").fill("https://git.example.com/me/shop.git");
    await expect(dialog(page).getByText("Makes ~/projects/shop")).toBeVisible();
    await dialog(page).getByRole("button", { name: "Create" }).click();
    await expect(dialog(page).locator(".job__step.is-failed")).toContainText("Build the image", { timeout: 15_000 });
    await expect(dialog(page).locator(".job__error")).toContainText("no space left");
    await dialog(page).getByRole("button", { name: "Retry" }).click();
    await expect(dialog(page).locator(".job.is-done")).toBeVisible({ timeout: 15_000 });
  });

  test("a name that is taken once folded is refused in the dialog, saying what it became", async ({ page }) => {
    await open(page);
    await page.locator(".sidebar__head").getByRole("button", { name: "More" }).click();
    await page.getByRole("menuitem", { name: "New project" }).click();
    await dialog(page).getByLabel("Project name").fill("Groceries");
    await expect(dialog(page).getByText("Makes ~/projects/groceries")).toBeVisible();
    await dialog(page).getByRole("button", { name: "Create" }).click();
    await expect(dialog(page).getByRole("alert")).toHaveText("“Groceries” becomes groceries, which is already a sandbox project");
    await expect(dialog(page).locator(".job")).toHaveCount(0);
    // Changing the name clears it.
    await dialog(page).getByLabel("Project name").fill("Groceries 2");
    await expect(dialog(page).getByRole("alert")).toHaveCount(0);
  });

  test("the admin picks whose new project it is", async ({ page }) => {
    await open(page);
    await page.locator(".sidebar__head").getByRole("button", { name: "More" }).click();
    await page.getByRole("menuitem", { name: "New project" }).click();
    const whose = dialog(page).getByLabel("Whose project");
    await expect(whose.locator("option")).toHaveText(["Georgi (you)", "Ana", "Boris", "Cleo"]);
  });
});

test.describe("shares", () => {
  test("a chat in a shared project says who has the project, and its Share picks a person", async ({ page }) => {
    await open(page, "#/topic/t9");
    await expect(page.locator(".chat__head").getByText("Shared with Ana")).toBeVisible();
    await page.locator(".chat__head").getByRole("button", { name: "Share project" }).click();
    await expect(dialog(page).getByRole("heading", { name: "Share groceries" })).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: /Boris/ })).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Sharing for groceries" })).toBeVisible();
  });

  test("a host chat has no Share", async ({ page }) => {
    await open(page, "#/topic/t4");
    await expect(page.locator(".chat__head").getByRole("button", { name: "Share project" })).toHaveCount(0);
  });

  test("a person's prompt in a given chat is a card with their name", async ({ page }) => {
    await open(page, "#/topic/t9");
    await fetch(`${MOCK}/sharing/prompt?topic=t9&text=${encodeURIComponent("Add rice too.")}`);
    const card = page.locator(".chat__column .bubble--origin", { hasText: "Add rice too." });
    await expect(card).toContainText("From");
    await expect(card).toContainText("Ana");
  });

  test("a received project is its own group with its sharer; its chats take prompts and new agents", async ({ page }) => {
    await open(page, "#/topic/ts1");
    await expect(page.locator(".sidebar").getByText("recipes · Ana")).toBeVisible();
    const head = page.locator(".chat__head");
    await expect(head.getByText("Shared by Ana")).toBeVisible();
    await expect(head.getByText(/Collaborator|Viewer/)).toHaveCount(0);
    await expect(page.locator(".chat__column .bubble--origin").first()).toContainText("Ana");
    await expect(page.getByLabel("Message", { exact: true })).toBeVisible();
    // Stopping, deleting, and renaming stay the sharer's.
    await head.getByRole("button", { name: "More" }).click();
    await expect(page.getByRole("menuitem", { name: "Stop agent" })).toHaveCount(0);
    await expect(page.getByRole("menuitem", { name: /Delete/ })).toHaveCount(0);
    await expect(page.getByRole("menuitem", { name: "Rename" })).toHaveCount(0);
    await expect(page.getByRole("menuitem", { name: "Interrupt" })).toBeVisible();
    await page.keyboard.press("Escape");
    await page.goto("/#/project/" + encodeURIComponent("recipes · Ana"));
    await page.getByRole("main").getByRole("button", { name: "New agent" }).click();
    await expect.poll(async () => (await (await fetch(`${MOCK}/launches`)).json()).at(-1)?.group).toBe("g-peer-ana-recipes");
  });

  test("an unreachable sharer's chats take no input and say why", async ({ page }) => {
    await open(page, "#/topic/ts1", ["/sharing/peer?name=ana&state=unreachable"]);
    await expect(page.getByText("Ana's Vendetta is not reachable. What shows is the last it sent.")).toBeVisible();
    await expect(page.getByLabel("Message", { exact: true })).toHaveCount(0);
    await fetch(`${MOCK}/sharing/peer?name=ana&state=linked`);
    await expect(page.getByLabel("Message", { exact: true })).toBeVisible();
  });

  test("a shared chat's approvals stay the sharer's while its questions are answered here", async ({ page }) => {
    await open(page, "#/topic/ts2", ["/command-approval?topic=ts2", "/ask?topic=ts2"]);
    const chat = page.locator(".chat__column");
    const approval = chat.getByTestId("approval-card");
    const question = chat.getByRole("region", { name: "Question" });
    await expect(approval.locator(".approval-card__title")).toHaveText("Deploy to staging");
    await expect(approval.getByRole("button")).toHaveCount(0);
    await expect(question.getByRole("radio", { name: /Staging/ })).toBeEnabled();
    await expect(question.locator(".question__actions").getByRole("button").first()).toBeVisible();
    // While the sharer is out of reach, the question takes no answer from here either.
    await fetch(`${MOCK}/sharing/peer?name=ana&state=unreachable`);
    await expect(question.getByRole("radio", { name: /Staging/ })).toBeDisabled();
    await expect(question.locator(".question__actions")).toHaveCount(0);
    await fetch(`${MOCK}/sharing/peer?name=ana&state=linked`);
  });

  test("New agent and + on a shared project start at the sharer's, and are gone while they are out of reach", async ({ page }) => {
    await open(page, "#/project/" + encodeURIComponent("recipes · Ana"));
    const plus = page.locator(".sidebar").getByRole("button", { name: "Start an agent in recipes · Ana" });
    const shortcut = page.getByRole("main").getByRole("button", { name: "New agent" });
    await expect(plus).toBeVisible();
    await expect(shortcut).toBeVisible();
    await fetch(`${MOCK}/sharing/peer?name=ana&state=unreachable`);
    await expect(plus).toHaveCount(0);
    await expect(shortcut).toHaveCount(0);
    await page.locator(".sidebar .project", { hasText: "recipes · Ana" }).getByRole("button", { name: "Actions for recipes · Ana" }).click();
    await expect(page.getByRole("menuitem", { name: "New agent here" })).toHaveCount(0);
    await page.keyboard.press("Escape");
    await fetch(`${MOCK}/sharing/peer?name=ana&state=linked`);
    await plus.click();
    await expect.poll(async () => (await (await fetch(`${MOCK}/launches`)).json()).at(-1)?.group).toBe("g-peer-ana-recipes");
  });

  test("a revoked share's chats go, with a toast", async ({ page }) => {
    await open(page, "#/topic/ts1");
    // The shares list is in once the chat offers Leave: what goes is told against it.
    await expect(page.locator(".chat__head").getByRole("button", { name: "Leave Ana’s project" })).toBeVisible();
    await fetch(`${MOCK}/sharing/revoke?id=r-ana-recipes`);
    await expect(page.getByText("Ana stopped sharing recipes with you.")).toBeVisible();
    await expect(row(page, "Meal plan")).toHaveCount(0);
    await expect(page.locator(".sidebar").getByText("recipes · Ana")).toHaveCount(0);
  });

  test("leaving a received share removes it, with no toast that it was stopped", async ({ page }) => {
    await open(page, "#/topic/ts1");
    await page.locator(".chat__head").getByRole("button", { name: "Leave Ana’s project" }).click();
    const ask = page.locator(".dialog--confirm");
    await expect(ask.getByRole("heading", { name: "Leave recipes?" })).toBeVisible();
    await expect(ask.getByText("Its chats go from your devices. Ana can share it again.")).toBeVisible();
    // Nothing goes until it is confirmed.
    await expect(row(page, "Meal plan").first()).toBeVisible();
    await ask.getByRole("button", { name: "Leave" }).click();
    await expect(row(page, "Meal plan")).toHaveCount(0);
    await expect(page.getByText("Left Ana’s recipes")).toBeVisible();
    await page.waitForTimeout(2000);
    await expect(page.getByText(/stopped sharing/)).toHaveCount(0);
  });

  test("a revoked project is said once, by the app itself", async ({ page }) => {
    const toasts: string[] = [];
    await open(page, "#/topic/ts1");
    await page.exposeFunction("sawToast", (text: string) => toasts.push(text));
    await page.evaluate(() => {
      new MutationObserver(() => {
        for (const el of document.querySelectorAll(".toast")) {
          const text = el.textContent ?? "";
          if (text && (el as HTMLElement).dataset.seen !== text) {
            (el as HTMLElement).dataset.seen = text;
            (window as unknown as { sawToast: (t: string) => void }).sawToast(text);
          }
        }
      }).observe(document.body, { subtree: true, childList: true, characterData: true });
    });
    // The shares list is in once the chat offers Leave: what goes is told against it.
    await expect(page.locator(".chat__head").getByRole("button", { name: "Leave Ana’s project" })).toBeVisible();
    await fetch(`${MOCK}/sharing/revoke?id=r-ana-recipes`);
    await expect(page.getByText("Ana stopped sharing recipes with you.")).toBeVisible();
    await page.waitForTimeout(2500);
    expect(toasts.filter((t) => t.includes("stopped sharing"))).toEqual(["Ana stopped sharing recipes with you."]);
  });

  test("the overview shows a shared agent's card, which opens its chat", async ({ page }) => {
    await open(page, "#/p/dashboard/overview");
    const agent = page.getByRole("main", { name: "Overview" }).getByRole("group", { name: "Shopping list", exact: true }).first();
    await expect(agent).toBeVisible();
    await agent.locator(".dash-card__title").click();
    await expect(page).toHaveURL(/#\/topic\//);
  });
});

test.describe("sharing lists", () => {
  const sentFrames = (page: Page) => {
    const sent: Record<string, any>[] = [];
    page.on("websocket", (ws) => ws.on("framesent", (f) => typeof f.payload === "string" && sent.push(JSON.parse(f.payload))));
    return sent;
  };
  const sharing = (page: Page) => page.getByRole("region", { name: "Sharing" });

  test("a switch shares at once with sharing set; Everyone's shows on everywhere and says so", async ({ page }) => {
    const sent = sentFrames(page);
    await open(page, "#/people/ana");
    const claude = sharing(page).getByRole("switch", { name: "Claude" });
    await claude.click();
    await expect(claude).not.toBeChecked();
    expect(sent.find((f) => f.type === "sharing" && f.action === "set")?.args).toEqual({ to: "person:ana", what: "claude@own", on: false });
    await expect(page.getByRole("navigation", { name: "People" }).getByRole("button", { name: /^Ana/ })).toContainText("Git · Voice · humanizer · 3 more");
    // On for everyone: Boris's Claude stays on, dimmed, and is turned off where it was set.
    await page.goto("/#/people/everyone");
    await sharing(page).getByRole("switch", { name: "Voice" }).click();
    await page.goto("/#/people/boris");
    await expect(sharing(page).getByRole("switch", { name: "Voice" })).toBeChecked();
    await sharing(page).getByRole("switch", { name: "Voice" }).click();
    const voice = sharing(page).locator(".q-grow", { hasText: "Voice" });
    await expect(voice.getByText("From Everyone")).toBeVisible();
    await expect(sharing(page).getByRole("switch", { name: "Voice" })).toBeDisabled();
  });

  test("Claude on a person whose project runs applies when it restarts", async ({ page }) => {
    await open(page, "#/people/boris");
    const claude = sharing(page).getByRole("switch", { name: "Claude" });
    await claude.click();
    await claude.click();
    await expect(sharing(page).locator(".q-grow", { hasText: "Claude" }).getByText("Applies when shop restarts")).toBeVisible();
  });

  test("the skills picker: search, tick, Everyone's ticked and marked, a refusal and a clash said", async ({ page }) => {
    const sent = sentFrames(page);
    await open(page, "#/people/ana");
    await sharing(page).getByRole("button", { name: /^Skills/ }).click();
    const picker = dialog(page);
    await expect(picker.getByRole("heading", { name: "Skills for Ana" })).toBeVisible();
    await expect(picker.getByRole("checkbox", { name: "humanizer" })).toBeChecked();
    const plans = picker.getByRole("checkbox", { name: "writing-plans" });
    await expect(plans).toBeChecked();
    await expect(plans).toBeDisabled();
    await expect(picker.locator(".picker-row", { hasText: "writing-plans" }).getByText("Everyone")).toBeVisible();
    await expect(picker.getByRole("checkbox", { name: "proton-pass" })).toBeDisabled();
    await expect(picker.getByText("proton-pass/session.key is named like a credential or a database")).toBeVisible();
    await expect(picker.getByText("Ana has one of the same name; it wins")).toBeVisible();
    await picker.getByLabel("Search skills").fill("refero");
    await expect(picker.locator(".picker-row")).toHaveCount(1);
    await picker.getByText("refero-design").click();
    await expect(picker.getByRole("checkbox", { name: "refero-design" })).toBeChecked();
    expect(sent.find((f) => f.type === "sharing" && f.action === "set")?.args).toEqual({ to: "person:ana", what: "skill:refero-design", on: true });
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/picker-skills.png` });
    await picker.getByRole("button", { name: "Done" }).click();
    await expect(sharing(page).getByRole("button", { name: "Skills: 3" })).toBeVisible();
  });

  test("Check all and Uncheck all act only on the searched skills that can change here", async ({ page }) => {
    const sent = sentFrames(page);
    await open(page, "#/people/ana");
    await sharing(page).getByRole("button", { name: /^Skills/ }).click();
    const picker = dialog(page);
    await picker.getByLabel("Search skills").fill("refero");
    await picker.getByRole("button", { name: "Check all", exact: true }).click();
    await expect(picker.getByRole("checkbox", { name: "refero-design" })).toBeChecked();
    const sets = () => sent.filter((f) => f.type === "sharing" && f.action === "set").map((f) => f.args);
    expect(sets()).toEqual([{ to: "person:ana", what: "skill:refero-design", on: true }]);
    await picker.getByLabel("Search skills").fill("");
    await picker.getByRole("button", { name: "Uncheck all", exact: true }).click();
    await expect(picker.getByRole("checkbox", { name: "humanizer" })).not.toBeChecked();
    await expect(picker.getByRole("checkbox", { name: "writing-plans" })).toBeChecked();
    expect(sets().filter((a) => !a.on).map((a) => a.what).sort()).toEqual(["skill:humanizer", "skill:refero-design"]);
  });

  test("a refused share says why and stays off", async ({ page }) => {
    await open(page, "#/people/cleo");
    await sharing(page).getByRole("button", { name: /^MCP servers/ }).click();
    const brave = dialog(page).getByRole("checkbox", { name: "brave" });
    await dialog(page).getByText("brave").click();
    await expect(page.getByText(/sharing_busy/)).toBeVisible();
    await expect(brave).not.toBeChecked();
  });

  test("the passwords picker: whole vaults, the single items shared, and a search for one more", async ({ page }) => {
    await open(page, "#/people/ana");
    await sharing(page).getByRole("button", { name: /^Passwords/ }).click();
    const picker = dialog(page);
    await expect(picker.getByRole("checkbox", { name: "Team" })).toBeChecked();
    await expect(picker.getByRole("checkbox", { name: "Personal" })).not.toBeChecked();
    await expect(picker.locator(".picker-row", { hasText: "Personal" })).toContainText("208 items");
    await expect(picker.getByRole("checkbox", { name: "GitHub PAT" })).toBeChecked();
    await expect(picker.getByText("Agents ask when they need one; Ana approves each read.", { exact: false })).toBeVisible();
    await picker.getByLabel("Search items").fill("npm");
    await picker.getByText("npm token").click();
    await expect(picker.getByRole("checkbox", { name: "npm token" })).toBeChecked();
    await picker.getByLabel("Search items").fill("");
    await expect(picker.getByRole("checkbox", { name: "npm token" })).toBeChecked();
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/picker-passwords.png` });
  });
});

test.describe("project sharing", () => {
  test("my project: who has it with Stop sharing, Share with someone, and its own Sharing list", async ({ page }) => {
    await open(page, "#/people/ana");
    await page.locator(".person-projects").getByRole("button", { name: /vendetta/ }).click();
    await expect(page).toHaveURL(/#\/project\/vendetta\/sharing$/);
    const screen = page.getByRole("article", { name: "vendetta sharing" });
    await expect(screen.getByText("Claude and Git are your own login.", { exact: false })).toBeVisible();
    // Claude and Git are mine; Codex and Antigravity are grants of their own (#341).
    await expect(screen.getByRole("switch")).toHaveCount(2);
    await expect(screen.getByRole("switch", { name: "Codex" })).not.toBeChecked();
    await expect(screen.getByRole("switch", { name: "Antigravity" })).not.toBeChecked();
    await expect(screen.getByRole("button", { name: "MCP servers: 1" })).toContainText("gateway");
    await expect(screen.getByRole("button", { name: "Skills: 1" })).toContainText("1 from Everyone");
    await screen.getByRole("button", { name: "Share with someone" }).click();
    await dialog(page).getByRole("button", { name: /Boris/ }).click();
    await expect(page.getByText("Shared vendetta with Boris")).toBeVisible();
    await expect(screen.locator(".q-grow", { hasText: "Boris" })).toBeVisible();
    await screen.locator(".q-grow", { hasText: "Ana" }).getByRole("button", { name: "Stop sharing" }).click();
    await page.locator(".dialog--confirm").getByRole("button", { name: "Remove" }).click();
    await expect(screen.locator(".q-grow", { hasText: "Ana" })).toHaveCount(0);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/project-mine.png` });
  });

  test("their project: what comes from them dimmed, extras for it alone, and Leave", async ({ page }) => {
    await open(page, "#/people/ana/pinebox");
    const screen = page.getByRole("article", { name: "pinebox sharing" });
    await expect(screen.locator(".people-chips .q-chip.is-dim")).toHaveText(["Git", "humanizer", "writing-plans", "Team", "GitHub PAT"]);
    await expect(screen.getByRole("button", { name: "MCP servers: 1" })).toContainText("gateway");
    await screen.getByRole("button", { name: "Add Codex, Antigravity, Skills, or Passwords" }).click();
    await dialog(page).getByRole("button", { name: "Passwords" }).click();
    await expect(dialog(page).getByRole("heading", { name: "Passwords for pinebox" })).toBeVisible();
    await expect(dialog(page).getByRole("checkbox", { name: "Team" })).toBeDisabled();
    await dialog(page).locator(".picker-row", { hasText: "31 items" }).click();
    await expect(dialog(page).getByRole("checkbox", { name: "Agents" })).toBeChecked();
    await dialog(page).getByRole("button", { name: "Done" }).click();
    await expect(screen.getByRole("button", { name: "Passwords: 1" })).toContainText("Agents");
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/project-theirs.png` });
    await screen.getByRole("button", { name: "Leave pinebox" }).click();
    await page.locator(".dialog--confirm").getByRole("button", { name: "Leave" }).click();
    await expect(screen.getByRole("button", { name: "Leave pinebox" })).toHaveCount(0);
  });

  test("sharing a project from a person: a host project moves into a sandbox first", async ({ page }) => {
    await open(page, "#/people/boris");
    await page.getByRole("button", { name: "Share a project with Boris" }).click();
    await expect(dialog(page).getByRole("button", { name: /xdealer/ })).toContainText("Only you");
    await dialog(page).getByRole("button", { name: /dotfiles/ }).click();
    await expect(dialog(page).getByRole("heading", { name: "Run dotfiles in a sandbox" })).toBeVisible();
  });
});
