import { test } from "./helpers";
// Providers as plugins publish them, against the mock's made-up ones
// (mock/providers.ts): Settings → Connections draws each `connections` page's
// `provider` node and walks each flow from data alone, New project lists a
// `new_project` source's items, and People draws the worker's `people` page
// in each card: what the admin gives as switches and a person's own providers
// as a line. PROVIDER_SHOTS names a folder for pictures.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const SHOTS = process.env.PROVIDER_SHOTS;

async function open(page: Page, route = "#/settings", setup: string[] = [], simple = false) {
  await fetch(`${MOCK}/reset`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate((simple) => {
    localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" }));
    localStorage.setItem("vendetta.simple", String(simple));
  }, simple);
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
}

const connections = (page: Page) => page.getByRole("region", { name: "Connections" });
const provider = (page: Page, name: string) => connections(page).getByRole("group", { name, exact: true });
const dialog = (page: Page) => page.getByRole("dialog");

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
});

test.describe("connections", () => {
  test("each provider shows from its data: icon, name, status, its buttons, and an unknown flow's message", async ({ page }) => {
    await open(page);
    await expect(provider(page, "Acme Code").getByText("Not connected")).toBeVisible();
    await expect(provider(page, "Acme Code").getByText("Your Acme Code account, for your projects")).toBeVisible();
    // Given by the admin: its status, no buttons.
    const given = provider(page, "Shared models");
    await expect(given.getByText("From Georgi")).toBeVisible();
    await expect(given.getByRole("button")).toHaveCount(0);
    // A status no client knows: its detail; its own image for an icon.
    const lab = provider(page, "Lab");
    await expect(lab.getByText("Asleep until Monday")).toBeVisible();
    await expect(lab.locator("img.provider-glyph")).toHaveCount(1);
    // A flow kind no client knows: said so, with Cancel; an unknown action has no button.
    const weather = provider(page, "Weather");
    await expect(weather.getByText("Update the app to connect this", { exact: true })).toBeVisible();
    await expect(weather.getByRole("button")).toHaveText(["Cancel"]);
    await weather.getByRole("button", { name: "Cancel" }).click();
    await expect(weather.getByText("Not connected")).toBeVisible();
    await expect(weather.getByRole("button", { name: "Connect" })).toBeVisible();
  });

  test("a device code: the code with Copy and the page to open, then the event connects it, and Disconnect", async ({ page }) => {
    await open(page);
    const acme = provider(page, "Acme Code");
    await acme.getByRole("button", { name: "Connect" }).click();
    await expect(acme.getByText("WDJB-MJHT")).toBeVisible();
    await expect(acme.getByRole("link", { name: "Open code.acme.test" })).toHaveAttribute("href", "https://code.acme.test/login/device");
    await expect(acme.getByRole("link", { name: "Open code.acme.test" })).toHaveAttribute("target", "_blank");
    await expect(acme.getByText("Enter this code at code.acme.test:")).toBeVisible();
    await expect(acme.getByLabel("Time left")).toHaveText(/^Expires in 1[45] min$/);
    await acme.getByRole("button", { name: "Copy code" }).click();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe("WDJB-MJHT");
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/connections-code.png`, fullPage: true });
    // Nothing polls: the person entering the code reaches the page as an event.
    await fetch(`${MOCK}/providers/authorize?id=acme`);
    await expect(acme.getByText("Connected as wile-e · Expires in 8 hours")).toBeVisible();
    await expect(acme.getByText("WDJB-MJHT")).toHaveCount(0);
    await acme.getByRole("button", { name: "Disconnect" }).click();
    const ask = page.locator(".dialog--confirm");
    await expect(ask.getByRole("heading", { name: "Disconnect Acme Code?" })).toBeVisible();
    await expect(ask.getByText("Vendetta forgets this connection. Projects that use it stop reaching it until you connect again.")).toBeVisible();
    await ask.getByRole("button", { name: "Disconnect" }).click();
    await expect(acme.getByText("Not connected · Acme Code keeps its grant until you revoke it there")).toBeVisible();
    await expect(acme.getByRole("button", { name: "Connect" })).toBeVisible();
  });

  test("a device code can be cancelled", async ({ page }) => {
    await open(page);
    const acme = provider(page, "Acme Code");
    await acme.getByRole("button", { name: "Connect" }).click();
    await expect(acme.getByText("WDJB-MJHT")).toBeVisible();
    await acme.getByRole("button", { name: "Cancel" }).click();
    await expect(acme.getByText("WDJB-MJHT")).toHaveCount(0);
    await expect(acme.getByText("Not connected")).toBeVisible();
  });

  test("a secret: its labelled field, help link, a refusal said in place, then Submit connects", async ({ page }) => {
    await open(page);
    const vault = provider(page, "Vault");
    await vault.getByRole("button", { name: "Connect" }).click();
    const field = vault.getByLabel("Access token");
    await expect(field).toHaveAttribute("type", "password");
    await expect(field).toHaveAttribute("placeholder", "vlt_…");
    await expect(vault.getByRole("link", { name: "Where to find it" })).toHaveAttribute("href", "https://vault.acme.test/tokens");
    await expect(vault.getByRole("button", { name: "Submit" })).toBeDisabled();
    await field.fill("wrong");
    await vault.getByRole("button", { name: "Submit" }).click();
    await expect(vault.getByRole("alert")).toHaveText("Vault refused that token.");
    // Kept to fix after a refusal; forgotten once taken.
    await expect(field).toHaveValue("wrong");
    await field.fill("vlt_good");
    await vault.getByRole("button", { name: "Submit" }).click();
    await expect(vault.getByText("Connected as ops-bot")).toBeVisible();
    await expect(vault.getByLabel("Access token")).toHaveCount(0);
  });

  test("yours, then From the admin with its note, each page by its contribution's order", async ({ page }) => {
    await open(page);
    const panel = connections(page);
    await expect(panel.getByRole("heading", { name: "Yours" })).toBeVisible();
    await expect(panel.getByRole("heading", { name: "From the admin" })).toBeVisible();
    await expect(panel.getByText("The admin gives these; they turn them on or off for you.")).toBeVisible();
    await expect(panel.locator(".provider-section, .provider > .setting:first-child strong")).toHaveText(["Yours", "Acme Code", "Vault", "Weather", "Lab", "From the admin", "Shared models", "Tools from Georgi"]);
  });

  test("each connection's page is open while Connections shows, and closed when it goes", async ({ page }) => {
    const sent: Record<string, string>[] = [];
    page.on("websocket", (ws) => ws.on("framesent", (f) => typeof f.payload === "string" && sent.push(JSON.parse(f.payload))));
    await open(page);
    await expect(provider(page, "Lab")).toBeVisible();
    const pages = (type: string) => sent.filter((f) => f.type === type).map((f) => `${f.plugin}/${f.page}`);
    expect(pages("ui_open")).toEqual(expect.arrayContaining(["acme/acme", "vault/vault", "weather/weather", "lab/lab", "vendetta/models", "vendetta/given-tools"]));
    expect(pages("ui_close")).toEqual([]);
    await page.goto("/#/people");
    await expect.poll(() => pages("ui_close").sort()).toEqual(["acme/acme", "lab/lab", "vault/vault", "vendetta/given-tools", "vendetta/models", "weather/weather"]);
  });

  test("Simple shows Connections too, without descriptions", async ({ page }) => {
    await open(page, "#/settings", [], true);
    await expect(provider(page, "Acme Code").getByRole("button", { name: "Connect" })).toBeVisible();
    await expect(connections(page).getByText("Your Acme Code account, for your projects")).toHaveCount(0);
  });

  test("with nothing to connect, Connections says so", async ({ page }) => {
    await open(page, "#/settings", ["/providers/none"]);
    await expect(connections(page).getByText("Nothing to connect here yet.", { exact: false })).toBeVisible();
    await expect(connections(page).locator(".provider")).toHaveCount(0);
    await fetch(`${MOCK}/providers/none?off`);
    await expect(provider(page, "Acme Code")).toBeVisible();
  });

  test("each button calls its node's action by index, the secret as context", async ({ page }) => {
    await open(page);
    await provider(page, "Vault").getByRole("button", { name: "Connect" }).click();
    await provider(page, "Vault").getByLabel("Access token").fill("vlt_good");
    await provider(page, "Vault").getByRole("button", { name: "Submit" }).click();
    await expect(provider(page, "Vault").getByText("Connected as ops-bot")).toBeVisible();
    const actions = (await (await fetch(`${MOCK}/ui-actions`)).json()) as Record<string, unknown>[];
    expect(actions).toEqual([
      { plugin: "vault", page: "vault", node: "provider", item: 0 },
      { plugin: "vault", page: "vault", node: "provider", item: 1, context: { secret: "vlt_good" } },
    ]);
  });
});

test.describe("project sources", () => {
  for (const simple of [false, true]) {
    test(`New project lists a connected provider's items and clones the picked one (${simple ? "Simple" : "Advanced"})`, async ({ page }) => {
      await open(page, "#/", ["/sharing?on", "/providers/authorize?id=acme"], simple);
      const sent: string[] = [];
      page.on("websocket", (ws) => ws.on("framesent", (f) => typeof f.payload === "string" && sent.push(f.payload)));
      // The websocket opened before listening: reload so its frames are seen.
      await page.reload();
      await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
      await page.locator(".sidebar").getByRole("button", { name: "More" }).first().click();
      await page.getByRole("menuitem", { name: "New project" }).click();
      if (simple) await dialog(page).getByRole("button", { name: "Copy from Acme Code" }).click();
      else await dialog(page).getByRole("radio", { name: "Copy from Acme Code" }).click();
      const items = dialog(page).getByRole("list", { name: "Copy from Acme Code" });
      await expect(items.getByRole("button")).toHaveCount(4);
      await expect(items.getByRole("button", { name: /acme\/rockets/ }).getByText("Private")).toBeVisible();
      await dialog(page).getByRole("textbox", { name: "Search" }).fill("wile");
      await expect(items.getByRole("button")).toHaveCount(2);
      await dialog(page).getByRole("textbox", { name: "Search" }).fill("");
      await expect(items.getByRole("button")).toHaveCount(4);
      await items.getByRole("button", { name: /acme\/rockets/ }).click();
      await expect(items.getByRole("button", { name: /acme\/rockets/ })).toHaveAttribute("aria-pressed", "true");
      await expect(dialog(page).getByText("Makes ~/projects/rockets")).toBeVisible();
      if (SHOTS && !simple) await page.screenshot({ path: `${SHOTS}/new-project-source.png` });
      await dialog(page).getByRole("button", { name: "Create" }).click();
      await expect(dialog(page).locator(".job")).toBeVisible();
      const create = sent.map((s) => JSON.parse(s)).find((f) => f.type === "projects" && f.action === "create");
      expect(create?.args).toEqual({ from: { clone: "https://code.acme.test/acme/rockets.git" } });
      const searched = sent.map((s) => JSON.parse(s)).filter((f) => f.type === "ui_action");
      expect(searched.map((f) => f.context?.query)).toContain("wile");
      expect(searched.every((f) => f.plugin === "acme" && f.node === "acme-source" && f.page === undefined && f.item === undefined)).toBe(true);
    });
  }

  test("no new_project contribution, no source", async ({ page }) => {
    await open(page, "#/", ["/sharing?on"]);
    await page.locator(".sidebar").getByRole("button", { name: "More" }).first().click();
    await page.getByRole("menuitem", { name: "New project" }).click();
    await expect(dialog(page).getByRole("radio", { name: "Clone URL" })).toBeVisible();
    await expect(dialog(page).getByText("Copy from Acme Code")).toHaveCount(0);
  });
});

test.describe("people", () => {
  test("what the admin gives is a switch that runs its job; a person's own providers are a line", async ({ page }) => {
    await open(page, "#/people", ["/sharing?on"]);
    const takes = page.getByRole("group", { name: "Takes from you: Ana" });
    await expect(takes.getByRole("switch")).toHaveCount(4);
    await expect(takes.getByRole("switch", { name: "Claude" })).toBeChecked();
    await expect(takes.getByRole("listitem", { name: "Git" }).getByText("Not set up on your side")).toBeVisible();
    await expect(takes.getByText("Your shared services, such as transcription and narration")).toBeVisible();
    await expect(takes.getByText("Acme Code: connected as ana-cooks")).toBeVisible();
    await expect(takes.getByText("Lab: unavailable")).toBeVisible();
    const boris = page.getByRole("group", { name: "Takes from you: Boris" });
    await expect(boris.getByRole("switch", { name: "Services" })).not.toBeChecked();
    await expect(boris.getByRole("listitem", { name: "Services" }).getByText("Pending update")).toBeVisible();
    await expect(boris.getByText("Acme Code: not connected")).toBeVisible();
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/people-providers.png`, fullPage: true });
    const sent: string[] = [];
    page.on("websocket", (ws) => ws.on("framesent", (f) => typeof f.payload === "string" && sent.push(f.payload)));
    await page.reload();
    const services = page.getByRole("group", { name: "Takes from you: Ana" }).getByRole("switch", { name: "Services" });
    await expect(services).toBeChecked();
    await services.click();
    await expect(services).toBeDisabled();
    await expect(page.getByRole("region", { name: "In progress" })).toHaveCount(0, { timeout: 15_000 });
    await expect(services).toBeEnabled();
    await expect(services).not.toBeChecked();
    // The switch is the page's node: a `ui_action`, never a People request.
    const frames = sent.map((s) => JSON.parse(s));
    expect(frames.find((f) => f.type === "people" && f.action === "share")).toBeUndefined();
    expect(frames.find((f) => f.type === "ui_action")).toMatchObject({ plugin: "vendetta", page: "people-ana", node: "cap:services" });
  });
});
