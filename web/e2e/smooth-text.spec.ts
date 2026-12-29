// Smooth streaming of a reply being written (`reply_text` + kit `paceAdvance`):
// even steps per frame, bounded per-frame jump, quick catch-up when whole,
// immediate display when opened mid-reply or with prefers-reduced-motion,
// and bottom-following vs scrolled-up behavior.
import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { expect } from "@playwright/test";
import { MOCK, chatAtRest, frames, open, test } from "./helpers";

const pushText = async (frame: Record<string, unknown>) => {
  const res = await fetch(`${MOCK}/log/text?frame=${encodeURIComponent(JSON.stringify(frame))}`);
  expect(res.ok).toBe(true);
};

const pushRow = async (fields: Record<string, unknown>, chat = "c-parity") => {
  const res = await fetch(`${MOCK}/log/row?chat=${chat}&row=${encodeURIComponent(JSON.stringify(fields))}`);
  expect(res.ok).toBe(true);
};

test("reply text flows smoothly across frames, catches up quickly when whole, and replaces under the same ID", async ({ page }) => {
  await open(page, "#/topic/t1");
  await fetch(`${MOCK}/log/live?topic=t1&chat=c-parity`);
  await expect(page.locator(".chat__scroll [data-message]")).toHaveCount(3);

  // Open while nothing is being written yet (`reset: true, blocks: []`).
  await pushText({ type: "reply_text", topic: "t1", reset: true, blocks: [] });

  // Sample drawn text length on every animation frame.
  await page.evaluate(() => {
    const w = window as unknown as {
      __samples: { t: number; len: number }[];
      __stopSampling?: boolean;
    };
    w.__samples = [];
    w.__stopSampling = false;
    const t0 = performance.now();
    const tick = () => {
      const md = document.querySelector(`[data-message="written~s.1"] .md`);
      w.__samples.push({ t: Math.round(performance.now() - t0), len: md?.textContent?.length ?? 0 });
      if (!w.__stopSampling) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });

  const chunks = [
    "Streaming text should flow evenly onto the screen a few letters at a time. ",
    "Each chunk arrives with around seventy characters from the server stream. ",
    "Instead of jumping chunk by chunk, the client paces it smoothly per frame. ",
    "When the reply finishes, any remaining tail catches up quickly and cleanly.",
  ];
  const fullText = chunks.join("");

  let offset = 0;
  for (let i = 0; i < chunks.length; i++) {
    const text = chunks[i];
    await pushText({
      type: "reply_text",
      topic: "t1",
      blocks: [{ block: "s.1", at: offset, text, ...(i === chunks.length - 1 ? { source: "src-s1" } : {}) }],
    });
    offset += Buffer.byteLength(text, "utf8");
    // Let a few animation frames run between chunks (no fixed sleeps).
    await frames(page, 3);
  }

  // Wait until caught up to the full text (within a tight bound).
  const finishStart = Date.now();
  await expect(page.locator(`[data-message="written~s.1"] .md`)).toHaveText(fullText, { timeout: 2000 });
  const catchupMs = Date.now() - finishStart;

  if (process.env.SMOOTH_CAPTURE) {
    const outDir = resolve(import.meta.dirname, "../../target/smooth-after");
    mkdirSync(outDir, { recursive: true });
    await page.screenshot({ path: resolve(outDir, "step-end.png") });
  }

  const samples = await page.evaluate(() => {
    const w = window as unknown as { __samples: { t: number; len: number }[]; __stopSampling?: boolean };
    w.__stopSampling = true;
    return w.__samples;
  });

  const deltas: number[] = [];
  for (let i = 1; i < samples.length; i++) {
    const d = samples[i].len - samples[i - 1].len;
    if (d > 0) deltas.push(d);
  }

  console.log("SMOOTH_E2E_METRICS", JSON.stringify({
    chunks: chunks.length,
    nonzeroFrames: deltas.length,
    maxJump: Math.max(0, ...deltas),
    medianJump: deltas.length ? [...deltas].sort((a, b) => a - b)[Math.floor(deltas.length / 2)] : 0,
    catchupMs,
    finalLen: samples.at(-1)?.len ?? 0,
  }));

  const medianJump = [...deltas].sort((a, b) => a - b)[Math.floor(deltas.length / 2)];
  // More nonzero frames than chunks sent: text flowed incrementally rather than jumping per chunk.
  expect(deltas.length).toBeGreaterThanOrEqual(chunks.length * 2);
  // Even steps (low median jump), bounded single-frame jump, and quick catch-up.
  expect(medianJump).toBeLessThanOrEqual(30);
  expect(Math.max(...deltas)).toBeLessThan(100);
  expect(catchupMs).toBeLessThan(1500);

  // Its log row takes its place under the same ID with real message actions.
  await pushRow({ kind: "reply", text: fullText, source: "src-s1" });
  await expect(page.locator(`[data-message="written~s.1"] .message__actions`)).toBeVisible();
  await expect(page.locator(`[data-message="written~s.1"] .md`)).toHaveText(fullText);
});

test("opening mid-reply shows the initial block at once, and prefers-reduced-motion shows pieces immediately", async ({ page }) => {
  await open(page, "#/topic/t1");
  await fetch(`${MOCK}/log/live?topic=t1&chat=c-parity`);
  await expect(page.locator(".chat__scroll [data-message]")).toHaveCount(3);

  // Mid-reply open (`reset: true` with a long block): full text appears immediately on first paint.
  const initial = "This long block was already written before the reader opened the chat, so it must appear at once without typing out from zero.";
  await pushText({ type: "reply_text", topic: "t1", reset: true, blocks: [{ block: "mid.1", at: 0, text: initial }] });
  await frames(page, 1);
  await expect(page.locator(`[data-message="written~mid.1"] .md`)).toHaveText(initial);

  // With prefers-reduced-motion: reduce, a brand-new chunk appears immediately on the very next frame.
  await page.emulateMedia({ reducedMotion: "reduce" });
  const extra = " And under reduced motion this entire appended sentence appears immediately in one piece.";
  await pushText({
    type: "reply_text",
    topic: "t1",
    blocks: [{ block: "mid.1", at: Buffer.byteLength(initial, "utf8"), text: extra }],
  });
  await frames(page, 1);
  await expect(page.locator(`[data-message="written~mid.1"] .md`)).toHaveText(initial + extra);
});

test("follows the end smoothly while streaming at bottom, and stays put when scrolled up", async ({ page }) => {
  await open(page, "#/topic/t1");
  await fetch(`${MOCK}/log/live?topic=t1&chat=c-long`);
  await expect(page.locator(".chat__scroll [data-message]").first()).toBeVisible();
  await chatAtRest(page);

  // Start at bottom and stream multiple lines.
  await pushText({ type: "reply_text", topic: "t1", reset: true, blocks: [] });
  const paragraph = Array.from({ length: 12 }, (_, i) => `Line ${i + 1} of a growing streamed reply that expands the chat height.`).join("\n\n");
  await pushText({ type: "reply_text", topic: "t1", blocks: [{ block: "scroll.1", at: 0, text: paragraph }] });
  await expect(page.locator(`[data-message="written~scroll.1"] .md`)).toContainText("Line 12", { timeout: 3000 });
  await frames(page, 2);

  // Still pinned at the bottom.
  const atBottom = await page.evaluate(() => {
    const el = document.querySelector(".chat__scroll")!;
    return el.scrollHeight - el.scrollTop - el.clientHeight;
  });
  expect(atBottom).toBeLessThan(4);

  // Scroll up away from the bottom (staying away from the top so loadOlder doesn't trigger).
  const savedTop = await page.evaluate(() => {
    const el = document.querySelector(".chat__scroll")!;
    el.scrollTop = Math.max(Math.floor(el.clientHeight * 0.6), el.scrollTop - 250);
    return el.scrollTop;
  });
  await frames(page, 2);

  // Stream more text: scrollTop must stay put!
  const more = "\n\nMore lines arriving while the reader is scrolled up reading earlier messages.\n\nAnd another line.";
  await pushText({
    type: "reply_text",
    topic: "t1",
    blocks: [{ block: "scroll.1", at: Buffer.byteLength(paragraph, "utf8"), text: more, source: "src-scroll" }],
  });
  await expect(page.locator(`[data-message="written~scroll.1"] .md`)).toContainText("And another line.", { timeout: 3000 });
  await frames(page, 2);

  const afterTop = await page.evaluate(() => document.querySelector(".chat__scroll")!.scrollTop);
  expect(Math.abs(afterTop - savedTop)).toBeLessThan(2);
});
