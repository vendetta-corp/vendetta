// Secrets, forges, and switching a running agent's model: each as a focused desktop still and
// as a still of the web client at phone size. bun media/capture/web/latest.ts [slug-part]
// DRAFT=DIR shoots each once at 1x into DIR and publishes nothing.
import { PANEL, PHONE, main, type Meta, type OpenOptions, type Page, beat, checkLeaks, down, launch, still, up } from "./lib";
const only = process.argv[2];
const web = { surface: "web", frame: "browser" } as const;
const phone = { surface: "web-phone", frame: "phone" } as const;
const TALL = main(700);
type Take = { slug: string; route: string; view: OpenOptions; meta: Meta; arrange?: (page: Page) => Promise<void> };

// One card: the second theme's page finds the one the first asked for.
const card = async (page: Page) => {
  const answer = page.getByRole("button", { name: "This session" });
  if (!(await answer.count())) await beat("secret");
  await answer.last().waitFor();
};
const item = async (page: Page) => { await page.getByText("Composer loses the draft when the link drops mid-send").first().click(); await page.getByRole("button", { name: /Send to agent/ }).first().waitFor(); };
const usageTab = async (page: Page) => { await page.getByRole("tab", { name: /^Usage/ }).click(); await page.getByRole("combobox", { name: "Switch model" }).waitFor(); };
const usage = async (page: Page) => {
  await page.getByRole("button", { name: "More", exact: true }).last().click();
  await page.getByText("Usage & context").first().click();
  await page.getByRole("combobox", { name: "Switch model" }).waitFor();
};

const takes: Take[] = [
  { slug: "secret-request", route: "#/topic/t1", view: TALL, arrange: card, meta: { ...web, alt: "An agent's request for a secret, as a card in its chat: the item and its vault, the agent's reason and the command it will run, and This session, Deny, Once, Project, and Always" } },
  { slug: "secret-request-web", route: "#/topic/t1", view: PHONE, arrange: card, meta: { ...phone, alt: "On a phone, an agent's request for a secret as a card in its chat, with its reason, its command, and the answers This session, Deny, Once, Project, and Always" } },
  { slug: "forges-issues", route: "#/p/forges/forges", view: TALL, meta: { ...web, alt: "The Issues page: open issues and pull requests from several repositories, each with its project, kind, and age, under filters for project, kind, state, and role" } },
  { slug: "forges-issues-web", route: "#/p/forges/forges", view: PHONE, meta: { ...phone, alt: "The Issues page on a phone: open issues and pull requests from several repositories, with filters above the list" } },
  { slug: "forges-item", route: "#/p/forges/forges", view: TALL, arrange: item, meta: { ...web, alt: "One issue's page: New agent, Send to agent, Copy link, and Open above its description and latest comments" } },
  { slug: "forges-item-web", route: "#/p/forges/forges", view: PHONE, arrange: item, meta: { ...phone, alt: "One issue's page on a phone: New agent, Send to agent, Copy link, and Open above its description" } },
  { slug: "model-effort", route: "#/topic/t1", view: PANEL, arrange: usageTab, meta: { ...web, alt: "A running agent's chat with its Usage tab beside it: its model and its effort, each a menu that switches it, over its context and the plan's limits" } },
  { slug: "model-effort-web", route: "#/topic/t1", view: PHONE, arrange: usage, meta: { ...phone, alt: "Usage & context on a phone: a running agent's model and effort, each a menu that switches it" } },
];

const browser = await launch();
const failed: string[] = [];
for (const take of takes) {
  if (only && !take.slug.includes(only)) continue;
  // A fresh world each time: a card asked for in one take would show in the next.
  await up("dev");
  try {
    await still(browser, take.slug, take.meta, { ...take.view, route: take.route }, take.arrange);
  } catch (error) {
    failed.push(`${take.slug}: ${String(error).slice(0, 200)}`);
  }
}
await browser.close();
down();
if (failed.length) console.error("failed:\n" + failed.join("\n"));
checkLeaks();
process.exit(failed.length ? 1 : 0);
