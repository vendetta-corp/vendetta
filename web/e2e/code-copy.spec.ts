import { test } from "./helpers";
// A reply's code block copies exactly its source, newlines as "\n", by its Copy button and by
// selecting it, so a terminal paste gets the lines it shows.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

const TOML = ['[plugins.terminal-tmux]', 'socket = "default"', "", "# the labels tmux shows", "tab_labels = [", '  "agent",', '\t"project",', "]", "", "[tui]", "theme = 'dark'"].join("\n");

async function open(page: Page) {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/#/topic/t4");
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
}

/** The clipboard's text/plain, and whether it holds text/html too. */
async function clipboard(page: Page) {
  return page.evaluate(async () => {
    const [item] = await navigator.clipboard.read();
    return { text: await (await item.getType("text/plain")).text(), types: item.types };
  });
}

test("a code block copies its exact source, by its button and by selection", async ({ browserName, page }) => {
  test.skip(browserName !== "chromium", "only Chrome grants the clipboard to tests");
  await open(page);
  await fetch(`${MOCK}/say?topic=t4&text=${encodeURIComponent(`Put this in your config:\n\n\`\`\`toml\n${TOML}\n\`\`\`\n\nThen restart.`)}`);
  const block = page.locator("figure.code").filter({ hasText: "plugins.terminal-tmux" });
  await expect(block).toBeVisible();

  await block.getByRole("button", { name: "Copy code" }).click();
  await expect.poll(async () => (await clipboard(page)).text).toBe(TOML);

  // Select the whole block, as a drag across it does, and copy.
  await page.evaluate(() => navigator.clipboard.writeText(""));
  const pre = block.locator("pre");
  await pre.evaluate((el) => {
    const range = document.createRange();
    range.selectNodeContents(el);
    getSelection()!.removeAllRanges();
    getSelection()!.addRange(range);
  });
  await page.keyboard.press("ControlOrMeta+c");
  await expect.poll(async () => (await clipboard(page)).text).toBe(TOML);

  // A mouse drag from the first line to the last.
  await page.evaluate(() => navigator.clipboard.writeText(""));
  const box = (await pre.boundingBox())!;
  await page.mouse.move(box.x + 1, box.y + 1);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width - 1, box.y + box.height - 1, { steps: 5 });
  await page.mouse.up();
  await page.keyboard.press("ControlOrMeta+c");
  const dragged = await clipboard(page);
  expect(dragged.text).toBe(TOML);
});
