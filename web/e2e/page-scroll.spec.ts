// A page's own code scrolls the page and never the chat around it; the owner's press on the page moves both.
import { type Frame, type Page, expect } from "@playwright/test";
import { MOCK, chatAtRest, open, test } from "./helpers";
import { postPage } from "./postPage";

/** A page longer than its card, what it brings into view far down it. */
const SCROLL_TEST = `<!doctype html><html><head><title>Scroll test</title><style>body{margin:0}</style></head><body>
<a id="link" href="#low">Down</a> <a id="byname" href="#part">Part</a> <a id="percent" href="#100%">All of it</a> <button id="press">Bring it up</button> <button id="late">Later</button> <button id="glide">Glide</button> <button id="down" onmousedown="low.scrollIntoView()">Held</button>
<div style="height:1200px"></div>
<a name="part"></a><b id="100%"></b><h2 id="low" tabindex="-1">Low words</h2><svg id="svg" tabindex="0" width="20" height="20"></svg>
<form id="form"><label id="label">Name <input id="must" required></label></form>
<button id="opener" popovertarget="pop">Open</button><div id="pop" popover style="inset:auto;position:absolute;top:1400px"><input id="popped" autofocus></div>
<dialog id="dialog" style="position:absolute;top:1300px"><button hidden>No</button><button id="ok">OK</button></dialog>
<iframe id="nested" srcdoc="<button id='up' onclick='deep.scrollIntoView()'>Up</button><button id='twice' onclick='document.title = &quot;&quot;; for (const [at, name] of [[900, &quot;once&quot;], [1800, &quot;twice&quot;]]) setTimeout(() => { deep.scrollIntoView(); document.title = name }, at)'>Twice</button><div style='height:400px'></div><b id='deep'>Deep</b><script>onmessage=()=>document.getElementById('deep').scrollIntoView()</script>"></iframe>
<div style="height:900px"></div>
<script>
const low = document.getElementById("low");
document.getElementById("press").onclick = () => low.scrollIntoView();
document.getElementById("glide").onclick = () => low.scrollIntoView({ behavior: "smooth" });
addEventListener("keydown", (e) => e.key === "u" && document.getElementById("link").scrollIntoView({ behavior: "smooth", block: "end" }));
document.getElementById("late").onclick = () => setTimeout(() => { low.scrollIntoView(); document.title = "done"; }, 1100);
</script></body></html>`;

/** The page in a chat of long messages, and the ways to look at both. */
async function scrollTest(page: Page, html = SCROLL_TEST) {
  await open(page, "#/topic/t4");
  await postPage(html, "t4", "2026-10-31-scroll-test.html");
  const say = (n: number) => Promise.all(Array.from({ length: n }, () => fetch(`${MOCK}/live`, { method: "POST", body: JSON.stringify({ message: { topic: "t4", text: "Words to read. ".repeat(120) } }) })));
  await say(6);
  const card = page.locator(".page-card", { hasText: "Scroll test" });
  await expect(card.locator(".page-frame__loading")).toHaveCount(0);
  await chatAtRest(page);
  const inside = (await (await card.locator("iframe").elementHandle())!.contentFrame())!;
  const box = page.locator(".chat__scroll");
  // As drawn: a jump is put back before the frame it comes in.
  const place = () => box.evaluate((el) => new Promise<number>((done) => requestAnimationFrame(() => done(el.scrollTop))));
  const fromEnd = () => box.evaluate((el) => new Promise<number>((done) => requestAnimationFrame(() => done(el.scrollHeight - el.scrollTop - el.clientHeight))));
  /** The frames drawn in which a jump, its word and its way back come. */
  const drawn = () => page.evaluate(() => new Promise<void>((done) => {
    let left = 8;
    const next = () => (left-- ? requestAnimationFrame(next) : done());
    next();
  }));
  /** The top of the page's frame shows at the chat's foot, the rest of it below. */
  const rest = async () => {
    await inside.evaluate(() => {
      (document.activeElement as HTMLElement | null)?.blur();
      scrollTo(0, 0);
    });
    const off = () => card.locator("iframe").evaluate((frame) => frame.getBoundingClientRect().top - frame.closest(".chat__scroll")!.getBoundingClientRect().bottom + 160);
    await expect(async () => {
      await box.evaluate((el, by) => (el.scrollTop += by), await off());
      await drawn();
      expect(Math.abs(await off())).toBeLessThan(2);
    }).toPass();
    return place();
  };
  return { card, inside, box, place, fromEnd, drawn, rest, say };
}

test("a page's own script scrolls the page and leaves the chat where it is", async ({ page }) => {
  const { inside, place, drawn, rest } = await scrollTest(page);
  const scripts: [string, string][] = [
    ["scrollIntoView", "low.scrollIntoView()"],
    ["a smooth scrollIntoView", "low.scrollIntoView({ behavior: 'smooth' })"],
    ["scrollIntoViewIfNeeded", "low.scrollIntoViewIfNeeded()"],
    ["focus", "low.focus()"],
    ["an SVG's focus", "document.getElementById('svg').focus()"],
    ["a script's click on a link", "document.getElementById('link').click()"],
    ["a script's click on a label", "document.getElementById('label').click()"],
    ["a script's own click on a label", "document.getElementById('label').dispatchEvent(new MouseEvent('click', { bubbles: true }))"],
    ["a changed hash", "location.hash = 'low'"],
    ["a hash of a link's name", "location.hash = 'part'"],
    ["an invalid form", "document.getElementById('form').reportValidity()"],
    ["an invalid submit", "document.getElementById('form').requestSubmit()"],
    ["a word found", "find('Low words', false, false, true)"],
    ["a dialog", "document.getElementById('dialog').show()"],
    ["a popover", "document.getElementById('pop').togglePopover()"],
  ];
  for (const [name, script] of scripts) {
    const before = await rest();
    await inside.evaluate(script);
    await expect.poll(() => inside.evaluate(() => scrollY), name).toBeGreaterThan(700);
    await drawn();
    expect(await place(), name).toBe(before);
  }
  // What opened has its own first control focused, as anywhere.
  expect(await inside.evaluate(() => document.activeElement?.id)).toBe("popped");
  await inside.evaluate(() => {
    (document.getElementById("pop") as HTMLElement).hidePopover();
    document.querySelector("dialog")!.close();
  });
  for (const how of ["click()", "dispatchEvent(new MouseEvent('click', { bubbles: true }))"]) {
    const stood = await rest();
    await inside.evaluate(`document.getElementById("opener").${how}`);
    await expect.poll(() => inside.evaluate(() => scrollY), how).toBeGreaterThan(700);
    await drawn();
    expect(await place(), how).toBe(stood);
    expect(await inside.evaluate(() => document.activeElement?.id)).toBe("popped");
    await inside.evaluate(() => document.getElementById("pop")!.hidePopover());
  }
  // A frame the page writes itself is the page's code too.
  const before = await rest();
  await inside.evaluate(() => (document.getElementById("nested") as HTMLIFrameElement).contentWindow!.postMessage("up", "*"));
  await expect.poll(() => inside.evaluate(() => scrollY)).toBeGreaterThan(700);
  await drawn();
  expect(await place()).toBe(before);
});

test("a chat at its end stays there as a page jumps, also while a message arrives", async ({ page }) => {
  const { inside, fromEnd, drawn, say, card } = await scrollTest(page);
  await inside.evaluate("location.hash = 'low'");
  await drawn();
  expect(await fromEnd()).toBeLessThan(2);
  await Promise.all([say(1), inside.evaluate("location.hash = 'link'"), say(1), inside.evaluate("low.scrollIntoView()")]);
  await expect.poll(fromEnd).toBeLessThan(2);
  // It still follows.
  const messages = page.locator(".message", { hasText: "Words to read." });
  const count = await messages.count();
  await say(1);
  await expect(messages).toHaveCount(count + 1);
  await expect.poll(fromEnd).toBeLessThan(2);
  await expect(card).toHaveCount(1);
});

/** The page says all the time that it may move the chat, and moves nothing. */
const busy = (inside: Frame) =>
  inside.evaluate(() => {
    const low = document.getElementById("low")!;
    low.scrollIntoView({ behavior: "instant" });
    setInterval(() => low.click(), 30);
  });

/** The page jumps from its top to far down it, over and over. */
const jumping = (inside: Frame) => inside.evaluate("setInterval(() => { scrollTo(0, 0); low.scrollIntoView(); }, 250)");

test("a page that jumps on a timer never moves the chat, at rest or after the owner's wheel or click", async ({ page }) => {
  const { inside, box, place, rest, drawn } = await scrollTest(page);
  const stood = await rest();
  await jumping(inside);
  /** The chat stands at `at` a moment after each of a few jumps. */
  const stays = async (at: number, why: string) => {
    for (let i = 0; i < 4; i++) {
      const jumped = inside.evaluate(() => new Promise<void>((done) => addEventListener("scroll", () => done(), { once: true })));
      await jumped;
      await drawn();
      expect(Math.abs((await place()) - at), why).toBeLessThan(2);
    }
  };
  await stays(stood, "at rest");
  // A click in the chat is no scroll of the owner's.
  await box.click({ position: { x: 8, y: 40 } });
  await stays(stood, "clicked");
  await box.hover({ position: { x: 40, y: 40 } });
  // One that comes in the same frame as a jump goes back with it.
  await expect(async () => {
    await page.mouse.wheel(0, -100);
    await expect.poll(place, { timeout: 500 }).toBeLessThan(stood - 50);
  }).toPass();
  // sleep-ok: the owner's scrolling counts a moment longer than it lasts
  await page.waitForTimeout(400);
  expect(await place()).toBeGreaterThan(stood - 200);
  await stays(await place(), "wheeled");
});

test("the app's own glide arrives though a page jumps in the middle of it", async ({ page }) => {
  const { inside, box, place, fromEnd, rest, drawn } = await scrollTest(page);
  for (const wait of [0, 80, 160, 240]) {
    await rest();
    await box.evaluate((el) => el.scrollTo({ top: 0, behavior: "instant" }));
    await drawn();
    await page.getByRole("button", { name: "Jump to latest" }).click();
    // sleep-ok: the page jumps this long into the glide
    await page.waitForTimeout(wait);
    await inside.evaluate("low.scrollIntoView()");
    await expect.poll(fromEnd, `${wait} ms in`).toBeLessThan(2);
    await drawn();
    expect(await fromEnd(), `${wait} ms in`).toBeLessThan(2);
  }
  // The owner's key in the middle of it goes where it goes, whatever the page says.
  for (const key of ["Home", "PageUp"]) {
    await rest();
    await box.evaluate((el) => el.scrollTo({ top: 0, behavior: "instant" }));
    await drawn();
    await page.getByRole("button", { name: "Jump to latest" }).click();
    await expect.poll(place, key).toBeGreaterThan(20);
    await box.press(key);
    await inside.evaluate("low.click()");
    // sleep-ok: the glide would have arrived by now
    await page.waitForTimeout(700);
    await inside.evaluate("low.click()");
    await drawn();
    expect(await place(), key).toBeLessThan(800);
    expect(await fromEnd(), key).toBeGreaterThan(300);
  }
  // One pressed elsewhere on the screen leaves the glide alone.
  await rest();
  await box.evaluate((el) => el.scrollTo({ top: 0, behavior: "instant" }));
  await drawn();
  await page.getByRole("button", { name: "Jump to latest" }).click();
  await expect.poll(place).toBeGreaterThan(20);
  await page.evaluate(() => {
    const aside = document.body.appendChild(document.createElement("button"));
    aside.focus({ preventScroll: true });
  });
  await page.keyboard.press("ArrowUp");
  await inside.evaluate("var words = setInterval(() => low.click(), 30)");
  await expect.poll(fromEnd, "a key elsewhere").toBeLessThan(2);
  await inside.evaluate("clearInterval(words)");
  // Where nothing was to glide, the next jump is put back as any.
  const stood = await rest();
  expect(stood).toBeGreaterThan(0);
  await inside.evaluate("low.scrollIntoView()");
  await drawn();
  expect(await place()).toBe(stood);
});

test("the owner drags the chat's scrollbar past a page that keeps asking to move it", async ({ page, playwright, launchOptions, contextOptions, baseURL, viewport, storageState }) => {
  // Its own browser: by default a test's hides scrollbars. A Mac's lie over the page, and have a width only as styled here.
  const browser = await playwright.chromium.launch({ ...launchOptions, ignoreDefaultArgs: ["--hide-scrollbars"] });
  try {
    await page.close();
    const own = await (await browser.newContext({ ...contextOptions, baseURL, viewport, storageState })).newPage();
    const { inside, box, place, rest, drawn } = await scrollTest(own);
    if (process.platform === "darwin") await own.addStyleTag({ content: ".chat__scroll { scrollbar-width: auto; scrollbar-color: auto } .chat__scroll::-webkit-scrollbar { width: 12px } .chat__scroll::-webkit-scrollbar-thumb { background: gray }" });
    const stood = await rest();
    await busy(inside);
    await drawn();
    const bar = await box.evaluate((el: HTMLElement) => {
      const { left, top } = el.getBoundingClientRect();
      const wide = el.offsetWidth - el.clientWidth;
      return { wide, x: left + el.clientWidth + wide / 2, y: top + ((el.scrollTop + el.clientHeight / 2) / el.scrollHeight) * el.clientHeight };
    });
    expect(bar.wide).toBeGreaterThan(4);
    await own.mouse.move(bar.x, bar.y);
    await own.mouse.down();
    await own.mouse.move(bar.x, bar.y - 60, { steps: 6 });
    await expect.poll(place).toBeLessThan(stood - 200);
    const there = await place();
    await own.mouse.up();
    await drawn();
    expect(Math.abs((await place()) - there)).toBeLessThan(2);
  } finally {
    await browser.close();
  }
});

test("the owner scrolls the chat past a page that keeps asking to move it", async ({ page }) => {
  const { inside, box, place, fromEnd, rest, drawn } = await scrollTest(page);
  await rest();
  await busy(inside);
  await drawn();
  const stood = await place();
  await box.hover({ position: { x: 40, y: 40 } });
  for (let i = 0; i < 4; i++) await page.mouse.wheel(0, -100);
  await expect.poll(place).toBeLessThan(stood - 300);
  const there = await place();
  await drawn();
  expect(Math.abs((await place()) - there)).toBeLessThan(120);

  // By key, by Tab to what is out of sight, and by the app's own button.
  // sleep-ok: right after the owner scrolls nothing is put back, so each step waits that out and stands on its own
  const lapse = () => page.waitForTimeout(400);
  const at = async (top: number) => {
    await lapse();
    await box.evaluate((el, to) => el.scrollTo({ top: to, behavior: "instant" }), top);
    await box.focus();
    await lapse();
  };
  await at(stood);
  await box.press("Home");
  await expect.poll(place, "Home").toBeLessThan(2);
  await lapse();
  await box.press("End");
  await expect.poll(fromEnd, "End").toBeLessThan(2);
  await lapse();
  await box.press("PageUp");
  await expect.poll(fromEnd, "Page Up").toBeGreaterThan(300);
  await lapse();
  await page.getByRole("button", { name: "Jump to latest" }).click();
  await expect.poll(fromEnd, "Jump to latest").toBeLessThan(2);
  // From a control far above, Tab brings the next one there into sight.
  await lapse();
  await box.evaluate((el) => el.querySelector<HTMLElement>("a, button")!.focus({ preventScroll: true }));
  await page.keyboard.press("Tab");
  const inSight = () =>
    box.evaluate((el) => {
      const [on, chat] = [document.activeElement!.getBoundingClientRect(), el.getBoundingClientRect()];
      return el.contains(document.activeElement) && on.bottom > chat.top && on.top < chat.bottom;
    });
  await expect.poll(inSight, "Tab").toBe(true);
  // In a field Page Up scrolls the chat all the same.
  await at(stood);
  await box.evaluate((el) => {
    const field = document.createElement("input");
    field.style.cssText = `position:absolute;top:${el.scrollTop + 40}px`;
    el.append(field);
    field.focus({ preventScroll: true });
  });
  await page.keyboard.press("PageUp");
  await expect.poll(place, "Page Up in a field").toBeLessThan(stood - 300);
});

test("two pages in one chat jump at once and the chat stays", async ({ page }) => {
  const { card, inside, place, rest, drawn } = await scrollTest(page);
  await postPage(SCROLL_TEST.replace("Scroll test", "Second page"), "t4", "2026-10-31-second-page.html");
  const other = page.locator(".page-card", { hasText: "Second page" });
  await expect(other.locator(".page-frame__loading")).toHaveCount(0);
  const second = (await (await other.locator("iframe").elementHandle())!.contentFrame())!;
  const stood = await rest();
  await Promise.all([inside.evaluate("low.scrollIntoView()"), second.evaluate("low.scrollIntoView()")]);
  await drawn();
  expect(await place()).toBe(stood);
  await busy(second);
  await inside.evaluate("scrollTo(0, 0); low.scrollIntoView()");
  await drawn();
  expect(await place()).toBe(stood);
  // The owner's press in one works, whatever the other says.
  for (const id of ["link", "press"]) {
    const before = await rest();
    await card.frameLocator("iframe").locator(`#${id}`).click();
    await expect.poll(place, id).toBeGreaterThan(before + 100);
    await drawn();
    expect(await place(), id).toBeGreaterThan(before + 100);
  }
  // The other's own jump does not ride on the glide a press began, the first time or later.
  await second.evaluate(() => scrollTo(0, 0));
  for (const time of ["first", "second", "third"]) {
    const before = await rest();
    await card.frameLocator("iframe").locator("#glide").click();
    await expect.poll(place, time).toBeGreaterThan(before + 60);
    await second.evaluate("scrollTo(0, 0); low.scrollIntoView()");
    // sleep-ok: the glide would be over, and the press with it
    await page.waitForTimeout(1200);
    expect(await place(), time).toBeLessThan(before + 1000);
  }
  // Also one that takes the chat back while the press before still glides.
  const top = await rest();
  await card.frameLocator("iframe").locator("#glide").click();
  await expect.poll(place).toBeGreaterThan(top + 150);
  await page.keyboard.press("u");
  await expect.poll(place, "back up").toBeLessThan(top + 100);
});

test("a chat close to its end stays as close when a page jumps, and a smooth jump does not ride on the owner's wheel", async ({ page }) => {
  const { inside, box, place, fromEnd, drawn } = await scrollTest(page);
  await box.evaluate((el) => el.scrollTo({ top: el.scrollHeight - el.clientHeight - 60, behavior: "instant" }));
  await drawn();
  await inside.evaluate("low.scrollIntoView()");
  await drawn();
  expect(Math.abs((await fromEnd()) - 60)).toBeLessThan(2);
  const stood = await place();
  await box.hover({ position: { x: 40, y: 40 } });
  await page.mouse.wheel(0, 20);
  await inside.evaluate("scrollTo(0, 0); void low.scrollIntoView({ behavior: 'smooth' })");
  // sleep-ok: nothing carries the chat on for as long as the page's glide lasts
  await page.waitForTimeout(1200);
  expect(Math.abs((await place()) - stood)).toBeLessThan(150);
});

test("the owner's press on a page, a #id link or a button, brings what it opens to them, and a second later the page is on its own", async ({ page }) => {
  const { card, inside, place, rest, drawn } = await scrollTest(page);
  const frame = card.frameLocator("iframe");
  for (const id of ["link", "press", "down", "byname", "percent"]) {
    const stood = await rest();
    await frame.locator(`#${id}`).click();
    await expect.poll(place, id).toBeGreaterThan(stood + 100);
    expect(await inside.evaluate(() => Math.abs(document.getElementById("low")!.getBoundingClientRect().top)), id).toBeLessThan(30);
  }
  // What the page's code did before a press takes nothing from it.
  const asked = await rest();
  // sleep-ok: the last press lets the page scroll for a second
  await page.waitForTimeout(1100);
  await inside.evaluate("low.focus()");
  await drawn();
  expect(await place()).toBe(asked);
  await inside.evaluate(() => scrollTo(0, 0));
  // sleep-ok: the page's own scroll is over, what it called still counted
  await page.waitForTimeout(500);
  await frame.locator("#link").click();
  await expect.poll(place, "after the page's own focus").toBeGreaterThan(asked + 100);
  await drawn();
  expect(await place(), "after the page's own focus").toBeGreaterThan(asked + 100);
  // In a frame of the page's own too.
  const before = await rest();
  await inside.evaluate(() => scrollTo({ top: document.getElementById("nested")!.offsetTop, behavior: "instant" }));
  await frame.frameLocator("#nested").locator("#up").click();
  await expect.poll(place, "in a frame").not.toBe(before);
  // There too, only for a second after the press.
  const nested = page.frames().find((at) => at.parentFrame() === inside)!;
  await expect(async () => {
    await rest();
    await inside.evaluate(() => scrollTo({ top: document.getElementById("nested")!.offsetTop, behavior: "instant" }));
    await frame.frameLocator("#nested").locator("#twice").click();
    const title = () => nested.evaluate(() => document.title);
    await expect.poll(title, { intervals: [50] }).not.toBe("");
    const again = await rest();
    expect(await title(), "back before the second").toBe("once");
    await expect.poll(title).toBe("twice");
    await drawn();
    expect(await place(), "a second after a press in a frame").toBe(again);
  }).toPass();
  await rest();
  await frame.locator("#late").click();
  const stood = await place();
  await expect.poll(() => inside.evaluate(() => document.title)).toBe("done");
  await drawn();
  expect(await place()).toBe(stood);
});
