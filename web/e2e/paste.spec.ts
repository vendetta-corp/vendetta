import { test } from "./helpers";
// Pasting photos and files into a chat attaches them as picking them does.
import { type Page, expect } from "@playwright/test";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;

async function open(page: Page, route = "#/topic/t4") {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `ws://${location.host}/v1`, token: "mock-token" })));
  await page.goto("/" + route);
  await page.reload();
  await expect(page.locator(".link-dot.link-online")).toBeVisible({ timeout: 15_000 });
}

type Piece = { kind: "png"; width: number; height: number; name?: string } | { kind: "file"; name: string; type: string; size: number };

/**
 * Dispatches a paste at `target` (a selector, or the page's body) carrying `pieces` as
 * clipboard files and `text` as its plain text, the way a browser fills it. Returns
 * whether the page let the paste go on (true) or took it (false).
 */
async function paste(page: Page, target: string | null, pieces: Piece[], text = "") {
  return page.evaluate(
    async ({ target, pieces, text }) => {
      const dt = new DataTransfer();
      for (const p of pieces) {
        if (p.kind === "png") {
          const canvas = document.createElement("canvas");
          canvas.width = p.width;
          canvas.height = p.height;
          const g = canvas.getContext("2d")!;
          g.fillStyle = "#3a7";
          g.fillRect(0, 0, p.width, p.height);
          const blob = await new Promise<Blob>((resolve) => canvas.toBlob((b) => resolve(b!), "image/png"));
          dt.items.add(new File([blob], p.name ?? "", { type: "image/png" }));
        } else dt.items.add(new File([new Uint8Array(p.size)], p.name, { type: p.type }));
      }
      if (text) dt.setData("text/plain", text);
      const el = target ? document.querySelector(target)! : document.body;
      return el.dispatchEvent(new ClipboardEvent("paste", { clipboardData: dt, bubbles: true, cancelable: true }));
    },
    { target, pieces, text },
  );
}

const field = (page: Page) => page.getByLabel("Message", { exact: true });
const tray = (page: Page) => page.getByLabel("Attachments");
const sentPhotos = async () => (await fetch(`${MOCK}/photos`)).json() as Promise<{ topic: string; mime: string; size: number; type?: string; text: string }[]>;

test("a screenshot pasted into the field attaches as a photo and reaches the agent", async ({ page }) => {
  await open(page);
  await field(page).focus();
  expect(await paste(page, ".composer__field", [{ kind: "png", width: 320, height: 200 }])).toBe(false);
  await expect(tray(page).locator("img")).toHaveCount(1);
  await expect(tray(page).getByRole("button", { name: "Remove pasted-1.png" })).toBeVisible();
  await field(page).fill("Like this");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(tray(page)).toHaveCount(0);
  await expect.poll(sentPhotos).toHaveLength(1);
  const [photo] = await sentPhotos();
  expect(photo).toMatchObject({ topic: "t4", mime: "image/png", type: "image/png", text: "Like this" });
  expect(photo.size).toBeGreaterThan(100);
});

test("text pasted with images still goes in the field, and every image attaches", async ({ page }) => {
  await open(page);
  await field(page).focus();
  // The rich field puts the text in itself, as the Markdown it is.
  expect(await paste(page, ".composer__field", [{ kind: "png", width: 40, height: 40 }, { kind: "png", width: 60, height: 30, name: "chart.png" }], "Revenue by month")).toBe(false);
  await expect(field(page)).toHaveText("Revenue by month");
  await expect(tray(page).locator("img")).toHaveCount(2);
  await expect(tray(page).getByRole("button", { name: "Remove chart.png" })).toBeVisible();
});

test("an image pasted with focus in the conversation attaches; other inputs keep their paste", async ({ page }) => {
  await open(page);
  await page.getByRole("main", { name: "Checkout copy" }).locator(".chat__scroll").click({ position: { x: 20, y: 20 } });
  expect(await paste(page, null, [{ kind: "png", width: 50, height: 50 }])).toBe(false);
  await expect(tray(page).locator("img")).toHaveCount(1);
  await expect(field(page)).toBeFocused();

  // The sidebar's search is not the chat's.
  expect(await paste(page, "input[type=search]", [{ kind: "png", width: 50, height: 50 }])).toBe(true);
  // Nor is a dialog's field, even with the chat behind it.
  await page.evaluate(() => {
    const d = document.createElement("dialog");
    d.innerHTML = "<input id='in-dialog'>";
    document.body.append(d);
    d.showModal();
  });
  expect(await paste(page, null, [{ kind: "png", width: 50, height: 50 }])).toBe(true);
  expect(await paste(page, "#in-dialog", [{ kind: "png", width: 50, height: 50 }])).toBe(true);
  await expect(tray(page).locator("img")).toHaveCount(1);
});

test("a pasted file attaches as a document, a large one too, and one over the limit says so as picking it would", async ({ page }) => {
  await open(page);
  await field(page).focus();
  await paste(page, ".composer__field", [{ kind: "file", name: "notes.pdf", type: "application/pdf", size: 1000 }]);
  await expect(tray(page).getByText("notes.pdf")).toBeVisible();
  await paste(page, ".composer__field", [{ kind: "file", name: "big.zip", type: "application/zip", size: 21 * 1024 * 1024 }]);
  await expect(tray(page).getByText("big.zip")).toBeVisible();
  await paste(page, ".composer__field", [{ kind: "file", name: "huge.zip", type: "application/zip", size: 256 * 1024 * 1024 + 1 }]);
  await expect(page.getByRole("alert")).toContainText("huge.zip is over 256 MB.");
  await expect(tray(page).locator(".tray__item")).toHaveCount(2);
});
