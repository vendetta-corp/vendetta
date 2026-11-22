import { test } from "./helpers";
// The chat composer's long text, its full-screen editor, and rich text sent as Markdown.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page, route = "#/topic/t4") {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeAttached({ timeout: 15_000 });
}

/** With `COMPOSER_SHOTS=DIR`, keeps a picture for review. */
async function shot(page: Page, name: string) {
  const dir = process.env.COMPOSER_SHOTS;
  if (dir) await page.screenshot({ path: `${dir}/${name}.png` });
}

/** The texts of the chat messages the page sends from now on. */
function sentTexts(page: Page): string[] {
  const texts: string[] = [];
  page.on("websocket", (ws) =>
    ws.on("framesent", (frame) => {
      if (typeof frame.payload !== "string") return;
      try {
        const msg = JSON.parse(frame.payload);
        const text = msg?.text ?? msg?.args?.text;
        if (msg?.type === "send" || msg?.method === "send" || (typeof text === "string" && msg?.topic)) texts.push(text);
      } catch {
        // Not JSON: not a message.
      }
    }),
  );
  return texts;
}

/** Selects the first `text` in the field, as dragging over it would. */
async function select(page: Page, text: string) {
  await page.getByLabel("Message", { exact: true }).evaluate((el, text) => {
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const at = node.textContent!.indexOf(text);
      if (at < 0) continue;
      const range = document.createRange();
      range.setStart(node, at);
      range.setEnd(node, at + text.length);
      getSelection()!.removeAllRanges();
      getSelection()!.addRange(range);
      return;
    }
    throw new Error(`no ${text}`);
  }, text);
}

/** Pastes `text` as plain text where the caret is. */
async function pasteText(page: Page, text: string) {
  await page.evaluate((text) => {
    const dt = new DataTransfer();
    dt.setData("text/plain", text);
    document.activeElement!.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
  }, text);
}

const lines = (page: Page) => page.getByLabel("Message", { exact: true }).evaluate((el) => (el as HTMLElement).innerText.split("\n").filter(Boolean).length);

/** The button sits in the composer box's top-right corner, at its padding. */
async function inCorner(page: Page, name: string) {
  const box = (await page.locator(".composer__row").boundingBox())!;
  const button = (await page.locator(".composer__row").getByRole("button", { name, exact: true }).boundingBox())!;
  const inset = await page.locator(".composer__row").evaluate((el) => {
    const s = getComputedStyle(el);
    return { top: parseFloat(s.paddingTop) + parseFloat(s.borderTopWidth), right: parseFloat(s.paddingRight) + parseFloat(s.borderRightWidth) };
  });
  expect(Math.abs(button.y - (box.y + inset.top))).toBeLessThanOrEqual(1);
  expect(Math.abs(box.x + box.width - inset.right - (button.x + button.width))).toBeLessThanOrEqual(1);
}

const LONG = Array.from({ length: 40 }, (_, i) => `Line ${i + 1} of a long brief for the agent`).join("\n");

for (const size of [
  { name: "phone", viewport: { width: 390, height: 844 } },
  { name: "desktop", viewport: { width: 1600, height: 1000 } },
]) {
  test.describe(size.name, () => {
    test.use({ viewport: size.viewport });

    test(`long text grows to its limit, then scrolls inside the field to any line (${size.name})`, async ({ page }) => {
      await open(page);
      const field = page.getByLabel("Message", { exact: true });
      await field.click();
      await pasteText(page, LONG);
      await expect(field).toContainText("Line 40 of a long brief");
      const box = (await field.boundingBox())!;
      // About 40% of the screen at most, and never off it.
      expect(box.height).toBeLessThanOrEqual(size.viewport.height * 0.4 + 1);
      expect(box.y).toBeGreaterThanOrEqual(0);
      expect(box.y + box.height).toBeLessThanOrEqual(size.viewport.height);
      const scroll = await field.evaluate((el) => ({ top: el.scrollTop, height: el.scrollHeight, client: el.clientHeight }));
      expect(scroll.height).toBeGreaterThan(scroll.client);
      // The caret's line, the last one, shows while typing.
      expect(scroll.top).toBeGreaterThan(0);
      await expect(page.locator(".composer__field div").last()).toBeInViewport();
      await shot(page, `long-end-${size.name}`);
      // Scrolled back up, the first line shows.
      await field.hover();
      await page.mouse.wheel(0, -5000);
      await expect.poll(() => field.evaluate((el) => el.scrollTop)).toBe(0);
      await expect(page.locator(".composer__field div").first()).toBeInViewport();
      await shot(page, `long-top-${size.name}`);
    });

    test(`Expand opens the text full screen with formatting, and Collapse returns (${size.name})`, async ({ page }) => {
      await open(page);
      const field = page.getByLabel("Message", { exact: true });
      await field.fill("one line");
      await expect(page.getByRole("button", { name: "Expand" })).toHaveCount(0);
      await field.press("Shift+Enter");
      await field.pressSequentially("two lines");
      await inCorner(page, "Expand");
      await page.getByRole("button", { name: "Expand" }).click();
      const editor = page.getByRole("dialog", { name: "Full-screen editor" });
      // Collapse takes the same corner of the box, full screen.
      await inCorner(page, "Collapse");
      await expect(editor).toBeVisible();
      await expect(editor.getByRole("toolbar", { name: "Formatting" })).toBeVisible();
      const box = (await field.boundingBox())!;
      expect(box.height).toBeGreaterThan(size.viewport.height * 0.5);
      // Shift+Enter is a new line here too; Enter sends, as in the box.
      await field.press("End");
      await field.press("Shift+Enter");
      await field.pressSequentially("three");
      await expect.poll(() => lines(page)).toBe(3);
      await shot(page, `expanded-${size.name}`);
      await editor.getByRole("button", { name: "Collapse" }).click();
      await expect(editor).toHaveCount(0);
      await expect(field).toContainText("three");
    });
  });
}

test("formatting shows as written and is sent as Markdown", async ({ page }) => {
  const sent = sentTexts(page);
  await open(page);
  const field = page.getByLabel("Message", { exact: true });
  await field.fill("make this bold and run tests");
  // Select "bold": the format bar shows for a selection.
  await select(page, "bold");
  await expect(page.getByRole("toolbar", { name: "Formatting" })).toBeVisible();
  await page.keyboard.press("Control+b");
  await expect(field.locator("b, strong")).toHaveText("bold");
  // "run tests" as code, from the bar.
  await select(page, "run tests");
  await page.getByRole("toolbar", { name: "Formatting" }).getByRole("button", { name: "Code", exact: true }).click();
  await expect(field.locator("code")).toHaveText("run tests");
  await shot(page, "formatted");
  await field.press("End");
  await field.press("Enter");
  await expect.poll(() => sent).toContain("make this **bold** and `run tests`");
  // The chat shows it styled, as it does the agent's Markdown.
  await expect(page.locator(".bubble--owner").last().locator("strong")).toHaveText("bold");
});

test("pasted Markdown keeps its styles in the field and in what is sent", async ({ page }) => {
  const sent = sentTexts(page);
  await open(page);
  const field = page.getByLabel("Message", { exact: true });
  await field.focus();
  await pasteText(page, "Plan:\n- **first** step\n- second\n> quoted");
  await expect(field.locator("li")).toHaveCount(2);
  await expect(field.locator("strong")).toHaveText("first");
  await expect(field.locator("blockquote")).toHaveText("quoted");
  await field.press("Enter");
  await expect.poll(() => sent).toContain("Plan:\n- **first** step\n- second\n> quoted");
});

test("spaces around a styled word stay, as drawn and as sent", async ({ page }) => {
  const sent = sentTexts(page);
  await open(page);
  const field = page.getByLabel("Message", { exact: true });
  await field.click();
  await field.pressSequentially("the ");
  await page.keyboard.press("Control+b");
  await field.pressSequentially("flaky");
  await page.keyboard.press("Control+b");
  await field.pressSequentially(" test");
  await expect(field.locator("b, strong")).toHaveText("flaky");
  // Drawn with its spaces: the words never run together.
  expect(await field.evaluate((el) => (el as HTMLElement).innerText.replace(/ /g, " "))).toBe("the flaky test");
  const words = await field.evaluate((el) => {
    const range = document.createRange();
    range.selectNodeContents(el);
    return [...range.getClientRects()].map((r) => ({ left: r.left, right: r.right }));
  });
  for (let i = 1; i < words.length; i++) expect(words[i].left).toBeGreaterThanOrEqual(words[i - 1].left);
  await field.press("Enter");
  await expect.poll(() => sent).toContain("the **flaky** test");
  await expect(page.locator(".bubble--owner").last()).toHaveText("the flaky test");
});

for (const size of [
  { name: "phone", viewport: { width: 390, height: 844 } },
  { name: "desktop", viewport: { width: 1600, height: 1000 } },
]) {
  test(`the text keeps its inset, and Expand has its own corner with no text under it (${size.name})`, async ({ page }) => {
    await page.setViewportSize(size.viewport);
    await open(page);
    const field = page.getByLabel("Message", { exact: true });
    const textLeft = () =>
      field.evaluate((el) => {
        const range = document.createRange();
        range.selectNodeContents(el);
        return range.getClientRects()[0].left - el.getBoundingClientRect().left;
      });
    await field.fill("one line");
    const inset = await textLeft();
    expect(inset).toBeGreaterThanOrEqual(4);
    expect(inset).toBeLessThanOrEqual(14);
    await field.press("End");
    await field.press("Shift+Enter");
    await field.pressSequentially("a second line long enough to reach the right edge of the field where the button sits, and then some more words");
    const expand = page.getByRole("button", { name: "Expand" });
    await expect(expand).toBeVisible();
    // The same inset with the button there.
    expect(await textLeft()).toBe(inset);
    const button = (await expand.boundingBox())!;
    const lines = await field.evaluate((el) => {
      const range = document.createRange();
      range.selectNodeContents(el);
      return [...range.getClientRects()].map((r) => ({ x: r.left, y: r.top, right: r.right, bottom: r.bottom }));
    });
    // No line of text runs under it.
    for (const line of lines) {
      const overlaps = line.right > button.x && line.x < button.x + button.width && line.bottom > button.y && line.y < button.y + button.height;
      expect(overlaps, JSON.stringify({ line, button })).toBe(false);
    }
    await shot(page, `expand-corner-${size.name}`);
  });
}
