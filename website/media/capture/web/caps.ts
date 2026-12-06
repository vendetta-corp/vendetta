// One focused desktop still per capability the site lists, where the web client can show it:
// a 920 px view of the window without its sidebar (or with it, where the sidebar is the point),
// dark and light. bun media/capture/web/caps.ts [slug-part]
// DRAFT=DIR shoots each once at 1x into DIR and publishes nothing.
// Needs the mock of the current product (VENDETTA_WEB, media/README.md).
import { join } from "node:path";
import { type Meta, type OpenOptions, type Page, beat, checkLeaks, down, hook, launch, open, still, up } from "./lib";

const only = process.argv[2];
const draft = process.env.DRAFT;
const web = { surface: "web", frame: "browser" } as const;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** The chat or page without the sidebar. */
const MAIN: OpenOptions = { w: 1200, h: 700, scale: 2, crop: { x: 281, y: 0, w: 919, h: 700 } };
/** The sidebar and the start of the chat beside it. */
const SIDE: OpenOptions = { w: 1200, h: 700, scale: 2, crop: { x: 0, y: 0, w: 919, h: 700 } };
/** The chat with its detail column, without the sidebar. */
const PANEL: OpenOptions = { w: 1440, h: 760, scale: 2, crop: { x: 281, y: 0, w: 1159, h: 760 } };
/** The new agent dialog over the overview. */
const COMPOSE: OpenOptions = { w: 1200, h: 700, scale: 2, crop: { x: 180, y: 34, w: 840, h: 630 } };
/** A dialog in the middle of the window. */
const DIALOG: OpenOptions = { w: 1200, h: 700, scale: 2, crop: { x: 140, y: 0, w: 919, h: 700 } };
/** The chat without the sidebar, tall enough for its whole menu. */
const TALL: OpenOptions = { w: 1200, h: 780, scale: 2, crop: { x: 281, y: 0, w: 919, h: 780 } };
/** A small window. */
const SMALL: OpenOptions = { w: 920, h: 620, scale: 2 };
/** A menu that opens left of the dialog it belongs to. */
const LEFT: OpenOptions = { w: 1200, h: 700, scale: 2, crop: { x: 100, y: 0, w: 919, h: 700 } };

type Take = { slug: string; world: string; route: string; view: OpenOptions; alt: string; prefs?: Record<string, string>; env?: Record<string, string>; arrange?: (page: Page) => Promise<void> };

const field = (page: Page) => page.getByRole("textbox", { name: /^(Message|Your answer|Queue a message)/ }).last();
const menu = async (page: Page) => {
  await page.getByRole("button", { name: "More", exact: true }).last().click();
  await sleep(400);
};
const item = async (page: Page, label: RegExp | string) => {
  await page.getByRole("menuitem", { name: label }).first().click();
  await sleep(700);
};
const newAgent = async (page: Page, project = true) => {
  await page.keyboard.press("n");
  await sleep(900);
  if (project) {
    await page.getByRole("button", { name: /Chats/ }).last().click();
    await sleep(300);
    await page.getByText("~/projects/northwind").last().click();
    await sleep(300);
  }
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
    arrange: async (page) => { await newAgent(page); await page.getByRole("textbox", { name: "First message" }).click(); await page.keyboard.type("Add a waitlist to fully booked classes, with an email when a spot opens."); } },
  { slug: "pick-place-focus", world: "showcase", route: "#/", view: COMPOSE, alt: "Where a new agent runs: the list of places for the northwind project, this host first, then other hosts and their checkouts",
    arrange: async (page) => { await newAgent(page); await page.getByRole("button", { name: /^Place:/ }).first().click(); await sleep(600); } },
  { slug: "new-manager-focus", world: "showcase", route: "#/", view: COMPOSE, alt: "The new agent composer set to start a manager: its request, and the team's provider, model, and effort under it",
    arrange: async (page) => { await newAgent(page); await page.getByRole("button", { name: /^Type:/ }).click(); await sleep(400); await page.locator('[role^="menuitem"]').filter({ hasText: "Manager" }).first().evaluate((el) => (el as HTMLElement).click()); await sleep(400); await page.getByRole("textbox", { name: "Request" }).click(); await page.keyboard.type("Run the growth experiments for December and report to me each Friday."); await sleep(300); } },

  // What the agent is doing.
  { slug: "working-turn-focus", world: "showcase", route: "#/topic/r1", view: MAIN, alt: "A turn in progress: the agent's replies, its thinking set apart, the tool calls it made, the working line with how long it has worked, and three subagents with what each is doing" },
  { slug: "plan-focus", world: "showcase", route: "#/topic/eng", view: MAIN, alt: "A manager's plan above the message box: what is done, what is under way, and what is next",
    arrange: async (page) => { await page.getByRole("button", { name: "Show Progress" }).first().click(); await sleep(600); } },
  { slug: "terminal-view-focus", world: "showcase", route: "#/topic/r1", view: MAIN, alt: "A read-only snapshot of a running agent's terminal, opened from its chat, with Refresh",
    arrange: async (page) => { await page.getByRole("button", { name: /terminal/i }).first().click(); await sleep(1200); } },
  { slug: "limits-focus", world: "showcase", route: "#/topic/lim", view: PANEL, alt: "An agent at its usage limit: the chat header says when it resets, and the detail column shows its model, context, and the 5-hour and weekly limits" },

  // Questions.
  { slug: "question-steps-focus", world: "showcase", route: "#/topic/pm", view: MAIN, alt: "A question in two steps: 1 of 2, which customers move first, with a recommended option, Other / custom, and a note" },
  { slug: "custom-answer-focus", world: "showcase", route: "#/topic/pm", view: MAIN, alt: "Answering a question in your own words: Other / custom opens the message box for the answer",
    arrange: async (page) => { await page.getByRole("button", { name: /Other \/ custom/ }).last().click(); await sleep(500); await page.keyboard.type("Everyone at renewal, but give annual customers a month free."); await sleep(3500); } },
  { slug: "terminal-prompt-focus", world: "showcase", route: "#/topic/ef", view: MAIN, alt: "Claude's own confirmation from its terminal as a card in the chat: make this edit to the invoice template, allow all edits this session, or tell Claude what to do instead" },
  { slug: "waiting-message-focus", world: "showcase", route: "#/topic/pm", view: MAIN, alt: "A message sent while a question is open waits behind it, marked Waiting, with Cancel",
    arrange: async (page) => { await field(page).click(); await page.keyboard.type("Also check what the annual plan does to the Stripe tax settings."); await page.keyboard.press("Enter"); await sleep(1200); } },

  // The chat.
  { slug: "chat-menu-focus", world: "showcase", route: "#/topic/e1", view: TALL, alt: "A chat's menu: Interrupt, voice mode, search, rename, picture, mute, keep or make ephemeral, the terminal and changes, restart, stop, and delete",
    arrange: async (page) => { await menu(page); } },
  { slug: "slash-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "Typing / in the message box lists the agent's slash commands and Vendetta's own, each with what it does",
    arrange: async (page) => { await field(page).click(); await page.keyboard.type("/"); await sleep(600); } },
  { slug: "mention-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "Typing @ in the message box lists agents to mention, each with its project and provider",
    arrange: async (page) => { await field(page).click(); await page.keyboard.type("Ask @"); await sleep(600); } },
  { slug: "quote-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "Replying to one message: the agent's reply quoted above the message box, and the answer typed under it",
    arrange: async (page) => { const m = lastMessage(page, "Move a booking"); await m.hover(); await m.getByRole("button", { name: "Reply" }).click(); await sleep(300); await page.keyboard.type("Add a screenshot of the button too."); await page.mouse.move(700, 120); } },
  { slug: "find-focus", world: "showcase", route: "#/topic/chief", view: MAIN, alt: "Search in a chat: the word refund typed, 2 of 2 matches, the current one outlined",
    arrange: async (page) => { await page.getByRole("button", { name: /search/i }).first().click(); await sleep(300); await page.keyboard.type("refund"); await sleep(600); } },
  { slug: "chat-picture-focus", world: "showcase", route: "#/topic/s2", view: DIALOG, alt: "Choosing a chat's picture: its initials now, emoji to pick from, any other emoji, or an uploaded image",
    arrange: async (page) => { await menu(page); await item(page, /Change picture/); } },
  { slug: "managers-focus", world: "showcase", route: "#/topic/s2", view: DIALOG, alt: "Choosing the managers an agent reports to",
    arrange: async (page) => { await page.locator("aside, nav").getByText("Help centre", { exact: true }).first().click({ button: "right" }); await sleep(400); await item(page, /^Managers/); } },
  { slug: "team-model-focus", world: "showcase", route: "#/topic/growth", view: DIALOG, alt: "Team model and effort: what the agents a manager starts run on, per provider, with the server's default",
    arrange: async (page) => { await menu(page); await item(page, /Team model/); } },
  { slug: "alerts-focus", world: "showcase", route: "#/topic/chief", view: MAIN, alt: "An alert from a webhook and a running timer in a chat: the timer counts down to the board call and says when it rings" },

  // Voice.
  { slug: "voice-note-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "A voice note sent to an agent with its waveform, length, and transcript, marked accepted, and the agent's reply" },
  { slug: "listen-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "Listening to a reply: the player bar reads it aloud, with a scrubber, skip back and forward, pause, and speed",
    arrange: async (page) => { const m = lastMessage(page, "Move a booking"); await m.hover(); await m.getByRole("button", { name: "Listen" }).click(); await sleep(2200); await page.mouse.move(700, 120); } },
  { slug: "voice-mode-focus", world: "showcase", route: "#/topic/s2", view: MAIN, alt: "Voice mode in a chat: a sheet with the microphone, Speak now, and Send now",
    arrange: async (page) => { await page.getByRole("button", { name: /Voice mode/ }).first().click(); await sleep(1500); } },
  { slug: "command-mode-focus", world: "showcase", route: "#/command", view: SMALL, alt: "Command mode: the Master listens, with the last question and its answer in large type, and Mute, Repeat, and End" },
  { slug: "master-focus", world: "showcase", route: "#/topic/master", view: MAIN, alt: "The Master's chat: a question about the whole company and its answer across the teams" },

  // Media.
  { slug: "agent-photo-focus", world: "showcase", route: "#/topic/g1", view: MAIN, alt: "A screenshot an agent sent in its chat, the checkout it built, with its note under it" },
  { slug: "media-viewer-focus", world: "showcase", route: "#/topic/g1", view: MAIN, alt: "The media viewer on an agent's screenshot, with Mark, zoom, and download",
    arrange: async (page) => { await page.locator("[data-message] img").first().click(); await sleep(900); } },

  // Pages, apps, and the overview.
  { slug: "page-chat-focus", world: "showcase", route: "#/topic/growth", view: MAIN, alt: "A page an agent made, live inside its chat: three ways to price the team plan, each with a Choose button that answers the agent" },
  { slug: "overview-filter-focus", world: "showcase", route: "#/p/dashboard/overview", view: MAIN, alt: "The overview filtered by provider: Any provider, Claude, Codex, or OMP, beside the project and team filters",
    arrange: async (page) => { await page.getByRole("button", { name: /Any provider/ }).click(); await sleep(500); } },
  { slug: "apps-focus", world: "showcase", route: "#/p/apps/apps", view: MAIN, alt: "Apps: the marketplace by source, Vendetta's own apps and the ones you made, each with a preview and its version",
    arrange: async (page) => { await page.getByText("Marketplace", { exact: true }).first().scrollIntoViewIfNeeded(); await scrollMain(page, 240); } },
  { slug: "changes-focus", world: "showcase", route: "#/p/diff/changes", view: MAIN, alt: "Changes: each agent's branch with its project, state, size, and age, filtered by project, agent, and state" },
  { slug: "calendar-focus", world: "showcase", route: "#/tasks", view: MAIN, alt: "Tasks on a week's calendar: scheduled tasks at their times and deadlines on their days",
    arrange: async (page) => {
      await page.locator('[title="Calendar"]').first().click();
      await sleep(800);
      // The world's tasks fill next week: the arrow right of the month.
      const box = (await page.getByText(/^[A-Z][a-z]+ 20\d\d$/).first().boundingBox())!;
      await page.mouse.click(box.x + box.width + 22, box.y + box.height / 2);
      await sleep(800);
    } },

  // History, layouts, and projects.
  { slug: "history-focus", world: "showcase", route: "#/topic/x1", view: SIDE, alt: "History in the sidebar: live and ended conversations newest first, and an ended one open beside it",
    arrange: async (page) => { await page.keyboard.press("Escape"); await page.keyboard.press("h"); await sleep(600); const ended = page.getByText("Q3 churn report").first(); await ended.scrollIntoViewIfNeeded(); } },
  { slug: "projects-layout-focus", world: "showcase", route: "#/project/northwind", view: SIDE, alt: "The Projects layout: projects in the sidebar with their state counts, and the northwind project's page beside it",
    arrange: async (page) => { await page.keyboard.press("Escape"); await page.keyboard.press("p"); await sleep(600); } },
  { slug: "drafts-focus", world: "showcase", route: "#/topic/s2", view: SIDE, alt: "A draft left in a chat: its row in the sidebar reads Draft with the start of what was typed",
    arrange: async (page) => { await field(page).click(); await page.keyboard.type("Add a screenshot of the button too."); await sleep(300); await page.getByText("Inbox triage").first().click(); await sleep(800); } },
  { slug: "project-settings-focus", world: "showcase", route: "#/project/northwind", view: DIALOG, alt: "A project's settings: its name, colour, and default place",
    arrange: async (page) => { await page.getByRole("button", { name: "Settings" }).first().click(); await sleep(700); } },
  { slug: "jump-focus", world: "showcase", route: "#/topic/chief", view: DIALOG, alt: "Jumping to a chat by name: Ctrl+K opens a list that narrows as you type",
    arrange: async (page) => { await page.keyboard.press("Escape"); await page.keyboard.press("Control+k"); await sleep(400); await page.keyboard.type("lead"); await sleep(600); } },

  // Keys and settings.
  { slug: "shortcuts-focus", world: "showcase", route: "#/", view: { w: 1200, h: 780, scale: 2, crop: { x: 100, y: 40, w: 1000, h: 700 } }, alt: "Keyboard shortcuts: a key for every screen, chat action, and list row",
    arrange: async (page) => { await page.keyboard.press("?"); await sleep(500); } },
  { slug: "rebind-focus", world: "showcase", route: "#/shortcuts", view: MAIN, alt: "Settings, Shortcuts: each shortcut with its key, Change and Clear, and Reset all" },
  { slug: "settings-focus", world: "showcase", route: "#/settings", view: MAIN, alt: "Settings: Advanced on, the server this browser is connected to, and the GitHub connection" },
  { slug: "appearance-focus", world: "showcase", route: "#/settings", view: MAIN, alt: "Settings, Appearance: system, light, or dark, the app colour, and matching project colours",
    arrange: async (page) => { await settingsTo(page, "Appearance"); } },
  { slug: "notifications-focus", world: "showcase", route: "#/settings", view: MAIN, alt: "Settings, Notifications and Alerts: desktop and push notifications, alert sounds to try, and alerts in the background",
    arrange: async (page) => { await settingsTo(page, "Notifications"); } },
  { slug: "pair-focus", world: "showcase", route: "#/", view: SMALL, alt: "Pairing a browser: the server's address and the code from the worker",
    arrange: async (page) => { await page.evaluate(() => localStorage.clear()); await page.reload(); await sleep(1500); } },

  // People and sharing (the product's own people, as its mock has them).
  { slug: "sharing-focus", world: "friends", route: "#/people", view: MAIN, alt: "Sharing: you, everyone, and each person with what they get, and the agents and passwords this worker shares" },
  { slug: "person-focus", world: "friends", route: "#/people", view: MAIN, alt: "One person's page: their address with Connect a device, the projects they and you share, their own Master, and what they get",
    arrange: async (page) => { await page.getByText("Tom", { exact: true }).locator("visible=true").first().click(); await sleep(800); } },
  { slug: "person-sharing-focus", world: "friends", route: "#/people", view: MAIN, alt: "What one person gets: switches for the Claude login, Git, voice, skills, MCP servers, and passwords",
    arrange: async (page) => { await page.getByText("Tom", { exact: true }).locator("visible=true").first().click(); await sleep(800); await page.getByText(/^For every project Tom makes/).first().evaluate((el) => el.scrollIntoView({ block: "start" })); await scrollMain(page, -90); } },
  { slug: "add-person-focus", world: "friends", route: "#/people", view: DIALOG, alt: "Adding a person: their name, and what they get to start with: Claude, Git, voice, and their own Master",
    arrange: async (page) => { await page.getByRole("button", { name: "Add person" }).click(); await sleep(500); await page.getByLabel("Name").fill("Nadia"); await sleep(300); } },
  { slug: "connect-device-focus", world: "friends", route: "#/people", view: DIALOG, alt: "Connecting a person's device: the address and a code to enter, as a QR code and an invite to send",
    arrange: async (page) => { await page.getByText("Tom", { exact: true }).locator("visible=true").first().click(); await sleep(600); await page.getByRole("button", { name: /Connect a device/ }).first().click(); await sleep(900); } },
  { slug: "share-project-focus", world: "friends", route: "#/topic/tm1", view: DIALOG, env: { FRIENDS_BEFORE_RUI: "1" }, alt: "Sharing a project from its chat: what they can do in it, and who to add",
    arrange: async (page) => { await page.getByRole("button", { name: /^Share/ }).first().click(); await sleep(800); } },
  { slug: "shared-chat-focus", world: "friends", route: "#/topic/tm1", view: MAIN, alt: "A chat shared with two friends: each one's message is marked with their name, and the agent answers them by name" },
  { slug: "hosts-focus", world: "friends", route: "#/hosts", view: MAIN, alt: "Hosts: this worker's virtual machines with their state and sizes, one open with its actions",
    arrange: async (page) => { await page.getByText("lab", { exact: true }).first().click(); await sleep(800); } },

  // What the agent is doing, more of it.
  { slug: "background-focus", world: "showcase", route: "#/topic/bg", view: MAIN, alt: "An agent whose turn ended but whose background jobs still run: the working line reads Background, 2 jobs, 12 minutes" },
  { slug: "startup-focus", world: "showcase", route: "#/topic/tax", view: MAIN, alt: "A new agent that didn't start: the bar above the message box says why, with Retry, and a message typed meanwhile waits in the queue" },
  { slug: "stale-focus", world: "showcase", route: "#/topic/st", view: SIDE, alt: "An agent whose status went quiet: its row and its chat say Status stale for 3h instead of guessing it is idle" },
  { slug: "collapse-focus", world: "showcase", route: "#/topic/r1", view: MAIN, alt: "In-between responses folded: the turn so far is one row saying how many there were and what the agent is on now",
    arrange: async (page) => { await page.evaluate(() => localStorage.setItem("vendetta.foldResponses", "true")); await page.reload(); await sleep(1500); } },
  { slug: "manager-relay-focus", world: "showcase", route: "#/topic/eng", view: MAIN, alt: "A manager's chat: its muted members' turn ends arrive as a team update, and the manager reads them before it reports" },
  { slug: "auto-delete-focus", world: "showcase", route: "#/topic/x1", view: SIDE, alt: "History with a stopped conversation open: auto-delete marks it Deletes soon, in its row and its header",
    arrange: async (page) => { await page.keyboard.press("Escape"); await page.keyboard.press("h"); await sleep(600); await page.getByText("Q3 churn report").first().scrollIntoViewIfNeeded(); } },
  { slug: "providers-focus", world: "showcase", route: "#/", view: LEFT, alt: "Choosing the provider for a new agent: Claude, Codex, OMP, or OpenCode, each with its mark",
    arrange: async (page) => { await page.keyboard.press("n"); await sleep(900); await page.getByRole("textbox", { name: "First message" }).click(); await page.keyboard.type("Compare our signup funnel with last month's."); await page.getByRole("button", { name: /^Provider/ }).first().click(); await sleep(600); } },

  // Questions and the chat, more of it.
  { slug: "unanswerable-focus", world: "showcase", route: "#/topic/s1", view: MAIN, alt: "A question that can no longer be answered: its buttons are gone and the card says the agent restarted; nothing was sent",
    // The mock keeps the card resolved, so the second theme's take finds no button; both drop the toast.
    arrange: async (page) => { await beat("unanswerable"); const option = page.getByText("Leave it to me").last(); if (await option.count()) await option.click(); await sleep(1200); await page.locator("[role=status], .toast").first().waitFor({ state: "detached", timeout: 10000 }).catch(() => {}); } },
  { slug: "command-approval-focus", world: "showcase", route: "#/command", view: SMALL, alt: "Command mode with an approval pinned on top: Allow once or Deny with A or D, or say allow or deny" },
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
  { slug: "home-pins-focus", world: "showcase", route: "#/settings", view: MAIN, alt: "Settings, Home Screen: the pages and apps pinned to open full screen as their own web apps",
    arrange: async (page) => { await settingsTo(page, "Home Screen"); } },
  { slug: "give-app-focus", world: "showcase", route: "#/p/apps/apps", view: MAIN, alt: "An app's page: Send to an agent, New agent with it, its preview, and what it does",
    arrange: async (page) => { await page.getByText("Board", { exact: true }).nth(1).click(); await sleep(1500); } },
  { slug: "comments-follow-focus", world: "showcase", route: "#/p/diff/changes", view: MAIN, alt: "Review threads on revision 2 of a change: one followed its line to where the code moved, one made on r1 is marked outdated",
    arrange: async (page) => { await page.getByText("Key charges by the webhook").first().click(); await sleep(1500); } },
  { slug: "project-file-focus", world: "showcase", route: "#/project/northwind", view: MAIN, alt: "A project's vendetta.toml on its page: trusted, with a new QA lead waiting for Approve, and the schedules it declares" },
  { slug: "follow-up-focus", world: "showcase", route: "#/schedules", view: MAIN, alt: "A follow-up an agent scheduled for itself: once, today, resuming its own conversation with the prompt it left",
    arrange: async (page) => { await page.getByText("refund-flow-follow-up").first().click(); await sleep(800); } },
  { slug: "schedule-target-focus", world: "showcase", route: "#/schedules", view: DIALOG, alt: "A new schedule's agent: a new one each time, the same agent each time, or resuming one conversation by its session",
    arrange: async (page) => { await page.getByRole("button", { name: /New schedule/ }).click(); await sleep(800); await page.getByRole("radio", { name: "Resume one" }).click().catch(() => page.getByText("Resume one", { exact: true }).click()); await sleep(500); } },
  { slug: "restart-notice-focus", world: "showcase", route: "#/", view: MAIN, alt: "The overview's notices: a host low on memory and disk, Restart the worker because it still runs the old build, and a project file change",
    arrange: async (page) => { await hook("/ui?replaced=1"); await sleep(1200); } },

  // Settings, sharing, and machines as the admin.
  { slug: "resources-focus", world: "showcase", route: "#/p/resources/resources", view: MAIN, alt: "Resources: each host's CPU, memory, and disk, the warnings first, and a host that is unreachable" },
  { slug: "scopes-focus", world: "showcase", route: "#/p/resources/resources", view: MAIN, alt: "One host open on Resources: its load and disks over 15 minutes, and each agent's CPU and memory by its own scope",
    arrange: async (page) => { await page.getByText("desk", { exact: true }).nth(3).click(); await sleep(1000); await scrollMain(page, 300); } },
  { slug: "mcp-gateway-focus", world: "showcase", route: "#/p/vendetta/mcp-gateway", view: MAIN, alt: "The MCP gateway: the servers on this worker and their state, the other workers', and who gets which tools" },
  { slug: "plugins-focus", world: "showcase", route: "#/p/vendetta/plugins", view: MAIN, alt: "Plugins: one waiting for you to install with what it asks for, the installed ones with a switch, Update, and Remove, and the index's to review" },
  { slug: "grants-focus", world: "showcase", route: "#/p/vendetta/secrets", view: MAIN, alt: "Secrets: the grants agents hold, each with Revoke, and the activity of every read and save",
    arrange: async (page) => { await settingsTo(page, "Grants"); } },
  { slug: "tailnet-focus", world: "showcase", route: "#/people", view: MAIN, alt: "A person whose address on the tailnet isn't live yet, with Fix, beside their projects and what they get",
    arrange: async (page) => { await page.getByText("Jonas", { exact: true }).first().click(); await sleep(1000); } },
  { slug: "logins-focus", world: "showcase", route: "#/people", view: MAIN, alt: "What a person gets: your Claude login through the proxy, from this worker, and Git, so no token is copied to them",
    arrange: async (page) => { await page.getByText("Mira", { exact: true }).first().click(); await sleep(1000); await page.getByText(/^For every project Mira makes/).first().evaluate((el) => el.scrollIntoView({ block: "start" })); await scrollMain(page, -90); } },
  { slug: "fleet-focus", world: "showcase", route: "#/hosts", view: MAIN, alt: "Hosts across the fleet: each worker of the coordinator, desk and vm, with the VMs it made, and one open",
    arrange: async (page) => { await beat("fleet"); await page.reload(); await sleep(2500); await page.getByText("lab", { exact: true }).first().click(); await sleep(800); } },
  { slug: "listening-focus", world: "showcase", route: "#/settings", view: MAIN, alt: "Settings, Listening: replies are read with the server's voice, cached in the browser so a replay is instant",
    arrange: async (page) => { await settingsTo(page, "Listening"); } },

  // A project shared with you, and new sandbox projects.
  { slug: "shared-with-you-focus", world: "friends", route: "#/topic/tb1", view: SIDE, alt: "A project Tom shares with you: listed under his name, his own prompts marked From Tom, and your question answered in the same chat" },
  { slug: "ssh-sandbox-focus", world: "friends", route: "#/topic/tm1", view: DIALOG, alt: "A new sandbox project made on another host: Runs on lab, one of the hosts in the config",
    arrange: async (page) => { await page.getByText("New project", { exact: true }).first().click(); await sleep(1000); await page.getByLabel("Project name").fill("ski-trips"); await page.locator("dialog select, [role=dialog] select").nth(1).selectOption({ label: "lab" }).catch(async () => { const s = page.locator("select").nth(1); const opts = await s.locator("option").allTextContents(); await s.selectOption({ label: opts.find((o: string) => o.startsWith("lab"))! }); }); await sleep(600); } },
  { slug: "vm-sandbox-focus", world: "friends", route: "#/topic/tm1", view: DIALOG, alt: "A new sandbox project in a VM: the runtimes this host runs, with the VM's CPUs, memory, and disk",
    arrange: async (page) => { await page.getByText("New project", { exact: true }).first().click(); await sleep(1000); await page.getByLabel("Project name").fill("ski-trips"); const s = page.locator("select").nth(2); const opts = await s.locator("option").allTextContents(); await s.selectOption({ label: opts.find((o: string) => /^VM/.test(o))! }); await sleep(600); } },

  // Video.
  { slug: "marks-video-focus", world: "video", route: "#/topic/lf1", view: SMALL, alt: "Marking a video an agent sent: the frame, its timeline, Box and Highlight to draw on a frame, and its narration cues to edit",
    arrange: async (page) => { await page.getByRole("button", { name: /full ?screen|expand|open/i }).first().click(); await sleep(900); await page.getByRole("dialog", { name: "Photos and videos" }).getByRole("button", { name: "Mark", exact: true }).click(); await sleep(3000); } },
  { slug: "captions-focus", world: "video", route: "#/topic/lf1", view: SMALL, alt: "A video in the viewer with its captions menu: off, the narration, or the on-screen text",
    arrange: async (page) => { await page.getByRole("button", { name: /full ?screen|expand|open/i }).first().click(); await sleep(900); await page.getByRole("dialog", { name: "Photos and videos" }).getByRole("button", { name: /^Captions/ }).click(); await sleep(700); } },
  { slug: "video-chat-focus", world: "video", route: "#/topic/lf1", view: MAIN, alt: "A video an agent sent, playing in its chat, and the sound effect it made beside it" },
];

const browser = await launch();
const failed: string[] = [];
let world = "";
for (const take of takes.toSorted((a, b) => a.world.localeCompare(b.world))) {
  if (only && !only.split(",").some((part) => take.slug.includes(part))) continue;
  // A fresh world each time: what one take changed would show in the next.
  await up((world = take.world), take.env);
  const meta: Meta = { ...web, alt: take.alt };
  try {
    if (draft) {
      const page = await open(browser, { ...take.view, scale: 1, route: take.route, prefs: take.prefs });
      try { if (take.arrange) await take.arrange(page); } catch (error) { failed.push(`${take.slug}: ${String(error).slice(0, 200)}`); }
      await page.waitForTimeout(400);
      const c = take.view.crop;
      await page.screenshot({ path: `${draft}/${take.slug}.png`, ...(c ? { clip: { x: c.x, y: c.y, width: c.w, height: c.h } } : {}) });
      await page.context().close();
    } else {
      await still(browser, take.slug, meta, { ...take.view, route: take.route, prefs: take.prefs }, take.arrange);
    }
  } catch (error) {
    failed.push(`${take.slug}: ${String(error).slice(0, 200)}`);
  }
}
void world;
await browser.close();
down();
if (failed.length) console.error("failed:\n" + failed.join("\n"));
if (!draft) checkLeaks();
process.exit(failed.length ? 1 : 0);
