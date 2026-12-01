// The worker's MCP gateway pages (docs/dev/plugin-ui-tools.md), drawn from the samples the worker's
// own page builder writes (mock/tools.ts): Settings opens the gateway page with every server's
// state, the other workers, and who gets what; a target's row opens its tool picker in Settings'
// column with its way back; search narrows it to matching tools; a server's All switch locks its
// tools on; Add a server asks for its name, URL, and token item and sends them; a person's MCP
// tools row opens the same picker; the empty and off pages. TOOLS_SHOTS names a folder for pictures.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const SHOTS = process.env.TOOLS_SHOTS;

const actions = async () => (await (await fetch(`${MOCK}/mcp-gateway-actions`)).json()) as { page: string; action: string; args: Record<string, unknown>; fields?: Record<string, string> }[];
const screen = (page: Page, name: string) => page.getByRole("main", { name });

test.beforeEach(async () => {
  await fetch(`${MOCK}/mcp-gateway?state=ready`);
});
test.afterAll(async () => {
  await fetch(`${MOCK}/mcp-gateway?off`);
});

test.describe("the MCP gateway", () => {
  test("Settings opens the gateway: every server's state, the other workers, and who gets what", async ({ page }) => {
    await open(page, "#/settings");
    const row = page.getByTestId("settings-ui-vendetta-mcp-gateway");
    await expect(row).toContainText("MCP gateway");
    await row.getByRole("button", { name: "Open MCP gateway" }).click();
    await expect(page).toHaveURL(/#\/p\/vendetta\/mcp-gateway$/);
    const gateway = screen(page, "MCP gateway");
    await expect(gateway.getByText("7 servers · 11 tools")).toBeVisible();
    for (const [server, status] of [["github", "Ready"], ["notion", "Needs sign-in"], ["printer-cam", "Couldn't start"], ["vault", "Waiting for its token"], ["weather", "Not listed yet"], ["old-feed", "Can't be shared"]]) {
      await expect(gateway.getByRole("listitem", { name: server, exact: true }).getByText(status, { exact: true })).toBeVisible();
    }
    await expect(gateway.getByRole("region", { name: "Other workers" }).getByText("Offline")).toBeVisible();
    await expect(gateway.getByText("7 tools · 1 skill")).toBeVisible();
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/gateway.png` });
  });

  test("a target opens its picker in Settings' column with its way back; search narrows it; All locks a server's tools on", async ({ page }) => {
    await open(page, "#/p/vendetta/mcp-gateway");
    await screen(page, "MCP gateway").getByText("Ana", { exact: true }).click();
    await expect(page).toHaveURL(/#\/p\/vendetta\/tools-ana$/);
    const picker = screen(page, "Tools for Ana");
    await expect(picker).toHaveClass(/is-settings/);
    await expect(picker.getByRole("button", { name: "Back to MCP gateway" })).toBeVisible();
    await expect(picker.getByText("7 of 15 tools")).toBeVisible();
    await picker.getByRole("searchbox", { name: "Search tools" }).fill("plane");
    await expect(picker.getByText("plane_cycle", { exact: true })).toBeVisible();
    await expect(picker.getByText("create_issue", { exact: true })).toBeHidden();
    await expect(picker.getByText("printer-cam", { exact: true })).toBeHidden();
    await picker.getByRole("searchbox", { name: "Search tools" }).fill("");
    const all = picker.getByRole("switch", { name: "All tools of homelab" });
    await expect(all).not.toBeChecked();
    await all.click();
    await expect(picker.getByRole("switch", { name: "posthog_query" })).toBeChecked();
    await expect(picker.getByRole("switch", { name: "posthog_query" })).toBeDisabled();
    expect((await actions()).map((a) => [a.action, a.args.what])).toEqual([["toggle", "mcp:homelab"]]);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/picker.png` });
  });

  test("Add a server asks for its name, URL, and token item, and sends them", async ({ page }) => {
    await open(page, "#/p/vendetta/mcp-gateway");
    await screen(page, "MCP gateway").getByRole("button", { name: "Add a server" }).click();
    const dialog = page.getByRole("dialog", { name: "Add an MCP server" });
    await dialog.getByLabel("Name").fill("homelab2");
    await dialog.getByLabel("URL").fill("https://gateway.example/mcp");
    await dialog.getByLabel("Token in your password manager").fill("pass://Homelab/Gateway");
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/add.png` });
    await dialog.getByRole("button", { name: "Add" }).click();
    await expect(page.getByText("Added homelab2. Confirm its token in Settings → Secrets.")).toBeVisible();
    const [added] = await actions();
    expect(added.action).toBe("add_server");
    expect(added.fields).toEqual({ name: "homelab2", url: "https://gateway.example/mcp", token: "pass://Homelab/Gateway" });
  });

  test("a person's MCP tools row opens their picker", async ({ page }) => {
    await open(page, "#/people/ana");
    // People's screens draw from the mock's sharing world, which the reset turned off.
    await fetch(`${MOCK}/sharing?on`);
    await page.reload();
    await page.getByRole("button", { name: /^MCP tools:/ }).click();
    await expect(page).toHaveURL(/#\/p\/vendetta\/tools-ana$/);
    await expect(screen(page, "Tools for Ana")).toBeVisible();
  });

  test("with no servers, and with the plugin off, the page says so", async ({ page }) => {
    await fetch(`${MOCK}/mcp-gateway?state=empty`);
    await open(page, "#/p/vendetta/mcp-gateway");
    await expect(screen(page, "MCP gateway").getByRole("heading", { name: "No MCP servers yet" })).toBeVisible();
    await expect(screen(page, "MCP gateway").getByRole("button", { name: "Add a server" })).toBeVisible();
    await fetch(`${MOCK}/mcp-gateway?state=off`);
    await open(page, "#/p/vendetta/mcp-gateway");
    await expect(screen(page, "MCP gateway").getByRole("heading", { name: "The tools plugin is off" })).toBeVisible();
  });
});
