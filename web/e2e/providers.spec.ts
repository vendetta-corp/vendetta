import { test, online } from "./helpers";
// Providers' Connections flows against the mock's made-up ones (mock/providers.ts): cancelling a
// device code, and the secret flow. The rest: src/ui/providers.test.tsx.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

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
  await online(page);
}

const connections = (page: Page) => page.getByRole("region", { name: "Connections" });
const provider = (page: Page, name: string) => connections(page).getByRole("group", { name, exact: true });

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
});

test.describe("connections", () => {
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
