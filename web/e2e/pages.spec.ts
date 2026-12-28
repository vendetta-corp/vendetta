// The web client against the mock endpoint: photos, interactive pages, pins, and page links.
import { readFileSync } from "node:fs";
import { expect } from "@playwright/test";
import { MOCK, chatAtRest, online, open, pageShown, sentFrames, settled, test } from "./helpers";
import { postPage } from "./postPage";

test("opens photos in the viewer and steps through them", async ({ page }) => {
  await open(page, "#/topic/t5");
  await page.locator(".tile").first().click();
  const gallery = page.getByRole("dialog", { name: "Photos and videos" });
  await expect(gallery).toContainText("1 of 5");
  await page.keyboard.press("ArrowRight");
  await expect(gallery).toContainText("2 of 5");
  await page.keyboard.press("Escape");
  await expect(gallery).toHaveCount(0);
});

test("renders an interactive page offline, and its older reply handler sends from it", async ({ page }) => {
  await open(page, "#/topic/t2");
  const frame = page.frameLocator(".page-card iframe");
  await expect(page.locator(".page-card__title")).toHaveText("HUD anchor options");
  // The page shows once it has said how tall it is.
  await expect(page.locator(".page-card iframe")).toBeVisible();
  // The chat settles at its end as its photos load; a click while it moves can miss.
  await chatAtRest(page);
  await frame.getByRole("button", { name: "Top right" }).click();
  const sent = page.locator(".message--owner", { hasText: "Use the top right anchor" });
  await expect(sent.locator(".from-page")).toHaveText("from HUD anchor options");
  // This chat's question is open: the message waits for it.
  await expect(sent.locator(".receipt")).toHaveText("Queued");
  await expect(page.getByLabel("Message", { exact: true })).toHaveText("");
  await expect(frame.locator("body")).toHaveAttribute("data-net", "blocked");
});

/** A page that tries to send at once, right after a click, and five seconds after one, and says what happened. */
const SEND_TEST = `<!doctype html><html><head><title>Send test</title></head><body>
<button id="now">Send now</button> <button id="later">Send later</button> <button id="old">Old handler</button>
<p id="load"></p><p id="out"></p><p id="token"></p>
<script>
const say = (id, text) => (document.getElementById(id).textContent = text);
// The page's own code never sees the token Vendetta's script used.
say("token", document.scripts.length === 1 ? "token hidden" : "token visible");
vendetta.send("Sent on load").then(() => say("load", "load: sent"), (e) => say("load", "load: refused"));
window.webkit.messageHandlers.vendetta.postMessage({ reply: "Old handler on load" });
document.getElementById("now").onclick = () => vendetta.send("Sent after a click").then((v) => say("out", "now: sent " + v), (e) => say("out", "now: " + e.message));
document.getElementById("later").onclick = () => { say("out", "waiting"); setTimeout(() => vendetta.send("Sent too late").then(() => say("out", "later: sent"), (e) => say("out", "later: " + e.message)), 5300); };
document.getElementById("old").onclick = () => window.webkit.messageHandlers.vendetta.postMessage({ reply: "Old handler after a click" });
</script></body></html>`;

test("a page sends only within five seconds of a click on it, and never on its own", async ({ page }) => {
  await open(page, "#/topic/t4");
  await postPage(SEND_TEST);
  const card = page.locator(".page-card", { hasText: "Send test" });
  const frame = card.frameLocator("iframe");
  await expect(frame.locator("#load")).toHaveText("load: refused");
  await expect(frame.locator("#token")).toHaveText("token hidden");
  await frame.getByRole("button", { name: "Send now" }).click();
  await expect(frame.locator("#out")).toHaveText("now: sent null");
  const sent = page.locator(".message--owner", { hasText: "Sent after a click" });
  await expect(sent.locator(".from-page")).toHaveText("from Send test");
  // The mock's reply turn grows the chat, which follows its end: a click while it moves can miss.
  const answered = (text: string) => expect(page.locator(".message", { hasText: `Here is my answer to ${text}` })).toBeVisible({ timeout: 15_000 });
  await answered("Sent after a click");
  await frame.getByRole("button", { name: "Old handler" }).click();
  await expect(page.locator(".message--owner", { hasText: "Old handler after a click" })).toBeVisible();
  await answered("Old handler after a click");
  // The card is turns above the end by now: a click that scrolls it into view can land
  // as the chat settles, so it is taken once the page says it heard it.
  await expect(async () => {
    await frame.getByRole("button", { name: "Send later" }).click();
    await expect(frame.locator("#out")).toHaveText("waiting", { timeout: 1000 });
  }).toPass({ timeout: 15_000 });
  await expect(frame.locator("#out")).toHaveText("later: vendetta.send works only within 5 seconds of a tap or key press on the page", { timeout: 9000 });
  // Nothing it tried without the owner reached the chat.
  for (const text of ["Sent on load", "Old handler on load", "Sent too late"]) await expect(page.locator(".message", { hasText: text })).toHaveCount(0);
});

test("the pages skill's starter page saves each set and sends the session from a tap", async ({ page }) => {
  // The page agents start from, as the skill teaches it.
  const skill = readFileSync(new URL("../../integrations/skills/vendetta-pages/SKILL.md", import.meta.url), "utf8");
  const starter = /```html\n([^]*?)\n```/.exec(skill)![1];
  const saves = sentFrames(page, ["page"]);
  await open(page, "#/topic/t7");
  await postPage(starter, "t7", "2026-10-31-starter-log.html");
  // It is titled as the chat's own log, so it is told apart as the newest card.
  await expect(page.locator(".page-card")).toHaveCount(3);
  await page.locator(".page-card").last().getByRole("button", { name: "Open full size" }).click();
  const viewer = page.getByRole("dialog").last();
  await pageShown(viewer);
  const frame = viewer.frameLocator("iframe");
  const row = frame.locator('[data-key="0-1"]');
  await row.getByLabel("kg").fill("102.5");
  await row.getByRole("button", { name: "Done" }).click();
  await expect(frame.locator("#status")).toHaveText("1 set logged");
  // Saved a moment after the change, it comes back when the page opens again.
  await expect.poll(() => saves.filter((frame) => frame.action === "save").length).toBeGreaterThan(0);
  await viewer.getByRole("button", { name: "Close" }).click();
  await page.locator(".page-card").last().getByRole("button", { name: "Open full size" }).click();
  await expect(page.getByRole("dialog").last().frameLocator("iframe").locator('[data-key="0-1"].is-done [data-field="kg"]')).toHaveValue("102.5");
  const again = page.getByRole("dialog").last();
  await pageShown(again);
  await again.frameLocator("iframe").getByRole("button", { name: "Send" }).click();
  await expect(again.frameLocator("iframe").locator("#status")).toHaveText("Sent");
  const panel = again.getByRole("region", { name: "Sent from this page" });
  await expect(panel.locator(".sent-panel__text")).toHaveText("Logged: Squat: 102.5x5");
  await expect(panel.getByLabel("Reply")).toContainText("Here is my answer to", { timeout: 8000 });
});

test("the viewer shows what a page sent, then the agent's work and reply, and opens the chat", async ({ page }) => {
  await open(page, "#/topic/t7");
  await page.locator(".page-card", { hasText: "Training log" }).getByRole("button", { name: "Open full size" }).click();
  const viewer = page.getByRole("dialog", { name: "Training log" });
  const frame = viewer.frameLocator("iframe");
  await expect(frame.getByText("No sets yet")).toBeVisible();
  // Shown once loaded: the page's own script, at the end of its body, has defined what its buttons call.
  await pageShown(viewer);
  await frame.getByRole("button", { name: "Log set" }).click();
  await expect(frame.getByRole("status")).toHaveText("Saved");
  await frame.getByRole("button", { name: "Send to coach" }).click();
  await expect(frame.getByRole("status")).toHaveText("Sent to your coach");
  const panel = viewer.getByRole("region", { name: "Sent from this page" });
  await expect(panel.locator(".sent-panel__label")).toHaveText("Sent to Training coach");
  await expect(panel.locator(".sent-panel__text")).toHaveText("Today's sets:\n1. Squat 8 × 80 kg");
  await expect(panel.locator(".sent-panel__working")).toBeVisible();
  await expect(panel.getByLabel("Reply")).toContainText("Here is my answer to", { timeout: 8000 });
  await expect(panel.locator(".sent-panel__working")).toHaveCount(0);
  // The agent has it: its receipt follows the delivery checks.
  await expect(panel.locator(".receipt")).toHaveText("Read");
  // The chat holds the same exchange, with the page named.
  await panel.getByRole("button", { name: "Open chat" }).click();
  await expect(viewer).toHaveCount(0);
  await expect(page.locator(".message--owner", { hasText: "1. Squat 8 × 80 kg" }).locator(".from-page")).toHaveText("from Training log");
});

test("a press right as a page shows is the page's, every time", async ({ page }) => {
  await open(page, "#/topic/t7");
  for (let n = 1; n <= 8; n++) {
    await page.locator(".page-card", { hasText: "Training log" }).getByRole("button", { name: "Open full size" }).click();
    const viewer = page.getByRole("dialog", { name: "Training log" });
    const frame = viewer.frameLocator("iframe");
    // What was logged is there again, so nothing moves under the pointer.
    await expect(frame.getByRole("listitem")).toHaveCount(Math.max(1, n - 1));
    const at = (await frame.getByRole("button", { name: "Log set" }).boundingBox())!;
    await pageShown(viewer);
    // At once and wherever it lands: Playwright's own click waits for more than a hand does.
    await page.mouse.click(at.x + 20, at.y + 20);
    await expect(frame.getByRole("status")).toHaveText("Saved");
    await expect(frame.getByRole("listitem")).toHaveCount(n);
    await viewer.getByRole("button", { name: "Close" }).click();
    await expect(viewer).toHaveCount(0);
  }
});

test.describe("under a finger", () => {
  test.use({ hasTouch: true });

  test("a page still covered takes no key, and no tap that began on its cover", async ({ page }) => {
    // The cover stays until the test lets it go, whichever way it would: by the page's word or by the time.
    await page.addInitScript(() => {
      const held: (() => void)[] = [];
      let holds = true;
      Object.assign(window, { uncover: () => void ((holds = false), held.splice(0).forEach((go) => go())) });
      const hold = (go: () => void) => void (holds ? held.push(go) : go());
      const { setTimeout: later } = window;
      window.setTimeout = ((go: () => void, ms?: number, ...rest: unknown[]) => later(ms === 1500 ? () => hold(go) : go, ms, ...rest)) as typeof setTimeout;
      const { set } = Object.getOwnPropertyDescriptor(MessagePort.prototype, "onmessage")!;
      Object.defineProperty(MessagePort.prototype, "onmessage", {
        set(this: MessagePort, hear: (event: MessageEvent) => void) {
          set!.call(this, (event: MessageEvent) => (event.data?.method === "shown" ? hold(() => hear(event)) : hear(event)));
        },
      });
    });
    await open(page, "#/topic/t4");
    await postPage(`<title>Ask</title><body style="margin:0"><button style="width:100%;height:300px" onclick="this.textContent = 'Approved ' + ++n">Approve</button><script>let n = 0</script>`);
    const card = page.locator(".page-card", { hasText: "Ask" });
    const cover = card.locator(".page-frame__loading");
    const button = card.frameLocator("iframe").getByRole("button");
    await expect(button).toHaveText("Approve");
    await chatAtRest(page);
    const at = (await cover.boundingBox())!;
    const point = { x: Math.round(at.x + at.width / 2), y: Math.round(at.y + at.height / 4) };

    const tab = async () => {
      await card.getByRole("button").last().focus();
      // Where the page runs in a process of its own it loses the focus a moment later, and takes a key pressed before that.
      await expect(button).not.toBeFocused();
      await page.keyboard.press("Tab");
      return page.evaluate(() => document.activeElement?.tagName);
    };
    const cdp = await page.context().newCDPSession(page);
    expect(await tab()).not.toBe("IFRAME");
    // Nor when the page's own code takes the focus.
    await button.evaluate((el: HTMLElement) => el.focus());
    expect(await page.evaluate(() => document.activeElement?.tagName)).toBe("IFRAME");
    await page.keyboard.press("Enter");
    await page.keyboard.press("Space");
    await page.keyboard.down("Enter");
    await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [point] });
    await page.evaluate(() => (window as unknown as { uncover(): void }).uncover());
    await expect(cover).toHaveCount(0);
    // Held since, a key goes on repeating.
    await page.keyboard.down("Enter");
    await page.keyboard.up("Enter");
    await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });

    // One that began on the page is the first it hears of.
    await page.touchscreen.tap(point.x, point.y);
    await expect(button).toHaveText("Approved 1");
    // The tap gives the page the focus, in its own time where the page runs in a process of its own.
    await expect.poll(() => page.evaluate(() => document.activeElement?.tagName)).toBe("IFRAME");
    expect(await tab()).toBe("IFRAME");
    await expect(button).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(button).toHaveText("Approved 2");
  });
});

test("a page's saved state comes back when it is opened again, here and after a reload", async ({ page }) => {
  await open(page, "#/topic/t7");
  const openLog = async () => {
    const card = page.locator(".page-card", { hasText: "Training log" });
    await expect(card).toBeVisible();
    // Each page in the chat takes its height as it is drawn, which moves the button.
    await expect(page.locator(".chat__scroll[data-growing], .page-card__loading, .page-card .page-frame__loading")).toHaveCount(0);
    await chatAtRest(page);
    await card.getByRole("button", { name: "Open full size" }).click();
    const viewer = page.getByRole("dialog", { name: "Training log" });
    await pageShown(viewer);
    return viewer;
  };
  let viewer = await openLog();
  let frame = viewer.frameLocator("iframe");
  await frame.getByLabel("Reps").fill("5");
  await frame.getByRole("button", { name: "Log set" }).click();
  await expect(frame.getByRole("status")).toHaveText("Saved");
  await frame.getByLabel("Exercise").fill("Bench");
  await frame.getByRole("button", { name: "Log set" }).click();
  await expect(frame.getByRole("status")).toHaveText("Saved");
  await viewer.getByRole("button", { name: "Close" }).click();
  await expect(viewer).toHaveCount(0);
  viewer = await openLog();
  frame = viewer.frameLocator("iframe");
  await expect(frame.getByRole("list", { name: "Sets" }).getByRole("listitem")).toHaveText(["1. Squat5 × 80 kg", "2. Bench5 × 80 kg"]);
  await page.reload();
  await online(page);
  viewer = await openLog();
  await expect(viewer.frameLocator("iframe").getByRole("listitem")).toHaveText(["1. Squat5 × 80 kg", "2. Bench5 × 80 kg"]);
});

test("pins a page from its card, opens it from the strip, and unpins it from the viewer, without moving the chat", async ({ page }) => {
  await open(page, "#/topic/t2");
  const strip = page.getByRole("region", { name: "Pinned pages" });
  await expect(strip).toHaveCount(0);
  await expect(page.locator(".page-card iframe")).toBeVisible();
  await chatAtRest(page);
  const last = page.locator(".message").last();
  const before = (await last.boundingBox())!;
  await page.locator(".page-card").getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Pin to chat" }).click();
  await expect(strip.locator(".page-pins__label")).toHaveText("Pinned page");
  await expect(strip.locator(".page-pins__title")).toHaveText("HUD anchor options");
  await expect(page.locator(".page-card").getByLabel("Pinned")).toBeVisible();
  // The chat's end stays where it was.
  await settled(page);
  expect((await last.boundingBox())!.y).toBeCloseTo(before.y, 0);
  await strip.getByRole("button", { name: "Open HUD anchor options" }).click();
  const viewer = page.getByRole("dialog", { name: "HUD anchor options" });
  await expect(viewer.frameLocator("iframe").getByRole("button", { name: "Top right" })).toBeVisible();
  await viewer.getByRole("button", { name: "Unpin from chat" }).click();
  await expect(strip).toHaveCount(0);
  // The viewer stays open; pinning again from it brings the strip back.
  await viewer.getByRole("button", { name: "Pin to chat" }).click();
  await expect(strip.locator(".page-pins__title")).toHaveText("HUD anchor options");
  await viewer.getByRole("button", { name: "Close" }).click();
  await strip.getByRole("button", { name: "Unpin HUD anchor options" }).click();
  await expect(strip).toHaveCount(0);
  await expect(page.locator(".page-card").getByLabel("Pinned")).toHaveCount(0);
});

test("lists several pins newest first, opens one, and unpins from the list", async ({ page }) => {
  await open(page, "#/topic/t7");
  const strip = page.getByRole("region", { name: "Pinned pages" });
  await expect(strip.locator(".page-pins__label")).toHaveText("2 pinned pages");
  await expect(strip.locator(".page-pins__title")).toHaveText("Training log");
  const toggle = strip.getByRole("button", { name: "2 pinned pages, newest Training log" });
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(strip.locator(".page-pins__entry")).toHaveText(["Training log", "Weekly plan"]);
  await strip.getByRole("button", { name: "Weekly plan", exact: true }).click();
  const viewer = page.getByRole("dialog", { name: "Weekly plan" });
  await expect(viewer.frameLocator("iframe").getByRole("heading", { name: "This week" })).toBeVisible();
  await viewer.getByRole("button", { name: "Close" }).click();
  await expect(strip.locator(".page-pins__entry")).toHaveCount(0);
  await toggle.click();
  await strip.getByRole("button", { name: "Unpin Weekly plan" }).click();
  await expect(strip.locator(".page-pins__label")).toHaveText("Pinned page");
  await expect(strip.locator(".page-pins__title")).toHaveText("Training log");
  await strip.getByRole("button", { name: "Open Training log" }).click();
  await expect(page.getByRole("dialog", { name: "Training log" }).frameLocator("iframe").getByRole("button", { name: "Log set" })).toBeVisible();
});

test("a strip appearing or going keeps what the reader sees in place when scrolled up", async ({ page }) => {
  await open(page, "#/topic/t4");
  await postPage("<title>Checklist</title><p>Items</p>", "t4", "2026-10-31-checklist.html");
  const card = page.locator(".page-card", { hasText: "Checklist" });
  await card.getByRole("button", { name: "Page actions" }).click();
  await page.getByRole("menuitem", { name: "Pin to chat" }).click();
  const strip = page.getByRole("region", { name: "Pinned pages" });
  await expect(strip).toBeVisible();
  // The card's page sizes its frame once it runs (360 px until then): below the
  // reader, that shrink can leave too little to scroll and move what shows.
  await expect(card.locator("iframe")).toBeAttached();
  await expect(card.locator(".page-frame__loading")).toHaveCount(0);
  const scroller = page.locator(".chat__scroll");
  // Halfway through what scrolls, not the content: the chat is short, and half its
  // height leaves the reader at the end, which follows the end as the strip goes.
  await scroller.evaluate((el) => (el.scrollTop = (el.scrollHeight - el.clientHeight) / 2));
  expect(await scroller.evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeGreaterThan(200);
  const paragraph = page.locator(".md p", { hasText: "Paragraph 15:" });
  // Late content (the page card, fonts, replies to requests sent on connecting) settles first:
  // measure once the paragraph has stayed put for half a second, not one poll's tick.
  const settled = async () => {
    let last = Number.NaN;
    let still = 0;
    await expect
      .poll(async () => {
        const y = (await paragraph.boundingBox())!.y;
        still = y === last ? still + 1 : 0;
        last = y;
        return still >= 4;
      }, { intervals: [125], timeout: 10_000 })
      .toBe(true);
    return last;
  };
  const before = await settled();
  await strip.getByRole("button", { name: "Unpin Checklist" }).click();
  await expect(strip).toHaveCount(0);
  expect(await settled()).toBeCloseTo(before, 0);
});

test("a link in another chat opens its page full size, bound to the page's own chat", async ({ page }) => {
  await open(page, "#/topic/t4");
  const address = new URL("/?page=2026-10-31-training-log", page.url()).href;
  expect((await fetch(`${MOCK}/say?topic=t4&text=${encodeURIComponent(`Log it: [Today's log](${address})`)}`)).ok).toBe(true);
  await page.getByRole("main").getByRole("link", { name: "Today's log", exact: true }).click();
  const viewer = page.getByRole("dialog", { name: "Training log" });
  const frame = viewer.frameLocator("iframe");
  await expect(frame.getByRole("button", { name: "Log set" })).toBeVisible();
  await frame.getByRole("button", { name: "Log set" }).click();
  await expect(frame.getByRole("status")).toHaveText("Saved");
  await frame.getByRole("button", { name: "Send to coach" }).click();
  const panel = viewer.getByRole("region", { name: "Sent from this page" });
  await expect(panel.locator(".sent-panel__label")).toHaveText("Sent to Training coach");
  await expect(panel.getByLabel("Reply")).toContainText("Here is my answer to", { timeout: 8000 });
  await panel.getByRole("button", { name: "Open chat" }).click();
  await expect(page).toHaveURL(/#\/topic\/t7$/);
  await expect(page.locator(".message--owner", { hasText: "1. Squat 8 × 80 kg" }).locator(".from-page")).toHaveText("from Training log");
});

test("a page link waits through pairing, and a page without a chat keeps its state but cannot send", async ({ page }) => {
  await fetch(`${MOCK}/reset`);
  // As the page at a server's own address sends it on.
  await page.goto("/");
  await page.goto(`/#/at/${new URL(page.url()).host}/view/2026-10-31-stretches`);
  await page.getByLabel("Pairing code").fill("mock-mock-mock-mock-mock");
  await page.getByLabel("Server", { exact: true }).fill(`ws://${new URL(page.url()).host}`);
  await page.getByRole("button", { name: "Pair", exact: true }).last().click();
  const viewer = page.getByRole("main", { name: "Stretches" });
  const frame = viewer.frameLocator(".page-view__frame iframe");
  await frame.getByLabel("Hips, 60 seconds a side").check();
  await expect(frame.getByRole("status")).toHaveText("Saved");
  await frame.getByRole("button", { name: "Done" }).click();
  await expect(frame.getByRole("status")).toHaveText("Not sent: This page was opened from a link without its chat, so it cannot send to an agent");
  await expect(viewer.getByRole("button", { name: "Pin to chat" })).toHaveCount(0);
  await page.goto("/#/tasks");
  await expect(viewer).toHaveCount(0);
  await page.goto("/#/view/2026-10-31-stretches");
  await expect(frame.getByLabel("Hips, 60 seconds a side")).toBeChecked();
});

test("a link in a message opens the page the reply carries, or the one Vendetta's address names", async ({ page }) => {
  await open(page, "#/topic/t7");
  await page.locator(".message", { hasText: "Here is this week's plan" }).getByRole("link", { name: "Training log" }).click();
  const viewer = page.getByRole("dialog", { name: "Training log" });
  await expect(viewer.frameLocator("iframe").getByRole("button", { name: "Log set" })).toBeVisible();
  await viewer.getByRole("button", { name: "Close" }).click();
  // A link to a page this chat never carried opens it by name.
  const address = new URL("/?page=2026-10-31-stretches", page.url()).href;
  expect((await fetch(`${MOCK}/say?topic=t7&text=${encodeURIComponent(`Stretch after: [Stretches](${address})`)}`)).ok).toBe(true);
  await page.getByRole("main").getByRole("link", { name: "Stretches", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Stretches" }).frameLocator("iframe").getByRole("heading", { name: "Cool-down stretches" })).toBeVisible();
  expect(page.context().pages()).toHaveLength(1);
});

test("a form in a page submits to the page's own code and goes nowhere", async ({ page }) => {
  await open(page, "#/topic/t4");
  await postPage(`<!doctype html><title>Form test</title><form id="add" action="https://example.com/"><input id="what"><button>Add</button></form><dialog id="ask" open><form method="dialog"><button value="yes">Yes</button></form></dialog><p id="out"></p>
<script>document.addEventListener("submit", (e) => (document.getElementById("out").textContent = "Added " + document.getElementById("what").value))</script>`);
  const frame = page.locator(".page-card", { hasText: "Form test" }).frameLocator("iframe");
  await frame.locator("#what").fill("milk");
  await frame.locator("#what").press("Enter");
  await expect(frame.locator("#out")).toHaveText("Added milk");
  // A dialog's own form closes it.
  await frame.getByRole("button", { name: "Yes" }).click();
  expect(await frame.locator("#ask").evaluate((dialog) => [(dialog as HTMLDialogElement).open, (dialog as HTMLDialogElement).returnValue])).toEqual([false, "yes"]);
  await frame.locator("#add").evaluate((form) => (form as HTMLFormElement).submit());
  await expect(frame.locator("#out")).toHaveText("Added milk");
});

test("a link tapped in a page, or window.open from a tap, opens in a new tab, and the page stays where it is", async ({ page, context }) => {
  await context.route("https://example.com/**", (route) => route.fulfill({ body: "<title>Example</title>", contentType: "text/html" }));
  await open(page, "#/topic/t4");
  // The height each page frame first shows at, taken as its spinner goes.
  await page.evaluate(() => {
    const first = new WeakMap<Element, number>();
    const watch = new MutationObserver(() => {
      for (const frame of document.querySelectorAll("iframe.page-frame"))
        if (!first.has(frame) && !frame.parentElement?.querySelector(".page-frame__loading")) first.set(frame, frame.getBoundingClientRect().height);
    });
    watch.observe(document.body, { subtree: true, childList: true, attributes: true });
    // Held, or it may be collected before the card comes.
    Object.assign(window, { firstShown: (frame: Element) => first.get(frame), watch });
  });
  await postPage(`<!doctype html><html><head><title>Link test</title></head><body>
<a id="blank" href="https://example.com/a" target="_blank" rel="noopener">New tab</a>
<a id="self" href="https://example.com/b">Same tab</a> <button id="script" onclick="window.open('https://example.com/c')">Script</button> <a id="local" href="other.html">Local</a> <a id="hash" href="#x">Hash</a> <a id="percent" href="#100%">Percent</a>
<svg width="80" height="20"><a id="drawn" href="https://example.com/d" target="_blank"><text y="15">Drawn</text></a></svg>
<p id="x">here</p></body></html>`, "t4", "2026-10-31-link-test.html");
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  const card = page.locator(".page-card", { hasText: "Link test" });
  const frame = card.frameLocator("iframe");
  // The card shows at the page's own height, never at the placeholder's first; a
  // card that shrank under a tap moved the link out from under it.
  await expect(card.locator("iframe")).toBeAttached();
  await expect(card.locator(".page-frame__loading")).toHaveCount(0);
  const shown = await card.locator("iframe").evaluate((f) => [(window as unknown as { firstShown: (f: Element) => number }).firstShown(f), f.getBoundingClientRect().height]);
  expect(shown[0]).toBe(shown[1]);
  for (const [id, path] of [["blank", "/a"], ["self", "/b"], ["script", "/c"], ["drawn", "/d"]]) {
    const opened = context.waitForEvent("page");
    await frame.locator(`#${id}`).click();
    const tab = await opened;
    await expect(tab).toHaveURL(`https://example.com${path}`);
    await tab.close();
  }
  expect(errors).toEqual([]);
  // A link that isn't to the web opens nothing, and none moves the page.
  await expect(frame.locator("#x")).toHaveText("here");
  await frame.locator("#local").click();
  await expect(frame.locator("#x")).toHaveText("here");
  const failed: string[] = [];
  page.on("pageerror", (error) => failed.push(error.message));
  for (const id of ["hash", "percent"]) await frame.locator(`#${id}`).click();
  expect(failed).toEqual([]);
  await expect(frame.locator("#x")).toHaveText("here");
  expect(context.pages()).toHaveLength(1);
});
