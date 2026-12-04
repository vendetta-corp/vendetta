// VMs in the web client against the mock's hosts (mock/hosts.ts, in the sharing
// world): New project's Runtime choice, Settings → Fleet → Hosts, New host and
// its job, and a made host's page with its actions (docs/app-protocol.md, "Hosts").
import { type Page, expect } from "@playwright/test";
import { MOCK, test } from "./helpers";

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
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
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

const dialog = (page: Page) => page.getByRole("dialog");
const hosts = (page: Page) => page.getByRole("navigation", { name: "Hosts" });

test.afterAll(async () => {
  await fetch(`${MOCK}/sharing?off`);
  await fetch(`${MOCK}/reset`);
});

test("New project offers the runtimes that run here, says why one can't, and sends a VM's changed sizes", async ({ page }) => {
  const creates = sent(page, "projects");
  await open(page);
  await page.locator(".sidebar__head").getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: "New project" }).click();
  const runtime = dialog(page).getByLabel("Runtime");
  await expect(runtime.locator("option")).toHaveText(["Container", "VM"]);
  await expect(runtime).toHaveValue("podman");
  await expect(dialog(page).getByText("Micro VM can't run here: no writable /dev/kvm.")).toBeVisible();
  await expect(dialog(page).locator("#sandbox-cpus")).toHaveCount(0);
  await runtime.selectOption("vm");
  await expect(dialog(page).locator("#sandbox-cpus .stepper__value")).toHaveText("2");
  await expect(dialog(page).locator("#sandbox-memory .stepper__value")).toHaveText("4 GB");
  await expect(dialog(page).locator("#sandbox-disk .stepper__value")).toHaveText("30 GB");
  await expect(dialog(page).getByText("VM: a full VM on this host.")).toBeVisible();
  await expect(dialog(page).getByText("VM folder: 14 GB of 40 GB used")).toBeVisible();
  await dialog(page).getByRole("button", { name: "More cpus" }).click();
  await dialog(page).getByRole("button", { name: "More disk" }).click();
  await expect(dialog(page).locator("#sandbox-disk .stepper__value")).toHaveText("35 GB");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/new-project-runtime.png` });
  await dialog(page).getByLabel("Project name").fill("vmbench");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page).locator(".job.is-done")).toBeVisible({ timeout: 15_000 });
  expect(creates.filter((f) => f.action === "create").map((f) => f.args)).toEqual([{ from: { new: "vmbench" }, runtime: "vm", size: { cpus: 3, disk: "35G" } }]);
});

test("Hosts lists this worker's, and a host's page refuses Destroy naming its running agents", async ({ page }) => {
  await open(page, "#/settings");
  await page.locator("#settings-hosts").click();
  await expect(page.getByRole("heading", { name: "Hosts", level: 1 })).toBeVisible();
  const lab = hosts(page).locator("#host-row-lab");
  await expect(lab).toContainText("VM · Running");
  await expect(lab.locator(".host-sizes")).toHaveText("2 CPUs · 4 GB · 40 GB");
  await expect(hosts(page).locator("#host-row-tiny")).toContainText("Micro VM · Stopped");
  await lab.click();
  await expect(page.locator("#host-state dd")).toHaveText("Running");
  await expect(page.locator("#host-disk-used dd")).toHaveText("12.1 GB of 40 GB");
  await expect(page.locator("#host-start")).toHaveCount(0);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/host-page.png` });
  await page.locator("#host-destroy").click();
  await expect(dialog(page).getByText("Its worker leaves the fleet, and its VM and every disk of it are deleted.")).toBeVisible();
  await dialog(page).getByRole("button", { name: "Destroy lab" }).click();
  const busy = page.getByRole("dialog", { name: "Agents run on lab" });
  await expect(busy.locator("li")).toHaveText(["Fix login", "Review PR"]);
  await expect(busy.getByText("Stop them first.")).toBeVisible();
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/host-busy.png` });
});

test("a stopped host starts through its job's steps, and one destroyed leaves the list", async ({ page }) => {
  await open(page, "#/hosts/_/tiny");
  await expect(page.locator("#host-state dd")).toHaveText("Stopped");
  await page.locator("#host-start").click();
  await expect(page.locator(".job__step")).toHaveText(["Start the VM", "Wait for its worker to link"]);
  await expect(page.locator("#host-state dd")).toHaveText("Running", { timeout: 15_000 });
  await expect(page.locator("#host-worker dd")).toHaveText("Linked");
  await page.locator("#host-destroy").click();
  await dialog(page).getByRole("button", { name: "Destroy tiny" }).click();
  await expect(page).toHaveURL(/#\/hosts$/, { timeout: 15_000 });
  await expect(hosts(page).locator("#host-row-tiny")).toHaveCount(0, { timeout: 15_000 });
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

test("with a fleet, each worker has its section, and a host made on another follows its job there", async ({ page }) => {
  const asked = sent(page, "hosts");
  await open(page, "#/hosts", ["/fleet?on"]);
  const sections = hosts(page).locator(".hosts-section .q-section__title");
  // Relayed through desk: asked once without `at`, once with it, shown once.
  await expect(sections).toHaveText(["desk", "vm"]);
  await expect(hosts(page).getByRole("region", { name: "vm" })).toContainText("None made here.");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/hosts-fleet.png` });
  await page.locator("#hosts-new").click();
  const sheet = page.getByRole("dialog", { name: "New host" });
  await sheet.getByLabel("Made by").selectOption("vm");
  await expect(sheet.getByLabel("Kind").locator("option")).toHaveText(["VM", "Micro VM"]);
  await sheet.getByLabel("Kind").selectOption("microvm");
  await expect(sheet.locator("#host-cpus .stepper__value")).toHaveText("2");
  await expect(sheet.getByText("Micro VM: starts in seconds, runs agents only.")).toBeVisible();
  await sheet.getByLabel("Name").fill("burst");
  await sheet.locator("#host-create").click();
  await expect(sheet.getByText("burst is linked. Its agents show with the fleet’s.")).toBeVisible({ timeout: 20_000 });
  expect(asked.find((f) => f.action === "create")?.args).toEqual({ name: "burst", kind: "microvm", at: "vm" });
  await sheet.getByRole("button", { name: "Done" }).click();
  await expect(hosts(page).getByRole("region", { name: "vm" }).locator("#host-row-burst")).toContainText("Micro VM · Running", { timeout: 15_000 });
  await hosts(page).locator("#host-row-burst").click();
  await expect(page).toHaveURL(/#\/hosts\/vm\/burst$/);
  await expect(page.locator("#host-made-by dd")).toHaveText("vm");
});

test("a host page on another worker shows a job another device started there, and its end", async ({ page }) => {
  await open(page, "#/hosts", ["/fleet?on", "/hosts?at=vm&add=edge"]);
  await hosts(page).locator("#host-row-edge").click();
  await expect(page.locator("#host-state dd")).toHaveText("Stopped");
  // Another device starts it: only `jobs list {at: "vm"}` says so.
  const started = await fetch(`${MOCK}/hosts?at=vm&name=edge&act=start&step=2500`);
  expect(started.ok).toBe(true);
  await page.getByRole("button", { name: "Refresh" }).click();
  await expect(page.locator("#host-state dd")).toHaveText("Busy");
  await expect(page.locator(".job__step")).toHaveText(["Start the VM", "Wait for its worker to link"]);
  await expect(page.locator("#host-start, #host-stop, #host-destroy")).toHaveCount(0);
  await expect(page.locator("#host-state dd")).toHaveText("Running", { timeout: 15_000 });
  await expect(page.locator("#host-stop")).toBeVisible();
});
