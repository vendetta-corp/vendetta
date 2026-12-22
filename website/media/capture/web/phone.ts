// The web client at phone size, as stills: the phone take of each desktop capture that has
// no clip or native capture at that size. bun media/capture/web/phone.ts [slug-part]
// DRAFT=DIR shoots each once at 1x into DIR and publishes nothing.
import { PHONE, type Page, beat, checkLeaks, down, launch, still, up } from "./lib";
const only = process.argv[2];
const phone = { surface: "web-phone", frame: "phone" } as const;
type Take = { slug: string; world: string; route: string; alt: string; arrange?: (page: Page) => Promise<void> };

const takes: Take[] = [
  {
    slug: "still-overview-web", world: "dev", route: "#/p/dashboard/overview",
    alt: "The overview on a phone, on its Working tab: four agents from three providers, each with the command it is running and how far it is through its plan",
    arrange: async (page) => { await page.getByRole("tab", { name: /Working/ }).or(page.getByRole("button", { name: /Working/ })).first().click(); },
  },
  {
    slug: "overview-answer-web", world: "dev", route: "#/p/dashboard/overview",
    alt: "The overview on a phone, on its Needs you tab: an approval and a question, each answered with the buttons on its card",
  },
  {
    slug: "queue-web", world: "dev", route: "#/topic/t1",
    alt: "An agent's plan and queue on a phone: three messages wait for the end of its turn, each with Edit and Remove, under what it has done and what it does now",
    arrange: async (page) => { await page.locator("button.strip").click(); await page.getByRole("region", { name: "Queued" }).waitFor(); },
  },
  {
    slug: "schedule-history-web", world: "dev", route: "#/schedule/staging-smoke",
    alt: "A schedule on a phone: the smoke test failed this morning and stays paused until the owner checks it, above its timing and the agent it prompts",
    arrange: async (page) => { await page.getByText("Paused: check the last run").waitFor(); },
  },
  {
    slug: "search-web", world: "dev", route: "#/",
    alt: "Search on a phone: a word typed above the chat list finds the messages that say it",
    arrange: async (page) => {
      await page.getByRole("button", { name: "Search chats" }).click();
      await page.getByRole("searchbox", { name: "Search chats" }).or(page.getByLabel("Search chats")).last().fill("lease");
      await page.getByRole("radio", { name: "Messages", exact: true }).or(page.getByRole("button", { name: "Messages", exact: true })).or(page.getByRole("tab", { name: "Messages", exact: true })).first().click();
    },
  },
  {
    slug: "change-diff-web", world: "dev", route: "#/p/diff/changes",
    alt: "An agent's change on a phone: the files it touched and the diff of one of them, with a button on each line to mark it",
    arrange: async (page) => {
      await page.getByRole("main").getByText("Stop session_expires racing the lease timer").click();
      await page.locator(".ui-hunk").first().waitFor();
    },
  },
  {
    slug: "marks-audio-web", world: "video", route: "#/topic/lf1",
    alt: "A sound effect open in the marks editor on a phone: its waveform, the play control, and the In and Out buttons that mark a segment",
    arrange: async (page) => {
      await page.getByRole("group", { name: "Audio whoosh-2.wav" }).getByRole("button", { name: "Mark" }).click();
      const editor = page.getByRole("dialog", { name: "Marks" });
      await editor.getByTestId("marks-audio").waitFor();
    },
  },
  {
    slug: "webhook-run-web", world: "company", route: "#/schedule/support-inbox",
    alt: "An on-demand schedule on a phone: the support inbox's webhook runs it, the same agent takes each ticket, and its runs are listed under the prompt",
  },
  {
    slug: "team-tree-web", world: "company", route: "#/",
    alt: "A company's agents on a phone, as a tree: the chief of staff, the leads under it, and each lead's members with their states",
    arrange: async (page) => { await page.locator(".list-head__menu").click(); await page.getByRole("menuitem", { name: "By project" }).or(page.getByRole("menuitemradio", { name: "By project" })).first().click(); await page.waitForTimeout(500); await page.getByRole("button", { name: "Show northwind's agents" }).click(); await page.waitForTimeout(500); while (await page.locator(".sidebar .team-fold.is-collapsed").count()) await page.locator(".sidebar .team-fold.is-collapsed").first().click(); await page.getByText("Support lead").first().waitFor(); await page.waitForTimeout(500); },
  },
  {
    slug: "plugin-page-web", world: "dev", route: "#/",
    alt: "A plugin's page in the web client on a phone: the week's deploys, drawn by the app from what the plugin published",
    arrange: async (page) => {
      await beat("plugin");
      await page.waitForTimeout(800);
      await page.evaluate(() => (location.hash = "#/p/deploys/deploys"));
      await page.getByText("Retry budget for outbound calls").first().waitFor();
    },
  },
  {
    slug: "usage-web", world: "dev", route: "#/topic/t1",
    alt: "Usage and context on a phone, from a chat's menu: the model, how full its context is, and the 5-hour and weekly limits with their reset times",
    arrange: async (page) => {
      await page.getByRole("button", { name: "More", exact: true }).last().click();
      await page.getByText("Usage & context").first().click();
      await page.waitForTimeout(600);
    },
  },
  {
    slug: "restore-web", world: "dev", route: "#/",
    alt: "History on a phone: ended conversations stay listed under the chats, each one a tap away from being restored",
    arrange: async (page) => { await page.locator(".list-head__menu").click(); await page.getByRole("menuitem", { name: "History" }).click(); await page.waitForTimeout(600); },
  },
  {
    slug: "still-tasks-web", world: "dev", route: "#/tasks",
    alt: "Tasks on a phone, grouped by project, with due dates and priorities",
  },
  {
    slug: "screen-browser-web", world: "dev", route: "#/topic/t1",
    alt: "A running agent's conversation in the web client on a phone, with its tool calls and the line that says what it is doing",
  },
  {
    slug: "still-chat-web", world: "dev", route: "#/topic/t4",
    alt: "A conversation on a phone with an agent that reviewed four pull requests and answered with its verdicts",
  },
];

const browser = await launch();
let world = "";
const failed: string[] = [];
for (const take of takes) {
  if (only && !take.slug.includes(only)) continue;
  if (world !== take.world) await up((world = take.world));
  try {
    await still(browser, take.slug, { ...phone, alt: take.alt }, { ...PHONE, route: take.route }, take.arrange);
  } catch (error) {
    failed.push(`${take.slug}: ${String(error).slice(0, 200)}`);
  }
}
await browser.close();
down();
if (failed.length) console.error("failed:\n" + failed.join("\n"));
checkLeaks();
process.exit(failed.length ? 1 : 0);
