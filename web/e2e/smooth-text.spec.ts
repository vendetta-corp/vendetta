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

  // Sample drawn text length and currently-held target length on every animation frame.
  await page.evaluate(() => {
    const w = window as unknown as {
      __samples: { t: number; len: number; held: number; piece: number }[];
      __held: number;
      __piece: number;
      __stopSampling?: boolean;
    };
    w.__samples = [];
    w.__held = 0;
    w.__piece = -1;
    w.__stopSampling = false;
    const t0 = performance.now();
    const tick = () => {
      const md = document.querySelector(`[data-message="written~s.1"] .md`);
      w.__samples.push({
        t: Math.round(performance.now() - t0),
        len: md?.textContent?.length ?? 0,
        held: w.__held,
        piece: w.__piece,
      });
      if (!w.__stopSampling) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });

  // Five 75-character plain pieces pushed 9 animation frames apart (~150 ms at 60 Hz).
  const chunks = [
    "Streaming text should flow evenly onto the screen a few letters every frame",
    " rather than jumping in big uneven chunks whenever a network piece arrives.",
    " Pushing each seventy-five-letter piece nine frames apart shows real smooth",
    " pacing where most frames advance steadily without long pauses or big leaps",
    " and when the reply finishes the remaining tail catches up cleanly at once.",
  ];
  const pieceSize = chunks[0].length; // 75
  const fullText = chunks.join("");

  let offset = 0;
  for (let i = 0; i < chunks.length; i++) {
    const text = chunks[i];
    const nextHeld = offset + text.length;
    await page.evaluate(([h, p]) => {
      const w = window as unknown as { __held: number; __piece: number };
      w.__held = h;
      w.__piece = p;
    }, [nextHeld, i]);
    await pushText({
      type: "reply_text",
      topic: "t1",
      blocks: [{ block: "s.1", at: offset, text, ...(i === chunks.length - 1 ? { source: "src-s1" } : {}) }],
    });
    offset += Buffer.byteLength(text, "utf8");
    // Push each piece 9 animation frames apart (no fixed sleeps).
    await frames(page, 9);
  }

  // Wait until caught up to the full text.
  const finishStart = Date.now();
  await expect(page.locator(`[data-message="written~s.1"] .md`)).toHaveText(fullText, { timeout: 2000 });
  const catchupMs = Date.now() - finishStart;

  if (process.env.SMOOTH_CAPTURE) {
    const outDir = resolve(import.meta.dirname, "../../target/smooth-after");
    mkdirSync(outDir, { recursive: true });
    await page.screenshot({ path: resolve(outDir, "step-end.png") });
  }

  const samples = await page.evaluate(() => {
    const w = window as unknown as {
      __samples: { t: number; len: number; held: number; piece: number }[];
      __stopSampling?: boolean;
    };
    w.__stopSampling = true;
    return w.__samples;
  });

  // Analyze frames from the first non-zero draw through the end of streaming (before caught up).
  const active = samples.filter((s) => s.piece >= 0);
  const deltas: number[] = [];
  let standstill = 0;
  let longestStandstill = 0;
  let maxBacklog = 0;
  let framesBetweenPieces = 0;
  let growingBetweenPieces = 0;

  for (let i = 1; i < active.length; i++) {
    const prev = active[i - 1];
    const cur = active[i];
    const d = cur.len - prev.len;
    if (d > 0) deltas.push(d);
    if (cur.len < cur.held) {
      if (d === 0) {
        standstill++;
        longestStandstill = Math.max(longestStandstill, standstill);
      } else {
        standstill = 0;
      }
      // Track backlog in letters (steady rate = 75 letters / 150 ms = 0.5 letters/ms).
      maxBacklog = Math.max(maxBacklog, cur.held - cur.len);
    }
    // Frames between piece 0 and piece 3 (steady stream before final drain).
    if (cur.piece >= 0 && cur.piece < chunks.length - 1 && cur.len > 0) {
      framesBetweenPieces++;
      if (d > 0) growingBetweenPieces++;
    }
  }

  const sorted = [...deltas].sort((a, b) => a - b);
  const medianJump = sorted.length ? sorted[Math.floor(sorted.length / 2)] : 0;
  const maxJump = sorted.length ? sorted[sorted.length - 1] : 0;
  // Equivalent lag in ms at 60 Hz (75 chars / 9 frames = 500 chars/s => 2 ms per char).
  const maxLagMs = Math.round((maxBacklog / pieceSize) * 150);
  const growingRatio = framesBetweenPieces ? growingBetweenPieces / framesBetweenPieces : 0;

  console.log("SMOOTH_E2E_METRICS", JSON.stringify({
    pieceSize,
    chunks: chunks.length,
    nonzeroFrames: deltas.length,
    medianJump,
    maxJump,
    longestStandstill,
    maxBacklog,
    maxLagMs,
    growingBetweenPieces,
    framesBetweenPieces,
    growingRatio: Number(growingRatio.toFixed(2)),
    catchupMs,
  }));

  // 1. No frame brings more than a third of a piece (<= 25 chars for 75-char pieces).
  expect(maxJump).toBeLessThanOrEqual(Math.floor(pieceSize / 3));
  // 2. Text goes on growing in most frames between two pieces.
  expect(growingRatio).toBeGreaterThan(0.5);
  // 3. Never more than ~300 ms behind (at steady 75 chars / 150 ms).
  expect(maxLagMs).toBeLessThanOrEqual(330);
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
