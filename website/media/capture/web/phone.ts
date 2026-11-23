// The web client at phone size, as stills: the phone take of each desktop capture that has
// no clip or native capture at that size. bun media/capture/web/phone.ts [slug-part]
// DRAFT=DIR shoots each once at 1x into DIR and publishes nothing.
import { PHONE, type Meta, type Page, beat, checkLeaks, down, launch, open, still, up } from "./lib";
const only = process.argv[2];
const draft = process.env.DRAFT;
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
    alt: "The queue on a phone: three messages held for the end of the agent's turn, each with controls to reorder, edit, or remove it",
    arrange: async (page) => { await page.locator(".working__queue").click(); await page.getByRole("dialog", { name: "Queue" }).waitFor(); },
  },
  {
    slug: "schedule-history-web", world: "dev", route: "#/schedule/staging-smoke",
    alt: "A schedule on a phone: the smoke test failed this morning and stays paused until it is acknowledged, above its timing and the agent it prompts",
    arrange: async (page) => { await page.getByText("Paused for your check").waitFor(); },
  },
  {
    slug: "search-web", world: "dev", route: "#/",
    alt: "Search on a phone: a word typed above the chat list finds the messages that say it",
    arrange: async (page) => {
      await page.getByLabel("Search chats").fill("lease");
      await page.getByRole("button", { name: "Messages", exact: true }).or(page.getByRole("tab", { name: "Messages", exact: true })).or(page.getByRole("radio", { name: "Messages", exact: true })).first().click();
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
    alt: "An on-demand schedule on a phone: the support inbox's webhook address and the prompt each call runs",
  },
  {
    slug: "container-project-web", world: "friends", route: "#/project/trail-maps",
    alt: "A container project's machine on a phone: its repository, memory, and the controls to stop it, fetch branches, or recreate it",
    arrange: async (page) => { await page.getByRole("button", { name: "Machine" }).click(); await page.getByRole("dialog").waitFor(); },
  },
  {
    slug: "team-tree-web", world: "company", route: "#/",
    alt: "A company's agents on a phone, as a tree: the chief of staff, the leads under it, and each lead's members with their states",
    arrange: async (page) => { await page.getByText("Support lead").first().waitFor(); },
  },
  {
    slug: "plugin-page-web", world: "dev", route: "#/",
    alt: "A plugin's page in the web client on a phone: the week's deploys, drawn by the app from what the plugin published",
    arrange: async (page) => {
      await beat("plugin");
      // The page's entry is in the navigation's overflow at this width: it opens as its key would open it.
      await page.locator('[data-jump-key="nav:deploys/deploys"]').waitFor({ state: "attached" });
      await page.evaluate(() => (location.hash = "#/p/deploys/deploys"));
      await page.getByText("Retry budget for outbound calls").first().waitFor();
    },
  },
  {
    slug: "usage-web", world: "dev", route: "#/topic/t1",
    alt: "Usage and context on a phone, from a chat's menu: the model, how full its context is, and the 5-hour and weekly limits with their reset times",
    arrange: async (page) => {
      await page.getByRole("button", { name: "More", exact: true }).last().click();
      await page.getByText("Usage & Context").first().click();
      await page.waitForTimeout(600);
    },
  },
  {
    slug: "restore-web", world: "dev", route: "#/",
    alt: "History on a phone: ended conversations stay listed under the chats, each one a tap away from being restored",
    arrange: async (page) => { await page.getByRole("button", { name: "History", exact: true }).or(page.getByRole("tab", { name: "History", exact: true })).or(page.getByRole("radio", { name: "History", exact: true })).first().click(); await page.waitForTimeout(600); },
  },
  {
    slug: "still-tasks-web", world: "dev", route: "#/tasks",
    alt: "Tasks on a phone, grouped by project, with due dates and priorities",
  },
  {
    slug: "still-settings-people-web", world: "friends", route: "#/people",
    alt: "People in Settings on a phone: Tom and Rui each have their own Vendetta on this computer, with the skills and MCP servers shared with them",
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
    if (draft) {
      const page = await open(browser, { ...PHONE, scale: 1, route: take.route });
      try { if (take.arrange) await take.arrange(page); } catch (error) { failed.push(`${take.slug}: ${String(error).slice(0, 200)}`); }
      await page.waitForTimeout(400);
      await page.screenshot({ path: `${draft}/${take.slug}.png` });
      await page.context().close();
    } else {
      const meta: Meta = { ...phone, alt: take.alt };
      await still(browser, take.slug, meta, { ...PHONE, route: take.route }, take.arrange);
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
