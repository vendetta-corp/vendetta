// The web stills, dark and light: bun media/capture/web/stills.ts [slug-part]
import { DESKTOP, MAIN, SMALL, type Meta, type OpenOptions, checkLeaks, down, launch, still, up } from "./lib";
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
async function both(slug: string, alt: string, route: string, focus: OpenOptions, focusedIsMain: boolean) {
  if (!want(slug)) return;
  const meta: Meta = { ...web, alt };
  await still(browser, focusedIsMain ? slug : `${slug}-focus`, meta, { ...focus, route });
  await still(browser, focusedIsMain ? `${slug}-full` : slug, meta, { ...FULL, route });
}
const LANES = MAIN;

await up("dev");
await both("screen-browser", "Vendetta's web client in a browser: the list of agents by project on the left, a running agent's conversation with its tool calls in the middle, and its plan, model, and context on the right", "#/topic/t1", SMALL, true);
await both("still-overview", "The overview: agents in four lanes, Needs you, Working, Ready, and Ended today, with a question and an approval that can be answered on their cards", "#/p/dashboard/overview", LANES, true);
await both("still-chat", "A conversation with an agent that reviewed four pull requests and answered with a table of verdicts", "#/topic/t4", MAIN, false);
await both("still-question", "An agent's question shown as a card with three options, the first marked Recommended", "#/topic/t2", MAIN, false);
await both("still-approval", "An approval card with the command the agent wants to run, the reason it needs approval, and Allow once and Deny buttons", "#/topic/t3", MAIN, false);
await both("still-schedules", "Schedules: a nightly audit, a weekly review, and a smoke test that failed this morning and stays paused until it is acknowledged, with its run history", "#/schedule/staging-smoke", MAIN, false);
await both("still-tasks", "Tasks grouped by project, with due dates, priorities, and a snoozed task", "#/tasks", MAIN, false);

if (want("still-settings-people")) {
  await up("friends");
  await both("still-settings-people", "People: Tom and Rui each have their own Vendetta on this computer, with a pairing code, the skills shared with them, and a button to remove them", "#/people", MAIN, false);
}
await browser.close();
down();
checkLeaks();
process.exit(0);
