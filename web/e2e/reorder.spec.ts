// A chat that moves in the list glides to its new place, as on iOS: from where it
// was, steadily, settling where it now is, whatever the motion setting.
import { type Page, expect } from "@playwright/test";
import { MOCK, open, row, test } from "./helpers";

test.use({ viewport: { width: 1280, height: 1000 } });

/** Each frame's top of `title`'s row and whether it was gliding, from now for `ms`. */
async function trace(page: Page, title: string, ms: number) {
  await page.evaluate(
    ([title, ms]) => {
      const frames: { top: number; moving: boolean }[] = [];
      (window as unknown as { trace: typeof frames }).trace = frames;
      (window as unknown as { traced: boolean }).traced = false;
      const start = performance.now();
      const step = () => {
        const el = Array.from(document.querySelectorAll<HTMLElement>(".sidebar .row")).find((r) => r.querySelector(".row__title")?.textContent === title);
        if (el) frames.push({ top: el.getBoundingClientRect().top, moving: el.getAnimations().length > 0 });
        if (performance.now() - start < (ms as number)) requestAnimationFrame(step);
        else (window as unknown as { traced: boolean }).traced = true;
      };
      requestAnimationFrame(step);
    },
    [title, ms] as const,
  );
}

/** The frames `trace` saw, once it has seen them all. */
async function frames(page: Page) {
  await page.waitForFunction(() => (window as unknown as { traced?: boolean }).traced);
  return page.evaluate(() => (window as unknown as { trace: { top: number; moving: boolean }[] }).trace);
}

test("a chat that moves up glides from where it was to where it is, steadily, and settles", async ({ page }) => {
  await open(page);
  const photos = row(page, "Product photos");
  const before = (await photos.boundingBox())!.y;
  const above = (await row(page, "Checkout copy").boundingBox())!.y;
  expect(before).toBeGreaterThan(above);
  await trace(page, "Product photos", 1200);
  // A new reply makes it the project's most recent: it moves above Checkout copy.
  await fetch(`${MOCK}/say?topic=t5&text=${encodeURIComponent("Cropped all of them.")}`);
  await expect.poll(async () => (await photos.boundingBox())!.y, { timeout: 5000 }).toBeLessThan(above + 1);
  const seen = await frames(page);
  const after = (await photos.boundingBox())!.y;
  // It glided: several frames on the way.
  const moving = seen.filter((f) => f.moving);
  expect(moving.length).toBeGreaterThan(3);
  const tops = seen.map((f) => f.top);
  // It started where it was, not at its new place first.
  const firstMoving = seen.findIndex((f) => f.moving);
  expect(Math.abs(tops[firstMoving] - before)).toBeLessThan(8);
  // From there, only ever on toward its new place, never past it.
  for (let i = firstMoving + 1; i < tops.length; i++) {
    expect(tops[i]).toBeLessThanOrEqual(tops[i - 1] + 0.5);
    expect(tops[i]).toBeGreaterThanOrEqual(after - 1);
  }
  // Settled: no transform left, at its new place.
  expect(seen.at(-1)).toEqual({ top: after, moving: false });
  expect(await photos.evaluate((el) => getComputedStyle(el).transform)).toBe("none");
});

test("with reduced motion a chat that moves still glides, as the owner asked", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await open(page);
  const photos = row(page, "Product photos");
  const above = (await row(page, "Checkout copy").boundingBox())!.y;
  await trace(page, "Product photos", 1000);
  await fetch(`${MOCK}/say?topic=t5&text=${encodeURIComponent("Cropped all of them.")}`);
  await expect.poll(async () => (await photos.boundingBox())!.y, { timeout: 5000 }).toBeLessThan(above + 1);
  expect((await frames(page)).filter((f) => f.moving).length).toBeGreaterThan(3);
});
