// The web stills, dark and light: bun media/capture/web/stills.ts [slug-part]
import { DESKTOP, checkLeaks, down, launch, still, up } from "./lib";
const only = process.argv[2];
const want = (slug: string) => !only || slug.includes(only);
const browser = await launch();
const web = { surface: "web", frame: "browser" } as const;

await up("dev");
if (want("screen-browser")) await still(browser, "screen-browser", { ...web, alt: "Vendetta's web client in a browser: the list of agents by project on the left, a running agent's conversation with its tool calls in the middle, and its plan, model, and context on the right" }, { ...DESKTOP, route: "#/topic/t1" });
if (want("still-overview")) await still(browser, "still-overview", { ...web, alt: "The overview: agents in four lanes, Needs you, Working, Ready, and Ended today, with a question and an approval that can be answered on their cards" }, { ...DESKTOP, route: "#/p/dashboard/overview" });
if (want("still-chat")) await still(browser, "still-chat", { ...web, alt: "A conversation with an agent that reviewed four pull requests and answered with a table of verdicts" }, { ...DESKTOP, route: "#/topic/t4" });
if (want("still-question")) await still(browser, "still-question", { ...web, alt: "An agent's question shown as a card with three options, the first marked Recommended" }, { ...DESKTOP, route: "#/topic/t2" });
if (want("still-approval")) await still(browser, "still-approval", { ...web, alt: "An approval card with the command the agent wants to run, the reason it needs approval, and Allow once and Deny buttons" }, { ...DESKTOP, route: "#/topic/t3" });
if (want("still-schedules")) await still(browser, "still-schedules", { ...web, alt: "Schedules: a nightly audit, a weekly review, and a smoke test that failed this morning and stays paused until it is acknowledged, with its run history" }, { ...DESKTOP, route: "#/schedule/staging-smoke" });
if (want("still-tasks")) await still(browser, "still-tasks", { ...web, alt: "Tasks grouped by project, with due dates, priorities, and a snoozed task" }, { ...DESKTOP, route: "#/tasks" });

if (want("still-settings-people")) {
  await up("friends");
  await still(browser, "still-settings-people", { ...web, alt: "People: Tom and Rui each have their own Vendetta on this computer, with a pairing code, the skills shared with them, and a button to remove them" }, { ...DESKTOP, route: "#/people" });
}
await browser.close();
down();
checkLeaks();
process.exit(0);
