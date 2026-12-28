// Marks on an agent's photos: the editor, the send panel, the sent pictures,
// the marked reply, and sends kept until accepted.
import { mkdirSync } from "node:fs";
import { type Page, expect } from "@playwright/test";
import { chatAtRest, online, settled, test } from "./helpers";

const MOCK = `http://127.0.0.1:${Number(process.env.E2E_MOCK_PORT) || 8798}`;
/** Where screenshots go, when asked for. */
const SHOTS = process.env.MARKS_SHOTS;

async function open(page: Page, route = "#/") {
  await fetch(`${MOCK}/reset`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/" + route);
  await page.reload();
  await online(page);
}

async function shot(page: Page, name: string) {
  if (!SHOTS) return;
  mkdirSync(SHOTS, { recursive: true });
  const size = page.viewportSize();
  await page.screenshot({ path: `${SHOTS}/${name}-${size?.width}x${size?.height}.png` });
}

/** A reply of `n` photos, live, in the Checkout copy chat. */
async function photoReply(page: Page, n = 2) {
  await open(page, "#/topic/t4");
  const ids: string[] = await (await fetch(`${MOCK}/photo-reply?topic=t4&n=${n}`)).json();
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await expect(chat.locator(".tile img")).toHaveCount(n);
  return { chat, ids };
}

/** Drags across the stage, from and to fractions of the picture. */
async function drag(page: Page, from: [number, number], to: [number, number], steps = 8) {
  const box = (await page.locator(".mark-stage__content").boundingBox())!;
  await page.mouse.move(box.x + box.width * from[0], box.y + box.height * from[1]);
  await page.mouse.down();
  for (let i = 1; i <= steps; i++) {
    const t = i / steps;
    await page.mouse.move(box.x + box.width * (from[0] + (to[0] - from[0]) * t), box.y + box.height * (from[1] + (to[1] - from[1]) * t + (steps > 8 ? Math.sin(t * 6) * 0.05 : 0)));
  }
  await page.mouse.up();
}

/** Types a new mark's note, once its field has the keyboard. */
async function note(page: Page, text: string) {
  await expect(page.getByTestId("note-field")).toBeFocused();
  await page.keyboard.type(text);
}

const viewer = (page: Page) => page.getByRole("dialog", { name: "Photos and videos" });

/** Back to the chat: the viewer the editor returned to, if any, closes. */
async function closeViewer(page: Page) {
  // The editor closes once its send is made.
  await expect(page.getByRole("dialog", { name: "Marks" })).toBeHidden({ timeout: 15_000 });
  if (await viewer(page).isVisible()) {
    await page.keyboard.press("Escape");
    await expect(viewer(page)).toBeHidden();
  }
}

async function openEditor(page: Page, chat: ReturnType<Page["getByRole"]>) {
  await chat.locator(".tile").first().click();
  await page.getByTestId("viewer-mark").click();
  const editor = page.getByRole("dialog", { name: "Marks" });
  await expect(editor).toBeVisible();
  // The photo is in, and can be drawn on.
  await expect(editor.getByTestId("mark-canvas")).not.toHaveClass(/is-disabled/);
  return editor;
}

type Sent = { text?: string; reply_to?: string; marks: { number: number; blob: string; note: string; rect?: unknown; stroke?: { points: unknown[] }; at_ms?: number; start_ms?: number; end_ms?: number }[]; attachments: { kind: string; mime: string; marks?: number[]; bytes: number }[] };

test("marks two photos of a reply with a box and a highlight, and sends them with their pictures", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  const { chat } = await photoReply(page);
  const editor = await openEditor(page, chat);
  await expect(editor.getByRole("tab")).toHaveCount(2);
  await expect(editor.getByText("Draw a box or a highlight on the photo.")).toBeVisible();
  await shot(page, "editor-empty");

  // A box, with its note typed in place.
  await drag(page, [0.2, 0.2], [0.5, 0.6]);
  await expect(editor.getByTestId("mark-row-1")).toBeVisible();
  await note(page, "Logo too close to the edge");
  await expect(editor.getByTestId("mark-row-1")).toContainText("Area");
  await expect(editor.getByTestId("mark-row-1")).toContainText("Logo too close to the edge");

  // The second photo: a highlight, numbered after the first photo's mark.
  await editor.getByRole("tab").nth(1).click();
  await editor.getByRole("radio", { name: "Highlight" }).click();
  await drag(page, [0.2, 0.5], [0.8, 0.55], 30);
  await note(page, "Make this line bolder");
  await expect(editor.getByTestId("mark-row-2")).toContainText("Item 2 · Highlight");
  await expect(editor.getByRole("tab").nth(0).locator(".strip-thumb__count")).toHaveText("1");
  await expect(editor.getByRole("tab").nth(1).locator(".strip-thumb__count")).toHaveText("1");
  await shot(page, "editor-marks");

  // Closing returns to the viewer, which keeps the draft: it says so, and it comes back whole.
  await editor.getByTestId("marks-close").click();
  await expect(editor).toBeHidden();
  await expect(viewer(page)).toBeVisible();
  await expect(page.getByTestId("viewer-mark")).toHaveText("Marks (2)");
  // The first photo shows its mark over it.
  await expect(viewer(page).getByTestId("viewer-marks").first()).toHaveAttribute("data-count", "1");
  await page.getByTestId("viewer-mark").click();
  await expect(editor.locator(".mark-row")).toHaveCount(2);

  // Send: what goes, with optional words.
  await editor.getByTestId("marks-send").click();
  await expect(editor.getByTestId("marks-send-panel")).toContainText("2 marks on 2 pictures");
  await editor.getByTestId("marks-text").fill("Two fixes.");
  await shot(page, "send-panel");
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  await expect(editor).toBeHidden();

  // One send: both marks numbered across the reply, one JPEG per photo naming its mark.
  await expect.poll(async () => ((await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[]).length).toBe(1);
  const [sent] = (await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[];
  expect(sent.text).toBe("Two fixes.");
  expect(sent.marks.map((m) => [m.number, m.blob, m.note])).toEqual([
    [1, "m-" + "6".repeat(32), "Logo too close to the edge"],
    [2, "m-" + "7".repeat(32), "Make this line bolder"],
  ]);
  expect(sent.marks[0].rect).toBeTruthy();
  expect(sent.marks[1].stroke!.points.length).toBeGreaterThanOrEqual(2);
  expect(sent.marks[1].stroke!.points.length).toBeLessThanOrEqual(64);
  expect(sent.attachments.map((a) => [a.kind, a.mime, a.marks])).toEqual([
    ["photo", "image/jpeg", [1]],
    ["photo", "image/jpeg", [2]],
  ]);
  // The pictures are at most 2048 pixels long, the marks drawn on them in yellow.
  const picture = await page.evaluate(async (url) => {
    const image = new Image();
    image.src = url;
    await image.decode();
    const canvas = document.createElement("canvas");
    [canvas.width, canvas.height] = [image.naturalWidth, image.naturalHeight];
    const ctx = canvas.getContext("2d")!;
    ctx.drawImage(image, 0, 0);
    // The box's left edge, halfway down.
    const [r, g, b] = ctx.getImageData(Math.round(canvas.width * 0.2), Math.round(canvas.height * 0.4), 1, 1).data;
    return { width: image.naturalWidth, height: image.naturalHeight, r, g, b };
  }, `data:image/jpeg;base64,${Buffer.from(await (await fetch(`${MOCK}/marked-picture?send=0&index=0`)).arrayBuffer()).toString("base64")}`);
  expect(Math.max(picture.width, picture.height)).toBeLessThanOrEqual(2048);
  expect(picture.r).toBeGreaterThan(200);
  expect(picture.g).toBeGreaterThan(170);
  expect(picture.b).toBeLessThan(90);

  // The reply in the chat: each photo drawn with its marks, then the notes.
  const marked = chat.getByRole("group", { name: "Marks" }).last();
  await expect(marked.locator(".marked__picture canvas")).toHaveCount(2);
  await expect(marked.getByTestId("marked-note-1")).toContainText("Logo too close to the edge");
  await expect(marked.getByTestId("marked-note-2")).toContainText("Make this line bolder");
  await expect(chat.locator(".message--owner").last()).toContainText("Two fixes.");
  // Accepted: the draft is gone.
  await expect(page.locator(".message--owner").last().getByLabel("Accepted")).toBeVisible();
  await chat.locator(".tile").first().click();
  await expect(page.getByTestId("viewer-mark")).toHaveText("Mark");
  await page.keyboard.press("Escape");
  await shot(page, "marked-reply");
  expect(errors).toEqual([]);
});

test("a marked picture opens the photo it marks", async ({ page }) => {
  const { chat } = await photoReply(page, 1);
  const editor = await openEditor(page, chat);
  await drag(page, [0.3, 0.3], [0.6, 0.6]);
  await note(page, "Here");
  await editor.getByTestId("marks-send").click();
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  const picture = chat.locator(".marked__picture").last();
  await expect(picture.locator("canvas")).toBeVisible();
  await picture.click();
  await expect(viewer(page)).toBeVisible();
  // Opened from the reply: its marks are drawn, and there is nothing to mark again.
  await expect(viewer(page).getByTestId("viewer-marks").first()).toHaveAttribute("data-count", "1");
  await expect(page.getByTestId("viewer-mark")).toHaveCount(0);
});

test("the chat stays at its end when Vendetta's copy of a marked reply takes the place of what was sent", async ({ page }) => {
  const { chat } = await photoReply(page, 1);
  const editor = await openEditor(page, chat);
  await drag(page, [0.3, 0.3], [0.6, 0.6]);
  await note(page, "Here");
  await editor.getByTestId("marks-send").click();
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  // Accepted is the last to come: no turn follows, and nothing more moves the chat.
  await expect(chat.locator(".message--owner").last().getByLabel("Accepted")).toBeVisible();
  await expect(chat.locator(".marked__picture canvas").last()).toBeVisible();
  await chatAtRest(page);
  expect(await chat.locator(".chat__scroll").evaluate((el) => Math.round(el.scrollHeight - el.scrollTop - el.clientHeight))).toBeLessThanOrEqual(1);
});

test("a refused marked send keeps its draft and goes again whole", async ({ page }) => {
  const { chat } = await photoReply(page, 1);
  await fetch(`${MOCK}/fail?request=marks&message=${encodeURIComponent("A mark names media that message does not have")}`);
  const editor = await openEditor(page, chat);
  await drag(page, [0.3, 0.3], [0.6, 0.6]);
  await note(page, "Crop here");
  await editor.getByTestId("marks-send").click();
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  const failed = chat.locator(".message--owner").last();
  await expect(failed.locator(".failed-mark")).toContainText("A mark names media that message does not have");
  // Its marks are still shown, and its draft still there.
  await expect(failed.getByTestId("marked-note-1")).toContainText("Crop here");
  await fetch(`${MOCK}/fail?request=marks&clear`);
  await failed.locator(".failed-mark").click();
  await expect.poll(async () => ((await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[]).length).toBe(1);
  const [sent] = (await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[];
  expect(sent.marks[0].note).toBe("Crop here");
  expect(sent.attachments.map((a) => [a.kind, a.marks])).toEqual([["photo", [1]]]);
  // One message, accepted; the failed one replaced.
  await expect(chat.locator(".message--owner .failed-mark")).toHaveCount(0);
  await expect(chat.locator(".message--owner").last().getByLabel("Accepted")).toBeVisible();
});

test("a marked send that could not go survives a reload, and goes by itself", async ({ page }) => {
  const { chat } = await photoReply(page, 1);
  // Offline: the send waits, with its pictures, for a connection.
  const editor = await openEditor(page, chat);
  await drag(page, [0.3, 0.3], [0.6, 0.6]);
  await note(page, "Brighter");
  await page.evaluate(() => {
    // The socket dies quietly: the send can't go.
    (window as unknown as { WebSocket: { prototype: { send: () => void } } }).WebSocket.prototype.send = () => {
      throw new Error("closed");
    };
  });
  await editor.getByTestId("marks-send").click();
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  await expect(chat.locator(".message--owner").last().getByTestId("marked-note-1")).toContainText("Brighter");
  // Saved: the chat with its waiting send, and the send with its pictures.
  const saved = () =>
    page.evaluate(async () => {
      const read = (name: string, store: string, key: string) =>
        new Promise<unknown>((resolve) => {
          const request = indexedDB.open(name);
          request.onsuccess = () => {
            const get = request.result.transaction(store).objectStore(store).get(key);
            get.onsuccess = () => resolve(get.result);
            get.onerror = () => resolve(undefined);
          };
          request.onerror = () => resolve(undefined);
        });
      // The chat engine's saved form: each chat's messages as JSON under `chat:<id>`.
      const chats = await new Promise<{ marks?: unknown[]; delivery?: string }[][]>((resolve) => {
        const request = indexedDB.open("vendetta-state.mock");
        request.onsuccess = () => {
          const store = request.result.transaction("kv").objectStore("kv");
          const keysReq = store.getAllKeys();
          const valsReq = store.getAll();
          Promise.all([
            new Promise<IDBValidKey[]>((r) => (keysReq.onsuccess = () => r(keysReq.result))),
            new Promise<unknown[]>((r) => (valsReq.onsuccess = () => r(valsReq.result))),
          ]).then(([keys, vals]) =>
            resolve(
              keys.flatMap((k, i) =>
                typeof k === "string" && k.startsWith("chat:") && typeof vals[i] === "string"
                  ? [JSON.parse(vals[i] as string) as { marks?: unknown[]; delivery?: string }[]]
                  : [],
              ),
            ),
          );
        };
        request.onerror = () => resolve([]);
      });
      const sends = await read("vendetta-marks.mock", "kv", "sends");
      return !!sends && chats.some((list) => list.some((m) => m.marks?.length && m.delivery && m.delivery !== "failed"));
    });
  await expect.poll(saved).toBe(true);
  await page.reload();
  await online(page);
  const kept = page.getByRole("main", { name: "Checkout copy" }).locator(".message--owner").filter({ has: page.getByTestId("marked-note-1") });
  await expect(kept.last()).toContainText("Brighter");
  await expect.poll(async () => ((await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[]).length).toBe(1);
  const [sent] = (await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[];
  expect(sent.attachments.map((a) => [a.kind, a.marks])).toEqual([["photo", [1]]]);
  await expect(kept).toHaveCount(1);
  await expect(kept.getByLabel("Accepted")).toBeVisible();
  await expect(kept.locator(".failed-mark")).toHaveCount(0);
});

test("zooms with the wheel and pinches, and a selected box moves and resizes", async ({ page }) => {
  const { chat } = await photoReply(page, 1);
  const editor = await openEditor(page, chat);
  await drag(page, [0.2, 0.2], [0.4, 0.4]);
  await editor.getByRole("radio", { name: "Select" }).click();
  // Move the box by its middle.
  await drag(page, [0.3, 0.3], [0.5, 0.5]);
  // Resize it by its bottom-right corner.
  await drag(page, [0.6, 0.6], [0.8, 0.7]);
  // Ctrl+wheel zooms at the pointer; Fit goes back.
  const stage = editor.getByTestId("mark-canvas");
  const box = (await stage.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.keyboard.down("Control");
  await page.mouse.wheel(0, -400);
  await page.keyboard.up("Control");
  await expect.poll(async () => Number(await stage.getAttribute("data-zoom"))).toBeGreaterThan(1.5);
  await shot(page, "editor-zoomed");
  await editor.getByRole("button", { name: /Fit/ }).click();
  await expect(stage).toHaveAttribute("data-zoom", "1.00");
  await editor.getByTestId("marks-close").click();
  const draft = await page.evaluate(async () => {
    const request = indexedDB.open("vendetta-marks.mock");
    const db: IDBDatabase = await new Promise((resolve) => (request.onsuccess = () => resolve(request.result)));
    const get = db.transaction("kv").objectStore("kv").get("drafts");
    return new Promise<Record<string, { marks: { region: { rect: { x: number; y: number; w: number; h: number } } }[] }>>((resolve) => (get.onsuccess = () => resolve(get.result)));
  });
  const rect = Object.values(draft)[0].marks[0].region.rect;
  // Moved by 0.2 each way, then its corner pulled to (0.8, 0.7).
  expect(rect.x).toBeCloseTo(0.4, 1);
  expect(rect.y).toBeCloseTo(0.4, 1);
  expect(rect.x + rect.w).toBeCloseTo(0.8, 1);
  expect(rect.y + rect.h).toBeCloseTo(0.7, 1);
});

test("the editor works at phone width", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const { chat } = await photoReply(page, 2);
  const message = chat.locator(".message--agent").filter({ has: page.locator(".tile") }).first();
  await message.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Mark" }).click();
  const editor = page.getByRole("dialog", { name: "Marks" });
  await expect(editor.getByTestId("mark-canvas")).not.toHaveClass(/is-disabled/);
  await drag(page, [0.2, 0.2], [0.6, 0.6]);
  await note(page, "Too dark");
  await shot(page, "editor-phone");
  await editor.getByTestId("marks-send").click();
  await shot(page, "send-panel-phone");
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  await expect(chat.getByRole("group", { name: "Marks" }).last().locator(".marked__picture canvas")).toBeVisible();
  await shot(page, "marked-reply-phone");
  // Nothing scrolls sideways.
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});

/** The reply with a video and a sound, with the video's message's Mark open. */
async function videoEditor(page: Page) {
  await open(page, "#/topic/t4");
  const [, , soundId] = (await (await fetch(`${MOCK}/video-reply?topic=t4`)).json()) as string[];
  // The reply's video and sound are one session: open it from the sound, then go to the video.
  await page.locator(`[data-message="${soundId}"]`).getByRole("button", { name: "Mark" }).click();
  const editor = page.getByRole("dialog", { name: "Marks" });
  await expect(editor.getByRole("tab")).toHaveCount(2);
  await editor.getByRole("tab", { name: "Video 1" }).click();
  // The exact first frame, ready to mark.
  await expect(editor.getByTestId("mark-canvas")).not.toHaveClass(/is-disabled/, { timeout: 15_000 });
  return editor;
}

test("marks a video's frames and a segment on its own player, and sends a picture per marked frame", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  const editor = await videoEditor(page);
  await expect(editor.getByTestId("marks-time")).toHaveText("0:00.0");
  await expect(editor.getByText("Draw on the frame, or add a frame or an In and Out segment.")).toBeVisible();
  // A frame mark here.
  await editor.getByTestId("marks-frame").click();
  await note(page, "Starts too abruptly");
  // Three frames on, at 30 fps: a box on that exact frame.
  for (let i = 0; i < 3; i++) await editor.getByTestId("marks-forward").click();
  await expect(editor.getByTestId("marks-time")).toHaveText("0:00.1");
  await expect(editor.getByTestId("mark-canvas")).not.toHaveClass(/is-disabled/);
  await drag(page, [0.3, 0.3], [0.7, 0.7]);
  await note(page, "Number too small");
  // A segment, In here and Out further on.
  await editor.getByTestId("marks-in").click();
  for (let i = 0; i < 12; i++) await editor.getByTestId("marks-forward").click();
  await editor.getByTestId("marks-out").click();
  await note(page, "Slower here");
  await expect(editor.locator(".mark-row")).toHaveCount(3);
  await expect(editor.getByTestId("mark-row-2")).toContainText("0:00.1 · Area");
  await expect(editor.getByTestId("mark-row-3")).toContainText("0:00.1–0:00.5 · Segment");
  // The timeline shows them: two ticks and a range.
  await expect(editor.locator(".mark-scrubber__marker")).toHaveCount(3);
  await expect(editor.locator(".mark-scrubber__marker--range")).toHaveCount(1);
  // Play, then a frame mark pauses first and lands on the frame shown.
  await editor.getByTestId("marks-play").click();
  await expect(editor.getByTestId("marks-playing")).toBeVisible();
  // Played on from where it started.
  const started = await editor.getByTestId("marks-time").textContent();
  await expect(editor.getByTestId("marks-time")).not.toHaveText(started!);
  await editor.getByTestId("marks-play").click();
  await expect(editor.getByTestId("mark-canvas")).not.toHaveClass(/is-disabled/);
  const paused = await editor.getByTestId("marks-time").textContent();
  expect(paused).not.toBe("0:00.5");
  await shot(page, "editor-video");
  await editor.getByTestId("marks-send").click();
  await expect(editor.getByTestId("marks-send-panel")).toContainText("3 marks on 2 pictures");
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  await expect(editor).toBeHidden();
  await expect.poll(async () => ((await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[]).length).toBe(1);
  const [sent] = (await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[];
  // Where it opened, 0, then frame 3 at its middle, 3.5/30 s.
  expect(sent.marks.map((m) => [m.number, m.at_ms, m.start_ms, m.end_ms, !!m.rect])).toEqual([
    [1, 0, undefined, undefined, false],
    [2, 117, undefined, undefined, true],
    [3, undefined, 117, 517, false],
  ]);
  // Mark 1's frame, and mark 2's frame with the segment that starts there.
  expect(sent.attachments.map((a) => [a.kind, a.marks])).toEqual([
    ["photo", [1]],
    ["photo", [2, 3]],
  ]);
  // The reply draws both frames.
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await expect(chat.getByRole("group", { name: "Marks" }).last().locator(".marked__picture canvas")).toHaveCount(2, { timeout: 15_000 });
  await expect(chat.getByRole("group", { name: "Marks" }).last().locator(".marked__time")).toHaveText(["0:00.0", "0:00.1"]);
  await shot(page, "marked-reply-video");
  // A marked frame opens the viewer paused there, its marks drawn and on the filmstrip.
  await chat.getByRole("group", { name: "Marks" }).last().locator(".marked__picture").nth(1).click();
  await expect(viewer(page)).toBeVisible();
  await expect(viewer(page).getByRole("button", { name: "Play" })).toBeVisible();
  await expect(viewer(page).getByTestId("viewer-marks")).toHaveAttribute("data-count", "2", { timeout: 10_000 });
  await expect(viewer(page).locator(".scrubber__tick")).toHaveCount(2);
  await expect(viewer(page).locator(".scrubber__range")).toHaveCount(1);
  await expect(page.getByTestId("viewer-mark")).toHaveCount(0);
  // Once its fade-in is over.
  await settled(page);
  await shot(page, "viewer-marks");
  expect(errors).toEqual([]);
});

test("marks a time and a segment on a sound's waveform", async ({ page }) => {
  await open(page, "#/topic/t4");
  const [, , soundId] = (await (await fetch(`${MOCK}/video-reply?topic=t4`)).json()) as string[];
  const row = page.locator(`[data-message="${soundId}"]`).getByRole("group", { name: "Audio whoosh-2.wav" });
  await row.getByRole("button", { name: "Mark" }).click();
  const editor = page.getByRole("dialog", { name: "Marks" });
  await expect(editor.getByTestId("marks-audio")).toBeVisible();
  // No box or highlight on a sound.
  await expect(editor.getByTestId("marks-tool")).toHaveCount(0);
  await expect(editor.getByText("Add a time, or an In and Out segment, then its note.")).toBeVisible();
  await expect(editor.getByTestId("marks-play")).toBeEnabled({ timeout: 10_000 });
  for (let i = 0; i < 4; i++) await editor.getByTestId("marks-forward").click();
  await editor.getByTestId("marks-frame").click();
  await note(page, "Cut the attack here");
  await editor.getByTestId("marks-in").click();
  for (let i = 0; i < 6; i++) await editor.getByTestId("marks-forward").click();
  await editor.getByTestId("marks-out").click();
  await note(page, "Fade the tail");
  // Its waveform, read from the file.
  await expect.poll(() => editor.locator(".audio-stage__wave").evaluate((c: HTMLCanvasElement) => c.getContext("2d")!.getImageData(0, 0, c.width, c.height).data.some((v, i) => i % 4 === 3 && v > 0))).toBe(true);
  await shot(page, "editor-audio");
  await editor.getByTestId("marks-send").click();
  await expect(editor.getByTestId("marks-send-panel")).toContainText("2 marks");
  await expect(editor.getByTestId("marks-send-panel")).not.toContainText("picture");
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  await expect.poll(async () => ((await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[]).length).toBe(1);
  const [sent] = (await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[];
  expect(sent.marks.map((m) => [m.at_ms, m.start_ms, m.end_ms])).toEqual([
    [450, undefined, undefined],
    [undefined, 450, 1050],
  ]);
  expect(sent.attachments).toEqual([]);
});

test("a mark's note is spoken: held on the mic, sent as its voice, and shown with its transcript", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/features?transcription=true`);
  const { chat } = await (async () => {
    await page.goto("/");
    await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
    await page.goto("/#/topic/t4");
    await page.reload();
    await online(page);
    await fetch(`${MOCK}/photo-reply?topic=t4&n=1`);
    const chat = page.getByRole("main", { name: "Checkout copy" });
    await expect(chat.locator(".tile img")).toHaveCount(1);
    return { chat };
  })();
  await fetch(`${MOCK}/heard?text=${encodeURIComponent("make the logo smaller")}`);
  const editor = await openEditor(page, chat);
  await drag(page, [0.3, 0.3], [0.6, 0.6]);
  const mic = editor.getByTestId("mark-mic");
  const box = (await mic.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await expect(editor.locator(".mic__bar .num")).toHaveText(/^0:0[1-9]/);
  await page.mouse.up();
  await expect(editor.getByTestId("mark-row-1")).toContainText("Spoken 0:0");
  await expect(editor.getByTestId("mark-row-1")).toContainText("Spoken note");
  await editor.getByTestId("marks-send").click();
  await expect(editor.getByTestId("marks-send-panel")).toContainText("1 mark on 1 picture · 1 spoken");
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  await expect.poll(async () => ((await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[]).length).toBe(1);
  const [sent] = (await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[];
  expect(sent.attachments.map((a) => [a.kind, a.mime, a.marks])).toEqual([
    ["photo", "image/jpeg", [1]],
    ["voice", "audio/webm", [1]],
  ]);
  // Its clip plays in the reply; the transcript arrives by edit.
  const note1 = chat.getByTestId("marked-note-1").last();
  await expect(note1).toContainText("make the logo smaller");
  await expect(note1.locator(".audio")).toBeVisible();
});

test("without transcription the mic is dimmed and says why", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/features?transcription=false`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/#/topic/t4");
  await page.reload();
  await online(page);
  await fetch(`${MOCK}/photo-reply?topic=t4&n=1`);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const editor = await openEditor(page, chat);
  await drag(page, [0.3, 0.3], [0.6, 0.6]);
  await editor.getByRole("button", { name: "Voice notes unavailable" }).click();
  await expect(page.locator(".toast")).toHaveText("Voice notes need transcription in Vendetta. Type the note instead.");
});

test("a marked reply reads its video once for all its frames, and offers Retry when that fails", async ({ page }) => {
  const frames: { type?: string; blob?: string }[] = [];
  page.on("websocket", (ws) => ws.on("framesent", (f) => frames.push(JSON.parse(String(f.payload)))));
  const editor = await videoEditor(page);
  await editor.getByTestId("marks-frame").click();
  await note(page, "One");
  for (let i = 0; i < 3; i++) await editor.getByTestId("marks-forward").click();
  await expect(editor.getByTestId("mark-canvas")).not.toHaveClass(/is-disabled/);
  await drag(page, [0.3, 0.3], [0.7, 0.7]);
  await note(page, "Two");
  const before = frames.filter((f) => f.type === "media").length;
  await editor.getByTestId("marks-send").click();
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const marked = chat.getByRole("group", { name: "Marks" }).last();
  await expect(marked.locator(".marked__picture canvas")).toHaveCount(2, { timeout: 15_000 });
  await expect(chat.locator(".message--owner").last().getByLabel("Accepted")).toBeVisible();
  await expect(marked.locator(".marked__picture canvas")).toHaveCount(2);
  // Both frames from one read of the video, on the URL the editor already held.
  expect(frames.filter((f) => f.type === "media").length - before).toBeLessThanOrEqual(1);

  // In a fresh page, nothing kept: Vendetta refuses the URL, and the frames say Retry, never gone.
  await fetch(`${MOCK}/fail?request=media.undefined&message=Busy`);
  await page.reload();
  const again = page.getByRole("main", { name: "Checkout copy" }).getByRole("group", { name: "Marks" }).last();
  await expect(again.getByTestId("marked-retry")).toHaveCount(2, { timeout: 15_000 });
  await expect(again).not.toContainText("No longer available");
  await fetch(`${MOCK}/fail?request=media.undefined&clear`);
  await again.getByTestId("marked-retry").first().click();
  // That one read brings the other frame too, which shows on its own Retry without asking again.
  await expect(again.locator(".marked__picture canvas")).toHaveCount(1, { timeout: 15_000 });
  await again.getByTestId("marked-retry").click();
  await expect(again.locator(".marked__picture canvas")).toHaveCount(2);
});

test("the whole reply is spoken in the send panel, in place of words", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/features?transcription=true`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/#/topic/t4");
  await page.reload();
  await online(page);
  await fetch(`${MOCK}/photo-reply?topic=t4&n=1`);
  await fetch(`${MOCK}/heard?text=${encodeURIComponent("please fix the header")}`);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  const editor = await openEditor(page, chat);
  await drag(page, [0.3, 0.3], [0.6, 0.6]);
  await note(page, "Here");
  await editor.getByTestId("marks-send").click();
  const mic = editor.getByRole("button", { name: "Speak the reply" });
  // A tap starts it and the next tap keeps it.
  await mic.click();
  await expect(editor.locator(".mic__bar .num")).toHaveText(/^0:0[1-9]/);
  await editor.getByRole("button", { name: "Stop recording" }).click();
  await expect(editor.getByRole("button", { name: "Delete spoken reply" })).toBeVisible();
  await expect(editor.getByTestId("marks-text")).toHaveCount(0);
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  await expect.poll(async () => ((await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[]).length).toBe(1);
  const [sent] = (await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[];
  expect(sent.text).toBeUndefined();
  expect(sent.attachments.map((a) => [a.kind, a.marks])).toEqual([
    ["photo", [1]],
    ["voice", undefined],
  ]);
  const reply = chat.getByTestId("marked-spoken-reply").last();
  await expect(reply).toContainText("please fix the header");
});

test("Mark in the viewer opens the editor over it at the viewer's time, and closing returns to it", async ({ page }) => {
  await open(page, "#/topic/t4");
  const [, videoId] = (await (await fetch(`${MOCK}/video-reply?topic=t4`)).json()) as string[];
  const tile = page.locator(`[data-message="${videoId}"]`);
  await tile.locator(".video-tile__surface").click();
  await tile.getByRole("button", { name: "Full screen" }).click();
  await expect(viewer(page)).toBeVisible();
  // Played past the start, however long that takes here.
  await expect.poll(() => viewer(page).locator("video").first().evaluate((v: HTMLVideoElement) => v.currentTime), { timeout: 15_000 }).toBeGreaterThan(0.2);
  await page.getByTestId("viewer-mark").click();
  const editor = page.getByRole("dialog", { name: "Marks" });
  await expect(editor.getByTestId("mark-canvas")).not.toHaveClass(/is-disabled/, { timeout: 15_000 });
  // Where the viewer paused, not the start.
  await expect(editor.getByTestId("marks-time")).not.toHaveText("0:00.0");
  await editor.getByTestId("marks-frame").click();
  await note(page, "Here");
  // Escape leaves the note, then the editor, never the viewer under it.
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(editor).toBeHidden();
  await expect(viewer(page)).toBeVisible();
  await expect(page.getByTestId("viewer-mark")).toHaveText("Marks (1)");
  // The draft's mark is a tick on the viewer's filmstrip, and drawn on its paused frame.
  await expect(viewer(page).locator(".scrubber__tick")).toHaveCount(1);
  await expect(viewer(page).getByTestId("viewer-marks")).toHaveAttribute("data-count", "1");
});

test("a dropped marked prompt is resent whole, inline and from its menu: marks, picture, and spoken clip", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/features?transcription=true`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/#/topic/t4");
  await page.reload();
  await online(page);
  await fetch(`${MOCK}/photo-reply?topic=t4&n=1`);
  const chat = page.getByRole("main", { name: "Checkout copy" });
  await expect(chat.locator(".tile img")).toHaveCount(1);
  const editor = await openEditor(page, chat);
  await drag(page, [0.3, 0.3], [0.6, 0.6]);
  await note(page, "Crop");
  const mic = editor.getByTestId("mark-mic");
  const box = (await mic.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await expect(editor.locator(".mic__bar .num")).toHaveText(/^0:0[1-9]/);
  await page.mouse.up();
  await expect(editor.getByTestId("mark-row-1")).toContainText("Spoken");
  await editor.getByTestId("marks-send").click();
  await editor.getByTestId("marks-text").fill("Fix it");
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  const sends = async () => (await (await fetch(`${MOCK}/marked-sends`)).json()) as Sent[];
  await expect.poll(async () => (await sends()).length).toBe(1);
  // Accepted, transcribed, then dropped by the agent: everything this browser kept is gone by now.
  await expect(chat.locator(".message--owner").last()).toContainText("Spoken note for mark 1");
  await fetch(`${MOCK}/drop-marked`);
  const dropped = chat.locator(".message--owner").last();
  await expect(dropped.locator(".receipt--dropped")).toContainText("Not delivered");
  await dropped.getByRole("button", { name: "Resend" }).click();
  await expect.poll(async () => (await sends()).length).toBe(2);
  const shape = (s: Sent) => ({ text: s.text, reply_to: s.reply_to, marks: s.marks, attachments: s.attachments.map((a) => [a.kind, a.mime, a.marks]) });
  const [first, again] = await sends();
  expect(shape(again)).toEqual(shape(first));
  expect(again.attachments.map((a) => a.kind)).toEqual(["photo", "voice"]);
  // From the menu, the same.
  await expect(chat.locator(".message--owner").last()).toContainText("Spoken note for mark 1");
  await fetch(`${MOCK}/drop-marked`);
  const droppedAgain = chat.locator(".message--owner").last();
  await expect(droppedAgain.locator(".receipt--dropped")).toBeVisible();
  await droppedAgain.locator(".marked__note").first().click({ button: "right" });
  await page.getByRole("menuitem", { name: "Resend" }).click();
  await expect.poll(async () => (await sends()).length).toBe(3);
  expect(shape((await sends())[2])).toEqual(shape(first));
});

test("unpairing forgets the marked pictures: paired again, a reply reads its photo afresh", async ({ page }) => {
  // The page's link, through a stand-in that, once told, holds every attachment fetch unanswered, noting it.
  let holdFetches = false;
  const held: string[] = [];
  await page.routeWebSocket(/\/v1/, (ws) => {
    const server = ws.connectToServer();
    ws.onMessage((message) => {
      const frame = JSON.parse(String(message));
      if (holdFetches && frame.type === "fetch") held.push(frame.blob);
      else server.send(message);
    });
    server.onMessage((message) => ws.send(message));
  });
  const { chat } = await photoReply(page, 1);
  const editor = await openEditor(page, chat);
  await drag(page, [0.3, 0.3], [0.6, 0.6]);
  await note(page, "Here");
  await editor.getByTestId("marks-send").click();
  await editor.getByTestId("marks-send-confirm").click();
  await closeViewer(page);
  await expect(chat.locator(".marked__picture").last().locator("canvas")).toBeVisible();

  // Unpair and pair again in the same page, with nothing to fetch the photo from.
  await page.goto("/#/settings");
  await page.getByRole("button", { name: "Unpair" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Unpair" }).click();
  await expect(page.getByLabel("Pairing code")).toBeVisible();
  holdFetches = true;
  await page.getByLabel("Pairing code").fill("mock-mock-mock-mock-mock");
  await page.getByLabel("Server", { exact: true }).fill(`ws://${new URL(page.url()).host}`);
  await page.getByRole("button", { name: "Pair", exact: true }).last().click();
  await page.goto("/#/topic/t4");
  const marked = page.getByRole("main", { name: "Checkout copy" }).getByRole("group", { name: "Marks" }).last();
  // Read again, not drawn from the last pairing's memory: it waits on its fetch.
  await expect(marked.getByRole("img", { name: "Marked photo" }).getByRole("status", { name: "Loading" })).toBeVisible({ timeout: 15_000 });
  await expect.poll(() => held.length).toBeGreaterThan(0);
  await settled(page);
  await expect(marked.locator(".marked__picture canvas")).toHaveCount(0);
});
