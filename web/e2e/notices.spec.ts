// The Notices screen in a real browser: bell in the sidebar, a waiting decision card,
// tapping a low-disk alert to open Resources, and no message box.
import { type Page, expect } from "@playwright/test";
import { MOCK, test, online } from "./helpers";

async function open(page: Page, route = "#/") {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/resources?on=1&variant=full&move=0`);
  await fetch(`${MOCK}/secret?kind=computers&quiet`);
  await page.goto("/");
  await page.evaluate(() =>
    localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])),
  );
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

test("bell opens Notices with waiting decision, Resources tap, and no message box", async ({ page }) => {
  await open(page);

  const bell = page.locator(".list-head").getByRole("button", { name: /^Notices/ });
  await expect(bell).toBeVisible();
  await expect(bell.locator(".list-head__dot")).toBeVisible();

  await bell.click();
  const notices = page.getByRole("main", { name: "Notices" });
  await expect(notices).toBeVisible();

  // No message box on Notices.
  await expect(notices.getByRole("textbox")).toHaveCount(0);

  // Waiting decision card on top, with its Confirm button.
  const waiting = notices.getByRole("region", { name: "Waiting on you" });
  await expect(waiting.getByTestId("secret-card")).toBeVisible();
  if (process.env.NOTICES_SHOTS) {
    await page.emulateMedia({ colorScheme: "light" });
    await page.evaluate(() => {
      document.documentElement.dataset.theme = "light";
      document.documentElement.style.colorScheme = "light";
    });
    await page.screenshot({ path: "../target/pictures/web-notices-light.png" });
    await page.emulateMedia({ colorScheme: "dark" });
    await page.evaluate(() => {
      document.documentElement.dataset.theme = "dark";
      document.documentElement.style.colorScheme = "dark";
    });
    await page.screenshot({ path: "../target/pictures/web-notices-dark.png" });
    await page.emulateMedia({ colorScheme: "light" });
    await page.evaluate(() => {
      delete document.documentElement.dataset.theme;
      document.documentElement.style.colorScheme = "";
    });
  }
  const confirm = waiting.getByRole("button", { name: "Confirm" });
  await expect(confirm).toBeEnabled({ timeout: 3000 });
  await confirm.click();
  await expect(waiting).toHaveCount(0);

  // Low-disk alert opens Resources.
  const disk = notices.getByRole("button", { name: /mac has 4\.2 GB of disk left/ });
  await expect(disk).toBeVisible();
  await disk.click();
  await expect(page.getByRole("main", { name: "Resources" })).toBeVisible();
});
