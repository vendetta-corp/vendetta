// New host on this worker in the web client against the mock's hosts (mock/hosts.ts, in the sharing
// world): its name check, its job's steps until linked, and the list. The rest: src/ui/hosts.test.tsx.
import { type Page, expect } from "@playwright/test";
import { MOCK, test, online } from "./helpers";

/** A folder for the screens' pictures, when set. */
const SHOTS = process.env.HOSTS_SHOTS;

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

/** The frames of `type` the page sends from now on. */
function sent(page: Page, type: string): Record<string, any>[] {
  const frames: Record<string, any>[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", (f) => {
      const frame = JSON.parse(String(f.payload));
      if (frame.type === type) frames.push(frame);
    }),
  );
  return frames;
}

const hosts = (page: Page) => page.getByRole("navigation", { name: "Hosts" });

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
  await fetch(`${MOCK}/reset`);
});

test("New host checks its name, makes it through each step until linked, and lists it", async ({ page }) => {
  const asked = sent(page, "hosts");
  await open(page, "#/hosts");
  await page.locator("#hosts-new").click();
  const sheet = page.getByRole("dialog", { name: "New host" });
  await expect(sheet.locator("#host-worker")).toHaveCount(0);
  await expect(sheet.getByLabel("Kind").locator("option")).toHaveText(["VM"]);
  await expect(sheet.getByText("Micro VM can’t run on this worker: no writable /dev/kvm.")).toBeVisible();
  await sheet.getByLabel("Name").fill("lab_2");
  await expect(sheet.getByText("Use a-z, 0-9 and -.")).toBeVisible();
  await expect(sheet.locator("#host-create")).toBeDisabled();
  await sheet.getByLabel("Name").fill("box");
  await sheet.getByLabel("Tags").fill("gpu, big");
  await sheet.getByRole("button", { name: "More memory" }).click();
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/new-host.png` });
  await sheet.locator("#host-create").click();
  await expect(sheet.locator(".job__step")).toHaveText(["Get the host image", "Make its disks", "Start the VM", "Join the fleet", "Wait for its worker to link"]);
  await expect(sheet.getByText("box is linked. Its agents show with the fleet’s.")).toBeVisible({ timeout: 15_000 });
  expect(asked.find((f) => f.action === "create")?.args).toEqual({ name: "box", kind: "vm", size: { memory: "5g" }, tags: ["gpu", "big"] });
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(hosts(page).locator("#host-row-box")).toContainText("VM · Running");
  await expect(hosts(page).locator("#host-row-box .host-sizes")).toHaveText("2 CPUs · 5 GB · 30 GB");
});
