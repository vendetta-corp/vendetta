// The web client against the mock endpoint: mentions, slash commands, settings, and links.
// Scrolling, Connections' scroll into view, a photo's decoding, and a page's own script:
// e2e/composer-settings.spec.ts.
import { fireEvent } from "@testing-library/react";
import { expect, test } from "vitest";
import { type Opened, agentsSent, all, go, mock, openApp, openRow, poll, projectGroup, reloadApp, screen, sentFrames, waitFor, within } from "../test/app";

const composer = () => screen.getByRole("textbox", { name: "Message" });
/** A right click on an element, as opens its menu. */
const rightClick = (user: Opened["user"], target: Element) => user.pointer({ keys: "[MouseRight]", target });
const messages = (selector: string, text: string) => all(selector).filter((el) => el.textContent?.includes(text));
/** Replaces the composer's text at once, as Playwright's fill: pasted, so no letter typed before the last shows its own list. */
async function fill(user: Opened["user"], text: string) {
  await user.clear(composer());
  if (text) await user.paste(text);
}
const commandList = () => screen.queryByRole("listbox", { name: "Commands" });
const command = (name: string) => within(screen.getByRole("listbox", { name: "Commands" })).getByRole("option", { name: new RegExp(`^/${name}\\b`) });

test("lists an agent once when its name is typed letter by letter", async () => {
  // Changelog sweep is listed in its project and beneath its manager in another.
  const { user } = await openApp("#/topic/t4");
  await user.type(composer(), "@changelog");
  const options = () => within(screen.getByRole("listbox", { name: "Mention" })).getAllByRole("option", { name: /Changelog sweep/ });
  await waitFor(() => expect(options()).toHaveLength(1));
});

test("mentions agents and tasks with @ and sends their references", async () => {
  const { user } = await openApp("#/topic/t4");
  await user.type(composer(), "@");
  await screen.findByRole("listbox", { name: "Mention" });
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("listbox", { name: "Mention" })).toBeNull());
  await fill(user, "Ask @fix");
  const mentions = () => within(screen.getByRole("listbox", { name: "Mention" })).getAllByRole("option");
  await waitFor(() => expect(mentions()).toHaveLength(1));
  // The provider shows once history, which carries the conversation key, has loaded.
  await waitFor(() => expect(mentions()[0]).toHaveTextContent(/vendetta(Claude|Codex|Omp)/));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(composer().textContent).toBe("Ask @Fix the HUD resize "));
  await user.keyboard("about @renew");
  await user.click(await screen.findByRole("option", { name: /Renew the domain/ }));
  await waitFor(() => expect(composer().textContent).toBe("Ask @Fix the HUD resize about @Renew the domain "));
  await user.keyboard("{Enter}");
  // The agent gets the references block; the chat shows the text, each name a link.
  const sent = () => messages(".message--owner", "Ask @Fix the HUD resize about @Renew the domain").at(-1)!;
  await waitFor(() => expect(sent().querySelector(".content")).toHaveTextContent(/^Ask @Fix the HUD resize about @Renew the domain$/));
  expect(screen.queryByText("Vendetta references:")).toBeNull();
  await waitFor(() => expect(within(sent()).getByRole("link", { name: "@Renew the domain" })).toHaveAttribute("href", "#/task/task-1"));
  // The agent's link opens its chat.
  await user.click(within(sent()).getByRole("link", { name: "@Fix the HUD resize" }));
  await waitFor(() => expect(location.hash).toBe("#/topic/t2"));
  go("#/topic/t4");
  // The task's opens it.
  await user.click(await waitFor(() => within(sent()).getByRole("link", { name: "@Renew the domain" })));
  await waitFor(() => expect(location.hash).toBe("#/task/task-1"));
});

test("suggests the agent's slash commands while one is typed, picked by arrow and Enter, Tab, or a click", async () => {
  const frames = sentFrames(["agents", "send"]);
  const asked = () => frames.filter((f) => f.action === "commands").map((f) => f.args);
  const { user } = await openApp("#/topic/t4", { delays: { "agents.commands": 800 } });
  await user.type(composer(), "/");
  expect(await screen.findByText("Loading commands…")).toBeInTheDocument();
  await screen.findByRole("listbox", { name: "Commands" });
  await waitFor(() => expect(screen.queryByText("Loading commands…")).toBeNull());
  // Everything, by name, with arguments; a badge only for commands that aren't the agent's own.
  await waitFor(() => expect(within(commandList()!).getAllByRole("option")[0]).toHaveTextContent("/add-dir"));
  expect(command("compact")).toHaveTextContent("<optional custom summarization instructions>");
  expect(command("compact")).toHaveTextContent("Clear conversation history but keep a summary in context");
  expect(command("compact").querySelector(".command__source")).toBeNull();
  expect(command("marketing-skills:copywriting").querySelector(".command__source")).toHaveTextContent(/^plugin$/);
  expect(command("writing-plans").querySelector(".command__source")).toHaveTextContent(/^skill$/);
  expect(command("queue").querySelector(".command__source")).toHaveTextContent(/^Vendetta$/);
  // Names starting with what is typed lead, then a part after a dash, then descriptions; the match in bold.
  await fill(user, "/re");
  const names = () => all(".command__name", commandList()!);
  await waitFor(() => expect(names()[0]).toHaveTextContent(/^\/release-notes$/));
  expect(names().slice(0, 4).map((el) => el.textContent)).toEqual(["/release-notes", "/rename", "/review", "/security-review"]);
  expect(names()[0].querySelector("b")).toHaveTextContent(/^re$/);
  expect(names()[3].querySelector("b")).toHaveTextContent(/^re$/);
  // Arrows highlight a row and Enter picks it, without sending.
  expect(composer()).not.toHaveAttribute("aria-activedescendant");
  await user.keyboard("{ArrowDown}{ArrowDown}{ArrowDown}");
  await waitFor(() => expect(command("review")).toHaveAttribute("aria-selected", "true"));
  expect(composer()).toHaveAttribute("aria-activedescendant", "command-2");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(composer().textContent).toBe("/review "));
  expect(composer()).toHaveFocus();
  expect(commandList()).toBeNull();
  // Tab completes the best match.
  await fill(user, "/comp");
  await user.keyboard("{Tab}");
  await waitFor(() => expect(composer().textContent).toBe("/compact "));
  expect(composer()).toHaveFocus();
  // Escape hides the list until the text changes.
  await fill(user, "/in");
  await waitFor(() => expect(commandList()).not.toBeNull());
  await user.keyboard("{Escape}");
  await waitFor(() => expect(commandList()).toBeNull());
  await user.keyboard("i");
  await waitFor(() => expect(commandList()).not.toBeNull());
  // A click picks a command and keeps the focus.
  await user.click(command("init"));
  await waitFor(() => expect(composer().textContent).toBe("/init "));
  expect(composer()).toHaveFocus();
  // Nothing matching hides the list.
  await fill(user, "/zzz");
  await waitFor(() => expect(commandList()).toBeNull());
  expect(frames.filter((f) => f.type === "send")).toEqual([]);
  // With no row highlighted, Enter sends what is typed.
  await fill(user, "/context");
  await waitFor(() => command("context"));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(messages(".message--owner", "/context").length).toBeGreaterThan(0));
  await waitFor(() => expect(composer().textContent).toBe(""));
  await poll(
    () => frames.filter((f) => f.type === "send").map((f) => f.text),
    (texts) => expect(texts).toEqual(["/context"]),
  );
  expect(asked()).toEqual([{ topic: "t4" }]);
});

test("offers no commands in a reply, and asks each chat once until a new connection", async () => {
  const asked = agentsSent("commands");
  const { user } = await openApp("#/topic/t4");
  // Replies refuse slash commands, so none are offered or asked for.
  const message = messages(".message--agent", "Almost yours")[0];
  await user.click(within(message).getAllByRole("button", { name: "Reply" })[0]);
  await user.type(composer(), "/");
  await waitFor(() => expect(document.querySelector(".composer__reply")).not.toBeNull());
  // Two frames later the composer has drawn the text and run its effects.
  await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
  expect(screen.queryByText("Loading commands…")).toBeNull();
  expect(commandList()).toBeNull();
  expect([...asked]).toEqual([]);
  await user.click(screen.getByRole("button", { name: "Cancel reply" }));
  await waitFor(() => command("review"));
  // Typed again in the same chat, the list is already here.
  await fill(user, "");
  await user.type(composer(), "/");
  await waitFor(() => expect(commandList()).not.toBeNull());
  // Another chat asks for its own agent's commands.
  await openRow(user, "Fix the HUD resize");
  await screen.findByRole("main", { name: "Fix the HUD resize" });
  await waitFor(() => expect(composer().textContent).toBe(""));
  await user.type(composer(), "/");
  await waitFor(() => command("diff"));
  await openRow(user, "Checkout copy");
  await screen.findByRole("main", { name: "Checkout copy" });
  await waitFor(() => expect(composer().textContent).toBe("/"));
  await waitFor(() => command("review"));
  expect([...asked]).toEqual([{ topic: "t4" }, { topic: "t2" }]);
  // A new connection drops the lists: the open chat asks again.
  await mock("/reset");
  await poll(
    () => [...asked],
    (a) => expect(a).toEqual([{ topic: "t4" }, { topic: "t2" }, { topic: "t4" }]),
    15_000,
  );
  await waitFor(() => command("review"));
});

test("shows project task counts at once and follows task changes from elsewhere", async () => {
  const { user } = await openApp();
  expect(await screen.findByRole("link", { name: "acme-art.shop tasks, 1" })).toBeInTheDocument();
  await mock("/hub-task");
  await user.click(await screen.findByRole("link", { name: "acme-art.shop tasks, 2" }));
  await waitFor(() => expect(messages(".task", "Answer the supplier").length).toBeGreaterThan(0));
});

test("hides exited agents once read until asked, and search still finds them", async () => {
  const { user } = await openApp();
  const photos = () => all(".sidebar .row").filter((el) => el.textContent?.includes("Product photos"));
  expect(photos()).toHaveLength(1);
  // Health check has ended already, the stopped sandbox's Watering plan, and billing's paused and failed declared agents.
  expect(screen.getByRole("button", { name: "Show 4 exited agents" })).toBeInTheDocument();
  // Product photos has unread replies: exited, it stays listed, and the toggle counts only hidden agents.
  await mock("/exit?topic=t5");
  await waitFor(() => expect(photos()[0]?.querySelector(".badge")).not.toBeNull());
  expect(photos()).toHaveLength(1);
  expect(screen.getByRole("button", { name: "Show 4 exited agents" })).toBeInTheDocument();
  // Once read, it leaves.
  await rightClick(user, photos()[0]);
  await user.click(await screen.findByRole("menuitem", { name: "Mark as read" }));
  await waitFor(() => expect(photos()).toHaveLength(0));
  await user.click(await screen.findByRole("button", { name: "Show 5 exited agents" }));
  await waitFor(() => expect(photos()).toHaveLength(1));
  await user.click(screen.getByRole("button", { name: "Hide exited agents" }));
  await waitFor(() => expect(photos()).toHaveLength(0));
  await user.click(screen.getByRole("button", { name: "More" }));
  await user.click(await screen.findByRole("menuitem", { name: "Show exited agents" }));
  await waitFor(() => expect(photos()).toHaveLength(1));
  await user.click(screen.getByRole("button", { name: "Hide exited agents" }));
  // The search finds them anyway.
  await user.click(screen.getByLabelText("Search chats"));
  const search = within(await screen.findByRole("dialog", { name: "Search" }));
  await user.type(search.getByRole("combobox"), "product");
  await waitFor(() => expect(search.getAllByRole("option").filter((el) => el.textContent?.includes("Product photos"))).toHaveLength(1));
});

const groupRows = (name: string) => all(".row", screen.getByRole("region", { name }));
const toggle = (name: string) => all(".project__toggle").find((el) => el.textContent?.includes(name))!;

test("opens a project with all its agents from its header", async () => {
  const { user } = await openApp();
  await mock("/topics?group=g-shop&n=4");
  const group = () => projectGroup("acme-art.shop");
  await group().findByRole("button", { name: "See all 7 agents" });
  expect(groupRows("acme-art.shop")).toHaveLength(5);
  await user.click(toggle("acme-art.shop"));
  await waitFor(() => expect(location.hash).toBe("#/project/acme-art.shop"));
  const page = () => within(screen.getByRole("main", { name: "acme-art.shop" }));
  await waitFor(() => expect(screen.getByRole("main", { name: "acme-art.shop" }).querySelector(".screen__head h1")).toHaveTextContent(/^acme-art\.shop$/));
  // As on iOS, its chats whose manager runs elsewhere are listed too.
  const agents = () => all(".row", page().getByRole("region", { name: "Agents" }));
  await waitFor(() => expect(agents()).toHaveLength(7));
  expect(agents().filter((el) => el.textContent?.includes("Changelog sweep"))).toHaveLength(1);
  await waitFor(() => expect(page().getByRole("region", { name: "Resume" })).toHaveTextContent("Old pricing experiment"));
  expect(page().getByRole("link", { name: /Tasks 1/ })).toBeInTheDocument();
  await user.click(page().getByRole("button", { name: "Pin project" }));
  await page().findByRole("button", { name: "Unpin project" });
  await user.click(page().getByRole("link", { name: /Schedules/ }));
  await waitFor(() => expect(location.hash).toBe("#/schedules/acme-art.shop"));
  await user.click(screen.getByRole("button", { name: "Hide acme-art.shop's agents" }));
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(0));
});

test("limits how many agents each project lists, from Settings", async () => {
  const { user } = await openApp("#/settings");
  await mock("/topics?group=g-shop&n=4");
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(5));
  await user.selectOptions(screen.getByLabelText("Agents per project"), "2");
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(2));
  expect(projectGroup("acme-art.shop").getByRole("button", { name: "See all 7 agents" })).toBeInTheDocument();
  const again = await reloadApp();
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(2));
  await again.user.selectOptions(screen.getByLabelText("Agents per project"), "All");
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(7));
  expect(projectGroup("acme-art.shop").queryByRole("button", { name: /See all/ })).toBeNull();
});

test("See all lists a project's every agent right there, and it stays so until Show fewer", async () => {
  const { user } = await openApp();
  await mock("/topics?group=g-shop&n=4");
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(5));
  await user.click(projectGroup("acme-art.shop").getByRole("button", { name: "See all 7 agents" }));
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(7));
  expect(location.hash).toMatch(/^(#\/)?$/);
  expect(projectGroup("acme-art.shop").queryByRole("button", { name: /See all/ })).toBeNull();
  // Still so on another screen, and after a reload.
  await user.click(screen.getByRole("button", { name: "Overview" }));
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(7));
  const again = await reloadApp();
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(7));
  // On the project's own page too, where a link there did nothing.
  await again.user.click(toggle("acme-art.shop"));
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(7));
  await again.user.click(projectGroup("acme-art.shop").getByRole("button", { name: "Show fewer" }));
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(5));
  expect(projectGroup("acme-art.shop").getByRole("button", { name: "See all 7 agents" })).toBeInTheDocument();
});

test("recolors the app from Settings and keeps the choice", async () => {
  const { user } = await openApp("#/settings");
  const accent = () => document.documentElement.dataset.accent;
  await user.click(screen.getByRole("radio", { name: "Teal" }));
  expect(accent()).toBe("teal");
  // A reload keeps it (index.html sets the page's colour before the app loads).
  const again = await reloadApp();
  expect(screen.getByRole("radio", { name: "Teal" })).toBeChecked();
  const custom = screen.getByLabelText("Custom color");
  // A colour input takes its value whole, as a picker gives it.
  fireEvent.input(custom, { target: { value: "#cc3366" } });
  await waitFor(() => expect(accent()).toBe("custom"));
  await again.user.click(screen.getByRole("radio", { name: "Default" }));
  expect(accent()).toBeUndefined();
});

test("shows a task's notes and edits them", async () => {
  const { user } = await openApp("#/tasks");
  const trip = () => messages(".task", "Plan the trip")[0];
  await waitFor(() => expect(trip().querySelector(".task__notes")).toHaveTextContent(/Flights for 13–17 Mar\s+- Hotel near the venue/));
  await user.click(trip().querySelector<HTMLElement>(".task__body")!);
  const dialog = within(await screen.findByRole("dialog"));
  const notes = dialog.getByLabelText("Notes");
  expect(notes).toHaveValue("- Flights for 13–17 Mar\n- Hotel near the venue\n- Book the museum tour");
  await user.clear(notes);
  await user.type(notes, "- Flights booked\n- Hotel near the venue\n");
  await user.click(dialog.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(trip().querySelector(".task__notes")).toHaveTextContent(/Flights booked\s+- Hotel near the venue$/));
});

/** The conversation hash a notification names a chat by. */
async function conversationHash(key: string) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(key));
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0"))
    .join("")
    .slice(0, 32);
}

test("opens a conversation link that arrives before the connection", async () => {
  // A fresh load with the link: no history yet and the connection still coming up.
  await openApp(`#/conversation/${await conversationHash("k-t4")}`);
  await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
});

test("switches between light and dark", async () => {
  const { user } = await openApp("#/settings");
  await user.click(screen.getByRole("radio", { name: /Light/ }));
  expect(document.documentElement.dataset.mode).toBe("light");
  // A reload keeps it (index.html sets the page's mode before the app loads).
  const again = await reloadApp();
  expect(screen.getByRole("radio", { name: /Light/ })).toBeChecked();
  await again.user.click(screen.getByRole("radio", { name: /System/ }));
  expect(document.documentElement.dataset.mode).toBeUndefined();
});

test("steps between chats from the keyboard", async () => {
  const { user } = await openApp("#/topic/master");
  await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
  await waitFor(() => expect(location.hash).toBe("#/topic/t3"));
});

/** The composer's photo library input, which the Photos button opens. */
const library = () => document.querySelector<HTMLInputElement>("input[type=file][accept='image/*,video/*']:not([capture])")!;

test("an MP4 picked from Photos attaches as a video, and a WebM goes as a file and says so", async () => {
  const { user } = await openApp("#/topic/t5");
  await user.upload(library(), new File([new Uint8Array(4096).fill(1)], "clip.mp4", { type: "video/mp4" }));
  await waitFor(() => expect(all(".tray__item")).toHaveLength(1));
  expect(all(".tray__item")[0]).toHaveTextContent("clip.mp4");
  await user.upload(library(), new File([new Uint8Array(4096).fill(1)], "screen.webm", { type: "video/webm" }));
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^screen\.webm goes as a file: only MP4 and MOV videos play in the chat\.$/));
  await waitFor(() => expect(all(".tray__item")).toHaveLength(2));
});

test("copies a link from a message's menu", async () => {
  const { user } = await openApp("#/topic/t1");
  const message = messages(".message--agent", "the protocol")[0];
  // A held link keeps the browser's own menu for that link.
  await rightClick(user, within(message).getByRole("link", { name: "the protocol" }));
  expect(screen.queryByRole("menuitem", { name: "Copy link" })).toBeNull();
  await rightClick(user, message.querySelector(".bubble")!);
  await user.click(await screen.findByRole("menuitem", { name: "Copy link" }));
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^Link copied$/));
  expect(await navigator.clipboard.readText()).toBe("https://example.com/docs/app-protocol.md");
});

test("sends a refused message again with its photo", async () => {
  const { user } = await openApp("#/topic/t3");
  const refused = () => messages(".message--owner", "Use this screenshot");
  await waitFor(() => expect(refused()[0]?.querySelector("img")).not.toBeNull());
  expect(within(refused()[0]).getByLabelText("Not taken")).toBeInTheDocument();
  await rightClick(user, refused()[0].querySelector(".bubble")!);
  await user.click(await screen.findByRole("menuitem", { name: "Send again" }));
  await waitFor(() => expect(refused()).toHaveLength(2));
  const again = () => refused()[1];
  await waitFor(() => expect(again().querySelector("img")).not.toBeNull());
  await waitFor(() => expect(within(again()).getByLabelText("Delivered")).toBeInTheDocument());
  // The refused one stays as it was.
  expect(within(refused()[0]).getByLabelText("Not taken")).toBeInTheDocument();
});

test("voice links start voice mode with Master or a chat", async () => {
  const { user } = await openApp("#/tasks");
  go("#/voice");
  await waitFor(() => expect(document.querySelector(".voice-panel")).toHaveTextContent("Master"));
  await waitFor(() => expect(location.hash).toBe("#/tasks"));
  await user.keyboard("{Escape}");
  go("#/voice/t4");
  await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
  await waitFor(() => expect(document.querySelector(".chat .voice-panel")).not.toBeNull());
});

test("vendetta:// links in a reply open this app's screens, as on iOS", async () => {
  const { user } = await openApp("#/topic/t4");
  await mock(`/say?topic=t4&text=${encodeURIComponent("Talk at vendetta://voice/t4 or see [your people](vendetta://people).")}`);
  const reply = () => messages(".message", "Talk at")[0];
  await waitFor(() => expect(within(reply()).getByRole("link", { name: "vendetta://voice/t4" })).toHaveAttribute("href", "#/voice/t4"));
  await user.click(within(reply()).getByRole("link", { name: "your people" }));
  await waitFor(() => expect(location.hash).toBe("#/people"));
  expect(await screen.findByRole("heading", { name: "Sharing" })).toBeInTheDocument();
});

test("names its version and build in settings", async () => {
  await openApp("#/settings");
  await waitFor(() => expect(all(".q-ruled").find((el) => el.textContent?.includes("Version"))).toHaveTextContent("1.0.0"));
});

test("reads a schedule's history when opened straight from its address", async () => {
  await openApp("#/schedule/daily-health-check");
  await waitFor(() => expect(document.querySelector(".run")).not.toBeNull());
  await waitFor(() => expect(document.querySelector(".run--linked")).toHaveTextContent("Prompt sent"));
});

test("adds to the queue with Ctrl+Enter", async () => {
  const { user } = await openApp("#/topic/t1");
  await user.type(composer(), "after this turn");
  await user.keyboard("{Control>}{Enter}{/Control}");
  await waitFor(() => expect(document.querySelector(".working__queue")).toHaveTextContent("1 queued"));
});

test("opens the chat a notification names by conversation hash", async () => {
  await openApp("#/tasks");
  go(`#/conversation/${await conversationHash("k-t4")}`);
  await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
  go(`#/conversation/${"0".repeat(32)}`);
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^That conversation is no longer in Vendetta’s history$/));
});
