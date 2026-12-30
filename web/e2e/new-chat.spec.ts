import { holdToRecord, newAgent, settled, test, recordId, online } from "./helpers";
// The new chat screen where a browser is needed: where its mic, To Master, and menus sit, Ctrl+B
// bold, a voice note, and a pasted photo. Projects, To Master, and a manager's request:
// src/ui/new-chat.test.tsx.
import { type Locator, type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page, route = "", setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

/** With `COMPOSER_SHOTS=DIR`, keeps a picture for review. */
async function shot(page: Page, name: string) {
  const dir = process.env.COMPOSER_SHOTS;
  if (dir) {
    await settled(page);
    await page.screenshot({ path: `${dir}/${name}.png` });
  }
}

const launches = async () => (await fetch(`${MOCK}/launches`)).json() as Promise<Record<string, unknown>[]>;
const sentPhotos = async () => (await fetch(`${MOCK}/photos`)).json() as Promise<{ topic: string; text: string }[]>;
const screen = (page: Page) => page.getByRole("dialog", { name: /^New (agent|manager)$/ });

async function newChat(page: Page) {
  await newAgent(page);
  await expect(screen(page)).toBeVisible();
}

/** Pastes a photo in the field that has the focus, and these Markdown files with it. */
async function pastePhoto(page: Page, files: Record<string, string> = {}) {
  await page.evaluate(async (files) => {
    const canvas = document.createElement("canvas");
    canvas.width = 40;
    canvas.height = 40;
    canvas.getContext("2d")!.fillRect(0, 0, 40, 40);
    const blob = await new Promise<Blob>((resolve) => canvas.toBlob((b) => resolve(b!), "image/png"));
    const dt = new DataTransfer();
    dt.items.add(new File([blob], "shot.png", { type: "image/png" }));
    for (const [name, text] of Object.entries(files)) dt.items.add(new File([text], name, { type: "text/markdown" }));
    document.activeElement!.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
  }, files);
}

for (const size of [
  { name: "phone", viewport: { width: 390, height: 844 } },
  { name: "desktop", viewport: { width: 1600, height: 1000 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });

    test(`starts an ephemeral agent in the chosen project with the text as its first message (${size.name})`, async ({ page }) => {
      await open(page);
      await newChat(page);
      const field = screen(page).getByRole("textbox", { name: "First message" });
      // Focused, ready to type.
      await expect(field).toBeFocused();
      const send = screen(page).getByRole("button", { name: /^Start the (agent|manager) in / });
      // Nothing typed: To Master and Start wait for text, the mic between them.
      await expect(send).toBeDisabled();
      const mic = screen(page).getByRole("button", { name: "Record a voice message" });
      await expect(mic).toBeVisible();
      const toMaster = screen(page).getByRole("button", { name: "To Master" });
      await expect(toMaster).toBeVisible();
      await expect(toMaster).toBeDisabled();
      const [m, b] = [(await mic.boundingBox())!, (await toMaster.boundingBox())!];
      expect(Math.abs(m.y + m.height / 2 - (b.y + b.height / 2))).toBeLessThan(2);
      const s = (await send.boundingBox())!;
      expect(Math.abs(m.y + m.height / 2 - (s.y + s.height / 2))).toBeLessThan(2);
      expect(b.x + b.width).toBeLessThanOrEqual(m.x);
      expect(m.x + m.width).toBeLessThanOrEqual(s.x);
      await shot(page, `new-chat-empty-${size.name}`);
      // The project dropdown: Chats, first in its list; another is picked from it.
      const projectButton = screen(page).getByRole("button", { name: /^Project: / });
      await expect(projectButton).toHaveAccessibleName("Project: Chats");
      await projectButton.click();
      await expect(screen(page).getByRole("option").first()).toHaveAccessibleName(/^Chats/);
      await expect(screen(page).getByRole("option").first()).toContainText("A new folder for each chat");
      await screen(page).getByRole("textbox", { name: "Find a project" }).fill("dot");
      await screen(page).getByRole("option", { name: /^dot/ }).click();
      await expect(projectButton).toHaveAccessibleName("Project: dot");
      // Ephemeral is a switch, and the screen says when it goes.
      const timer = screen(page).getByRole("switch", { name: "Ephemeral" });
      await expect(timer).toHaveAttribute("aria-checked", "false");
      await timer.click();
      await expect(timer).toHaveAttribute("aria-checked", "true");
      await expect(screen(page).getByRole("status")).toHaveText("Deletes after 30 min idle");
      await field.click();
      await field.pressSequentially("Summarize the ");
      await page.keyboard.press("Control+b");
      await field.pressSequentially("open");
      await page.keyboard.press("Control+b");
      await field.pressSequentially(" issues");
      await expect(field.locator("b, strong")).toHaveText("open");
      await expect(toMaster).toBeEnabled();
      // The menus show what it runs on.
      await expect(screen(page).getByRole("group", { name: "Agent" }).getByRole("button")).toHaveText([/Claude/, /^Claude on this computer$/, "Default model", "Default effort"]);
      await shot(page, `new-chat-typed-${size.name}`);
      // The menus never sit under To Master and Send.
      const menus = (await screen(page).locator(".new-chat__choices").boundingBox())!;
      for (const name of ["To Master", "Start the agent in dot"]) {
        const b = (await screen(page).getByRole("button", { name }).boundingBox())!;
        const overlaps = menus.x < b.x + b.width && menus.x + menus.width > b.x && menus.y < b.y + b.height && menus.y + menus.height > b.y;
        expect(overlaps, name).toBe(false);
      }
      await send.click();
      await expect(screen(page)).toHaveCount(0);
      await expect.poll(launches).toEqual([expect.objectContaining({ project_id: recordId("dot"), ephemeral: true, prompt: "Summarize the **open** issues" })]);
      // Its chat opens ephemeral: its menu offers to end that (the header carries no mark, as iOS's).
      const chat = page.getByRole("main", { name: /New / });
      await expect(chat.locator(".chat__head")).toBeVisible({ timeout: 10_000 });
      await expect(async () => {
        await chat.locator(".chat__about").click();
        await expect(page.getByRole("menuitem", { name: "Not ephemeral" })).toBeVisible({ timeout: 1000 });
      }).toPass({ timeout: 10_000 });
      await page.keyboard.press("Escape");
    });
  });
}

test("a manager takes a voice note as its request, shown in its chat", async ({ page }) => {
  await open(page, "#/project/homelab");
  await page.getByRole("main", { name: "homelab" }).getByRole("button", { name: "New agent" }).first().click();
  await screen(page).getByRole("button", { name: "Type: Agent" }).click();
  await page.getByRole("menuitemradio", { name: /Manager/ }).click();
  await holdToRecord(page);
  await expect.poll(launches, { timeout: 15_000 }).toEqual([
    expect.objectContaining({ manager: true, attachments: [expect.objectContaining({ kind: "voice" })] }),
  ]);
  expect((await launches())[0]).not.toHaveProperty("task");
  await page.locator(".sidebar .row__link", { hasText: /New manager/ }).first().click();
  await expect(page.locator(".message--owner .audio")).toBeVisible({ timeout: 15_000 });
});

for (const kind of ["agent", "manager"]) test(`photos and files go with a new ${kind}'s first message, an admin's project too`, async ({ page }) => {
  // The admin's own projects open their agents in the project's Agents window.
  await open(page, "", ["/features?admin=true"]);
  await newChat(page);
  const field = screen(page).getByRole("textbox", { name: "First message" });
  await field.fill("Crop these");
  await pastePhoto(page, { "notes.md": "# Notes" });
  await expect(screen(page).locator(".tray__item")).toHaveCount(2);
  if (kind === "manager") {
    await screen(page).getByRole("button", { name: "Type: Agent" }).click();
    await page.getByRole("menuitemradio", { name: /^Manager/ }).click();
    await expect(screen(page).locator(".tray__item")).toHaveCount(2);
    await shot(page, "new-chat-manager-attachments");
  }
  await expect(screen(page).getByRole("button", { name: "Attach" })).toBeVisible();
  await screen(page).getByRole("button", { name: `Start the ${kind} in Chats` }).click();
  await expect(screen(page)).toHaveCount(0, { timeout: 10_000 });
  const [launch] = await launches();
  // In Chats: no project and no folder, so the worker makes the chat's folder there.
  expect(launch).not.toHaveProperty("project");
  expect(launch).not.toHaveProperty("cwd");
  expect(launch).toMatchObject({
    ...(kind === "manager" ? { manager: true, task: "Crop these" } : { prompt: "Crop these" }),
    attachments: [expect.objectContaining({ kind: "photo", file_name: "shot.png" }), expect.objectContaining({ kind: "document", file_name: "notes.md" })],
  });
  await expect.poll(sentPhotos).toEqual([expect.objectContaining({ text: "Crop these" })]);
});

for (const width of [390, 1280]) {
  test(`a photo stands in line with the title and the words under it, ${width} wide`, async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    await open(page);
    await newChat(page);
    const field = screen(page).getByRole("textbox", { name: "First message" });
    await field.fill("Crop this");
    await pastePhoto(page);
    const thumb = screen(page).locator(".tray__item");
    await expect(thumb).toHaveCount(1);
    await shot(page, `new-chat-photo-${width}`);
    /** Where its words begin, whatever its padding. */
    const words = (of: Locator) =>
      of.evaluate((element) => {
        const range = document.createRange();
        range.selectNodeContents(element);
        return range.getBoundingClientRect().x;
      });
    const edges = { title: await words(screen(page).locator(".new-chat__type .pick__value")), field: await words(field), photo: (await thumb.boundingBox())!.x };
    expect(Math.abs(edges.photo - edges.field), JSON.stringify(edges)).toBeLessThanOrEqual(1);
    expect(Math.abs(edges.photo - edges.title), JSON.stringify(edges)).toBeLessThanOrEqual(1);
  });
}

for (const width of [360, 390]) {
  test(`everything stays within a phone ${width} wide: Cancel, the title and Start, for an agent, a manager and one in a team`, async ({ page }) => {
    await page.setViewportSize({ width, height: 780 });
    await open(page);
    await newChat(page);
    await screen(page).getByRole("switch", { name: "Ephemeral" }).click();
    /** Each is whole on the screen, its words uncut, and beside no other. */
    const fits = async (type: "Agent" | "Manager") => {
      const parts = [screen(page).getByRole("button", { name: `Type: ${type}` }), screen(page).getByRole("switch", { name: "Ephemeral" }), screen(page).getByRole("button", { name: "Cancel" })];
      let end = 0;
      for (const part of [...parts, screen(page).getByRole("button", { name: /^Start the / })]) {
        const box = (await part.boundingBox())!;
        expect(box.x).toBeGreaterThanOrEqual(0);
        expect(box.x + box.width).toBeLessThanOrEqual(width);
      }
      // Its words are whole inside the title's button.
      const [title, words] = [(await parts[0].boundingBox())!, (await parts[0].locator(".pick__value").boundingBox())!];
      expect(words.x + words.width).toBeLessThanOrEqual(title.x + title.width);
      for (const part of parts) {
        const box = (await part.boundingBox())!;
        expect(box.x).toBeGreaterThanOrEqual(end);
        end = box.x + box.width;
      }
      const gone = (await screen(page).getByRole("status").boundingBox())!;
      const bar = (await parts[2].boundingBox())!;
      expect(gone.y).toBeGreaterThanOrEqual(bar.y + bar.height - 8);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
    };
    await fits("Agent");
    await shot(page, `new-chat-ephemeral-${width}`);
    await screen(page).getByRole("button", { name: "Type: Agent" }).click();
    await page.getByRole("menuitemradio", { name: /^Manager/ }).click();
    await fits("Manager");
    await shot(page, `new-manager-ephemeral-${width}`);
    // From a manager's chat it joins that team, said on a line of its own too.
    await page.goto("/#/topic/t2");
    await page.reload();
    await online(page);
    await page.locator(".chat__about").click();
    await page.getByRole("menuitem", { name: "New agent in team…" }).click();
    await screen(page).getByRole("switch", { name: "Ephemeral" }).click();
    await fits("Agent");
    const team = (await screen(page).getByTestId("new-chat-in-team").boundingBox())!;
    expect(team.x + team.width).toBeLessThanOrEqual(width);
    await shot(page, `new-chat-in-team-${width}`);
  });
}
