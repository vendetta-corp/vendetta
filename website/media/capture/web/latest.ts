// Secrets, forges, and switching a running agent's model: each as a focused desktop still and
// as a still of the web client at phone size. bun media/capture/web/latest.ts [slug-part]
// DRAFT=DIR shoots each once at 1x into DIR and publishes nothing.
import { MAIN, PHONE, type Meta, type OpenOptions, type Page, checkLeaks, down, hook, launch, open, still, up } from "./lib";
const only = process.argv[2];
const draft = process.env.DRAFT;
const web = { surface: "web", frame: "browser" } as const;
const phone = { surface: "web-phone", frame: "phone" } as const;
const TALL: OpenOptions = { ...MAIN, h: 700, crop: { x: 281, y: 0, w: 919, h: 700 } };
// The chat with its panel beside it, without the sidebar.
const PANEL: OpenOptions = { w: 1440, h: 760, scale: 2, crop: { x: 281, y: 0, w: 1159, h: 760 } };
type Take = { slug: string; route: string; view: OpenOptions; meta: Meta; arrange?: (page: Page) => Promise<void> };

// One card: the second theme's page finds the one the first asked for.
const card = async (page: Page) => {
  const answer = page.getByRole("button", { name: "This session" });
  if (!(await answer.count())) await hook("/secret?topic=t1");
  await answer.last().waitFor();
};
const item = async (page: Page) => { await page.getByText("Composer loses the draft when the link drops mid-send").first().click(); await page.getByRole("button", { name: /Send to agent/ }).first().waitFor(); };
const usage = async (page: Page) => {
  await page.getByRole("button", { name: "More", exact: true }).last().click();
  await page.getByText("Usage & Context").first().click();
  await page.getByText("Switch model").first().waitFor();
};

const takes: Take[] = [
  { slug: "secret-request", route: "#/topic/t1", view: TALL, arrange: card, meta: { ...web, alt: "An agent's request for a secret, as a card in its chat: the item and its vault, the agent's reason and the command it will run, and This session, Deny, Once, Project, and Always" } },
  { slug: "secret-request-web", route: "#/topic/t1", view: PHONE, arrange: card, meta: { ...phone, alt: "On a phone, an agent's request for a secret as a card in its chat, with its reason, its command, and the answers This session, Deny, Once, Project, and Always" } },
  { slug: "secrets-settings", route: "#/p/vendetta/secrets", view: TALL, meta: { ...web, alt: "Settings, Secrets: a config change waiting for Confirm, the password manager and its state, and a switch for each vault agents see" } },
  { slug: "secrets-settings-web", route: "#/p/vendetta/secrets", view: PHONE, meta: { ...phone, alt: "Settings, Secrets on a phone: a config change waiting for Confirm, the password manager, and the vaults agents see" } },
  { slug: "forges-issues", route: "#/p/forges/forges", view: TALL, meta: { ...web, alt: "The Issues page: open issues and pull requests from several repositories, each with its project, kind, and age, under filters for project, kind, state, and role" } },
  { slug: "forges-issues-web", route: "#/p/forges/forges", view: PHONE, meta: { ...phone, alt: "The Issues page on a phone: open issues and pull requests from several repositories, with filters above the list" } },
  { slug: "forges-item", route: "#/p/forges/forges", view: TALL, arrange: item, meta: { ...web, alt: "One issue's page: New agent, Send to agent, Copy link, and Open above its description and latest comments" } },
  { slug: "forges-item-web", route: "#/p/forges/forges", view: PHONE, arrange: item, meta: { ...phone, alt: "One issue's page on a phone: New agent, Send to agent, Copy link, and Open above its description" } },
  { slug: "model-effort", route: "#/topic/t1", view: PANEL, meta: { ...web, alt: "A running agent's chat with Usage & Context beside it: the model it is on, and Switch model and Switch effort under it" } },
  { slug: "model-effort-web", route: "#/topic/t1", view: PHONE, arrange: usage, meta: { ...phone, alt: "Usage & Context on a phone: a running agent's model, with Switch model and Switch effort under it" } },
];

const browser = await launch();
const failed: string[] = [];
for (const take of takes) {
  if (only && !take.slug.includes(only)) continue;
  // A fresh world each time: a card asked for in one take would show in the next.
  await up("dev");
  try {
    if (draft) {
      const page = await open(browser, { ...take.view, scale: 1, route: take.route });
      try { if (take.arrange) await take.arrange(page); } catch (error) { failed.push(`${take.slug}: ${String(error).slice(0, 200)}`); }
      await page.waitForTimeout(500);
      await page.screenshot({ path: `${draft}/${take.slug}.png`, ...(take.view.crop ? { clip: { x: take.view.crop.x, y: take.view.crop.y, width: take.view.crop.w, height: take.view.crop.h } } : {}) });
      await page.context().close();
    } else {
      await still(browser, take.slug, take.meta, { ...take.view, route: take.route }, take.arrange);
    }
  } catch (error) {
    failed.push(`${take.slug}: ${String(error).slice(0, 200)}`);
  }
}
await browser.close();
down();
if (failed.length) console.error("failed:\n" + failed.join("\n"));
if (!draft) checkLeaks();
process.exit(failed.length ? 1 : 0);
