// One focused desktop still per capability the site lists, where the web client can show it:
// a 920 px view of the window without its rail and list (or with them, where the list is the point),
// dark and light. bun media/capture/web/caps.ts [slug-part]
// DRAFT=DIR shoots each once at 1x into DIR and publishes nothing.
import { join } from "node:path";
import { LANES, PANEL, SMALL, main, type Meta, type OpenOptions, type Page, beat, checkLeaks, down, hook, launch, still, up } from "./lib";

const only = process.argv[2];
const web = { surface: "web", frame: "browser" } as const;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

const MAIN = main(700);
/** A small window with its list, where the list is the point. */
const SIDE: OpenOptions = { w: 1000, h: 700, scale: 2 };
/** The new agent dialog over the overview. */
const COMPOSE: OpenOptions = { w: 1279, h: 700, scale: 2, crop: { x: 220, y: 60, w: 840, h: 420 } };
/** A dialog in the middle of the window. */
const DIALOG: OpenOptions = { w: 1279, h: 700, scale: 2, crop: { x: 180, y: 0, w: 919, h: 700 } };
/** The chat, tall enough for its whole menu. */
const TALL = main(780);

type Take = { slug: string; world: string; route: string; view: OpenOptions; alt: string; prefs?: Record<string, string>; env?: Record<string, string>; /** The arrangement changes the world, so each theme starts afresh. */ changes?: boolean; arrange?: (page: Page) => Promise<void> };

const field = (page: Page) => page.getByRole("textbox", { name: /^(Message|Your answer|Queue a message)/ }).last();
const menu = async (page: Page) => {
  await page.getByRole("button", { name: "More", exact: true }).last().click();
  await sleep(400);
};
const item = async (page: Page, label: RegExp | string) => {
  await page.getByRole("menuitem", { name: label }).first().click();
  await sleep(700);
};
const newAgent = async (page: Page) => {
  await page.keyboard.press("n");
  await page.getByRole("button", { name: /^Project: / }).click();
  await page.getByRole("option", { name: /^northwind/ }).first().click();
  await sleep(300);
};
/** The list by project, every project and team open. */
const byProject = async (page: Page) => {
  await page.locator(".list-head__menu").click();
  await page.getByRole("menu").getByText("By project").click();
  await sleep(500);
};
const lastMessage = (page: Page, text?: string) => (text ? page.locator("[data-message]").filter({ hasText: text }).last() : page.locator("[data-message]").last());
const scrollMain = async (page: Page, dy: number) => {
  await page.mouse.move(800, 400);
  await page.mouse.wheel(0, dy);
  await sleep(600);
};
const settingsTo = async (page: Page, heading: string) => {
  await page.getByText(heading, { exact: true }).first().scrollIntoViewIfNeeded();
  await page.evaluate((h: string) => {
    const el = [...document.querySelectorAll("main *")].find((e) => e.textContent?.trim() === h && e.children.length === 0) as HTMLElement | undefined;
    el?.scrollIntoView({ block: "start" });
  }, heading);
  await scrollMain(page, -60);
};

const takes: Take[] = [
  // Starting agents.
  { slug: "new-agent-focus", world: "showcase", route: "#/", view: COMPOSE, alt: "The new agent composer over the overview: a first message typed, the northwind project, where it runs, and the provider, model, and type under it",
    arrange: async (page) => { await newAgent(page); await page.getByRole("textbox", { name: "First message" }).click(); await page.keyboard.type("Add a waiting list to fully booked classes, with an email when a spot opens."); } },
  { slug: "pick-place-focus", world: "showcase", route: "#/", view: { ...COMPOSE, crop: { x: 220, y: 60, w: 840, h: 520 } }, alt: "Where a new agent runs: the list of places for the northwind project, this host first, then other hosts and their checkouts",
    arrange: async (page) => { await newAgent(page); await page.getByRole("button", { name: /^Host: / }).first().click(); await sleep(600); } },
  { slug: "new-manager-focus", world: "showcase", route: "#/", view: COMPOSE, alt: "The new agent composer set to start a manager: its request, and the team's provider, model, and effort under it",
    arrange: async (page) => { await newAgent(page); await page.getByRole("button", { name: /^Type:/ }).click(); await sleep(400); await page.locator('[role^="menuitem"]').filter({ hasText: "Manager" }).first().evaluate((el) => (el as HTMLElement).click()); await sleep(400); await page.getByRole("textbox", { name: "Request" }).click(); await page.keyboard.type("Run the growth experiments for December and report to me each Friday."); await sleep(300); } },

  // What the agent is doing.
  { slug: "working-turn-focus", world: "showcase", route: "#/topic/r1", view: MAIN, alt: "A turn in progress: the agent's replies, its thinking set apart, the files it read and changed counted, and the line on the message box with the step it is on, how long it has worked, and its three subagents" },
  { slug: "tool-calls-focus", world: "showcase", route: "#/topic/r1", view: MAIN, alt: "The same turn with everything shown: each file the agent read and edited and each command it ran, between its replies",
    arrange: async (page) => { await page.locator(".chat__head").getByText("All", { exact: true }).click(); await sleep(600); } },
  { slug: "subagents-focus", world: "showcase", route: "#/topic/r1", view: main(780), alt: "What an agent is at, opened above the message box: its plan, and three subagents with their models and what each is doing",
    arrange: async (page) => { await page.locator("button.strip").click(); await sleep(600); } },
  { slug: "plan-focus", world: "showcase", route: "#/topic/eng", view: MAIN, alt: "A manager's plan above the message box: what is done, what is under way, and what is next",
    arrange: async (page) => { await page.getByRole("button", { name: "Show Progress" }).first().click(); await sleep(600); } },
  { slug: "terminal-view-focus", world: "showcase", route: "#/topic/r1", view: DIALOG, alt: "A read-only snapshot of a running agent's terminal, opened from its chat, with Refresh",
    arrange: async (page) => { await menu(page); await item(page, "View terminal"); await sleep(600); } },
  { slug: "limits-focus", world: "showcase", route: "#/topic/lim", view: PANEL, alt: "An agent at its usage limit: the line on the message box says when it resets, and the detail column shows its model, context, and the 5-hour and weekly limits" },

  // Questions.
  { slug: "question-steps-focus", world: "showcase", route: "#/topic/pm", view: MAIN, alt: "A question in two steps: 1 of 2, which customers move first, with a recommended option, Other / custom, and a note" },
  { slug: "custom-answer-focus", world: "showcase", route: "#/topic/pm", view: MAIN, alt: "Answering a question in your own words: Other / custom opens the message box for the answer",
    arrange: async (page) => { await page.getByRole("button", { name: /Other \/ custom/ }).last().click(); await sleep(500); await page.keyboard.type("Everyone at renewal, but give annual customers a month free."); await sleep(3500); } },
  { slug: "terminal-prompt-focus", world: "showcase", route: "#/topic/ef", view: MAIN, alt: "Claude's own confirmation from its terminal as a card in the chat: make this edit to the invoice template, allow all edits this session, or tell Claude what to do instead" },
  { slug: "waiting-message-focus", world: "showcase", route: "#/topic/pm", view: MAIN, alt: "A message sent while a question is open waits behind it, marked Queued, with Cancel",
    changes: true, arrange: async (page) => { await field(page).click(); await page.keyboard.type("Also check what the annual plan does to the Stripe tax settings."); await page.keyboard.press("Enter"); await sleep(1200); } },

  // The chat.
  { slug: "chat-menu-focus", world: "showcase", route: "#/topic/e1", view: TALL, alt: "A chat's menu: Interrupt, voice mode, the terminal, search, usage, pin, snooze, settle, unmute, changes, keep or make ephemeral, rename, managers, picture, restart, and stop",
    arrange: async (page) => { await menu(page); } },
  { slug: "slash-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "Typing / in the message box lists the agent's slash commands and Vendetta's own, each with what it does",
    arrange: async (page) => { await field(page).click(); await page.keyboard.type("/"); await sleep(600); } },
  { slug: "mention-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "Typing @ in the message box lists agents to mention, each with its project and provider",
    arrange: async (page) => { await field(page).click(); await page.keyboard.type("Ask @"); await sleep(600); } },
  { slug: "quote-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "Replying to one message: the agent's reply quoted above the message box, and the answer typed under it",
    arrange: async (page) => { const m = lastMessage(page, "Move a booking"); await m.hover(); await m.getByRole("button", { name: "Reply" }).click(); await sleep(300); await page.keyboard.type("Add a screenshot of the button too."); await page.mouse.move(700, 120); } },
  { slug: "find-focus", world: "showcase", route: "#/topic/chief", view: MAIN, alt: "Search in a chat: the word refund typed, 3 of 3 matches, the current one outlined",
    arrange: async (page) => { await page.getByRole("button", { name: "Search in chat" }).click(); await sleep(300); await page.keyboard.type("refund"); await sleep(600); } },
  { slug: "chat-picture-focus", world: "showcase", route: "#/topic/s2", view: DIALOG, alt: "Choosing a chat's picture: none yet, emoji to pick from, any other emoji, or an uploaded image",
    arrange: async (page) => { await menu(page); await item(page, /Change picture/); } },
  { slug: "managers-focus", world: "showcase", route: "#/topic/s2", view: DIALOG, alt: "Choosing the managers an agent reports to",
    arrange: async (page) => { await menu(page); await item(page, /^Managers/); } },
  { slug: "team-model-focus", world: "showcase", route: "#/topic/growth", view: DIALOG, alt: "Team model and effort: what the agents a manager starts run on, per provider, with the server's default",
    arrange: async (page) => { await menu(page); await item(page, /Team model/); } },
  { slug: "alerts-focus", world: "showcase", route: "#/topic/chief", view: MAIN, alt: "An alert from a webhook and a running timer in a chat: the timer counts down to the board call and says when it rings" },

  // Voice.
  { slug: "voice-note-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "A voice note sent to an agent with its waveform, length, and transcript, marked accepted, and the agent's reply" },
  { slug: "listen-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "Listening to a reply: the player bar reads it aloud, with a scrubber, skip back and forward, pause, and speed",
    arrange: async (page) => { const m = lastMessage(page, "Move a booking"); await m.hover(); await m.getByRole("button", { name: "Listen" }).click(); await sleep(2200); await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur()); await page.mouse.move(700, 20); } },
  { slug: "voice-mode-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "Voice mode in a chat: a sheet with the microphone, Speak now, and Send now",
    arrange: async (page) => { await page.getByRole("button", { name: /Voice mode/ }).first().click(); await sleep(1500); } },
  { slug: "command-mode-focus", world: "showcase", route: "#/command", view: SMALL, alt: "Command mode: the Master listens, with the last question and its answer in large type, and Mute, Repeat, and End" },
  { slug: "master-focus", world: "showcase", route: "#/topic/master", view: MAIN, alt: "The Master's chat: a question about the whole company and its answer across the teams" },

  // Media.
  { slug: "agent-photo-focus", world: "showcase", route: "#/topic/g1", view: MAIN, alt: "A screenshot an agent sent in its chat, the checkout it built, with its note under it" },
  { slug: "media-viewer-focus", world: "showcase", route: "#/topic/g1", view: SMALL, alt: "The media viewer on an agent's screenshot, with Mark, zoom, and download",
    arrange: async (page) => { await page.locator("[data-message] img").first().click(); await sleep(900); } },

  // Pages, apps, and the overview.
  { slug: "page-chat-focus", world: "showcase", route: "#/topic/growth", view: MAIN, alt: "A page an agent made, live inside its chat: three ways to price the team plan, each with a Choose button that answers the agent" },
  { slug: "overview-filter-focus", world: "showcase", route: "#/p/dashboard/overview", view: LANES, alt: "The overview filtered by harness: Any harness, Claude, Codex, or OMP, beside the project and team filters",
    arrange: async (page) => { await hook("/resources?on=0"); await page.reload(); await page.getByRole("button", { name: /Any harness/ }).click(); await sleep(500); } },
  { slug: "apps-focus", world: "showcase", route: "#/p/apps/apps", view: MAIN, alt: "Apps: the marketplace by source, Vendetta's own apps and the ones you made, each with a preview and its version",
    arrange: async (page) => { await page.getByText("Marketplace", { exact: true }).first().scrollIntoViewIfNeeded(); await scrollMain(page, 240); } },
  { slug: "changes-focus", world: "showcase", route: "#/p/diff/changes", view: MAIN, alt: "Changes: each agent's branch with its project, state, size, and age, filtered by project, agent, and state" },
  { slug: "calendar-focus", world: "showcase", route: "#/tasks", view: MAIN, alt: "Tasks on a week's calendar: scheduled tasks at their times and deadlines on their days",
    // The world's tasks fill next week.
    arrange: async (page) => { await page.locator("main").getByText("Calendar", { exact: true }).click(); await sleep(800); await page.getByRole("button", { name: "Next week" }).click(); await sleep(800); } },

  // History, layouts, and projects.
  { slug: "history-focus", world: "showcase", route: "#/topic/x1", view: SIDE, alt: "History in place of the chat list: live and ended conversations newest first, and an ended one open beside it",
    arrange: async (page) => { await page.keyboard.press("Escape"); await page.keyboard.press("h"); await sleep(600); const ended = page.getByText("Q3 churn report").first(); await ended.scrollIntoViewIfNeeded(); } },
  { slug: "projects-layout-focus", world: "showcase", route: "#/project/northwind", view: SIDE, alt: "The chat list by project: northwind with its state counts and its teams unfolded, and the project's page beside it",
    arrange: async (page) => { await byProject(page); } },
  { slug: "drafts-focus", world: "showcase", route: "#/topic/st", view: SIDE, alt: "A draft kept in its chat: back from another chat, the words typed before are still in the message box",
    arrange: async (page) => {
      await field(page).click(); await page.keyboard.type("Rank the pages people open from support replies first."); await sleep(500);
      for (const title of ["Chief of staff", "Search tuning"]) { await page.locator("a, button").filter({ hasText: title }).first().click(); await sleep(800); }
    } },
  { slug: "project-settings-focus", world: "showcase", route: "#/project/northwind", view: DIALOG, alt: "A project's settings: its name, colour, and default place",
    arrange: async (page) => { await page.locator("main").getByRole("button", { name: "Settings" }).click(); await sleep(700); } },
  { slug: "jump-focus", world: "showcase", route: "#/topic/chief", view: DIALOG, alt: "Jumping to a chat by name: Ctrl+K opens a list that narrows as you type",
    arrange: async (page) => { await page.keyboard.press("Escape"); await page.keyboard.press("Control+k"); await sleep(400); await page.keyboard.type("lead"); await sleep(600); } },

  // Keys and settings.
  { slug: "shortcuts-focus", world: "showcase", route: "#/", view: { w: 1200, h: 780, scale: 2, crop: { x: 100, y: 40, w: 1000, h: 700 } }, alt: "Keyboard shortcuts: a key for every screen, chat action, and list row",
    arrange: async (page) => { await page.keyboard.press("?"); await sleep(500); } },
  { slug: "rebind-focus", world: "showcase", route: "#/shortcuts", view: MAIN, alt: "Settings, Shortcuts: each shortcut with its key, Change and Clear, and Reset all" },
  { slug: "settings-focus", world: "showcase", route: "#/settings", view: MAIN, alt: "Settings: the server this browser is connected to, its look, and how its chats read" },
  { slug: "appearance-focus", world: "showcase", route: "#/settings", view: MAIN, alt: "Settings, Appearance: system, light, or dark, the app colour, and matching project colours",
    arrange: async (page) => { await settingsTo(page, "Appearance"); } },
  { slug: "notifications-focus", world: "showcase", route: "#/settings", view: MAIN, alt: "Settings, Notifications and Alerts: desktop and push notifications, alert sounds to try, and alerts in the background",
    arrange: async (page) => { await settingsTo(page, "Notifications"); } },
  { slug: "pair-focus", world: "showcase", route: "#/", view: SMALL, alt: "Pairing a browser: the server's address and the code from the worker",
    arrange: async (page) => { await page.evaluate(() => localStorage.clear()); await page.reload(); await sleep(1500); } },

  // Shared chats.
  { slug: "shared-chat-focus", world: "friends", route: "#/topic/tm1", view: MAIN, alt: "A chat shared with two friends: each one's message is marked with their name, and the agent answers them by name" },

  // What the agent is doing, more of it.
  { slug: "background-focus", world: "showcase", route: "#/topic/bg", view: MAIN, alt: "An agent whose turn ended but whose background jobs still run: the working line reads Background, 2 jobs, 12 minutes" },
  { slug: "startup-focus", world: "showcase", route: "#/topic/tax", view: MAIN, alt: "A new agent that didn't start: the line on the message box says why, with Retry" },
  { slug: "stale-focus", world: "showcase", route: "#/topic/st", view: SIDE, alt: "An agent whose status went quiet, with what it is at open under its name: how long its status has been stale, instead of a guess that it is idle",
    arrange: async (page) => { await page.locator("button.chat__about").click(); await sleep(800); } },
  { slug: "collapse-focus", world: "showcase", route: "#/topic/r1", view: MAIN, alt: "A turn's steps folded: one row for each run of them, counting the thoughts, reads, edits, and commands in it" },
  { slug: "manager-relay-focus", world: "showcase", route: "#/topic/eng", view: MAIN, alt: "A manager's chat: its muted members' turn ends arrive as a team update, and the manager reads them before it reports" },
  { slug: "auto-delete-focus", world: "showcase", route: "#/topic/x1", view: SIDE, alt: "History with a stopped conversation open: auto-delete marks it Deletes soon in its row",
    arrange: async (page) => { await page.keyboard.press("Escape"); await page.keyboard.press("h"); await sleep(600); await page.getByText("Q3 churn report").first().scrollIntoViewIfNeeded(); } },
  { slug: "providers-focus", world: "showcase", route: "#/", view: DIALOG, alt: "Choosing the harness for a new agent: Claude, Codex, OMP, or OpenCode, each with its logo",
    arrange: async (page) => { await page.keyboard.press("n"); await sleep(900); await page.getByRole("textbox", { name: "First message" }).click(); await page.keyboard.type("Compare our signup funnel with last month's."); await page.getByRole("button", { name: /^Harness/ }).first().click(); await sleep(600); } },

  // Questions and the chat, more of it.
  { slug: "unanswerable-focus", world: "showcase", route: "#/topic/s1", view: MAIN, alt: "A question that can no longer be answered: its buttons are gone and the card says the agent restarted; nothing was sent",
    // The mock keeps the card resolved, so the second theme's take finds no button; both drop the toast.
    arrange: async (page) => { await beat("unanswerable"); const option = page.getByText("Leave it to me").last(); if (await option.count()) await option.click(); await sleep(600); await beat("rested"); await sleep(600); await page.locator("[role=status], .toast").first().waitFor({ state: "detached", timeout: 10000 }).catch(() => {}); } },
  { slug: "command-approval-focus", world: "showcase", route: "#/command", view: SMALL, alt: "Command mode with an approval pinned on top: Allow once or Deny with A or D, or say allow or deny",
    arrange: async (page) => { if (!(await page.locator(".command-screen").count())) await page.goto(page.url().replace(/#.*/, "#/command")); await page.locator(".command-screen__reply").first().waitFor(); await sleep(800); } },
  { slug: "format-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "The message box with selected text and its format bar: bold, italic, strikethrough, code, link, quote, list, and code block",
    arrange: async (page) => {
      await field(page).click();
      await page.keyboard.type("Link the ");
      await page.keyboard.press("Control+b"); await page.keyboard.type("Move a booking"); await page.keyboard.press("Control+b");
      await page.keyboard.type(" page from the confirmation email");
      await page.keyboard.down("Shift"); for (let i = 0; i < 18; i++) await page.keyboard.press("ArrowLeft"); await page.keyboard.up("Shift");
      await sleep(600);
    } },
  { slug: "chat-link-focus", world: "showcase", route: "#/topic/chief", view: MAIN, alt: "A link from one chat to another: the Chief of staff's message links to the reply in Refund flow that explains the double charge" },
  { slug: "banner-focus", world: "showcase", route: "#/topic/s2", view: MAIN, prefs: { notifications: "true" }, alt: "A banner at the top for a message in another chat, the Chief of staff's, while you read this one",
    arrange: async (page) => { await sleep(500); await beat("elsewhere"); await sleep(900); } },
  { slug: "quiet-note-focus", world: "showcase", route: "#/topic/e2", view: MAIN, alt: "A quiet note in a chat, Reloaded to pick up new tools: shown in grey, with no notification and not counted as unread" },
  { slug: "pin-chat-focus", world: "showcase", route: "#/topic/chief", view: SIDE, alt: "A chat row's menu with Pin, Mute, Keep, and Mark as read, beside a preview of the chat",
    arrange: async (page) => { await page.getByText("Chief of staff", { exact: true }).first().click({ button: "right" }); await sleep(500); await page.getByRole("menuitem", { name: "Pin" }).hover(); await sleep(400); } },

  // Voice and photos.
  { slug: "voice-call-focus", world: "showcase", route: "#/topic/eng", view: MAIN, alt: "A voice call about the Engineering lead's work: it listens, and the working line above shows what the agent is doing",
    arrange: async (page) => { await beat("calls"); await page.reload(); await sleep(2000); await page.getByRole("button", { name: /Voice mode/ }).first().click(); await sleep(5000); } },
  { slug: "attach-focus", world: "showcase", route: "#/topic/g1", view: MAIN, alt: "A screenshot attached to the message box, waiting to be sent with the next message",
    arrange: async (page) => { await page.locator("input[type=file]").first().setInputFiles(join(import.meta.dir, "../../worlds/assets/northwind-checkout.png")); await sleep(1500); } },
  { slug: "photo-editor-focus", world: "showcase", route: "#/topic/g1", view: SMALL, alt: "The photo editor before sending: pen, rectangle, ellipse, arrow, text, and crop, with colours and sizes",
    arrange: async (page) => { await page.locator("input[type=file]").first().setInputFiles(join(import.meta.dir, "../../worlds/assets/northwind-checkout.png")); await sleep(1500); await page.locator("[aria-label=Attachments] img").first().click(); await sleep(1500); } },

  // Pages, apps, changes, and schedules, more of them.
  { slug: "pin-page-focus", world: "showcase", route: "#/topic/growth", view: MAIN, alt: "A page pinned above the chat's messages: Pricing options stays in reach while the chat goes on" },
  { slug: "give-app-focus", world: "showcase", route: "#/p/apps/apps", view: MAIN, alt: "An app's page: Send to an agent, New agent with it, its preview, and what it does",
    arrange: async (page) => { await page.getByText("Board", { exact: true }).nth(1).click(); await sleep(1500); } },
  { slug: "comments-follow-focus", world: "showcase", route: "#/p/diff/changes", view: MAIN, alt: "Review threads on revision 2 of a change: one followed its line to where the code moved, one made on r1 is marked outdated",
    arrange: async (page) => { await page.getByText("Key charges by the webhook").first().click(); await sleep(1500); } },
  { slug: "project-file-focus", world: "showcase", route: "#/project/northwind", view: MAIN, alt: "A project's vendetta.toml on its page: trusted, with a new QA lead waiting for Approve, and the schedules it declares" },
  { slug: "follow-up-focus", world: "showcase", route: "#/schedules", view: MAIN, alt: "A follow-up an agent scheduled for itself: once, today, resuming its own conversation with the prompt it left",
    arrange: async (page) => { await page.getByText("refund-flow-follow-up").first().click(); await sleep(800); } },
  { slug: "schedule-target-focus", world: "showcase", route: "#/schedules", view: DIALOG, alt: "A new schedule's agent: a new one each time, the same agent each time, or resuming one conversation by its session",
    arrange: async (page) => { await page.getByRole("button", { name: /New schedule/ }).click(); await sleep(800); await page.getByRole("radio", { name: "Resume one" }).click().catch(() => page.getByText("Resume one", { exact: true }).click()); await sleep(500); } },
  { slug: "restart-notice-focus", world: "showcase", route: "#/p/dashboard/overview", view: LANES, alt: "The overview's notices opened: a host low on memory and disk, Restart the worker because it still runs the old build, and a project file change",
    arrange: async (page) => { await hook("/ui?replaced=1"); await sleep(1200); await page.getByText(/^\d+ more$/).first().click(); await sleep(500); } },

  // Machines and listening.
  { slug: "resources-focus", world: "showcase", route: "#/p/resources/resources", view: MAIN, alt: "Resources: each host's CPU, memory, and disk, the warnings first, and a host that is unreachable" },
  { slug: "scopes-focus", world: "showcase", route: "#/p/resources/resources", view: MAIN, alt: "One host open on Resources: its load and disks over 15 minutes, and each agent's CPU and memory by its own scope",
    arrange: async (page) => { await page.getByText("desk", { exact: true }).nth(3).click(); await sleep(1000); await scrollMain(page, 300); } },
  { slug: "listening-focus", world: "showcase", route: "#/settings", view: MAIN, alt: "Settings, Listening: replies are read with the server's voice, cached in the browser so a replay is instant",
    arrange: async (page) => { await settingsTo(page, "Listening"); } },

  // A project shared with you.
  { slug: "shared-with-you-focus", world: "friends", route: "#/topic/tb1", view: SIDE, alt: "A project Tom shares with you: listed under his name, his own prompts marked From Tom, and your question answered in the same chat" },

  // Video.
  { slug: "marks-video-focus", world: "video", route: "#/topic/lf1", view: SMALL, alt: "Marking a video an agent sent: the frame, its timeline, Box and Highlight to draw on a frame, and its narration cues to edit",
    arrange: async (page) => { await page.getByRole("button", { name: /full ?screen|expand|open/i }).first().click(); await sleep(900); await page.getByRole("dialog", { name: "Photos and videos" }).getByRole("button", { name: "Mark", exact: true }).click(); await sleep(3000); } },
  { slug: "captions-focus", world: "video", route: "#/topic/lf1", view: SMALL, alt: "A video in the viewer with its captions menu: off, the narration, or the on-screen text",
    arrange: async (page) => { await page.getByRole("button", { name: /full ?screen|expand|open/i }).first().click(); await sleep(900); await page.getByRole("dialog", { name: "Photos and videos" }).getByRole("button", { name: /^Captions/ }).click(); await sleep(700); } },
  { slug: "video-chat-focus", world: "video", route: "#/topic/lf1", view: MAIN, alt: "A video an agent sent, playing in its chat, and the sound effect it made beside it" },

  // One moment of four clips, in both themes, for the home page's stage: what matters lies at the left.
  { slug: "overview-answer-still", world: "dev", route: "#/p/dashboard/overview", view: LANES, alt: "The overview: an agent's question waits in Needs you with its three answers on the card, beside the agents that work",
    arrange: async (page) => { await page.locator("main").getByRole("button", { name: "Redis", exact: true }).hover(); await sleep(400); } },
  { slug: "team-tree-still", world: "company", route: "#/project/northwind", view: TALL, alt: "A company's agents as a tree: the chief of staff, three leads under it, and each lead's members with their states" },
  { slug: "change-diff-full-still", world: "dev", route: "#/p/diff/changes", view: main(700), alt: "An agent's change as a side-by-side diff, with a question being written on one of its new lines",
    arrange: async (page) => {
      await page.getByRole("main").getByText("Stop session_expires racing the lease timer").click();
      await page.getByRole("button", { name: "Mark new 47" }).click();
      await page.getByRole("textbox", { name: "Note", exact: true }).fill("Is one tick enough on a slow CI runner?");
      await sleep(400);
    } },
  { slug: "plugin-page-still", world: "dev", route: "#/", view: MAIN, alt: "A plugin's own page in the web client: the week's deploys, each with its state and how long it took",
    arrange: async (page) => { await beat("plugin"); await page.locator(".rail").getByRole("button", { name: /^Deploys/ }).click(); await page.getByRole("main").getByText("Retry budget for outbound calls").waitFor(); await sleep(400); } },
];

const browser = await launch();
const failed: string[] = [];
for (const take of takes.toSorted((a, b) => a.world.localeCompare(b.world))) {
  if (only && !only.split(",").some((part) => take.slug.includes(part))) continue;
  // A fresh world each time: what one take changed would show in the next.
  await up(take.world, take.env);
  const meta: Meta = { ...web, alt: take.alt };
  try {
    await still(browser, take.slug, meta, { ...take.view, route: take.route, prefs: take.prefs, fresh: take.changes ? () => up(take.world, take.env) : undefined }, take.arrange);
  } catch (error) {
    failed.push(`${take.slug}: ${String(error).slice(0, 200)}`);
  }
}
await browser.close();
down();
if (failed.length) console.error("failed:\n" + failed.join("\n"));
checkLeaks();
process.exit(failed.length ? 1 : 0);
