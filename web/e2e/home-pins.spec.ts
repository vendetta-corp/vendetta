// Home Screen pins: adding a page from its chat or an app in use, Settings' list, a pin full
// screen at /?pin=PAGE (live, closable, named as its own web app), and taking one off.
import { expect } from "@playwright/test";
import { MOCK, open, test } from "./helpers";

const LOG = "2026-10-31-training-log";

test("a chat's pinned page goes on the Home Screen, opens full screen live, installs as its own app, and comes off", async ({ page }) => {
  await open(page, "#/topic/t7");
  const strip = page.getByRole("region", { name: "Pinned pages" });
  await strip.getByRole("button", { name: "2 pinned pages, newest Training log" }).click();
  await strip.getByRole("button", { name: "Add Training log to Home Screen" }).click();
  await expect(page.locator(".toast")).toHaveText("Added to the Home Screen");
  await expect(strip.getByRole("button", { name: "Remove Training log from Home Screen" })).toHaveAttribute("aria-pressed", "true");

  await page.goto("/#/settings");
  const list = page.getByRole("region", { name: "Home Screen" });
  await expect(list.locator(".home-pin strong")).toHaveText(["Training log"]);
  await expect(list).toContainText("Share → Add to Home Screen");
  // The agent wrote the log's state: the pin loads it.
  await fetch(`${MOCK}/page-state?page=${LOG}`, { method: "POST", body: JSON.stringify({ sets: [{ exercise: "Deadlift", reps: 5, weight: 120 }] }) });
  await list.getByRole("link", { name: "Open Training log" }).click();

  // Full screen, without the app around it.
  await expect(page).toHaveURL(new RegExp(`/\\?pin=${LOG}#?/?$`));
  const screen = page.getByRole("main", { name: "Training log" });
  await expect(screen).toBeVisible();
  await expect(page.locator(".sidebar")).toHaveCount(0);
  await expect(page.locator(".composer")).toHaveCount(0);
  await expect(page.locator(".pin-screen__title")).toHaveText("Training log");
  await expect(page).toHaveTitle("Training log");

  // Named as its own web app: its manifest, from the link alone, and its icon.
  const manifest = page.locator('link[rel="manifest"]');
  await expect(manifest).toHaveCount(1);
  const href = await manifest.getAttribute("href");
  expect(href).toBe(`/pin.webmanifest?page=${LOG}&title=Training%20log`);
  const fetched = await page.request.get(href!);
  expect(fetched.headers()["content-type"]).toContain("application/manifest+json");
  const json = await fetched.json();
  expect(json).toMatchObject({ id: `/?pin=${LOG}`, name: "Training log", start_url: `/?pin=${LOG}`, display: "standalone", scope: "/" });
  const icon = await page.request.get(json.icons[0].src);
  expect(icon.headers()["content-type"]).toContain("image/svg+xml");
  expect(await icon.text()).toContain(">T</text>");
  await expect(page.locator('meta[name="apple-mobile-web-app-capable"]')).toHaveAttribute("content", "yes");
  await expect(page.locator('meta[name="mobile-web-app-capable"]')).toHaveAttribute("content", "yes");
  await expect(page.locator('meta[name="apple-mobile-web-app-title"]')).toHaveAttribute("content", "Training log");
  expect(await page.locator('link[rel="apple-touch-icon"]').getAttribute("href")).toMatch(/^data:image\/png;base64,/);

  // Live as in its chat: it follows its saved state, loads it, saves, and sends.
  const frame = page.frameLocator(".pin-screen__frame iframe");
  await expect(frame.locator("#sets li")).toHaveText(["1. Deadlift5 × 120 kg"]);
  await expect.poll(async () => (await (await fetch(`${MOCK}/page-watches`)).json()) as { action: string; page: string }[]).toContainEqual({ action: "watch", page: LOG });
  await frame.getByRole("button", { name: "Log set" }).click();
  await expect(frame.locator("#status")).toHaveText("Saved");
  await frame.getByRole("button", { name: "Send to coach" }).click();
  await expect(frame.locator("#status")).toHaveText("Sent to your coach");
  const sent = page.getByRole("region", { name: "Sent from this page" });
  await expect(sent.locator(".sent-panel__text")).toContainText("1. Deadlift 5 × 120 kg");
  await expect(sent.locator(".sent-panel__text")).toContainText("2. Squat 8 × 80 kg");

  // Closing goes to the chat it sends to, where the send shows.
  await page.getByRole("button", { name: "Close" }).click();
  await expect(page).toHaveURL(/#\/topic\/t7$/);
  expect(new URL(page.url()).searchParams.has("pin")).toBe(false);
  await expect(page.locator(".pin-screen")).toHaveCount(0);
  await expect(page.locator('link[rel="manifest"]')).toHaveCount(0);
  await expect(page.locator(".message--owner", { hasText: "Deadlift 5 × 120 kg" }).locator(".from-page")).toHaveText("from Training log");

  // Taken off from Settings, the list is empty again.
  await page.goto("/#/settings");
  await list.getByRole("button", { name: "Remove Training log from Home Screen" }).click();
  await expect(page.locator(".toast")).toHaveText("Removed from the Home Screen");
  await expect(list.locator(".home-pin")).toHaveCount(0);
});

test("an app in use goes on the Home Screen from its viewer, with its icon and glance", async ({ page }) => {
  await open(page, "#/view/gym-log-3f9a1c");
  await page.getByRole("button", { name: "Add to Home Screen" }).click();
  await expect(page.getByRole("button", { name: "Remove from Home Screen" })).toHaveAttribute("aria-pressed", "true");
  // The agent writes the glance into its state: every device hears the new list.
  await fetch(`${MOCK}/page-state?page=gym-log-3f9a1c`, { method: "POST", body: JSON.stringify({ glance: "Today: 12 sets · Bench 3×8" }) });
  await page.goto("/#/settings");
  const row = page.getByRole("region", { name: "Home Screen" }).locator(".home-pin");
  await expect(row.locator("strong")).toHaveText("Gym log");
  await expect(row).toContainText("Today: 12 sets · Bench 3×8");
  // Opened again after a reload, it is still listed: the client kept it.
  await page.goto(`/?pin=gym-log-3f9a1c`);
  await expect(page.getByRole("main", { name: "Gym log" })).toBeVisible();
  // An app in use sends to its chat: closing goes there.
  await page.getByRole("button", { name: "Close" }).click();
  await expect(page).toHaveURL(/#\/topic\/t7$/);
});

test("a page added from its card's menu hears the agent's rewrites of its state while pinned full screen", async ({ page }) => {
  await open(page, "#/topic/t4");
  const html = `<!doctype html><html><head><title>Counter</title></head><body><p id="n">waiting</p><script>
vendetta.state.load().then((v) => (document.getElementById("n").textContent = "loaded " + JSON.stringify(v)));
vendetta.state.onchange((v) => (document.getElementById("n").textContent = "heard " + JSON.stringify(v)));
</script></body></html>`;
  const posted = await fetch(`${MOCK}/page?topic=t4&name=2026-10-31-counter.html`, { method: "POST", body: html });
  expect(posted.ok).toBe(true);
  const card = page.locator(".page-card", { hasText: "Counter" });
  await card.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Add to Home Screen" }).click();
  await expect(page.locator(".toast")).toHaveText("Added to the Home Screen");
  await page.goto("/?pin=2026-10-31-counter");
  const frame = page.frameLocator(".pin-screen__frame iframe");
  await expect(frame.locator("#n")).toHaveText("loaded null");
  await expect.poll(async () => (await (await fetch(`${MOCK}/page-watches`)).json()) as { action: string; page: string }[]).toContainEqual({ action: "watch", page: "2026-10-31-counter" });
  await fetch(`${MOCK}/page-state?page=2026-10-31-counter`, { method: "POST", body: JSON.stringify({ n: 3 }) });
  await expect(frame.locator("#n")).toHaveText('heard {"n":3}');
});
