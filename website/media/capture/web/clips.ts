// The web clips, recorded frame by frame: bun media/capture/web/clips.ts [slug ...]
import { Clip, FULL, MAIN, PHONE, SMALL, type OpenOptions, checkLeaks, down, launch, open, up, beat, hook, sleep } from "./lib";

const web = { surface: "web", frame: "browser" } as const;
const phone = { surface: "web-phone", frame: "phone" } as const;
/** A desktop clip is recorded twice: focused (`focus`, MAIN unless said) under its slug, and the full window as SLUG-full. */
type Shot = { world: string; env?: Record<string, string>; focus?: OpenOptions; run: (browser: any, slug: string, v: OpenOptions) => Promise<void> };
export const clips: Record<string, Shot> = {};

clips["question-buttons-web"] = {
  world: "dev",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/t2" });
    await c.run(0.3);
    c.hold(2);
    await c.click(c.page.getByRole("radio", { name: /Redis/ }), 1);
    await c.untilVisible(c.page.getByRole("main").getByText("Redis it is"), 6);
    await c.pointer(false);
    await c.untilGone(c.page.getByText("Answer submitted."));
    await c.run(0.5);
    c.hold(2.5);
    await c.finish({ ...phone, alt: "In the web client on a phone, an agent asks where the limiter should keep its counters; Redis is tapped and the agent carries on" }, { poster: 1 });
  },
};

clips["approval-web"] = {
  world: "dev",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/t3" });
    await c.run(0.3);
    c.hold(2.8);
    await c.click(c.page.getByRole("button", { name: "Allow once" }), 1);
    await c.untilVisible(c.page.getByRole("main").getByText("Allowed").first(), 6);
    await c.pointer(false);
    await c.until(async () => (await c.page.getByText("Ready").count()) > 0, 8);
    await c.run(0.8);
    c.hold(3.2);
    await c.finish({ ...phone, alt: "In the web client on a phone, an approval card shows the migration command an agent wants to run; Allow once is tapped and the agent continues" }, { poster: 1 });
  },
};

clips["overview-answer"] = {
  world: "dev",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/p/dashboard/overview" });
    await c.run(0.3);
    c.hold(2);
    const card = c.page.locator("main").getByRole("button", { name: "Redis", exact: true });
    await c.click(card, 0.9);
    await c.until(async () => !(await card.isVisible()), 6);
    await c.untilGone(c.page.getByText("Answer submitted."));
    await c.run(1.5);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(2.5);
    await c.finish({ ...web, alt: "On the overview, a question card in the Needs you lane is answered with one click and the agent moves to Working" }, { poster: 1 });
  },
};

clips["usage"] = {
  world: "dev",
  focus: { w: 920, h: 740, scale: 2 },
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/p/dashboard/overview" });
    await c.run(0.3);
    c.hold(1.8);
    await c.click(c.page.getByText("Claude", { exact: true }).last(), 1.1);
    await c.untilVisible(c.page.getByRole("dialog"));
    await c.run(0.5);
    await c.moveTo(c.page.getByRole("dialog").getByText("Weekly"), 0.8, { dx: 120 });
    c.hold(3);
    await c.click(c.page.getByRole("dialog").getByRole("button", { name: "Close" }).first(), 0.8);
    await c.untilGone(c.page.getByRole("dialog"));
    await c.pointer(false);
    await c.run(0.4);
    c.hold(1.5);
    await c.finish({ ...web, alt: "The usage strip at the foot of the overview opens a dialog with the model, how full its context is, and the 5-hour and weekly limits with their reset times" }, { poster: 5 });
  },
};

clips["queue"] = {
  world: "dev",
  focus: SMALL,
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/t1" });
    await c.run(0.3);
    c.hold(1.8);
    await c.click(".working__queue", 1);
    const dialog = c.page.getByRole("dialog", { name: "Queue" });
    await c.untilVisible(dialog);
    await c.run(0.4);
    c.hold(1.2);
    const up = dialog.getByRole("button", { name: "Move up" });
    await c.click(up.nth(2), 0.8);
    await c.run(0.5);
    c.hold(0.5);
    await c.click(up.nth(1), 0.5);
    await c.run(0.5);
    c.hold(1.6);
    await c.click(dialog.getByRole("button", { name: "Close" }).first(), 0.8);
    await c.untilGone(dialog);
    await c.pointer(false);
    await c.run(0.4);
    c.hold(1.8);
    await c.finish({ ...web, alt: "Three messages wait for the end of an agent's turn; the queue opens and the last message is moved to the top" }, { poster: 4.5 });
  },
};

clips["schedule-history"] = {
  world: "dev",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/schedules" });
    await c.run(0.3);
    c.hold(1.6);
    await c.click(c.page.locator(".schedule-row", { hasText: "staging-smoke" }), 1);
    await c.untilVisible(c.page.getByText("Paused for your check"));
    await c.run(0.4);
    c.hold(1);
    await c.moveTo(c.page.getByText("Prompt", { exact: true }), 0.6);
    await c.scroll(420, 1.1);
    c.hold(1.8);
    await c.scroll(-420, 0.9);
    await c.click(c.page.getByRole("button", { name: "I checked. Acknowledge" }), 0.8);
    await c.untilVisible(c.page.getByRole("dialog"));
    await c.run(0.4);
    c.hold(0.8);
    await c.click(c.page.getByRole("dialog").getByRole("button", { name: "Acknowledge and enable" }), 0.7);
    await c.untilGone(c.page.getByRole("dialog"));
    await c.untilGone(".toast");
    await c.pointer(false);
    await c.run(0.4);
    c.hold(2);
    await c.finish({ ...web, alt: "A schedule that failed this morning is paused; its run history is read, the failure acknowledged, and it is due again" }, { poster: 3.5 });
  },
};

clips["search"] = {
  world: "dev",
  focus: SMALL,
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/t4" });
    await c.run(0.3);
    c.hold(1.5);
    await c.click(c.page.getByLabel("Search chats"), 0.9);
    await c.run(0.2);
    await c.type("lease", 4);
    await c.run(0.5);
    c.hold(0.9);
    await c.click(c.page.getByRole("button", { name: "Messages", exact: true }).or(c.page.getByRole("tab", { name: "Messages", exact: true })).or(c.page.getByRole("radio", { name: "Messages", exact: true })).first(), 0.7);
    await c.run(0.8);
    c.hold(1.2);
    await c.click(c.page.locator(".sidebar").getByText("Fix flaky auth tests").first(), 0.8);
    await c.run(1);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(2.2);
    await c.finish({ ...web, alt: "Typing a word in the sidebar's search finds it in chat titles, then in messages, and opens the conversation that says it" }, { poster: 6 });
  },
};

clips["change-diff"] = {
  world: "dev",
  focus: { ...MAIN, h: 700, crop: { x: 281, y: 0, w: 919, h: 700 } },
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/p/diff/changes" });
    await c.run(0.3);
    c.hold(0.9);
    await c.click(c.page.getByRole("main").getByText("Stop session_expires racing the lease timer"), 0.9);
    const main = c.page.getByRole("main", { name: "Stop session_expires racing the lease timer" });
    await c.untilVisible(main.locator(".ui-hunk").first());
    await c.run(0.5);
    c.hold(0.9);
    await c.click(main.getByRole("button", { name: "Mark new 47" }), 0.9);
    await c.run(0.5);
    await c.click(main.getByRole("textbox", { name: "Note", exact: true }), 0.5);
    await c.type("Is one tick enough on a slow CI runner?", 1);
    await c.run(0.3);
    await c.click(main.getByRole("button", { name: "Add mark" }), 0.6);
    await c.run(0.6);
    c.hold(0.8);
    await c.click(c.page.getByRole("button", { name: /^Send 1 mark/ }), 0.7);
    await c.run(1.6);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(1.6);
    await c.finish({ ...web, alt: "An agent's change opens as a side-by-side diff; one new line is marked with a question and the mark is sent to the agent" }, { poster: 5 });
  },
};

clips["marks-photo"] = {
  world: "dev",
  focus: SMALL,
  async run(browser, slug, v) {
    await beat("screenshot");
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/t5" });
    const chat = c.page.getByRole("main");
    await c.untilVisible(chat.locator(".tile img").first(), 6);
    await c.run(0.4);
    c.hold(0.8);
    await c.click(chat.locator(".tile").first(), 0.9);
    await c.untilVisible(c.page.getByTestId("viewer-mark"));
    await c.run(0.5);
    await c.click(c.page.getByTestId("viewer-mark"), 0.7);
    const editor = c.page.getByRole("dialog", { name: "Marks" });
    await c.untilVisible(editor.getByTestId("mark-canvas"));
    await c.run(0.8);
    const box = (await c.page.locator(".mark-stage__content").boundingBox())!;
    const at = (x: number, y: number) => ({ x: box.x + box.width * x, y: box.y + box.height * y });
    await c.moveTo(at(0.575, 0.4), 0.8);
    await c.dragTo(at(0.915, 0.545), 0.9);
    await c.run(0.4);
    await c.type("Total 71.09, button 71.90", 1);
    await c.run(0.3);
    await c.key("Enter", 0.6);
    c.hold(0.5);
    await c.click(editor.getByTestId("marks-send"), 0.8);
    await c.run(0.5);
    await c.click(editor.getByTestId("marks-send-confirm"), 0.6);
    await c.untilGone(editor, 10);
    await c.run(0.8);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(1.5);
    await c.finish({ ...web, alt: "On an agent's screenshot of a checkout page, a box is drawn around two prices that disagree, a note is typed, and the marked picture is sent back" }, { poster: 9.5 });
  },
};

clips["marks-audio"] = {
  world: "video",
  focus: SMALL,
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/lf1" });
    await c.run(0.3);
    c.hold(0.8);
    const row = c.page.getByRole("group", { name: "Audio whoosh-2.wav" });
    await c.click(row.getByRole("button", { name: "Mark" }), 1);
    const editor = c.page.getByRole("dialog", { name: "Marks" });
    await c.untilVisible(editor.getByTestId("marks-audio"));
    await c.until(() => editor.getByTestId("marks-play").isEnabled(), 10);
    await c.run(0.6);
    c.hold(0.3);
    // The strip under the waveform seeks: it runs from the play button to the editor's right edge.
    const play = (await editor.getByTestId("marks-play").boundingBox())!;
    const right = (await editor.getByTestId("marks-in").boundingBox())!;
    const strip = (f: number) => ({ x: play.x + play.width + 16 + (right.x + right.width - play.x - play.width - 24) * f, y: play.y + play.height / 2 });
    await c.moveTo(strip(0.56), 0.8);
    await c.press();
    await c.run(0.3);
    await c.click(editor.getByTestId("marks-in"), 0.7);
    await c.run(0.2);
    await c.moveTo(strip(0.8), 0.7);
    await c.press();
    await c.run(0.3);
    await c.click(editor.getByTestId("marks-out"), 0.7);
    await c.run(0.4);
    await c.type("Too loud here", 1);
    await c.run(0.3);
    await c.key("Enter", 0.6);
    c.hold(0.5);
    await c.click(editor.getByTestId("marks-send"), 0.7);
    await c.run(0.5);
    await c.click(editor.getByTestId("marks-send-confirm"), 0.6);
    await c.untilGone(editor, 10);
    await c.run(1);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(1.3);
    await c.finish({ ...web, alt: "A sound effect opens as a waveform; an In and Out segment is marked on its loud tail with a note, and the mark is sent to the agent" }, { poster: 7 });
  },
};

clips["webhook-run"] = {
  world: "company",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/schedule/support-inbox" });
    await c.run(0.3);
    c.hold(1.2);
    await c.moveTo(c.page.getByText("Prompt", { exact: true }), 0.6);
    await c.scroll(420, 1);
    c.hold(1.4);
    await beat("webhook");
    await c.click(c.page.getByRole("button", { name: "Refresh" }).first(), 0.9);
    await c.run(1.2);
    c.hold(1.6);
    if (v === FULL) await c.click(c.page.locator(".sidebar .nav-item", { hasText: "Overview" }), 0.9);
    else {
      // The sidebar is outside this view: the overview opens as its key would open it.
      await c.pointer(false);
      await c.page.evaluate(() => (location.hash = "#/p/dashboard/overview"));
    }
    await c.untilVisible(c.page.getByRole("main").getByText("Ticket 2292"), 6);
    await c.run(0.6);
    await c.moveTo(c.page.getByRole("main").getByText("Ticket 2292"), 0.7);
    await c.run(0.3);
    await c.pointer(false);
    c.hold(2.4);
    await c.finish({ ...web, alt: "A webhook from the support inbox runs an on-demand schedule: a new run appears at the top of its history, and on the overview a new agent is working on the ticket" }, { poster: 6 });
  },
};

clips["container-project"] = {
  world: "friends",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/project/trail-maps" });
    await c.run(0.3);
    c.hold(1.8);
    await c.click(c.page.getByRole("button", { name: "Machine" }), 1);
    const dialog = c.page.getByRole("dialog");
    await c.untilVisible(dialog);
    await c.run(0.4);
    c.hold(2);
    await c.click(dialog.getByRole("button", { name: "Fetch branches" }), 0.9);
    await c.run(2.5);
    c.hold(1.5);
    await c.click(dialog.getByRole("button", { name: "Close" }).first(), 0.8);
    await c.untilGone(dialog);
    await c.pointer(false);
    await c.run(0.4);
    c.hold(1.6);
    await c.finish({ ...web, alt: "A container project's page: its agents run inside a machine, whose dialog shows the repository, memory, and controls to stop it, fetch branches, or recreate it" }, { poster: 4.5 });
  },
};

clips["team-tree"] = {
  world: "company",
  focus: { w: 1300, h: 680, scale: 2, crop: { x: 281, y: 0, w: 1019, h: 680 } },
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/chief" });
    await c.run(0.3);
    c.hold(1.8);
    const side = c.page.locator(".inspector").or(c.page.getByRole("complementary")).last();
    await c.click(side.getByRole("button", { name: "Team" }), 1);
    await c.untilVisible(c.page.getByText("Its team"));
    await c.run(0.5);
    c.hold(1.6);
    await c.moveTo(side.getByText("Support lead"), 0.7);
    await c.run(0.2);
    await c.moveTo(side.getByText("Inbox triage"), 0.5);
    c.hold(0.8);
    await c.press();
    await c.untilVisible(c.page.getByRole("main").getByText("Refund the double charge").first(), 6);
    await c.run(0.8);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(2.4);
    await c.finish({ ...web, alt: "The chief of staff's team opens as a tree: three leads, each with its own members and their states; a member that asks a question is opened from the tree" }, { poster: 4.5 });
  },
};

clips["plugin-page"] = {
  world: "dev",
  focus: SMALL,
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/t4" });
    await c.run(0.3);
    c.hold(2);
    await beat("plugin");
    const nav = c.page.locator(".sidebar .nav-item", { hasText: "Deploys" });
    await c.untilVisible(nav, 6);
    await c.run(0.8);
    c.hold(1.2);
    await c.click(nav, 1);
    await c.untilVisible(c.page.getByRole("main").getByText("Retry budget for outbound calls"), 6);
    await c.run(0.6);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(3);
    await c.finish({ ...web, alt: "A plugin starts and its page appears in the web client's navigation; opening it lists the week's deploys, drawn by the app from what the plugin published" }, { poster: 7 });
  },
};


// MARK: The web client at phone width

clips["working-line-web"] = {
  world: "video",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/lf2" });
    await c.run(0.3);
    c.hold(2.2);
    await c.click(c.page.locator(".working").first(), 1);
    await c.run(0.8);
    await c.pointer(false);
    c.hold(3);
    await c.pointer(true);
    await c.click(c.page.locator(".working").first(), 0.6);
    await c.run(0.8);
    await c.pointer(false);
    await c.run(0.2);
    c.hold(1.6);
    await c.finish({ ...phone, alt: "Above the composer a line says how long the agent has worked, the command it is running, and that it is on step 5 of 6; a tap opens its whole plan" }, { poster: 5 });
  },
};

clips["voice-note-web"] = {
  world: "video",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/lf1" });
    await c.run(0.3);
    c.hold(1.8);
    await c.moveTo(c.page.getByRole("button", { name: "Record a voice message" }), 0.9);
    await c.page.mouse.down();
    await c.page.evaluate(() => (window as any).__pointer(0, 0, "down")).catch(() => {});
    await c.moveTo(c.page.getByRole("button", { name: "Record a voice message" }), 0.05);
    await c.run(3.2);
    await c.page.mouse.up();
    await c.pointer(false);
    await c.untilVisible(c.page.locator(".message--owner .transcript").last().getByText("The logo on the title card"), 10);
    await c.until(async () => (await c.page.getByRole("main").getByText("On it: the new logo").count()) > 0, 10);
    await c.run(1);
    c.hold(2.5);
    await c.finish({ ...phone, alt: "The microphone is held to record a voice note; on release it is sent, its transcript appears under the waveform, and the agent answers" }, { poster: 8 });
  },
};

clips["listen-web"] = {
  world: "company",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/chief" });
    await c.run(0.3);
    c.hold(1.8);
    // A long press on the reply opens its menu (the same menu a right click opens).
    const reply = c.page.getByRole("main").getByText("Week 46");
    await c.moveTo(reply, 0.9, { dx: 60 });
    await c.pointerState("down");
    await c.run(0.5);
    await reply.click({ button: "right" });
    await c.pointerState("up");
    await c.untilVisible(c.page.getByRole("menuitem", { name: "Listen" }));
    await c.run(0.5);
    await c.click(c.page.getByRole("menuitem", { name: "Listen" }), 0.7);
    await c.untilVisible(".listen", 8);
    await c.run(3.5);
    await c.pointer(false);
    await c.run(1.5);
    c.hold(2);
    await c.finish({ ...phone, alt: "Listen is tapped on the chief of staff's weekly report and a player bar appears, reading the reply aloud with pause, skip, and speed controls" }, { poster: 6 });
  },
};

clips["page-pinned-web"] = {
  world: "family",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/gr1" });
    await c.run(0.4);
    c.hold(2);
    const frame = c.page.frameLocator(".page-card iframe").first();
    const tick = async (name: string) => {
      const box = (await frame.getByText(name, { exact: true }).boundingBox())!;
      await c.moveTo({ x: box.x - 22, y: box.y + box.height / 2 }, 0.7);
      await c.run(0.1);
      await c.press();
      await c.run(0.5);
    };
    await tick("Olive oil");
    await tick("Lemons, 6");
    await tick("Eggs");
    await c.pointer(false);
    await c.run(0.4);
    c.hold(2.6);
    await c.finish({ ...phone, alt: "A shopping list an agent made as a page sits pinned at the top of the chat; three items are ticked and the count of what is left goes down" }, { poster: 6 });
  },
};

clips["new-agent-web"] = {
  world: "dev",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/" });
    await c.run(0.3);
    c.hold(1);
    await c.click(c.page.locator(".dock").getByRole("button", { name: "New agent" }), 0.9);
    const screen = c.page.getByRole("dialog", { name: "New chat" });
    await c.untilVisible(screen);
    await c.run(0.5);
    await c.click(screen.getByRole("textbox", { name: "First message" }), 0.6);
    await c.type("Why is the import job slow on staging since Monday?", 1);
    await c.run(0.4);
    c.hold(0.5);
    await c.click(screen.getByRole("button", { name: /^Start in / }), 0.8);
    await c.pointer(false);
    await c.until(async () => (await c.page.getByRole("main").getByText("On it.").count()) > 0, 12);
    await c.untilGone(".toast");
    await c.run(0.5);
    c.hold(1.6);
    await c.finish({ ...phone, alt: "A new agent is started from the phone: a first message is typed, the project and model are shown below it, and the agent's chat opens with the message sent" }, { poster: 5 });
  },
};

clips["share-project-web"] = {
  world: "friends",
  env: { FRIENDS_BEFORE_RUI: "1" },
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/project/trail-maps" });
    await c.run(0.3);
    c.hold(1.8);
    await c.click(c.page.getByRole("button", { name: "Share", exact: true }), 0.9);
    const dialog = c.page.getByRole("dialog");
    await c.untilVisible(dialog);
    await c.run(0.6);
    c.hold(1.2);
    await c.click(dialog.getByRole("combobox"), 0.8);
    await dialog.getByRole("combobox").selectOption({ label: "Rui" });
    await c.run(0.6);
    c.hold(0.8);
    await c.click(dialog.getByRole("button", { name: "Share", exact: true }), 0.7);
    await c.untilVisible(c.page.getByText("Shared trail-maps with Rui"), 8);
    await c.pointer(false);
    await c.run(1.2);
    c.hold(2.5);
    await c.finish({ ...phone, alt: "A container project already shared with Tom is shared with Rui too: the share sheet says what a person can and cannot do, Rui is chosen, and the share is confirmed" }, { poster: 5 });
  },
};

clips["simple-advanced-web"] = {
  world: "family",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/", prefs: { simple: "true" } });
    await c.run(0.3);
    c.hold(2.2);
    await c.click(c.page.getByRole("button", { name: "Settings" }).first(), 0.9);
    await c.untilVisible(c.page.getByRole("switch", { name: /Advanced/ }), 6);
    await c.run(0.5);
    c.hold(1.2);
    await c.click(c.page.getByRole("switch", { name: /Advanced/ }), 0.8);
    await c.run(0.8);
    c.hold(1);
    await c.click({ x: 30, y: 27 }, 0.8);
    await c.run(1);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(2.6);
    await c.finish({ ...phone, alt: "The same account in Simple, with chats by project and nothing else, then with Advanced switched on in Settings: the overview, tasks, schedules, and history appear" }, { poster: 1 });
  },
};

clips["marks-video-web"] = {
  world: "video",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/lf1" });
    await c.run(0.3);
    c.hold(0.7);
    await c.click(c.page.getByRole("main").getByRole("button", { name: "Full screen" }).first(), 0.9);
    await c.untilVisible(c.page.getByTestId("viewer-mark"), 8);
    await c.run(0.5);
    await c.click(c.page.getByTestId("viewer-mark"), 0.7);
    const editor = c.page.getByRole("dialog", { name: "Marks" });
    await c.until(() => editor.getByTestId("marks-play").isEnabled(), 12);
    await c.run(0.8);
    c.hold(0.3);
    const box = (await c.page.locator(".mark-stage__content").boundingBox())!;
    const at = (x: number, y: number) => ({ x: box.x + box.width * x, y: box.y + box.height * y });
    await c.moveTo(at(0.3, 0.36), 0.7);
    await c.dragTo(at(0.7, 0.6), 0.8);
    await c.run(0.4);
    await c.type("Old logo here", 1);
    await c.key("Enter", 0.6);
    c.hold(0.3);
    // The filmstrip seeks: it runs from the play button to the editor's right edge.
    const play = (await editor.getByTestId("marks-play").boundingBox())!;
    const right = (await editor.getByTestId("marks-in").boundingBox())!;
    const strip = (f: number) => ({ x: play.x + play.width + 12 + (right.x + right.width - play.x - play.width - 16) * f, y: play.y + play.height / 2 });
    await c.moveTo(strip(0.5), 0.6);
    await c.press();
    await c.run(0.5);
    await c.click(editor.getByTestId("marks-in"), 0.5);
    await c.moveTo(strip(0.7), 0.6);
    await c.press();
    await c.run(0.5);
    await c.click(editor.getByTestId("marks-out"), 0.6);
    await c.run(0.4);
    await c.type("Cut this in half", 1);
    await c.key("Enter", 0.6);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(0.7);
    await c.finish({ ...phone, alt: "On a video an agent sent, a box is drawn on one frame with a note, then an In and Out segment is marked further on with a second note" }, { poster: 6 });
  },
};

clips["cue-sheet-web"] = {
  world: "video",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/lf1" });
    await c.run(0.3);
    c.hold(0.6);
    await c.click(c.page.getByRole("main").getByRole("button", { name: "Full screen" }).first(), 0.9);
    await c.untilVisible(c.page.getByTestId("viewer-mark"), 8);
    await c.run(0.5);
    await c.click(c.page.getByTestId("viewer-mark"), 0.7);
    const editor = c.page.getByRole("dialog", { name: "Marks" });
    const cues = editor.getByRole("region", { name: "Cues" });
    await c.untilVisible(cues.getByTestId("cue-3"), 12);
    await c.run(0.5);
    c.hold(0.7);
    await c.click(cues.getByRole("button", { name: "Suggest a change to cue 3" }), 0.9);
    await c.run(0.5);
    await c.click(c.page.getByRole("menuitem").first(), 0.6);
    const sheet = c.page.getByRole("dialog", { name: "Change cue 3" });
    await c.untilVisible(sheet.getByTestId("cue-text"), 6);
    await c.run(0.5);
    await sheet.getByTestId("cue-text").fill("");
    await c.run(0.2);
    await c.type("Answer on the card. The agent carries on.", 1);
    await c.run(0.4);
    c.hold(0.4);
    await c.click(sheet.getByRole("button", { name: /Save|Done|Suggest|Add/ }).last(), 0.7);
    await c.run(1);
    await c.pointer(false);
    await c.run(0.3);
    c.hold(1.6);
    await c.finish({ ...phone, alt: "A video's narration opens as a list of cues, each with its frame and times; the third line is rewritten and saved as a suggestion for the agent" }, { poster: 5 });
  },
};


// For the films: the rate limiting agent's chat from before its question to after the answer.
clips["question-arrives-web"] = {
  world: "dev-hero",
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/t2" });
    await c.run(0.3);
    c.hold(2);
    await beat("ask");
    const redis = c.page.getByRole("radio", { name: /Redis/ });
    await c.untilVisible(redis, 6);
    const asked = c.now;
    await c.run(0.6);
    c.hold(2.5);
    await c.click(redis, 1);
    const tapped = c.now;
    await c.untilVisible(c.page.getByRole("main").getByText("Redis it is"), 6);
    const answered = c.now;
    await c.pointer(false);
    await c.untilGone(c.page.getByText("Answer submitted."));
    await c.run(0.8);
    c.hold(2.5);
    await c.finish({ ...phone, alt: "In the web client on a phone, an agent that was working asks where the limiter should keep its counters; Redis is tapped and the agent works on" }, { poster: asked + 1, marks: { asked, tapped, answered } });
  },
};

// The same chat in a browser while the answer is given on another device.
clips["question-elsewhere"] = {
  world: "dev-hero",
  focus: SMALL,
  async run(browser, slug, v) {
    const c = await Clip.start(browser, slug, { ...v, route: "#/topic/t2" });
    await c.pointer(false);
    const other = await open(browser, { ...PHONE, scale: 1, route: "#/topic/t2" });
    await c.run(0.3);
    c.hold(2);
    await beat("ask");
    await c.untilVisible(c.page.getByRole("radio", { name: /Redis/ }), 6);
    const asked = c.now;
    await c.run(0.6);
    c.hold(2.5);
    await other.getByRole("radio", { name: /Redis/ }).click();
    await c.untilGone(c.page.getByRole("radio", { name: /Redis/ }), 6);
    const answered = c.now;
    await c.untilVisible(c.page.getByRole("main").getByText("Redis it is"), 6);
    await c.run(0.8);
    c.hold(2.5);
    await other.context().close();
    await c.finish({ ...web, alt: "An agent's chat in the browser: it asks where the limiter should keep its counters, the answer is given on a phone, and the card here shows Redis as the agent works on" }, { poster: asked + 1, marks: { asked, answered } });
  },
};


if (import.meta.main) {
  const wanted = process.argv.slice(2);
  const browser = await launch();
  const done: string[] = [];
  const failed: string[] = [];
  for (const [slug, shot] of Object.entries(clips)) {
    if (wanted.length && !wanted.includes(slug)) continue;
    const takes: [string, OpenOptions][] = slug.endsWith("-web") ? [[slug, PHONE]] : [[slug, shot.focus ?? MAIN], [`${slug}-full`, FULL]];
    for (const [name, view] of takes) {
      await up(shot.world, shot.env);
      await sleep(300);
      try {
        await shot.run(browser, name, view);
        done.push(name);
      } catch (error) {
        failed.push(name);
        console.error(`FAILED ${name}: ${String(error).split("\n").slice(0, 3).join(" | ")}`);
        for (const context of browser.contexts()) await context.close();
      }
    }
  }
  await browser.close();
  down();
  checkLeaks(done);
  if (failed.length) console.error(`failed: ${failed.join(", ")}`);
  process.exit(failed.length ? 1 : 0);
}
