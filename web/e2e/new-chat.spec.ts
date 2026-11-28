import { holdToRecord, test, recordId } from "./helpers";
// The new chat screen: a big composer, its project and ephemeral at the top, chips for
// what the agent runs on, Send to start it, and To Master.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page, route = "", setup: string[] = []) {
  await fetch(`${MOCK}/reset`);
  for (const path of setup) expect((await fetch(`${MOCK}${path}`)).ok).toBe(true);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
}

/** With `COMPOSER_SHOTS=DIR`, keeps a picture for review. */
async function shot(page: Page, name: string) {
  const dir = process.env.COMPOSER_SHOTS;
  if (dir) {
    await page.waitForTimeout(300);
    await page.screenshot({ path: `${dir}/${name}.png` });
  }
}

const launches = async () => (await fetch(`${MOCK}/launches`)).json() as Promise<Record<string, unknown>[]>;
const sentPhotos = async () => (await fetch(`${MOCK}/photos`)).json() as Promise<{ topic: string; text: string }[]>;
const screen = (page: Page) => page.getByRole("dialog", { name: "New chat" });

async function newChat(page: Page, phone: boolean) {
  if (phone) await page.locator(".dock").getByRole("button", { name: "New agent" }).click();
  else await page.locator(".sidebar__head").getByRole("button", { name: "New agent" }).click();
  await expect(screen(page)).toBeVisible();
}

for (const size of [
  { name: "phone", viewport: { width: 390, height: 844 } },
  { name: "desktop", viewport: { width: 1600, height: 1000 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });

    test(`starts an ephemeral agent in the chosen project with the text as its first message (${size.name})`, async ({ page }) => {
      await open(page);
      await newChat(page, size.name === "phone");
      const field = screen(page).getByRole("textbox", { name: "First message" });
      // Focused, ready to type.
      await expect(field).toBeFocused();
      const send = screen(page).getByRole("button", { name: /^Start in / });
      // Nothing typed: the mic, as in a chat's composer, and To Master beside it, waiting for text.
      await expect(send).toHaveCount(0);
      const mic = screen(page).getByRole("button", { name: "Record a voice message" });
      await expect(mic).toBeVisible();
      const toMaster = screen(page).getByRole("button", { name: "To Master" });
      await expect(toMaster).toBeVisible();
      await expect(toMaster).toBeDisabled();
      const [m, b] = [(await mic.boundingBox())!, (await toMaster.boundingBox())!];
      expect(Math.abs(m.y + m.height / 2 - (b.y + b.height / 2))).toBeLessThan(2);
      expect(b.x + b.width).toBeLessThanOrEqual(m.x);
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
      // Ephemeral: tinted, and the screen says when it goes.
      const timer = screen(page).getByRole("button", { name: "Ephemeral" });
      await expect(timer).toHaveAttribute("aria-pressed", "false");
      await timer.click();
      await expect(timer).toHaveAttribute("aria-pressed", "true");
      await expect(screen(page).getByRole("status")).toHaveText("Deletes after 30 min idle");
      await field.click();
      await field.pressSequentially("Summarize the ");
      await page.keyboard.press("Control+b");
      await field.pressSequentially("open");
      await page.keyboard.press("Control+b");
      await field.pressSequentially(" issues");
      await expect(field.locator("b, strong")).toHaveText("open");
      await expect(toMaster).toBeEnabled();
      // The chips show what it runs on.
      await expect(screen(page).getByRole("group", { name: "Agent" }).getByRole("button")).toHaveText([/Claude/, /Default model · default effort/, /Agent/]);
      await shot(page, `new-chat-typed-${size.name}`);
      // The chips never sit under To Master and Send.
      const chips = (await screen(page).getByRole("group", { name: "Agent" }).boundingBox())!;
      for (const name of ["To Master", "Start in dot"]) {
        const b = (await screen(page).getByRole("button", { name }).boundingBox())!;
        const overlaps = chips.x < b.x + b.width && chips.x + chips.width > b.x && chips.y < b.y + b.height && chips.y + chips.height > b.y;
        expect(overlaps, name).toBe(false);
      }
      await send.click();
      await expect(screen(page)).toHaveCount(0);
      await expect.poll(launches).toEqual([expect.objectContaining({ project_id: recordId("dot"), ephemeral: true, prompt: "Summarize the **open** issues" })]);
      // Its chat opens with the timer mark.
      const chat = page.getByRole("main", { name: /New / });
      await expect(chat.locator(".chat__head").getByRole("img", { name: "Ephemeral" })).toBeVisible({ timeout: 10_000 });
    });

    test(`To Master sends the text to the Master's chat and opens it (${size.name})`, async ({ page }) => {
      // An older, exited Master chat listed first: the text goes to the current one.
      await open(page, "", ["/old-master"]);
      await newChat(page, size.name === "phone");
      const field = screen(page).getByRole("textbox", { name: "First message" });
      await field.fill("Remind me what is due this week");
      await screen(page).getByRole("button", { name: "To Master" }).click();
      await expect(screen(page)).toHaveCount(0);
      const chat = page.getByRole("main", { name: "Master" });
      await expect(chat.locator(".bubble--owner").last()).toHaveText("Remind me what is due this week");
      expect(await launches()).toEqual([]);
      await expect(page).toHaveURL(/#\/topic\/master$/);
    });
  });
}

test("opened from a project, it starts there; a manager takes the text as its request; Cancel keeps the draft", async ({ page }) => {
  await open(page, "#/project/homelab");
  const here = page.getByRole("main", { name: "homelab" }).getByRole("button", { name: "New agent" }).first();
  await here.click();
  await expect(screen(page).getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: homelab");
  const field = screen(page).getByRole("textbox", { name: "First message" });
  await field.fill("Upgrade the cluster");
  await screen(page).getByRole("button", { name: "Cancel" }).click();
  await expect(screen(page)).toHaveCount(0);
  await here.click();
  await expect(field).toHaveText("Upgrade the cluster");
  await screen(page).getByRole("button", { name: "Type: Agent" }).click();
  await page.getByRole("menuitemradio", { name: /Manager/ }).click();
  await expect(screen(page).getByRole("textbox", { name: "Request" })).toBeVisible();
  // A manager's request starts a manager: To Master is for an agent's message.
  await expect(screen(page).getByRole("button", { name: "To Master" })).toHaveCount(0);
  // Its model and effort, and its team's, in the existing pickers.
  await screen(page).getByRole("button", { name: /^Model and effort/ }).click();
  await expect(page.getByRole("dialog", { name: "Model and effort" }).getByRole("radiogroup", { name: "Team model" })).toBeVisible();
  await page.getByRole("dialog", { name: "Model and effort" }).getByRole("button", { name: "Done" }).click();
  // Shift+Enter is a new line; Enter starts it, as Enter sends in a chat.
  const request = screen(page).getByRole("textbox", { name: "Request" });
  await request.press("End");
  await request.press("Shift+Enter");
  await request.pressSequentially("today");
  await expect.poll(launches).toEqual([]);
  await request.press("Enter");
  await expect.poll(launches, { timeout: 15_000 }).toEqual([expect.objectContaining({ project_id: recordId("homelab"), manager: true, task: "Upgrade the cluster\ntoday" })]);
});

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
  await page.getByRole("link", { name: /^New manager/ }).first().click();
  await expect(page.locator(".message--owner .audio")).toBeVisible({ timeout: 15_000 });
});

test("photos and files go with an agent's first message, an admin's project too; a manager's request is text alone", async ({ page }) => {
  // The admin's own projects open their agents in the project's Agents window.
  await open(page, "", ["/features?admin=true"]);
  await newChat(page, false);
  const field = screen(page).getByRole("textbox", { name: "First message" });
  await field.fill("Crop these");
  await page.evaluate(async () => {
    const canvas = document.createElement("canvas");
    canvas.width = 40;
    canvas.height = 40;
    canvas.getContext("2d")!.fillRect(0, 0, 40, 40);
    const blob = await new Promise<Blob>((resolve) => canvas.toBlob((b) => resolve(b!), "image/png"));
    const dt = new DataTransfer();
    dt.items.add(new File([blob], "shot.png", { type: "image/png" }));
    dt.items.add(new File(["# Notes"], "notes.md", { type: "text/markdown" }));
    document.activeElement!.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
  });
  await expect(screen(page).locator(".tray__item")).toHaveCount(2);
  await expect(screen(page).getByText("New agents open in the project’s Agents window.", { exact: false })).toBeVisible();
  // A manager takes no attachments: no Attach, and Start waits with what to do instead.
  await screen(page).getByRole("button", { name: "Type: Agent" }).click();
  await page.getByRole("menuitemradio", { name: /^Manager/ }).click();
  await expect(screen(page).getByRole("button", { name: "Attach" })).toHaveCount(0);
  await expect(screen(page).getByRole("button", { name: "Start in Chats" })).toBeDisabled();
  await expect(screen(page).locator(".new-chat__refused")).toHaveText("A manager’s request is text or a voice note: remove the attachments, or start an Agent.");
  await shot(page, "new-chat-manager-attachments");
  // An agent takes them, in the one create request.
  await screen(page).getByRole("button", { name: "Type: Manager" }).click();
  await page.getByRole("menuitemradio", { name: /^Agent/ }).click();
  await expect(screen(page).getByRole("button", { name: "Attach" })).toBeVisible();
  await expect(screen(page).locator(".new-chat__refused")).toHaveCount(0);
  await screen(page).getByRole("button", { name: "Start in Chats" }).click();
  await expect(screen(page)).toHaveCount(0, { timeout: 10_000 });
  const [launch] = await launches();
  // In Chats: no project and no folder, so the worker makes the chat's folder there.
  expect(launch).not.toHaveProperty("project");
  expect(launch).not.toHaveProperty("cwd");
  expect(launch).toMatchObject({
    prompt: "Crop these",
    attachments: [expect.objectContaining({ kind: "photo", file_name: "shot.png" }), expect.objectContaining({ kind: "document", file_name: "notes.md" })],
  });
  await expect.poll(sentPhotos).toEqual([expect.objectContaining({ text: "Crop these" })]);
});
