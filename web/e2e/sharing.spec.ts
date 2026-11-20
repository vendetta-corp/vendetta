// People, container projects, and shares against the mock's sharing world
// (mock/sharing.ts): this device's person is the admin, Georgi; Ana shares
// "recipes", Boris is unreachable;
// groceries is shared out to Ana. Only whole projects are shared, in full.
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
/** A folder for the People screen's pictures, when set. */
const SHOTS = process.env.PEOPLE_SHOTS;

async function open(page: Page, route = "#/", setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/sharing?on`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  // A fresh load fetches every module from the dev server and connects: give it time on a busy machine.
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
}

const row = (page: Page, title: string) => page.locator(".sidebar .row", { hasText: title });
const dialog = (page: Page) => page.getByRole("dialog");

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
});

test.describe("people", () => {
  test("the admin's Settings opens People: each person's state, version, and projects", async ({ page }) => {
    await open(page, "#/settings");
    await expect(page.getByRole("region", { name: "Claude login" })).toBeVisible();
    await page.locator(".setting", { hasText: "People" }).getByRole("button", { name: "Open" }).click();
    const ana = page.getByRole("region", { name: "Ana" });
    // As iOS words it: up or down, then current or behind.
    await expect(ana.getByText("Up · Current")).toBeVisible();
    await expect(ana.getByRole("button", { name: "recipes machine" })).toBeVisible();
    const boris = page.getByRole("region", { name: "Boris" });
    await expect(boris.getByText(/^Worker down · Update available/)).toBeVisible();
    // A tailnet name still waiting for approval says so, with the one step it needs.
    await expect(ana.getByText("Waiting for approval.")).toBeVisible();
    await expect(ana.getByText(/First define svc:vendetta-ana at https:\/\/login\.tailscale\.com\/admin\/services/)).toBeVisible();
    await expect(boris.getByText("Waiting for approval.")).toHaveCount(0);
    await ana.getByText("Policy snippet for every name").click();
    await expect(ana.locator("pre")).toContainText('"svc:vendetta-ana": ["tag:server"]');
    await expect(ana.locator("pre")).toContainText('"ip": ["tcp:443"]');
    // A person's project opens its machine panel, never their chats.
    await ana.getByRole("button", { name: "recipes machine" }).click();
    await expect(dialog(page).getByText("Ana’s recipes")).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Stop" })).toBeVisible();
  });

  test("adds a person, shows each step, then the code, QR, and address to hand over", async ({ page }) => {
    await open(page, "#/people");
    await page.getByRole("button", { name: "Add person" }).click();
    // Capitals become lowercase as they are typed; a leading digit is refused.
    await dialog(page).getByLabel("Name", { exact: true }).fill("Cara");
    await expect(dialog(page).getByLabel("Name", { exact: true })).toHaveValue("cara");
    await dialog(page).getByLabel("Name", { exact: true }).fill("1cara");
    await expect(dialog(page).getByText("starting with a letter")).toBeVisible();
    await dialog(page).getByLabel("Name", { exact: true }).fill("cara");
    await dialog(page).getByLabel("Display name", { exact: true }).fill("Cara");
    await dialog(page).getByRole("button", { name: "Add", exact: true }).click();
    // As the worker's: no instance (the admin's own machine) and no step until the first.
    await expect(dialog(page).getByLabel("Starting: running")).toBeVisible();
    await expect(dialog(page).locator(".job__step").first()).toBeVisible();
    await expect(dialog(page).getByText("Pairing code for Cara")).toBeVisible({ timeout: 30_000 });
    await expect(dialog(page).getByRole("img", { name: "Pairing QR code" })).toBeVisible();
    await expect(dialog(page).getByText("needs access to this tailnet")).toBeVisible();
    await dialog(page).getByRole("button", { name: "Done" }).click();
    await expect(page.getByRole("region", { name: "Cara" })).toBeVisible();
  });

  test("adding a person whose Vendetta is slow to link offers a new code, never a refusal", async ({ page }) => {
    await open(page, "#/people");
    await page.getByRole("button", { name: "Add person" }).click();
    await dialog(page).getByLabel("Name", { exact: true }).fill("slowstart");
    await dialog(page).getByRole("button", { name: "Add", exact: true }).click();
    await expect(dialog(page).getByText("Vendetta is still starting")).toBeVisible({ timeout: 15_000 });
    await expect(page.getByText("cannot be reached")).toHaveCount(0);
    await dialog(page).getByRole("button", { name: "New pairing code" }).click();
    await expect(dialog(page).getByText("Pairing code for Slowstart")).toBeVisible();
  });

  test("removing a person shows the plan and needs their name typed", async ({ page }) => {
    await open(page, "#/people");
    await page.getByRole("region", { name: "Ana" }).getByRole("button", { name: "Remove" }).click();
    // The worker's plan says what goes, once.
    await expect(dialog(page).getByText("Ana's folder goes")).toHaveCount(1);
    const remove = dialog(page).getByRole("button", { name: "Remove Ana" });
    await expect(remove).toBeDisabled();
    await dialog(page).getByLabel("Type ana to confirm").fill("ana");
    await remove.click();
    await expect(dialog(page).locator(".job")).toBeVisible();
    // Once done its title says so, no longer asking.
    await expect(page.getByRole("dialog", { name: "Ana was removed" })).toBeVisible({ timeout: 15_000 });
    await dialog(page).getByRole("button", { name: "Done" }).click();
    await expect(page.getByRole("region", { name: "Ana" })).toHaveCount(0, { timeout: 15_000 });
  });

  test("what a person takes from the admin is the worker's page in their card: Services off runs its titled job, busy until it ends", async ({ page }) => {
    await open(page, "#/people");
    const takes = page.getByRole("group", { name: "Takes from you: Ana" });
    const services = takes.getByRole("switch", { name: "Services" });
    await expect(takes.getByText("Takes from you", { exact: true })).toBeVisible();
    await expect(takes.getByRole("switch", { name: "Claude" })).toBeChecked();
    await expect(services).toBeChecked();
    // The admin has no git hosts: the switch shows, and says so.
    await expect(takes.getByRole("listitem", { name: "Git" }).getByText("Not set up on your side")).toBeVisible();
    await expect(takes.getByText("Your shared services, such as transcription and narration")).toBeVisible();
    // Their own providers, as the worker words them.
    await expect(takes.getByText("Acme Code: connected as ana-cooks")).toBeVisible();
    await expect(takes.getByText("Lab: unavailable")).toBeVisible();
    // Boris was turned off, his side not updated yet.
    const boris = page.getByRole("group", { name: "Takes from you: Boris" });
    await expect(boris.getByRole("switch", { name: "Services" })).not.toBeChecked();
    await expect(boris.getByRole("listitem", { name: "Services" }).getByText("Pending update")).toBeVisible();
    // Their own machines take nothing here: no group in that card.
    await expect(page.getByRole("group", { name: "Takes from you: your container projects" })).toHaveCount(0);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/people-advanced.png`, fullPage: true });
    await services.click();
    // Its job shows under In progress with the worker's title.
    const progress = page.getByRole("region", { name: "In progress" });
    await expect(progress.getByText("Turning Services off for Ana")).toBeVisible();
    await expect(progress.getByLabel("Build the image: running")).toBeVisible();
    // Busy while their update runs: every switch of theirs waits.
    await expect(services).toBeDisabled();
    await expect(takes.getByRole("switch", { name: "Claude" })).toBeDisabled();
    await expect(takes.getByRole("listitem", { name: "Services" }).getByText("Pending update")).toBeVisible();
    await expect(progress).toHaveCount(0, { timeout: 15_000 });
    await expect(services).toBeEnabled();
    await expect(services).not.toBeChecked();
    await expect(takes.getByRole("listitem", { name: "Services" }).getByText("Pending update")).toHaveCount(0);
    const asked = (await (await fetch(`${MOCK}/sharing/jobs`)).json()) as { kind: string; target: string; state: string; title?: string }[];
    expect(asked[0]).toMatchObject({ kind: "instance_update", target: "ana", state: "done", title: "Turning Services off for Ana" });
    const actions = (await (await fetch(`${MOCK}/ui-actions`)).json()) as Record<string, unknown>[];
    expect(actions.at(-1)).toMatchObject({ plugin: "vendetta", page: "people-ana", node: "cap:services" });
    // Reopened, it is what the page says.
    await page.reload();
    await expect(page.getByRole("group", { name: "Takes from you: Ana" }).getByRole("switch", { name: "Services" })).not.toBeChecked();
  });

  test("turning off the Master asks first; Cancel leaves it on", async ({ page }) => {
    await open(page, "#/people");
    const takes = page.getByRole("group", { name: "Takes from you: Ana" });
    const master = takes.getByRole("switch", { name: "Master" });
    await master.click();
    await expect(dialog(page).getByText("Turn off Master?")).toBeVisible();
    await expect(dialog(page).getByText("Their Master stops and its chats end until you turn it on again.")).toBeVisible();
    await dialog(page).getByRole("button", { name: "Cancel" }).click();
    await expect(dialog(page)).toHaveCount(0);
    await expect(master).toBeChecked();
    expect(((await (await fetch(`${MOCK}/ui-actions`)).json()) as unknown[]).length).toBe(0);
    await master.click();
    await dialog(page).getByRole("button", { name: "Turn off" }).click();
    await expect(page.getByRole("region", { name: "In progress" }).getByText("Turning Master off for Ana")).toBeVisible();
    await expect(master).not.toBeChecked();
    // Turning it on again asks nothing.
    await expect(master).toBeEnabled({ timeout: 15_000 });
    await master.click();
    await expect(dialog(page)).toHaveCount(0);
    await expect(page.getByRole("region", { name: "In progress" }).getByText("Turning Master on for Ana")).toBeVisible();
  });

  test("a refused switch says why and stays as it was", async ({ page }) => {
    await open(page, "#/people", ["/sharing/share-refuse"]);
    const takes = page.getByRole("group", { name: "Takes from you: Ana" });
    const services = takes.getByRole("switch", { name: "Services" });
    await services.click();
    await expect(page.locator(".toast")).toContainText("not a person Vendetta added");
    await expect(services).toBeChecked();
    await expect(services).toBeEnabled();
    expect(((await (await fetch(`${MOCK}/sharing/jobs`)).json()) as unknown[]).length).toBe(0);
  });

  test("Simple shows the same switches", async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem("vendetta.simple", "true"));
    await open(page, "#/people");
    const takes = page.getByRole("group", { name: "Takes from you: Ana" });
    await expect(takes.getByRole("switch")).toHaveCount(4);
    await expect(takes.getByText("Not set up on your side")).toBeVisible();
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/people-simple.png`, fullPage: true });
  });

  test("a new pairing code for a person", async ({ page }) => {
    await open(page, "#/people");
    await page.getByRole("region", { name: "Ana" }).getByRole("button", { name: "New pairing code" }).click();
    await expect(dialog(page).getByText("Pairing code for Ana")).toBeVisible();
  });

  test("a device that is not the admin's has no People and no Claude login", async ({ page }) => {
    await open(page, "#/settings", ["/features?admin=false"]);
    await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
    await expect(page.locator(".setting", { hasText: "People" })).toHaveCount(0);
    await expect(page.getByRole("region", { name: "Claude login" })).toHaveCount(0);
  });

  test("the Claude login lists its source and each target, never a token", async ({ page }) => {
    await open(page, "#/settings");
    const login = page.getByRole("region", { name: "Claude login" });
    // The mock's login expires 3 h from when it answered; the line counts down in whole
    // minutes from when it draws, so a busy machine may read 2h 59m or a few minutes less.
    await expect(login.getByText(/^Expires in (3h|2h 5\dm)\b/)).toBeVisible();
    const targets = login.getByRole("list", { name: "Claude login targets" });
    await expect(targets.getByText("Ana · recipes")).toBeVisible();
    await expect(targets.locator("li", { hasText: "Boris" }).getByText("Waiting")).toBeVisible();
  });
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

test.describe("a container project never finished", () => {
  test("reads not finished, and Finish creating makes its machine", async ({ page }) => {
    await open(page, "#/project/half-made");
    await page.getByRole("button", { name: "Machine" }).click();
    await expect(dialog(page).getByText("Not finished")).toBeVisible();
    await expect(dialog(page).getByText("Its machine was never finished")).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Start" })).toHaveCount(0);
    await expect(dialog(page).getByRole("button", { name: "Recreate" })).toHaveCount(0);
    await dialog(page).getByRole("button", { name: "Finish creating" }).click();
    await expect(dialog(page).locator(".job.is-done")).toBeVisible({ timeout: 15_000 });
    await expect(dialog(page).getByText("Running")).toBeVisible();
  });

  test("a refused removal says why in its dialog", async ({ page }) => {
    await open(page, "#/project/half-made", ["/fail?request=projects.remove&message=half-made%20is%20busy%20right%20now"]);
    await page.getByRole("button", { name: "Machine" }).click();
    await dialog(page).getByRole("button", { name: "Remove" }).click();
    const remove = page.getByRole("dialog", { name: /Remove half-made/ });
    await expect(remove.locator(".confirm__items li").first()).toBeVisible();
    await remove.getByRole("button", { name: "Remove", exact: true }).click();
    await expect(remove.getByRole("alert")).toHaveText("half-made is busy right now");
  });

  test("Run in a container starts from the project's folder, as people type it", async ({ page }) => {
    await open(page, "#/project/shop");
    await page.getByRole("button", { name: "Run in a container" }).click();
    await expect(dialog(page).getByLabel("Folder")).toHaveValue(/\/shop$/);
    await expect(dialog(page).getByLabel("Folder")).not.toHaveValue("shop");
  });
});

test.describe("container projects", () => {
  test("the machine panel offers what its state allows, as on iOS: Stop and Update Vendetta inside while running, Start and Fetch branches once stopped", async ({ page }) => {
    await open(page, "#/project/groceries");
    await page.getByRole("button", { name: "Machine" }).click();
    await expect(dialog(page).getByText("Running")).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Stop" })).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Start" })).toHaveCount(0);
    await expect(dialog(page).getByRole("button", { name: "Fetch branches" })).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Update Vendetta inside" })).toBeVisible();
    await dialog(page).getByRole("button", { name: "Close" }).click();
    await open(page, "#/project/garden");
    await page.getByRole("button", { name: "Machine" }).click();
    await expect(dialog(page).getByRole("button", { name: "Start" })).toBeVisible();
    await expect(dialog(page).getByRole("button", { name: "Stop" })).toHaveCount(0);
    await expect(dialog(page).getByRole("button", { name: "Fetch branches" })).toBeVisible();
  });

  test("a container project's machine panel stops and starts it", async ({ page }) => {
    await open(page, "#/project/groceries");
    await page.getByRole("button", { name: "Machine" }).click();
    await expect(dialog(page).getByText("Running")).toBeVisible();
    await dialog(page).getByRole("button", { name: "Stop" }).click();
    await expect(dialog(page).getByText("Stopped", { exact: true })).toBeVisible();
    await dialog(page).getByRole("button", { name: "Start" }).click();
    await expect(dialog(page).getByText("Running")).toBeVisible();
  });

  test("recreating a running machine asks first, then stops and recreates it", async ({ page }) => {
    await open(page, "#/project/groceries");
    await page.getByRole("button", { name: "Machine" }).click();
    await dialog(page).getByRole("button", { name: "Recreate" }).click();
    const confirm = page.getByRole("dialog", { name: "Recreate groceries?" });
    await expect(confirm.getByText("It stops first, so its agents end.")).toBeVisible();
    await confirm.getByRole("button", { name: "Stop and recreate" }).click();
    await expect(page.locator(".job.is-done")).toBeVisible({ timeout: 15_000 });
    await expect(page.getByText(/pass --stop|stop it first/)).toHaveCount(0);
  });

  test("removing a project Vendetta made takes its folder, and says first what would be lost", async ({ page }) => {
    await open(page, "#/project/garden");
    await page.getByRole("button", { name: "Machine" }).click();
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
    await page.getByRole("button", { name: "Machine" }).click();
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

  test("removing a machine lists its conversations, the running one as stopping, and deletes them with their chats", async ({ page }) => {
    await open(page, "#/project/groceries");
    await expect(row(page, "Pantry sync")).toBeVisible();
    await page.getByRole("button", { name: "Machine" }).click();
    await dialog(page).getByRole("button", { name: "Remove" }).click();
    const remove = page.getByRole("dialog", { name: /Remove groceries/ });
    await expect(remove.locator(".confirm__items li", { hasText: "Its conversation Pantry sync, which runs: it stops" })).toBeVisible();
    await remove.getByRole("button", { name: "Remove", exact: true }).click();
    // Once done, nothing of it stays open.
    await expect(page.locator("dialog[open]")).toHaveCount(0, { timeout: 15_000 });
    // Nothing dead is left listed: its chat went with the machine.
    await expect(row(page, "Pantry sync")).toHaveCount(0);
  });

  test("a host project offers Run in a container; a folder that is not git asks first", async ({ page }) => {
    await open(page, "#/project/vendetta");
    await expect(page.getByRole("button", { name: "Share" })).toHaveCount(0);
    await page.getByRole("button", { name: "Run in a container" }).click();
    await dialog(page).getByLabel("Folder").fill("/home/georgi/projects/plain-notes");
    await dialog(page).getByRole("button", { name: "Run in a container" }).click();
    await expect(dialog(page).getByText("is not a git repository")).toBeVisible();
    await dialog(page).getByRole("button", { name: "Make it a git repository" }).click();
    await expect(dialog(page).locator(".job")).toBeVisible();
    await expect(dialog(page).locator(".job.is-done")).toBeVisible({ timeout: 15_000 });
  });

  test("a new container project's failing step shows its output, and Retry runs it again", async ({ page }) => {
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
    await expect(dialog(page).getByRole("alert")).toHaveText("“Groceries” becomes groceries, which is already a container project");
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
    await expect(whose.locator("option")).toHaveText(["Georgi (you)", "Ana", "Boris"]);
  });
});

test.describe("shares", () => {
  test("a project's share sheet: person and Share, then who has it with Remove, and no role or chat choice", async ({ page }) => {
    await open(page, "#/project/groceries");
    await page.getByRole("button", { name: "Share", exact: true }).click();
    await expect(dialog(page).getByRole("radio")).toHaveCount(0);
    await expect(dialog(page).getByText(/Viewer|Collaborator|this chat/)).toHaveCount(0);
    const list = dialog(page).getByRole("list", { name: "Shared with" });
    await expect(list.locator("li", { hasText: "Ana" })).toBeVisible();
    // Ana has it already, so Boris is the one left to give it to.
    const person = dialog(page).getByLabel("Person", { exact: true });
    await expect(person.locator("option")).toHaveText(["Choose a person", "Boris (not reachable)"]);
    // Nobody is picked for them: Share waits for a person.
    await expect(person).toHaveValue("");
    await expect(dialog(page).getByRole("button", { name: "Share", exact: true })).toBeDisabled();
    await person.selectOption("boris");
    await dialog(page).getByRole("button", { name: "Share", exact: true }).click();
    await expect(page.getByText("Shared groceries with Boris")).toBeVisible();
    await expect(list.locator("li", { hasText: "Boris" })).toBeVisible();
    await list.getByRole("button", { name: "Stop sharing with Boris" }).click();
    const ask = page.locator(".dialog--confirm");
    await expect(ask.getByRole("heading", { name: "Stop sharing groceries with Boris?" })).toBeVisible();
    await expect(ask.getByText("Its chats go from their devices at once. A turn they started runs on.")).toBeVisible();
    await ask.getByRole("button", { name: "Remove" }).click();
    await expect(page.getByText("groceries is no longer shared with Boris")).toBeVisible();
    await expect(list.locator("li", { hasText: "Boris" })).toHaveCount(0);
  });

  test("a chat in a shared project says who has the project, and opens the project's sheet", async ({ page }) => {
    await open(page, "#/topic/t9");
    await expect(page.locator(".chat__head").getByText("Shared with Ana")).toBeVisible();
    await page.locator(".chat__head").getByRole("button", { name: "Share project" }).click();
    await expect(dialog(page).getByRole("heading", { name: "Share groceries" })).toBeVisible();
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

  test("Settings → Sharing lists what is shared with you and by you, and asks before Leave and Remove", async ({ page }) => {
    await open(page, "#/settings");
    await page.locator(".setting", { hasText: "Projects shared with you" }).getByRole("button", { name: "Open" }).click();
    await expect(page).toHaveURL(/#\/sharing$/);
    const mine = page.getByRole("region", { name: "Shared with me" });
    const recipes = mine.locator("li", { hasText: "recipes" });
    await expect(recipes.getByText("Shared by Ana")).toBeVisible();
    await expect(mine.locator("li")).toHaveCount(3);
    const theirs = page.getByRole("region", { name: "Shared by me" });
    await expect(theirs.locator("li", { hasText: "garden" })).toBeVisible();
    await recipes.getByRole("button", { name: "Leave" }).click();
    const ask = page.locator(".dialog--confirm");
    await expect(ask.getByRole("heading", { name: "Leave recipes?" })).toBeVisible();
    await ask.getByRole("button", { name: "Cancel" }).click();
    await expect(recipes).toBeVisible();
    const garden = theirs.locator("li", { hasText: "garden" });
    await garden.getByRole("button", { name: "Remove" }).click();
    await expect(ask.getByRole("heading", { name: "Stop sharing garden with Boris?" })).toBeVisible();
    await ask.getByRole("button", { name: "Remove" }).click();
    await expect(garden).toHaveCount(0);
    await recipes.getByRole("button", { name: "Leave" }).click();
    await ask.getByRole("button", { name: "Leave" }).click();
    await expect(recipes).toHaveCount(0);
    await expect(mine.locator("li")).toHaveCount(2);
  });

  test("Settings → Sharing says when nothing is shared either way", async ({ page }) => {
    await open(page, "#/sharing", ["/empty"]);
    await expect(page.getByRole("region", { name: "Shared by me" }).getByText("Share a container project from its menu.")).toBeVisible();
    await expect(page.getByRole("region", { name: "Shared with me" }).getByText("Nobody shares a project with you yet.")).toBeVisible();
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
