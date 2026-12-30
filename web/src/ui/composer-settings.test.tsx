// The web client against the mock endpoint: mentions, slash commands, settings, and links.
// Scrolling, Connections' scroll into view, a photo's decoding, and a page's own script:
// e2e/composer-settings.spec.ts.
import { act, fireEvent } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { conversationHash } from "../kit/rust";
import type { AgentInfo } from "../kit/usage";
import { type Opened, agentsSent, all, go, mock, openApp, openProject, openRow, poll, projectGroup, reloadApp, screen, sentFrames, waitFor, within } from "../test/app";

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

const mentionRows = () => within(screen.getByRole("listbox", { name: "Mention" })).getAllByRole("option");
/** A row as it reads: its title, or what it opens. */
const rowName = (el?: Element | null) => (el?.querySelector(".mention__name") ?? el)?.textContent;
const project = (name: string) => within(screen.getByRole("group", { name: "Projects" })).getByRole("button", { name });

test("@ starts on the open chat's project, and its bar reaches every other", async () => {
  // Health check has ended; Release notes and Fix the HUD resize wait, Resumed audit starts.
  const { user } = await openApp("#/topic/t1");
  await user.type(composer(), "@");
  await screen.findByRole("listbox", { name: "Mention" });
  expect(project("vendetta")).toHaveAttribute("aria-pressed", "true");
  const own = mentionRows().map(rowName);
  expect(own.slice(0, 3).sort()).toEqual(["Fix the HUD resize", "Release notes", "Resumed audit"]);
  expect(own.slice(3)).toEqual(["1 older and ended"]);
  // The older ones open in place.
  await user.click(mentionRows()[3]);
  await waitFor(() => expect(mentionRows().map(rowName)).toEqual([...own.slice(0, 3), "Health check"]));
  expect(mentionRows()[3]).toHaveTextContent(/ended/);
  // Every project with a chat has its chip, one with only ended chats too.
  await waitFor(() => project("Tasks"));
  const chips = within(screen.getByRole("group", { name: "Projects" })).getAllByRole("button").map((el) => el.textContent);
  expect(chips.slice(0, 2)).toEqual(["All", "vendetta"]);
  for (const name of ["Chats", "acme-art.shop", "peak-coach", "groceries", "garden", "docs-site", "billing"]) expect(chips).toContain(name);
  await user.click(project("garden"));
  await waitFor(() => expect(mentionRows().map(rowName)).toEqual(["1 older and ended"]));
  // Tab goes to the next project, round to All; there a row says its project.
  await user.click(project("Tasks"));
  await waitFor(() => expect(mentionRows().map(rowName)).toContain("Renew the domain"));
  await user.keyboard("{Tab}");
  await waitFor(() => expect(project("All")).toHaveAttribute("aria-pressed", "true"));
  const copy = mentionRows().find((el) => rowName(el) === "Product photos")!;
  expect(copy.querySelector(".mention__place")).toHaveTextContent("acme-art.shop");
  await user.click(copy);
  await waitFor(() => expect(composer().textContent).toBe("@Product photos "));
  expect(screen.queryByRole("listbox", { name: "Mention" })).toBeNull();
  // The next @ starts on the chat's project again.
  await user.keyboard("and @");
  await waitFor(() => expect(project("vendetta")).toHaveAttribute("aria-pressed", "true"));
});

test("what @ is followed by narrows by every word, in the project and then in all", async () => {
  const { user } = await openApp("#/topic/t13");
  await user.type(composer(), "@lead docs");
  await waitFor(() => expect(mentionRows().map(rowName).slice(0, 1)).toEqual(["Endpoint examples"]));
  // Marked in the title and in the line under it.
  const lead = mentionRows().find((el) => rowName(el) === "Docs lead")!;
  expect([...lead.querySelectorAll("mark")].map((el) => el.textContent)).toEqual(["Docs", "lead"]);
  await fill(user, "@changelog shop");
  await waitFor(() => expect(mentionRows().map(rowName)).toEqual(["1 more in All"]));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(mentionRows().map(rowName)).toEqual(["Changelog sweep"]));
  await fill(user, "@zzz");
  expect(await screen.findByText("No chat matches.")).toBeInTheDocument();
  // A sentence that names nothing is no menu, so Enter sends.
  await user.keyboard(" and more");
  await waitFor(() => expect(screen.queryByText("No chat matches.")).toBeNull());
  // Closed with Escape, it stays closed for that @ alone.
  await fill(user, "@api");
  await screen.findByRole("listbox", { name: "Mention" });
  await user.keyboard("{Escape} ref");
  expect(screen.queryByRole("listbox", { name: "Mention" })).toBeNull();
  await user.keyboard(" @");
  await screen.findByRole("listbox", { name: "Mention" });
  // Taken out and typed anew, or in the next message, it opens again.
  for (const end of ["{Backspace}", " hello{Enter}"]) {
    await fill(user, "@");
    await screen.findByRole("listbox", { name: "Mention" });
    await user.keyboard(`{Escape}${end}`);
    await waitFor(() => expect(composer().textContent).toBe(""));
    await user.keyboard("@");
    await screen.findByRole("listbox", { name: "Mention" });
  }
});

test("keeps the @ list's highlight on the mention it was moved to as the rows move", async () => {
  const { user } = await openApp("#/topic/t11");
  /** The rows as they show now, the highlighted one, and the one the field tells a screen reader. */
  const shows = (rows: string[], active: string) =>
    waitFor(() => {
      expect(mentionRows().map(rowName)).toEqual(rows);
      expect(mentionRows().filter((el) => el.getAttribute("aria-selected") === "true").map(rowName)).toEqual([active]);
      expect(rowName(document.getElementById(composer().getAttribute("aria-activedescendant")!))).toBe(active);
    });
  const [examples, codes, reference] = ["Endpoint examples", "Error codes table", "API reference lead"];
  const state = (topic: string, to: string) => mock(`/state?topic=${topic}&state=${to}`);

  // Not moved: the first row, whichever agent comes to it. A manager is at work while its team is.
  await screen.findByRole("main", { name: "Docs lead" });
  await fill(user, "@");
  await shows([examples, reference, codes], examples);
  await state("t14", "exited");
  await shows([codes, reference, "1 older and ended"], codes);

  // Moved: the same row wherever it goes. A row that comes beneath a still pointer doesn't take it.
  await user.keyboard("{ArrowDown}{ArrowDown}{ArrowUp}{ArrowUp}");
  await shows([codes, reference, "1 older and ended"], codes);
  await state("t14", "running");
  await shows([examples, reference, codes], codes);
  fireEvent.pointerEnter(mentionRows()[0]);
  await state("t14", "exited");
  await shows([codes, reference, "1 older and ended"], codes);

  // Gone: the nearest row, here the first chat it opens. Another word starts from its first row.
  await user.keyboard("{ArrowUp}{Enter}");
  await shows([codes, reference, examples], examples);
  await fill(user, "@e");
  await waitFor(() => expect(mentionRows()[0]).toHaveAttribute("aria-selected", "true"));
  await user.keyboard("{ArrowDown}");
  await waitFor(() => expect(mentionRows()[1]).toHaveAttribute("aria-selected", "true"));
  await user.keyboard("r");
  await waitFor(() => expect(mentionRows()[0]).toHaveAttribute("aria-selected", "true"));
});

test("mentions agents and tasks with @ and sends their references", async () => {
  const { user } = await openApp("#/topic/t4");
  await user.type(composer(), "@");
  await screen.findByRole("listbox", { name: "Mention" });
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("listbox", { name: "Mention" })).toBeNull());
  await fill(user, "Ask @fix");
  // It is in another project, with the two that work under it: Enter opens all of them.
  await waitFor(() => expect(mentionRows().map(rowName)).toEqual(["3 more in All"]));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(mentionRows()).toHaveLength(3));
  for (const el of mentionRows()) expect(el.querySelector(".mention__place")).toHaveTextContent(/^vendetta( · under Fix the HUD resize)?$/);
  await user.click(mentionRows().find((el) => rowName(el) === "Fix the HUD resize")!);
  await waitFor(() => expect(composer().textContent).toBe("Ask @Fix the HUD resize "));
  await user.keyboard("about @renew");
  await user.click(await screen.findByRole("option", { name: "1 more in All" }));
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

test("lists exited agents with the live ones, read or not, and search finds them", async () => {
  const { user } = await openApp();
  const photos = () => all(".sidebar .row").filter((el) => el.textContent?.includes("Product photos"));
  expect(photos()).toHaveLength(1);
  // One list: Health check has ended already and stays listed; no toggle hides exited agents.
  await waitFor(() => expect(all(".sidebar .row").some((el) => el.textContent?.includes("Health check"))).toBe(true));
  expect(screen.queryByRole("button", { name: /exited agents/ })).toBeNull();
  // Product photos exits with unread replies, and stays once they are read.
  await mock("/exit?topic=t5");
  await waitFor(() => expect(photos()[0]?.querySelector(".badge")).not.toBeNull());
  await rightClick(user, photos()[0]);
  await user.click(await screen.findByRole("menuitem", { name: "Mark as read" }));
  await waitFor(() => expect(photos()[0]?.querySelector(".badge")).toBeNull());
  expect(photos()).toHaveLength(1);
  // The search finds it too.
  await user.click(screen.getByRole("button", { name: "Search chats" }));
  const search = within(await screen.findByRole("dialog", { name: "Search" }));
  await user.type(search.getByRole("combobox"), "product");
  await waitFor(() => expect(search.getAllByRole("option").filter((el) => el.textContent?.includes("Product photos"))).toHaveLength(1));
});

const groupRows = (name: string) => all(".row", screen.getByRole("region", { name }));
const header = (name: string) => all(".sidebar .project").find((el) => el.dataset.project === name)!;
const fold = (name: string) => header(name).querySelector<HTMLElement>(".project__fold")!;
const openHeader = (name: string) => header(name).querySelector<HTMLElement>(".project__open")!;

test("a project's chevron folds and unfolds it without opening; its menu opens the project with all its agents", async () => {
  const { user } = await openApp();
  await mock("/topics?group=g-shop&n=4");
  const group = () => projectGroup("acme-art.shop");
  await group().findByRole("link", { name: "See all 6 agents" });
  expect(groupRows("acme-art.shop")).toHaveLength(5);
  await user.click(fold("acme-art.shop"));
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(0));
  expect(fold("acme-art.shop")).toHaveAttribute("aria-expanded", "false");
  expect(location.hash).not.toContain("project");
  await user.click(fold("acme-art.shop"));
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(5));
  expect(fold("acme-art.shop")).toHaveAttribute("aria-expanded", "true");
  await openProject(user, header("acme-art.shop"));
  await waitFor(() => expect(location.hash).toBe("#/project/acme-art.shop"));
  const page = () => within(screen.getByRole("main", { name: "acme-art.shop" }));
  await waitFor(() => expect(screen.getByRole("main", { name: "acme-art.shop" }).querySelector(".screen__head h1")).toHaveTextContent(/^acme-art\.shop$/));
  // As on iOS, its chats whose manager runs elsewhere are listed too.
  const agents = () => all(".row", page().getByRole("region", { name: "Agents" }));
  await waitFor(() => expect(agents()).toHaveLength(7));
  expect(agents().filter((el) => el.textContent?.includes("Changelog sweep"))).toHaveLength(1);
  await waitFor(() => expect(page().getByRole("region", { name: "Ended" })).toHaveTextContent("Old pricing experiment"));
  expect(page().getByRole("link", { name: /Tasks 1/ })).toBeInTheDocument();
  await user.click(page().getByRole("button", { name: "Pin project" }));
  await page().findByRole("button", { name: "Unpin project" });
  await user.click(page().getByRole("link", { name: /Schedules/ }));
  await waitFor(() => expect(location.hash).toBe("#/schedules/acme-art.shop"));
  await user.click(fold("acme-art.shop"));
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(0));
});

test("clicking a project header opens it and expands its rows; clicking the open project collapses and reopens it", async () => {
  const { user } = await openApp("#/topic/t1", { prefs: { "mock.collapsedProjects": JSON.stringify(["g-shop"]) } });
  await waitFor(() => expect(header("acme-art.shop")).toBeInTheDocument());
  expect(groupRows("acme-art.shop")).toHaveLength(0);
  expect(fold("acme-art.shop")).toHaveAttribute("aria-expanded", "false");

  // First click on a collapsed, closed project opens its page and expands its rows.
  await user.click(openHeader("acme-art.shop"));
  await waitFor(() => expect(location.hash).toBe("#/project/acme-art.shop"));
  await screen.findByRole("main", { name: "acme-art.shop" });
  await waitFor(() => expect(header("acme-art.shop")).toHaveClass("is-current"));
  await waitFor(() => expect(groupRows("acme-art.shop").length).toBeGreaterThan(0));
  expect(fold("acme-art.shop")).toHaveAttribute("aria-expanded", "true");

  // Second click on the already-open project collapses its rows without leaving the project page.
  await user.click(openHeader("acme-art.shop"));
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(0));
  expect(fold("acme-art.shop")).toHaveAttribute("aria-expanded", "false");
  expect(location.hash).toBe("#/project/acme-art.shop");

  // Clicking it again re-expands its rows.
  await user.click(openHeader("acme-art.shop"));
  await waitFor(() => expect(groupRows("acme-art.shop").length).toBeGreaterThan(0));
  expect(fold("acme-art.shop")).toHaveAttribute("aria-expanded", "true");

  // Navigating away, folding via chevron, and clicking the header again later reopens and expands it.
  await openRow(user, "Release notes");
  await waitFor(() => expect(location.hash).toBe("#/topic/t3"));
  await user.click(fold("acme-art.shop"));
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(0));
  expect(location.hash).toBe("#/topic/t3");
  await user.click(openHeader("acme-art.shop"));
  await waitFor(() => expect(location.hash).toBe("#/project/acme-art.shop"));
  await waitFor(() => expect(groupRows("acme-art.shop").length).toBeGreaterThan(0));
});

test("limits how many agents each project lists, from Settings", async () => {
  const { user } = await openApp("#/settings");
  await mock("/topics?group=g-shop&n=4");
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(5));
  await user.selectOptions(screen.getByLabelText("Agents per project"), "2");
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(2));
  expect(projectGroup("acme-art.shop").getByRole("link", { name: "See all 6 agents" })).toBeInTheDocument();
  const again = await reloadApp();
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(2));
  await again.user.selectOptions(screen.getByLabelText("Agents per project"), "All");
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(6));
  expect(projectGroup("acme-art.shop").queryByRole("link", { name: /See all/ })).toBeNull();
});

test("See all opens the project's page with all of its agents instead of expanding the sidebar in place", async () => {
  const { user } = await openApp();
  await mock("/topics?group=g-shop&n=4");
  await waitFor(() => expect(groupRows("acme-art.shop")).toHaveLength(5));
  await user.click(projectGroup("acme-art.shop").getByRole("link", { name: "See all 6 agents" }));
  await waitFor(() => expect(location.hash).toBe("#/project/acme-art.shop"));
  const page = () => within(screen.getByRole("main", { name: "acme-art.shop" }));
  const agents = () => all(".row", page().getByRole("region", { name: "Agents" }));
  await waitFor(() => expect(agents()).toHaveLength(7));
  expect(groupRows("acme-art.shop")).toHaveLength(5);
  expect(projectGroup("acme-art.shop").queryByRole("button", { name: "Show fewer" })).toBeNull();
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

test("sizes the chat list's rows from Settings and keeps the choice", async () => {
  const { user } = await openApp("#/settings");
  const sidebar = () => screen.getByRole("navigation", { name: "Chats" });
  const sizes = within(screen.getByRole("radiogroup", { name: "Row size" }));
  expect(sizes.getByRole("radio", { name: "Regular" })).toBeChecked();
  expect(sidebar().className).toBe("sidebar");
  await user.click(sizes.getByRole("radio", { name: "Compact" }));
  expect(sidebar()).toHaveClass("sidebar--rows-compact");
  // A reload keeps it, on this browser only.
  const again = await reloadApp();
  expect(sidebar()).toHaveClass("sidebar--rows-compact");
  const reloaded = within(screen.getByRole("radiogroup", { name: "Row size" }));
  expect(reloaded.getByRole("radio", { name: "Compact" })).toBeChecked();
  await again.user.click(reloaded.getByRole("radio", { name: "Large" }));
  expect(sidebar()).toHaveClass("sidebar--rows-large");
  expect(sidebar()).not.toHaveClass("sidebar--rows-compact");
  // Regular is the default look: nothing kept, no class.
  await again.user.click(reloaded.getByRole("radio", { name: "Regular" }));
  expect(sidebar().className).toBe("sidebar");
  expect(localStorage.getItem("vendetta.rowSize")).toBeNull();
});

test("shows a task's notes and edits them", async () => {
  const { user } = await openApp("#/tasks");
  const trip = () => messages(".task", "Plan the trip")[0];
  await waitFor(() => expect(trip().querySelector(".task__notes")).toHaveTextContent(/^Flights for 13–17 Mar$/));
  await user.click(trip().querySelector<HTMLElement>(".task__body")!);
  const dialog = within(await screen.findByRole("dialog"));
  const notes = dialog.getByLabelText("Notes");
  expect(notes).toHaveValue("- Flights for 13–17 Mar\n- Hotel near the venue\n- Book the museum tour");
  await user.clear(notes);
  await user.type(notes, "- Flights booked\n- Hotel near the venue\n");
  await user.click(dialog.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(trip().querySelector(".task__notes")).toHaveTextContent(/^Flights booked$/));
  await user.click(trip().querySelector<HTMLElement>(".task__body")!);
  expect(within(await screen.findByRole("dialog")).getByLabelText("Notes")).toHaveValue("- Flights booked\n- Hotel near the venue");
});

test("opens a conversation link that arrives before the connection", async () => {
  // A fresh load with the link: no history yet and the connection still coming up.
  await openApp(`#/conversation/${conversationHash("k-t4")}`);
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

test("steps between chats from the keyboard, in the list's order", async () => {
  const { user } = await openApp("#/topic/master");
  // Newest created first: below the Master, the HUD's manager, then its team, then Release notes.
  await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
  await waitFor(() => expect(location.hash).toBe("#/topic/t2"));
  // An exited agent the list shows is a step too: Health check follows Release notes.
  go("#/topic/t3");
  await screen.findByRole("main", { name: "Release notes" });
  await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
  await waitFor(() => expect(location.hash).toBe("#/topic/t8"));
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

test("vendetta:// links in a reply open this app's screens, as on iOS, and start nothing", async () => {
  const { user } = await openApp("#/topic/t4");
  await mock(`/say?topic=t4&text=${encodeURIComponent("Talk [here](vendetta://voice/t4), see vendetta://topic/t4 or [your tasks](vendetta://tasks).")}`);
  const reply = () => messages(".message", "Talk [here](vendetta://voice/t4)")[0];
  await waitFor(() => expect(within(reply()).getByRole("link", { name: "vendetta://topic/t4" })).toHaveAttribute("href", "#/topic/t4"));
  expect(within(reply()).queryByRole("link", { name: /here/ })).toBeNull();
  await user.click(within(reply()).getByRole("link", { name: "your tasks" }));
  await waitFor(() => expect(location.hash).toBe("#/tasks"));
  expect(await screen.findByRole("heading", { name: "Tasks" })).toBeInTheDocument();
});

test("names its version and build in settings", async () => {
  await openApp("#/settings");
  await waitFor(() => expect(all(".q-ruled").find((el) => el.textContent?.includes("Version"))).toHaveTextContent(/\d+\.\d+\.\d+/));
});

test("reads a schedule's history when opened straight from its address", async () => {
  await openApp("#/schedule/daily-health-check");
  await waitFor(() => expect(document.querySelector(".run")).not.toBeNull());
  await waitFor(() => expect(document.querySelector(".run--linked")).toHaveTextContent("Prompt sent"));
});

test("an open schedule shows a run that a webhook or the clock started, once the list is read again", async () => {
  const { user } = await openApp("#/schedule/daily-health-check");
  await waitFor(() => expect(all(".run").length).toBeGreaterThan(0));
  const before = all(".run").length;
  const { store } = await import("../model/store");
  // As a webhook does: nothing on this page asked for it.
  expect(await store.call("schedule", "run", { id: "daily-health-check" })).toMatchObject({ kind: "done" });
  await user.click(screen.getByRole("button", { name: "Refresh" }));
  await waitFor(() => expect(all(".run")).toHaveLength(before + 1));
});

test("a schedule names the worker whose runs are missing, and never says it has not run", async () => {
  const { user } = await openApp("#/tasks");
  await mock("/fleet?silent=desk");
  go("#/schedule/daily-health-check");
  const runs = await screen.findByRole("region", { name: "Runs" });
  await waitFor(() => expect(runs).toHaveTextContent("desk did not answer; the runs it keeps are missing."));
  expect(runs).not.toHaveTextContent("It has not run yet.");
  // Beside the runs that are known.
  const { store } = await import("../model/store");
  expect(await store.call("schedule", "run", { id: "daily-health-check" })).toMatchObject({ kind: "done" });
  await user.click(screen.getByRole("button", { name: "Refresh" }));
  await waitFor(() => expect(within(runs).getByText("Prompt sent")).toBeInTheDocument());
  expect(runs).toHaveTextContent("desk did not answer;");
  // It answers again: its runs show, and nothing is missing.
  await mock("/fleet?silent=");
  await user.click(screen.getByRole("button", { name: "Refresh" }));
  await waitFor(() => expect(runs).not.toHaveTextContent("did not answer"));
  expect(all(".run")).toHaveLength(3);
});

test("a schedule's own agent is named apart from the manager it is under", async () => {
  await openApp("#/schedule/daily-health-check");
  const { store } = await import("../model/store");
  const listed = () => store.schedules?.schedules ?? [];
  await waitFor(() => expect(listed().some((s) => s.id === "daily-health-check")).toBe(true));
  await store.refreshHistory();
  const conversationKey = store.history!.find((entry) => entry.topic === "t1")!.conversationKey;
  await act(async () => {
    const conversation = { provider: "claude", sessionId: "s1", conversationKey, since: new Date() };
    store.schedules = { ...store.schedules!, schedules: listed().map((s) => (s.id === "daily-health-check" ? { ...s, reuse: true, conversation } : s)) };
    store.changed();
  });
  const agent = await screen.findByRole("link", { name: "Web client parity" });
  // As text it reads "Web client parity under Fix the HUD resize", not in one word.
  expect(agent.nextSibling?.textContent).toBe(" ");
  expect(agent.parentElement!.querySelector(".team-tag")).not.toBeNull();
});

test("adds to the queue with Ctrl+Enter", async () => {
  const { user } = await openApp("#/topic/t1");
  await user.type(composer(), "after this turn");
  await user.keyboard("{Control>}{Enter}{/Control}");
  await waitFor(() => expect(all(".queued__card")).toHaveLength(1));
});

test("opens the chat a notification names by conversation hash", async () => {
  await openApp("#/tasks");
  go(`#/conversation/${conversationHash("k-t4")}`);
  await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
  go(`#/conversation/${"0".repeat(32)}`);
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^Vendetta can't find that conversation$/));
  // One written before links read the same everywhere: the server finds its chat.
  go(`#/conversation/${conversationHash("old-k-t1")}`);
  await waitFor(() => expect(location.hash).toBe("#/topic/t1"));
  // A refusal is its answer, as from an older server: said at once, not asked again.
  const asked = agentsSent("conversation");
  const before = asked.length;
  await mock(`/fail?request=agents.conversation&message=${encodeURIComponent("Unsupported agent action")}`);
  go(`#/conversation/${conversationHash("old-k-t4")}`);
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^Unsupported agent action$/));
  expect(asked).toHaveLength(before + 1);
  expect(location.hash).toBe("#/topic/t1");
});

const setting = () => document.querySelector(".composer__setting");

test("a model or effort switched by a message shows in the composer by itself", async () => {
  // Too narrow for the inspector, whose own reads would show it too.
  const { user } = await openApp("#/topic/master", { width: 900 });
  await waitFor(() => expect(setting()).toHaveTextContent(/^Opus 5\.5 · xhigh/));
  const reads = () => sentFrames(["agents"]).filter((frame) => frame.action === "info").length;
  const before = reads();
  await fill(user, "/model claude-sonnet-5-5");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(setting()).toHaveTextContent(/^Sonnet 5\.5 · xhigh/));
  await fill(user, "/effort low");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(setting()).toHaveTextContent(/^Sonnet 5\.5 · low/));
  // Once for each switch.
  expect(reads()).toBe(before + 2);
});

test("a read out as the model changes is not the one that shows", async () => {
  const { store } = await openApp("#/topic/master", { width: 900 });
  await waitFor(() => expect(setting()).toHaveTextContent(/^Opus 5\.5/));
  const real = store.agentInfo.bind(store);
  const { info } = (await real("master")) as Extract<Awaited<ReturnType<typeof real>>, { info: unknown }>;
  const answers: ((name: string) => void)[] = [];
  store.agentInfo = () => new Promise((done) => answers.push((name) => done({ info: { ...info, model: { ...info.model!, name } } })));
  await mock("/choice?topic=master");
  await waitFor(() => expect(answers).toHaveLength(1));
  await mock("/choice?topic=master");
  await waitFor(() => expect(answers).toHaveLength(2));
  await act(async () => answers[1]("After"));
  await waitFor(() => expect(setting()).toHaveTextContent(/^After/));
  await act(async () => answers[0]("Before"));
  expect(setting()).toHaveTextContent(/^After/);
});

test("while a turn runs in view the context is read every 30 seconds, so a compaction in its middle doesn't hide it for long", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ["setInterval", "clearInterval", "Date"] });
  let hidden = false;
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => (hidden ? "hidden" : "visible") });
  try {
    // Too narrow for the inspector, whose own reads would show it too.
    const { store } = await openApp("#/topic/t1", { width: 900 });
    const figure = () => document.querySelector(".composer__context");
    await waitFor(() => expect(figure()).toHaveTextContent(/^71%$/));
    const { info } = (await store.agentInfo("t1", true)) as { info: AgentInfo };
    let context: AgentInfo["context"];
    let reads = 0;
    store.agentInfo = async () => (reads++, { info: { ...info, context } });
    const pass = () => act(() => vi.advanceTimersByTimeAsync(30_000));
    await pass();
    await waitFor(() => expect(figure()).toBeNull());
    context = { used: 130, window: 100 };
    await pass();
    // A smaller model than the context was counted for: full, never more.
    await waitFor(() => expect(figure()).toHaveTextContent(/^100%$/));
    const before = reads;
    hidden = true;
    await pass();
    expect(reads).toBe(before);
    hidden = false;
    await act(async () => void document.dispatchEvent(new Event("visibilitychange")));
    expect(reads).toBe(before + 1);
    // A harness that names no window is asked no more.
    context = { used: 130 };
    await pass();
    await waitFor(() => expect(figure()).toBeNull());
    const last = reads;
    await pass();
    expect(reads).toBe(last);
  } finally {
    Reflect.deleteProperty(document, "visibilityState");
    vi.useRealTimers();
  }
});
