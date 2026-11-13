// An agent with several managers: listed beneath each, the others named there; Managers… adds
// and removes them; leaving one manager's team keeps the others; a cycle is refused with its reason.
import { type Page, expect, test } from "@playwright/test";
import { MOCK, open, projectGroup, titled } from "./helpers";

/** With `COMPOSER_SHOTS=DIR`, keeps a picture for review. */
async function shot(page: Page, name: string) {
  const dir = process.env.COMPOSER_SHOTS;
  if (dir) {
    await page.waitForTimeout(300);
    await page.screenshot({ path: `${dir}/${name}.png` });
  }
}

const managerSets = async () => (await fetch(`${MOCK}/managers`)).json() as Promise<Record<string, unknown>[]>;
const dialog = (page: Page) => page.getByRole("dialog", { name: "Managers" });
const its = (page: Page) => dialog(page).getByRole("group", { name: "Its Managers" }).getByRole("checkbox");

/** "Web client parity" (in Fix the HUD resize's team) gets Release notes as a second manager from Managers…. */
async function addSecond(page: Page) {
  const mux = projectGroup(page, "muxscope");
  await titled(mux, "Web client parity").first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Managers…" }).click();
  await expect(its(page)).toHaveText([/Fix the HUD resize/]);
  await expect(its(page)).toHaveAttribute("aria-checked", "true");
  await dialog(page).getByRole("textbox", { name: "Find an agent" }).fill("release");
  await dialog(page).getByRole("group", { name: "Agents" }).getByRole("checkbox", { name: /Release notes/ }).click();
  await shot(page, `managers-dialog-${page.viewportSize()!.width < 600 ? "phone" : "desktop"}`);
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect.poll(managerSets).toEqual([{ topic: "t1", managers: ["t2", "t3"] }]);
}

for (const size of [
  { name: "phone", viewport: { width: 390, height: 844 } },
  { name: "desktop", viewport: { width: 1280, height: 900 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });

    test(`a member of two managers shows beneath each, naming the other there, and both in its chat (${size.name})`, async ({ page }) => {
      await open(page);
      await addSecond(page);
      const mux = projectGroup(page, "muxscope");
      const rows = titled(mux, "Web client parity");
      await expect(rows).toHaveCount(2);
      // Beneath each manager, "also" and the other's name.
      const beneath = (manager: string) =>
        mux.locator(".row").evaluateAll(
          (all, [manager, member]) => {
            const titles = all.map((r) => ({ title: r.querySelector(".row__title")?.textContent, depth: Number(r.getAttribute("data-depth") ?? 0), also: r.querySelector(".team-also .team-tag__names")?.textContent ?? "" }));
            const at = titles.findIndex((r) => r.title === manager);
            const team = [];
            for (let i = at + 1; i < titles.length && titles[i].depth > titles[at].depth; i++) team.push(titles[i]);
            return team.find((r) => r.title === member);
          },
          [manager, "Web client parity"],
        );
      expect(await beneath("Fix the HUD resize")).toMatchObject({ depth: 1, also: "also Release notes" });
      expect(await beneath("Release notes")).toMatchObject({ depth: 1, also: "also Fix the HUD resize" });
      await expect(rows.first().getByRole("button", { name: "Also managed by Fix the HUD resize" })).toBeVisible();
      await shot(page, `managers-tree-${size.name}`);
      // Beneath one manager, the mark names the other: a tap opens that one's chat, not the member's.
      await rows.first().locator(".team-also").click();
      await expect(page).toHaveURL(/#\/topic\/t2$/);
      // Its chat names both; the mark opens either one's chat from a short list.
      await page.evaluate(() => (location.hash = "#/topic/t1"));
      const head = page.getByRole("main", { name: "Web client parity" }).locator(".chat__head");
      const mark = head.locator(".team-tag--member");
      await expect(mark).toHaveAccessibleName("Managed by Fix the HUD resize and Release notes");
      // No tooltip of its own to lie over the menu.
      await expect(mark).not.toHaveAttribute("title");
      await expect(mark.locator(".team-tag__names")).toHaveText("Fix the HUD r…, Release notes");
      await mark.click();
      const choose = page.getByRole("menu", { name: "Open a Manager's Chat" });
      // One layer: its managers, then Managers… to change them; Save's toast no longer over it.
      await expect(choose.getByRole("menuitem")).toHaveText(["Fix the HUD resize", "Release notes", "Managers…"]);
      await expect(page.locator(".toast")).toHaveCount(0);
      await shot(page, `managers-chat-${size.name}`);
      await choose.getByRole("menuitem", { name: "Managers…" }).click();
      await expect(its(page)).toHaveText([/Fix the HUD resize/, /Release notes/]);
      await dialog(page).getByRole("button", { name: "Cancel" }).click();
      await mark.click();
      await choose.getByRole("menuitem", { name: "Release notes" }).click();
      await expect(page).toHaveURL(/#\/topic\/t3$/);
    });
  });
}

test("Remove from a manager beneath it leaves that team alone; removing in Managers… too", async ({ page }) => {
  await open(page);
  await addSecond(page);
  const mux = projectGroup(page, "muxscope");
  // The row beneath Release notes: its menu leaves Release notes.
  const underRelease = mux.locator(".row", { has: page.locator(".team-also", { hasText: "Fix the HUD resize" }) });
  await underRelease.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Remove from Release notes’s Team" }).click();
  await expect(titled(mux, "Web client parity")).toHaveCount(1);
  await expect(titled(mux, "Web client parity").locator(".team-also")).toHaveCount(0);
  // Still in Fix the HUD resize's team; Managers… removes that one too.
  await titled(mux, "Web client parity").click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: "Remove from Fix the HUD resize’s Team" })).toBeVisible();
  await page.getByRole("menuitem", { name: "Managers…" }).click();
  await its(page).click();
  await expect(its(page)).toHaveAttribute("aria-checked", "false");
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect.poll(managerSets).toEqual([
    { topic: "t1", managers: ["t2", "t3"] },
    { topic: "t1", managers: [] },
  ]);
  await expect(titled(mux, "Web client parity")).not.toHaveClass(/row--member/);
});

test("a manager that would make the agent its own manager is refused, its reason shown, nothing changed", async ({ page }) => {
  // Web client parity manages Release notes through an agent without a chat here: the server knows, this client does not.
  await open(page);
  expect((await fetch(`${MOCK}/hidden-manager?member=t3&manager=t1`)).ok).toBe(true);
  const mux = projectGroup(page, "muxscope");
  await titled(mux, "Web client parity").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Managers…" }).click();
  await dialog(page).getByRole("group", { name: "Agents" }).getByRole("checkbox", { name: /Release notes/ }).click();
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(dialog(page).getByRole("alert")).toHaveText("An agent cannot join the team of a manager in its own team, at any depth");
  // Nothing changed: still beneath Fix the HUD resize alone.
  await expect(titled(projectGroup(page, "muxscope"), "Web client parity")).toHaveCount(1);
  await shot(page, "managers-cycle");
});
