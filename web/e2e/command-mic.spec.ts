// The open line's microphone under the page policy the app plugin serves the
// client with (web/policy.txt, as plugins/app/src/app_web.rs serves it), not the dev server's none: the
// line hears the browser's own fake microphone, and every way the microphone
// or voice detection fails says so on the line.
import { readFileSync } from "node:fs";
import { type Page, expect } from "@playwright/test";
import { open, test } from "./helpers";

// A worker's own page: no coordinator's workers to reach.
const POLICY = readFileSync(new URL("../policy.txt", import.meta.url), "utf8").trim().replaceAll(" {workers}", "");

/**
 * Every page load carries the served policy, as a meta element put in as the
 * document starts (a fulfilled response would make the page public to Chrome's
 * local network checks, and its socket to the mock would fail); a meta policy
 * takes everything but `frame-ancestors`.
 */
async function servedPolicy(page: Page) {
  const policy = POLICY.split(";").filter((part) => !part.trim().startsWith("frame-ancestors")).join(";");
  await page.addInitScript((policy) => {
    const put = () => {
      // A meta policy counts only in the head.
      if (!document.head) return false;
      const meta = document.createElement("meta");
      meta.httpEquiv = "Content-Security-Policy";
      meta.content = policy;
      document.head.prepend(meta);
      return true;
    };
    if (put()) return;
    const watch = new MutationObserver(() => put() && watch.disconnect());
    watch.observe(document, { childList: true, subtree: true });
  }, policy);
}

const line = (page: Page) => page.getByRole("region", { name: "Command line" });
const detail = (page: Page) => page.getByTestId("line-detail");

async function enter(page: Page) {
  await open(page, "#/");
  await page.locator(".sidebar__head").getByRole("button", { name: "Command" }).click();
  await expect(page).toHaveURL(/#\/command$/);
}

/** The orb follows what the microphone hears: the fake device's beep, short and spaced, so looked at often. */
async function hears(page: Page) {
  await page.waitForFunction(() => !(document.querySelector(".line-bar__orb")?.getAttribute("style") ?? "scale(1)").includes("scale(1)"), null, { polling: 20, timeout: 20_000 });
}

test("the line hears the microphone under the served page policy", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await servedPolicy(page);
  await enter(page);
  // The policy holds: a script from a blob, as a worklet once was, is refused.
  expect(await page.evaluate(() => new AudioContext().audioWorklet.addModule(URL.createObjectURL(new Blob([""], { type: "text/javascript" }))).then(() => "loaded", () => "refused"))).toBe("refused");
  await expect(line(page).getByRole("status")).toHaveText("Listening", { timeout: 20_000 });
  await hears(page);
  await expect(detail(page)).toHaveText("Say what you need.");
  expect(errors).toEqual([]);
});

test("a blocked microphone says so on the line", async ({ page }) => {
  await page.addInitScript(() => {
    navigator.mediaDevices.getUserMedia = async () => {
      throw new DOMException("Permission denied", "NotAllowedError");
    };
  });
  await servedPolicy(page);
  await enter(page);
  await expect(line(page).getByRole("status")).toHaveText("Paused", { timeout: 20_000 });
  await expect(detail(page)).toHaveText("Microphone blocked: allow it in the site settings.");
});

test("voice detection that doesn't load says so, and the line listens for loudness", async ({ page }) => {
  await page.route("**/*.onnx*", (route) => route.abort());
  await servedPolicy(page);
  await enter(page);
  await expect(detail(page)).toHaveText("Voice detection didn't load: listening for loudness instead.", { timeout: 20_000 });
  await hears(page);
});

test("an audio tap that doesn't load says so on the line", async ({ page }) => {
  await page.route("**/tap.worklet.js*", (route) => route.abort());
  await servedPolicy(page);
  await enter(page);
  await expect(line(page).getByRole("status")).toHaveText("Paused", { timeout: 20_000 });
  await expect(detail(page)).toHaveText("The microphone's audio didn't load: reload the page.");
});
