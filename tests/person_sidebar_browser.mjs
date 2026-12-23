// The real web client, as a person's browser runs it from their app endpoint, for
// tests/person_sidebar.py. One browser profile across calls, so what the page keeps
// (IndexedDB, localStorage) carries from one step to the next as it does on a device.
//   node tests/person_sidebar_browser.mjs URL TOKEN PROFILE start SECTION PROMPT
//     "+" on the section labelled SECTION, and in New chat if it opens the first message PROMPT
//     and Start: prints {topic, dialog}, topic null when no chat opened within 90 s
//   node tests/person_sidebar_browser.mjs URL TOKEN PROFILE read SHOT
//     the rendered sidebar, saved to SHOT: prints {master, sections: [{label, rows}]}
import { chromium } from "../web/node_modules/playwright-core/index.mjs";

const [url, token, profile, action, ...rest] = process.argv.slice(2);
const LINK_MS = Number(process.env.VENDETTA_TEST_LINK_MS) || 60_000;

const context = await chromium.launchPersistentContext(profile, {
  executablePath: process.env.CHROME ?? "/usr/bin/google-chrome-stable",
  headless: true,
  viewport: { width: 1400, height: 1000 },
  colorScheme: "dark",
  // No session bus: Chrome would move itself out of tests/slot's slice.
  env: { ...process.env, DBUS_SESSION_BUS_ADDRESS: "disabled:" },
});
try {
  const page = context.pages()[0] ?? (await context.newPage());
  // The start's request and reply, for the test's log.
  const frames = [];
  page.on("websocket", (ws) => {
    const keep = (dir) => ({ payload }) => {
      const text = String(payload);
      if (/"agents(_result)?"|"error"/.test(text) && text.length < 4000) frames.push(`${dir} ${text}`);
    };
    ws.on("framesent", keep(">"));
    ws.on("framereceived", keep("<"));
  });
  await page.goto(url);
  const server = url.replace(/^http/, "ws").replace(/\/?$/, "/v1");
  await page.evaluate(([server, token]) => {
    localStorage.setItem("vendetta.credentials", JSON.stringify({ server, token }));
    localStorage.setItem("vendetta.simple", "false");
  }, [server, token]);
  await page.reload();
  await page.locator('[data-link="online"]').first().waitFor({ state: "attached", timeout: LINK_MS });
  const sidebar = page.locator("nav.sidebar");
  await sidebar.locator("section.group").first().waitFor({ timeout: LINK_MS });
  if (action === "start") {
    const [label, prompt] = rest;
    const section = sidebar.locator(`section.group[aria-label="${label}"]`);
    await section.getByRole("button", { name: /^Start an agent in / }).click();
    // A project of one's own opens New chat; a shared one starts at its sharer's at once, and its
    // chat opens once Vendetta replies. The test reads the new chat from the endpoint either way.
    const screen = page.getByRole("dialog", { name: "New chat" });
    const opened = await screen.waitFor({ timeout: 10_000 }).then(() => true, () => false);
    if (opened) {
      await screen.getByRole("textbox", { name: "First message" }).fill(prompt);
      await screen.getByRole("button", { name: /^Start in / }).click();
      await screen.waitFor({ state: "hidden", timeout: 60_000 });
    }
    // Until its reply opens the chat, the page stays.
    await page.waitForFunction(() => /#\/topic\//.test(location.hash), null, { timeout: 90_000 }).catch(() => {});
    const shown = page.url().match(/#\/topic\/([^/?]+)/);
    console.log(JSON.stringify({ topic: shown ? decodeURIComponent(shown[1]) : null, dialog: opened, frames }));
  } else if (action === "read") {
    // What is drawn now: the test reads again until it settles.
    const drawn = await sidebar.evaluate((nav) => {
      const row = (a) => ({ topic: decodeURIComponent(a.getAttribute("href").slice("#/topic/".length)), text: a.innerText.replace(/\s+/g, " ").trim() });
      const rows = [...nav.querySelectorAll('a[href^="#/topic/"]')];
      return {
        master: rows.filter((a) => !a.closest("section.group") && !a.closest(".hit")).map(row),
        sections: [...nav.querySelectorAll("section.group")].map((s) => ({
          label: s.getAttribute("aria-label"),
          rows: [...s.querySelectorAll('a[href^="#/topic/"]')].map(row),
        })),
      };
    });
    await sidebar.screenshot({ path: rest[0] });
    console.log(JSON.stringify(drawn));
  } else {
    throw new Error(`unknown action ${action}`);
  }
} catch (error) {
  // What the page showed, for the test's log.
  const page = context.pages()[0];
  if (page) {
    await page.screenshot({ path: `${profile}-failed.png` }).catch(() => {});
    const said = await page.evaluate(() => [...document.querySelectorAll('[role="alert"], [role="status"], .toast, dialog[open]')]
      .map((el) => el.innerText.replace(/\s+/g, " ").trim()).filter(Boolean)).catch(() => []);
    console.error(`page at ${page.url()} said: ${JSON.stringify(said)}; screenshot ${profile}-failed.png`);
  }
  throw error;
} finally {
  await context.close();
}
