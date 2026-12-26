// The web stills, dark and light: bun media/capture/web/stills.ts [slug-part]
// DRAFT=DIR shoots each once at 1x into DIR and publishes nothing, as in every script here.
import { DESKTOP, LANES, MAIN, PHONE, SMALL, main, type Meta, type OpenOptions, checkLeaks, down, launch, still, up } from "./lib";
const only = process.argv[2];
const want = (slug: string) => !only || slug.includes(only);
const browser = await launch();
const web = { surface: "web", frame: "browser" } as const;
const FULL = DESKTOP;
/**
 * Each still twice: focused, so its text reads at the width the site shows it, and the full window.
 * Where a page shows the focused one it has the slug and the window is SLUG-full; otherwise the
 * window keeps the slug and the focused one is SLUG-focus.
 */
async function both(slug: string, alt: string, route: string, focus: OpenOptions, focusedIsMain: boolean, windowAlt = alt) {
  if (!want(slug)) return;
  const meta: Meta = { ...web, alt };
  await still(browser, focusedIsMain ? slug : `${slug}-focus`, meta, { ...focus, route });
  await still(browser, focusedIsMain ? `${slug}-full` : slug, { ...web, alt: windowAlt }, { ...FULL, route });
}
await up("dev");
await both("screen-browser", "Vendetta's web client in a browser: the list of agents by what they need on the left, a running agent's conversation beside it, with the step it is on and a queued message above the message box", "#/topic/t1", SMALL, true,
  "Vendetta's web client in a browser: its screens at the far left, the agents by what they need beside them, a running agent's conversation in the middle, and the diff of its change on the right");
await both("still-overview", "The overview: agents in four lanes, Needs you, Working, Ready, and Ended today, with a question and an approval that can be answered on their cards", "#/p/dashboard/overview", LANES, true);
await both("still-chat", "A conversation with an agent that reviewed four pull requests and answered with a table of verdicts", "#/topic/t4", MAIN, false);
await both("still-question", "An agent's question shown as a card with three options, the first marked Recommended", "#/topic/t2", main(680), false);
await both("still-approval", "An approval card with the command the agent wants to run, the reason it needs approval, and Allow once and Deny buttons", "#/topic/t3", MAIN, false);
await both("still-schedules", "Schedules: a nightly audit, a weekly review, and a smoke test that failed this morning and stays paused until the owner checks it", "#/schedule/staging-smoke", MAIN, false,
  "Schedules: a nightly audit, a weekly review, and a smoke test that failed this morning and stays paused until the owner checks it, with its run history");
await both("still-tasks", "Tasks grouped by project, with due dates and priorities", "#/tasks", MAIN, false);

// For the use case films: one view each of the other worlds, dark only.
const phone = { surface: "web-phone", frame: "phone" } as const;
const PHONE_STILL = { ...PHONE, route: "" };
const extra: [string, string, Meta, OpenOptions, string, ((page: any) => Promise<void>)?][] = [
  ["friends-chat-web", "friends", { ...phone, alt: "A shared chat in the web client on a phone: Dessi, Tom, and Rui each ask the same agent for changes to a hiking route, each message under its sender's name, and the agent answers them by name" }, PHONE_STILL, "#/topic/tm1"],
  ["family-chat-web", "family", { ...phone, alt: "The shopping list chat on a phone: the list pinned at the top, Ani's voice note with its transcript asking for olive oil and lemons, and the agent's reply with the list as a page" }, PHONE_STILL, "#/topic/gr1", async (page) => { await page.getByText("out of olive oil").first().scrollIntoViewIfNeeded(); }],
  ["company-pricing-web", "company", { ...phone, alt: "The growth lead's chat on a phone: it compared three ways to price the team plan and answered with a page of the options" }, PHONE_STILL, "#/topic/growth"],
  ["company-overview", "company", { ...web, alt: "The overview of a company's agents: a chief of staff, three leads, and their members in lanes by what they need, one of them asking a question" }, LANES, "#/p/dashboard/overview", async (page) => { await page.getByText("Show muted", { exact: true }).click(); }],
];
let world = "";
for (const [slug, of, meta, view, route, arrange] of extra) {
  if (!want(slug)) continue;
  if (world !== of) await up((world = of));
  await still(browser, slug, meta, { ...view, route }, arrange, ["dark"]);
}
await browser.close();
down();
checkLeaks();
process.exit(0);
