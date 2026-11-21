import { test } from "./helpers";
// The admin's tools picked one by one, against the mock's made-up ones
// (mock/sharing.ts): People has a row per `people` contribution for each person
// and the admin's own container projects, opening the plugin's page
// (`share-NAME`) in the generic renderer: sections by kind, searchable, a
// switch per tool (`toggle_row`), Everyone as its action, and a reload asked
// for a server (`ask`). Connections lists a person's rows read-only on their
// own screen (mock/providers.ts). TOOLS_SHOTS names a folder for pictures.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const SHOTS = process.env.TOOLS_SHOTS;

async function open(page: Page, route = "#/people", sharing = true) {
  await fetch(`${MOCK}/reset`);
  if (sharing) await fetch(`${MOCK}/sharing?on`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
}

const picks = async () => (await (await fetch(`${MOCK}/sharing/picks`)).json()) as { people: Record<string, string[]>; machines: string[]; everyone: string[]; reloads: { name: string }[] };
/** A person's tools picker, the plugin's page for them (`#/p/toolbox/share-<person>`), as People's row opens it; its subtitle says whose. */
const tools = (page: Page, _person: string) => page.getByRole("main", { name: "Workshop tools" });
const pickerOf = (person: string) => `#/p/toolbox/share-${person}`;
const entry = (scope: ReturnType<typeof tools>, title: string) => scope.getByRole("listitem", { name: title, exact: true });
const ask = (page: Page) => page.locator(".dialog--confirm");

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
});

test.describe("shared tools on People", () => {
  test("each person and your container projects have a row that opens the picker's page", async ({ page }) => {
    await open(page);
    const regions = page.locator("section.person");
    await expect(regions.first()).toHaveAttribute("aria-label", "Your container projects");
    await page.getByRole("region", { name: "Ana" }).getByRole("link", { name: "Workshop tools" }).click();
    await expect(page).toHaveURL(/#\/p\/toolbox\/share-ana$/);
    await expect(entry(tools(page, "Ana"), "almanac")).toBeVisible();
    await page.goto("/#/people");
    await page.getByRole("region", { name: "Your container projects" }).getByRole("link", { name: "Workshop tools" }).click();
    await expect(page).toHaveURL(/#\/p\/toolbox\/share-_machines$/);
  });

  test("each person's rows: by kind, their status and detail, switches only where the row has them", async ({ page }) => {
    await open(page, pickerOf("ana"));
    const ana = tools(page, "Ana");
    await expect(ana.getByText("For Ana · 3 shared · 1 running conversation get new tools after a reload")).toBeVisible();
    await expect(ana.getByRole("list", { name: "MCP server" }).getByRole("listitem")).toHaveCount(2);
    await expect(ana.getByRole("list", { name: "Skill" }).getByRole("listitem")).toHaveCount(9);
    await expect(entry(ana, "almanac").getByText("Runs as you: they can use it as you can")).toBeVisible();
    await expect(entry(ana, "almanac").getByRole("switch")).toBeChecked();
    await expect(entry(ana, "switchboard").getByRole("switch")).not.toBeChecked();
    // Refused: its reason, and no switch.
    await expect(entry(ana, "ledger").getByText("Unavailable")).toBeVisible();
    await expect(entry(ana, "ledger").getByText(/looks like it holds a secret/)).toBeVisible();
    await expect(entry(ana, "ledger").getByRole("switch")).toHaveCount(0);
    // Theirs wins: picked, with its own words.
    await expect(entry(ana, "knots").getByText("Theirs wins")).toBeVisible();
    await expect(entry(ana, "telescopes").getByText("Being copied again")).toBeVisible();
    await expect(entry(ana, "typesetting").getByRole("button")).toHaveText(["Everyone"]);
    await expect(ana.locator("header").getByRole("button", { name: "Reload their sessions" })).toBeVisible();
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/people-tools.png`, fullPage: true });
  });

  test("a skill's switch turns it on at once, as the plugin publishes it back", async ({ page }) => {
    await open(page, pickerOf("ana"));
    const ana = tools(page, "Ana");
    const origami = entry(ana, "origami").getByRole("switch");
    await expect(origami).not.toBeChecked();
    await origami.click();
    // A skill needs no reload: nothing asks.
    await expect(origami).toBeChecked();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(ana.getByText(/^For Ana · 4 shared/)).toBeVisible();
    expect((await picks()).people.ana).toContain("skill:origami");
    await expect(origami).toBeEnabled();
    await origami.click();
    await expect(origami).not.toBeChecked();
    await expect.poll(async () => (await picks()).people.ana).not.toContain("skill:origami");
  });

  test("search narrows the rows by name or description, and a kind with none goes", async ({ page }) => {
    await open(page, pickerOf("ana"));
    const ana = tools(page, "Ana");
    const search = ana.getByRole("searchbox", { name: "Search Workshop tools" });
    await search.fill("paper");
    await expect(ana.getByRole("listitem")).toHaveCount(1);
    await expect(entry(ana, "origami")).toBeVisible();
    await search.fill("switch");
    await expect(ana.getByRole("listitem")).toHaveText([/switchboard/]);
    await expect(ana.getByRole("heading", { name: /Skill/ })).toHaveCount(0);
    await search.fill("nothing like this");
    await expect(ana.getByRole("listitem")).toHaveCount(0);
  });

  test("a server turned on asks to reload: Now sends the reload, Later does not", async ({ page }) => {
    await open(page, pickerOf("boris"));
    const boris = tools(page, "Boris");
    await entry(boris, "switchboard").getByRole("switch").click();
    await expect(ask(page).getByText("Their running conversations get it after a reload. Reload them now?")).toBeVisible();
    await expect(ask(page).getByText("Each reloads once idle; nothing working, asking, or waiting for approval is interrupted.")).toBeVisible();
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/people-tools-reload.png` });
    await ask(page).getByRole("button", { name: "Later" }).click();
    await expect(entry(boris, "switchboard").getByRole("switch")).toBeChecked();
    let p = await picks();
    expect(p.people.boris).toEqual(["mcp:switchboard"]);
    expect(p.reloads).toEqual([]);
    // Waiting for a reload now: the plugin offers it.
    await expect(boris.getByText(/2 running conversations get new tools after a reload/)).toBeVisible();
    await entry(boris, "almanac").getByRole("switch").click();
    await ask(page).getByRole("button", { name: "Reload now" }).click();
    await expect(page.getByText("1 reloaded · 3 reload when idle")).toBeVisible();
    await expect(entry(boris, "almanac").getByRole("switch")).toBeChecked();
    p = await picks();
    expect(p.people.boris).toEqual(["mcp:switchboard", "mcp:almanac"]);
    expect(p.reloads).toEqual([{ name: "boris" }]);
    await expect(boris.getByRole("button", { name: "Reload their sessions" })).toHaveCount(0);
    // Each choice ran as the plugin published it: the row's ask, by index.
    const actions = (await (await fetch(`${MOCK}/ui-actions`)).json()) as Record<string, unknown>[];
    expect(actions.map(({ node, choice }) => ({ node, choice }))).toEqual([
      { node: "item:mcp:switchboard", choice: 0 },
      { node: "item:mcp:almanac", choice: 1 },
    ]);
  });

  test("Cancel on the ask changes nothing", async ({ page }) => {
    await open(page, pickerOf("boris"));
    const boris = tools(page, "Boris");
    await entry(boris, "switchboard").getByRole("switch").click();
    await ask(page).getByRole("button", { name: "Cancel" }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(entry(boris, "switchboard").getByRole("switch")).not.toBeChecked();
    expect((await picks()).people.boris).toEqual([]);
  });

  test("Reload their sessions asks, then reloads that person only", async ({ page }) => {
    await open(page, pickerOf("ana"));
    const ana = tools(page, "Ana");
    await ana.getByRole("button", { name: "Reload their sessions" }).click();
    await expect(ask(page).getByText("Their running conversations get what you share after a reload. Reload them now?")).toBeVisible();
    await ask(page).getByRole("button", { name: "Reload now" }).click();
    await expect(page.getByText("1 reloaded", { exact: true })).toBeVisible();
    await expect(ana.getByRole("button", { name: "Reload their sessions" })).toHaveCount(0);
    expect((await picks()).reloads).toEqual([{ name: "ana" }]);
  });

  test("Share with everyone: on for every person, each row's switch locked on; off again", async ({ page }) => {
    await open(page, pickerOf("ana"));
    const ana = tools(page, "Ana");
    const boris = tools(page, "Boris");
    // Shared with everyone already: on and locked.
    await expect(entry(ana, "mapmaking").getByRole("switch")).toBeChecked();
    await expect(entry(ana, "mapmaking").getByRole("switch")).toBeDisabled();
    await expect(entry(ana, "mapmaking").getByText("On", { exact: true })).toBeVisible();
    await expect(entry(ana, "mapmaking").getByRole("button", { name: "Share mapmaking with everyone" })).toHaveAttribute("aria-pressed", "true");
    const sundials = entry(ana, "sundials").getByRole("button", { name: "Share sundials with everyone" });
    await expect(sundials).toHaveAttribute("aria-pressed", "false");
    await sundials.click();
    // Everyone's switch asks first.
    await expect(ask(page).getByRole("heading", { name: "Share sundials with everyone?" })).toBeVisible();
    await expect(ask(page).getByText("Everyone has it, now and people you add later, until you stop it here.")).toBeVisible();
    await expect(sundials).toHaveAttribute("aria-pressed", "false");
    await ask(page).getByRole("button", { name: "Share with everyone" }).click();
    await expect(sundials).toHaveAttribute("aria-pressed", "true");
    await expect(entry(ana, "sundials").getByRole("switch")).toBeDisabled();
    expect((await picks()).everyone).toContain("skill:sundials");
    await page.goto("/" + pickerOf("boris"));
    await expect(entry(boris, "sundials").getByRole("switch")).toBeChecked();
    await entry(boris, "sundials").getByRole("button", { name: /with everyone$/ }).click();
    await expect(ask(page).getByRole("heading", { name: "Stop sharing sundials with everyone?" })).toBeVisible();
    await expect(ask(page).getByText("Each person keeps it only where you turned it on for them.")).toBeVisible();
    await ask(page).getByRole("button", { name: "Stop sharing with everyone" }).click();
    await expect(entry(boris, "sundials").getByRole("button", { name: "Share sundials with everyone" })).toHaveAttribute("aria-pressed", "false");
    await page.goto("/" + pickerOf("ana"));
    await expect(entry(ana, "sundials").getByRole("switch")).not.toBeChecked();
    await expect(entry(ana, "sundials").getByRole("switch")).toBeEnabled();
    expect((await picks()).everyone).not.toContain("skill:sundials");
    // A server for everyone asks only about everyone, never about a reload, as on iOS.
    await entry(ana, "switchboard").getByRole("button", { name: /with everyone$/ }).click();
    await ask(page).getByRole("button", { name: "Share with everyone" }).click();
    await expect(entry(ana, "switchboard").getByRole("switch")).toBeDisabled();
    await page.goto("/" + pickerOf("boris"));
    await expect(entry(boris, "switchboard").getByRole("switch")).toBeChecked();
    await expect(page.getByText("Everyone’s running conversations get it after a reload. Reload them now?")).toHaveCount(0);
  });

  test("your container projects: picked the same way, with no everyone", async ({ page }) => {
    await open(page, pickerOf("_machines"));
    const picker = tools(page, "your container projects");
    await expect(entry(picker, "origami").getByRole("switch")).toBeChecked();
    await expect(picker.getByRole("button", { name: /with everyone$/ })).toHaveCount(0);
    // Everyone's picks are people's, not the admin's own machines'.
    await expect(entry(picker, "mapmaking").getByRole("switch")).not.toBeChecked();
    await entry(picker, "almanac").getByRole("switch").click();
    await expect(ask(page).getByText("Your container projects’ running conversations get it after a reload. Reload them now?")).toBeVisible();
    await ask(page).getByRole("button", { name: "Reload now" }).click();
    await expect(entry(picker, "almanac").getByRole("switch")).toBeChecked();
    const p = await picks();
    expect(p.machines).toContain("mcp:almanac");
    expect(p.reloads).toEqual([{ name: "_machines" }]);
    expect(p.people.ana).not.toContain("mcp:switchboard");
  });
});

test.describe("shared tools in Connections", () => {
  test("a person's rows are read-only beneath their provider, unknown status shown as its detail", async ({ page }) => {
    await open(page, "#/settings", false);
    // Connections lists it as a row that opens its own screen, as on iOS.
    await page.getByRole("region", { name: "Connections" }).getByRole("link", { name: /^Tools from Georgi/ }).click();
    await expect(page).toHaveURL(/#\/items\/vendetta\/given-tools$/);
    const given = page.getByRole("main", { name: "Tools from Georgi" }).getByRole("group", { name: "Tools from Georgi", exact: true });
    await expect(given.getByText("On · 4 from Georgi")).toBeVisible();
    await expect(given.getByRole("listitem")).toHaveCount(4);
    await expect(given.getByRole("heading", { name: /MCP server/ })).toBeVisible();
    await expect(given.getByRole("listitem", { name: "almanac" }).getByText("Runs as Georgi")).toBeVisible();
    await expect(given.getByRole("listitem", { name: "telescopes" }).getByText("Being copied again")).toBeVisible();
    // Read-only: no switch, no button.
    await expect(given.getByRole("switch")).toHaveCount(0);
    await expect(given.getByRole("button")).toHaveCount(0);
    // Few rows: no search box.
    await expect(given.getByRole("textbox")).toHaveCount(0);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/connections-tools.png`, fullPage: true });
  });
});
