// The admin's tools picked one by one (a provider's `items`) against the mock's
// made-up ones (mock/sharing.ts): People lists each person's rows grouped and
// searchable, with a switch, "Share with everyone", a reload asked for a server,
// and the admin's own container projects above the people; Connections lists a
// person's rows read-only (mock/providers.ts). TOOLS_SHOTS names a folder for pictures.
import { type Page, expect, test } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
const SHOTS = process.env.TOOLS_SHOTS;

async function open(page: Page, route = "#/people", sharing = true) {
  await fetch(`${MOCK}/reset`);
  if (sharing) await fetch(`${MOCK}/sharing?on`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("muxscope.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
}

const picks = async () => (await (await fetch(`${MOCK}/sharing/picks`)).json()) as { people: Record<string, string[]>; machines: string[]; everyone: string[]; reloads: { name: string }[] };
/** A person's Workshop tools, on their own screen (`#/items/toolbox/<person>`), as People's row opens them. */
const tools = (page: Page, person: string) => page.getByRole("region", { name: `For ${person}` }).getByRole("group", { name: "Workshop tools" });
const itemsOf = (person: string) => `#/items/toolbox/${person}`;
const entry = (scope: ReturnType<typeof tools>, title: string) => scope.getByRole("listitem", { name: title, exact: true });

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
});

test.describe("shared tools on People", () => {
  test("each person's rows: grouped, their status and detail, switches only where the row has them, unknown status and actions skipped", async ({ page }) => {
    await open(page, itemsOf("ana"));
    const ana = tools(page, "Ana");
    await expect(ana.getByText("3 shared · 1 running conversation get new tools after a reload")).toBeVisible();
    await expect(ana.getByRole("heading", { name: /MCP server/ })).toContainText("2");
    await expect(ana.getByRole("heading", { name: /Skill/ })).toContainText("9");
    await expect(ana.getByRole("list", { name: "MCP server" }).getByRole("listitem")).toHaveCount(2);
    await expect(entry(ana, "almanac").getByText("Runs as you: they can use it as you can")).toBeVisible();
    await expect(entry(ana, "almanac").getByRole("switch")).toBeChecked();
    await expect(entry(ana, "switchboard").getByRole("switch")).not.toBeChecked();
    // Refused: its reason, and no switch.
    await expect(entry(ana, "ledger").getByText("Unavailable")).toBeVisible();
    await expect(entry(ana, "ledger").getByText(/looks like it holds a secret/)).toBeVisible();
    await expect(entry(ana, "ledger").getByRole("switch")).toHaveCount(0);
    // Theirs wins: picked, with its own words.
    await expect(entry(ana, "knots").getByText("Theirs wins")).toBeVisible();
    // A status no client knows reads as its detail; an action none knows has no control.
    await expect(entry(ana, "telescopes").getByText("Being copied again")).toBeVisible();
    await expect(entry(ana, "typesetting").getByRole("button")).toHaveText(["Everyone"]);
    // The provider's unknown action is skipped too: only Reload.
    await expect(ana.locator(":scope > .setting").getByRole("button")).toHaveText(["Reload their sessions"]);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/people-tools.png`, fullPage: true });
  });

  test("a skill's switch turns it on at once, as the worker reads it back", async ({ page }) => {
    await open(page, itemsOf("ana"));
    const ana = tools(page, "Ana");
    const origami = entry(ana, "origami").getByRole("switch");
    await expect(origami).not.toBeChecked();
    await origami.click();
    // A skill needs no reload: nothing asks.
    await expect(origami).toBeChecked();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(ana.getByText(/^On · 4 shared/)).toBeVisible();
    expect((await picks()).people.ana).toContain("skill:origami");
    await origami.click();
    await expect(origami).not.toBeChecked();
    expect((await picks()).people.ana).not.toContain("skill:origami");
  });

  test("search narrows the rows by name or description", async ({ page }) => {
    await open(page, itemsOf("ana"));
    const ana = tools(page, "Ana");
    const search = ana.getByRole("textbox", { name: "Search Workshop tools" });
    await search.fill("paper");
    await expect(ana.getByRole("listitem")).toHaveCount(1);
    await expect(entry(ana, "origami")).toBeVisible();
    await search.fill("switch");
    await expect(ana.getByRole("listitem")).toHaveText([/switchboard/]);
    await expect(ana.getByRole("heading", { name: /Skill/ })).toHaveCount(0);
    await search.fill("nothing like this");
    await expect(ana.getByText("Nothing matches.")).toBeVisible();
  });

  test("a server turned on asks to reload: Now sends the reload, Later does not", async ({ page }) => {
    await open(page, itemsOf("boris"));
    const boris = tools(page, "Boris");
    await entry(boris, "switchboard").getByRole("switch").click();
    const ask = page.getByRole("dialog");
    await expect(ask.getByText("Their running conversations get it after a reload. Reload them now?")).toBeVisible();
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/people-tools-reload.png` });
    await ask.getByRole("button", { name: "Later" }).click();
    await expect(entry(boris, "switchboard").getByRole("switch")).toBeChecked();
    let p = await picks();
    expect(p.people.boris).toEqual(["mcp:switchboard"]);
    expect(p.reloads).toEqual([]);
    // Waiting for a reload now: the provider offers it.
    await expect(boris.getByText(/2 running conversations get new tools after a reload/)).toBeVisible();
    await entry(boris, "almanac").getByRole("switch").click();
    await page.getByRole("dialog").getByRole("button", { name: "Now" }).click();
    await expect(page.getByText("1 reloaded · 3 reload when idle")).toBeVisible();
    await expect(entry(boris, "almanac").getByRole("switch")).toBeChecked();
    p = await picks();
    expect(p.people.boris).toEqual(["mcp:switchboard", "mcp:almanac"]);
    expect(p.reloads).toEqual([{ name: "boris" }]);
    await expect(boris.getByRole("button", { name: "Reload their sessions" })).toHaveCount(0);
  });

  test("Reload their sessions asks, then reloads that person only", async ({ page }) => {
    await open(page, itemsOf("ana"));
    const ana = tools(page, "Ana");
    await ana.getByRole("button", { name: "Reload their sessions" }).click();
    await page.getByRole("dialog").getByRole("button", { name: "Now" }).click();
    await expect(page.getByText("1 reloaded", { exact: true })).toBeVisible();
    await expect(ana.getByRole("button", { name: "Reload their sessions" })).toHaveCount(0);
    expect((await picks()).reloads).toEqual([{ name: "ana" }]);
  });

  test("Share with everyone: on for every person, each row's switch locked on; off again", async ({ page }) => {
    await open(page, itemsOf("ana"));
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
    const ask = page.locator(".dialog--confirm");
    await expect(ask.getByRole("heading", { name: "Share sundials with everyone?" })).toBeVisible();
    await expect(ask.getByText("Everyone has it, now and people you add later, until you stop it here.")).toBeVisible();
    await expect(sundials).toHaveAttribute("aria-pressed", "false");
    await ask.getByRole("button", { name: "Share with everyone" }).click();
    await expect(sundials).toHaveAttribute("aria-pressed", "true");
    await expect(entry(ana, "sundials").getByRole("switch")).toBeDisabled();
    await page.goto("/" + itemsOf("boris"));
    await expect(entry(boris, "sundials").getByRole("switch")).toBeChecked();
    expect((await picks()).everyone).toContain("skill:sundials");
    await entry(boris, "sundials").getByRole("button", { name: "Share sundials with everyone" }).click();
    await expect(ask.getByRole("heading", { name: "Stop sharing sundials with everyone?" })).toBeVisible();
    await expect(ask.getByText("Each person keeps it only where you turned it on for them.")).toBeVisible();
    await ask.getByRole("button", { name: "Stop sharing with everyone" }).click();
    await expect(entry(boris, "sundials").getByRole("button", { name: "Share sundials with everyone" })).toHaveAttribute("aria-pressed", "false");
    await page.goto("/" + itemsOf("ana"));
    await expect(entry(ana, "sundials").getByRole("switch")).not.toBeChecked();
    await expect(entry(ana, "sundials").getByRole("switch")).toBeEnabled();
    expect((await picks()).everyone).not.toContain("skill:sundials");
    // A server for everyone asks only about everyone, never about a reload, as on iOS.
    await entry(ana, "switchboard").getByRole("button", { name: "Share switchboard with everyone" }).click();
    await ask.getByRole("button", { name: "Share with everyone" }).click();
    await expect(entry(ana, "switchboard").getByRole("switch")).toBeDisabled();
    await page.goto("/" + itemsOf("boris"));
    await expect(entry(boris, "switchboard").getByRole("switch")).toBeChecked();
    await expect(page.getByText("Everyone’s running conversations get it after a reload. Reload them now?")).toHaveCount(0);
  });

  test("your container projects: above the people, picked the same way, with no everyone", async ({ page }) => {
    await open(page);
    const own = page.getByRole("region", { name: "Your container projects" });
    const regions = page.locator("section.person");
    await expect(regions.first()).toHaveAttribute("aria-label", "Your container projects");
    // A row that opens them, with how many of each kind.
    await own.getByRole("link", { name: /^Workshop tools/ }).click();
    await expect(page).toHaveURL(/#\/items\/toolbox\/_machines$/);
    const picker = page.getByRole("region", { name: "For your container projects" }).getByRole("group", { name: "Workshop tools" });
    await expect(entry(picker, "origami").getByRole("switch")).toBeChecked();
    await expect(picker.getByRole("button", { name: /with everyone/ })).toHaveCount(0);
    // Everyone's picks are people's, not the admin's own machines'.
    await expect(entry(picker, "mapmaking").getByRole("switch")).not.toBeChecked();
    await entry(picker, "almanac").getByRole("switch").click();
    await expect(page.getByRole("dialog").getByText("Your container projects’ running conversations get it after a reload. Reload them now?")).toBeVisible();
    await page.getByRole("dialog").getByRole("button", { name: "Now" }).click();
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
    await expect(page).toHaveURL(/#\/items\/given-tools$/);
    const given = page.getByRole("main", { name: "Tools from Georgi" }).getByRole("group", { name: "Tools from Georgi", exact: true });
    await expect(given.getByText("4 from Georgi")).toBeVisible();
    await expect(given.getByRole("listitem")).toHaveCount(4);
    await expect(given.getByRole("heading", { name: /MCP server/ })).toBeVisible();
    await expect(entry(given, "almanac").getByText("Runs as Georgi")).toBeVisible();
    await expect(entry(given, "telescopes").getByText("Being copied again")).toBeVisible();
    // Read-only: no switch, no button, whatever the row's actions say.
    await expect(given.getByRole("switch")).toHaveCount(0);
    await expect(given.getByRole("button")).toHaveCount(0);
    // Few rows: no search box.
    await expect(given.getByRole("textbox")).toHaveCount(0);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/connections-tools.png`, fullPage: true });
  });
});
