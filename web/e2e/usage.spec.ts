// The usage plugin's Usage page in headless Chromium at desktop and phone sizes:
// navigation, one card per subscription in a responsive grid, meter warning colour,
// live refresh, and screenshot captures.
import { mkdirSync } from "node:fs";
import { resolve } from "node:path";
import { type Page, expect } from "@playwright/test";
import { MOCK, actionOption, online, settled, test } from "./helpers";

const SHOTS_DIR = process.env.USAGE_SHOTS_DIR || "/tmp/usage-per-login";
const usage = (page: Page) => page.getByRole("main", { name: "Usage" });

async function openUsage(page: Page, desktop: boolean) {
  await fetch(`${MOCK}/reset`);
  await fetch(`${MOCK}/usage?on=1`);
  await page.goto("/");
  await page.evaluate(() => localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `ws://${location.host}/v1`, token: "mock-token" }])));
  await page.goto("/");
  await page.reload();
  await online(page);
  if (desktop) {
    const entry = await actionOption(page, "Usage");
    await expect(entry).toContainText("Claude 84%");
    await entry.click();
  } else {
    await page.goto("/#/p/usage/usage");
    await online(page);
  }
  await expect(usage(page).getByRole("heading", { name: "Usage", level: 1 })).toBeVisible();
}

test("desktop Usage lays out one card per subscription in a grid, refreshes, and captures screenshot", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 960 });
  await openUsage(page, true);

  const main = usage(page);
  await expect(main).toContainText("As of 08:00");
  await expect(main.locator(".ui-grid > .ui-section.is-card")).toHaveCount(5);
  await expect(main.getByRole("region", { name: "Claude · Max 20x" })).toContainText("me@example.com");
  await expect(main.getByRole("region", { name: "Claude · Max 20x" })).toContainText("Claude Code, omp");
  await expect(main.getByRole("region", { name: "Claude · Max 20x" })).toContainText("Weekly · Opus");
  await expect(main.getByRole("region", { name: "Claude · Max 5x" }).locator(".ui-meter.is-ask")).toHaveCount(1);
  await expect(main.getByRole("region", { name: "Claude · Max 5x" })).not.toHaveClass(/\bis-ask\b/);
  await expect(main.getByRole("region", { name: "Antigravity" }).locator(".ui-text.is-caption")).toHaveText("me@example.com");
  await expect(main.getByRole("region", { name: "Antigravity" })).toContainText("Gemini Models · 5-hour");
  await expect(main.getByRole("region", { name: "Codex · Pro" }).locator(".ui-text.is-caption")).toHaveCount(0);
  await expect(main.getByRole("region", { name: "Codex · Pro" })).toContainText("38%");
  await expect(main.getByRole("region", { name: "OpenAI" })).toContainText("omp");
  await expect(main.getByRole("region", { name: "OpenAI" })).toContainText("19%");
  await expect(main.getByRole("toolbar")).toHaveCount(0);
  await expect(main.getByRole("searchbox")).toHaveCount(0);

  await expect(main.locator(".ui-section.is-card .provider-icon__generic")).toHaveCount(0);
  await page.evaluate(async () => {
    const imgs = [...document.querySelectorAll<HTMLImageElement>(".ui-section.is-card img.provider-icon__logo")];
    await Promise.all(imgs.map((img) => (img.complete ? Promise.resolve() : new Promise((r) => { img.onload = r; img.onerror = r; }))));
  });

  await settled(page);
  const xs = await main.locator(".ui-grid > .ui-section.is-card").evaluateAll((els) =>
    [...new Set(els.map((el) => Math.round(el.getBoundingClientRect().x)))],
  );
  expect(xs.length).toBeGreaterThan(1);

  if (process.env.USAGE_SHOTS) {
    mkdirSync(SHOTS_DIR, { recursive: true });
    await page.screenshot({ path: resolve(SHOTS_DIR, "usage-desktop.png") });
  }

  await main.getByRole("button", { name: "Refresh" }).click();
  await expect(page.locator(".toast")).toHaveText("Refreshing");
  await expect(main).toContainText("Updated just now");
});

test("phone Usage stacks login cards in one column without sideways overflow and captures screenshot", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await openUsage(page, false);

  const main = usage(page);
  await expect(main.locator(".ui-grid > .ui-section.is-card")).toHaveCount(5);
  await expect(main.getByRole("region", { name: "Claude · Max 20x" })).toBeVisible();
  await expect(main.locator(".ui-section.is-card .provider-icon__generic")).toHaveCount(0);
  await page.evaluate(async () => {
    const imgs = [...document.querySelectorAll<HTMLImageElement>(".ui-section.is-card img.provider-icon__logo")];
    await Promise.all(imgs.map((img) => (img.complete ? Promise.resolve() : new Promise((r) => { img.onload = r; img.onerror = r; }))));
  });

  await settled(page);
  const xs = await main.locator(".ui-grid > .ui-section.is-card").evaluateAll((els) =>
    [...new Set(els.map((el) => Math.round(el.getBoundingClientRect().x)))],
  );
  expect(xs).toHaveLength(1);
  const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  expect(overflow).toBeLessThanOrEqual(0);

  if (process.env.USAGE_SHOTS) {
    mkdirSync(SHOTS_DIR, { recursive: true });
    await page.screenshot({ path: resolve(SHOTS_DIR, "usage-phone.png") });
  }
});
