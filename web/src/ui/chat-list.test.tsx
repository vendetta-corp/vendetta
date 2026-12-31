// The web client against the mock endpoint: the queue, search, history, new agents, pins, renames, and usage.
// Usage kept current on the page's clock: e2e/chat-list.spec.ts.
import { expect, test } from "vitest";
import { all, chatTitle, doAction, go, mock, newAgent, openApp, openRow, reloadApp, row, screen, sentFrames, showHistory, startNewChat, startSelecting, waitFor, within, type Opened } from "../test/app";

const composer = () => screen.getByRole("textbox", { name: "Message" });

test("queues messages for after the turn, edits and reorders them", async () => {
  const { user } = await openApp("#/topic/t1");
  await waitFor(() => expect(document.querySelector(".strip")).not.toBeNull());
  // Not a mode: Queue keeps this one message for after the turn; Ctrl+Enter does too.
  await user.type(composer(), "first queued");
  await user.click(screen.getByRole("button", { name: "Queue for after this turn" }));
  await waitFor(() => expect(composer()).toHaveTextContent(/^$/));
  await user.type(composer(), "second queued");
  await user.keyboard("{Control>}{Enter}{/Control}");
  // The newest shows at once under the strip, which counts them; the strip opens to them all.
  const queued = () => within(screen.getByRole("list", { name: "Queued messages" })).getAllByRole("listitem").map((el) => el.querySelector(".queued__text")?.textContent);
  await waitFor(() => expect(queued()).toEqual(["second queued"]));
  const strip = document.querySelector<HTMLElement>(".strip")!;
  await waitFor(() => expect(strip).toHaveTextContent("2 queued"));
  await user.click(strip);
  await waitFor(() => expect(queued()).toEqual(["first queued", "second queued"]));
  await user.click(within(screen.getByRole("list", { name: "Queued messages" })).getAllByRole("button", { name: "Edit" })[0]);
  const dialog = () => screen.getByRole("dialog");
  const item = (text: string) => all(".queue-item", dialog()).find((el) => el.textContent?.includes(text))!;
  await user.click(within(item("second queued")).getByRole("button", { name: "Move up" }));
  await waitFor(() => expect(all(".queue-item__text", dialog())[0]).toHaveTextContent("second queued"));
  await user.click(within(item("first queued")).getByRole("button", { name: "Edit" }));
  const edit = within(dialog()).getByLabelText("Queued message");
  await user.clear(edit);
  await user.type(edit, "first, edited");
  await user.click(within(dialog()).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(all(".queue-item__text", dialog()).at(-1)).toHaveTextContent("first, edited"));
  await user.click(within(item("second queued")).getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(all(".queue-item", dialog())).toHaveLength(1));
  expect(within(screen.getByRole("list", { name: "Queued messages" })).getByText("first, edited")).toBeInTheDocument();
});

test("a queued message with mentions shows its text, and an edit keeps the references it still names", async () => {
  const frames = sentFrames(["queue"]);
  const { user } = await openApp("#/topic/t1");
  await waitFor(() => expect(document.querySelector(".strip")).not.toBeNull());
  await user.type(composer(), "Ask @fix");
  const manager = (el: Element) => el.querySelector(".mention__name")?.textContent === "Fix the HUD resize";
  await waitFor(() => expect(screen.getAllByRole("option").filter(manager)).toHaveLength(1));
  await user.click(screen.getAllByRole("option").find(manager)!);
  await user.keyboard("about @renew");
  await user.click(await screen.findByRole("option", { name: "1 more in All" }));
  await user.click(await screen.findByRole("option", { name: /Renew the domain/ }));
  await user.keyboard("{Control>}{Enter}{/Control}");
  await waitFor(() => expect(all(".queued__card")).toHaveLength(1));
  await user.click(within(screen.getByRole("list", { name: "Queued messages" })).getByRole("button", { name: "Edit" }));
  const dialog = () => within(screen.getByRole("dialog"));
  // The queue shows what was typed; the references block is the agent's.
  await waitFor(() => expect(document.querySelector(".queue-item__text")).toHaveTextContent("Ask @Fix the HUD resize about @Renew the domain"));
  expect(screen.queryByText("Vendetta references:")).toBeNull();
  await user.click(dialog().getByRole("button", { name: "Edit" }));
  const edit = dialog().getByLabelText("Queued message");
  expect(edit).toHaveValue("Ask @Fix the HUD resize about @Renew the domain");
  await user.clear(edit);
  await user.type(edit, "Only @Fix the HUD resize, please");
  await user.click(dialog().getByRole("button", { name: "Save" }));
  await waitFor(() => expect(document.querySelector(".queue-item__text")).toHaveTextContent("Only @Fix the HUD resize, please"));
  // The edit sent keeps the agent's reference and drops the task's.
  await waitFor(() => expect(frames.find((frame) => frame.action === "edit")).toBeDefined());
  const sent = frames.find((frame) => frame.action === "edit");
  expect(sent?.text).toMatch(/^Only @Fix the HUD resize, please\n\nVendetta references:\n- @Fix the HUD resize: Vendetta agent [^\n]*conversation_key \S+$/);
});

test("the list's Search button opens the search, which finds titles, messages, and exited conversations", async () => {
  const { user } = await openApp();
  const box = screen.getByRole("button", { name: "Search chats" });
  await user.click(box);
  const dialog = () => within(screen.getByRole("dialog", { name: "Search" }));
  const search = () => dialog().getByRole("combobox");
  await waitFor(() => expect(search()).toHaveFocus());
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Search" })).toBeNull());
  await user.click(box);
  await waitFor(() => expect(search()).toHaveFocus());
  await user.keyboard("anchor");
  await waitFor(() => expect(search()).toHaveValue("anchor"));
  // The list itself is never filtered in place.
  expect(row("Checkout copy")).toBeInTheDocument();
  const hits = () => all(".is-hit", screen.getByRole("dialog", { name: "Search" }));
  const hit = (text: string) => hits().find((el) => el.textContent?.includes(text));
  // Titles first: messages are searched only once picked.
  expect(dialog().getByRole("radio", { name: "Titles" })).toHaveAttribute("aria-checked", "true");
  await waitFor(() => expect(dialog().getByRole("listbox")).toHaveAttribute("aria-busy", "false"));
  expect(hits()).toHaveLength(0);
  await user.click(dialog().getByRole("radio", { name: "Messages" }));
  await waitFor(() => expect(search()).toHaveAttribute("placeholder", "Messages"));
  await waitFor(() => expect(hit("Where should the HUD anchor")).toBeDefined());
  expect(search()).toHaveFocus();
  // A match shows as plain text, as the chat list previews it.
  await waitFor(() => expect(hit("Release notes needs an approval")).toBeDefined());
  expect(hit("Release notes needs an approval")).not.toHaveTextContent("**");
  await user.click(dialog().getByRole("radio", { name: "Titles" }));
  await waitFor(() => expect(hits()).toHaveLength(0));
  // Clearing the search forgets the scope: the next one starts on titles.
  await user.click(dialog().getByRole("radio", { name: "All" }));
  await waitFor(() => expect(hits().length).toBeGreaterThan(0));
  await user.clear(search());
  await user.type(search(), "anchor");
  await waitFor(() => expect(dialog().getByRole("radio", { name: "Titles" })).toHaveAttribute("aria-checked", "true"));
  await waitFor(() => expect(dialog().getByRole("listbox")).toHaveAttribute("aria-busy", "false"));
  expect(hits()).toHaveLength(0);
  // A message found opens its chat.
  await user.click(dialog().getByRole("radio", { name: "Messages" }));
  await waitFor(() => expect(hit("Where should the HUD anchor")).toBeDefined());
  await user.click(hit("Where should the HUD anchor")!);
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Search" })).toBeNull());
  await waitFor(() => expect(location.hash).toMatch(/^#\/topic\//));
  // An exited conversation without a chat is found, and resumes after asking.
  await user.click(box);
  await user.type(search(), "coach");
  const coach = () => all(".is-resume", screen.getByRole("dialog", { name: "Search" })).find((el) => el.textContent?.includes("Personal coach"));
  await waitFor(() => expect(coach()).toHaveTextContent("Resume"));
  await user.click(coach()!);
  await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Resume" }));
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent("Resuming Personal coach"));
  // Down moves through the results; Enter opens the one chosen.
  await user.click(box);
  await user.type(search(), "checkout");
  await waitFor(() => expect(dialog().getAllByRole("option")[0]).toHaveTextContent("Checkout copy"));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
});

test("History filters its own list in place", async () => {
  const { user } = await openApp();
  await showHistory(user);
  await user.type(screen.getByLabelText("Search history"), "coach");
  expect(screen.queryByRole("dialog")).toBeNull();
  const history = (text: string) => all(".row--history").filter((el) => el.textContent?.includes(text));
  await waitFor(() => expect(history("Personal coach").length).toBeGreaterThan(0));
  await waitFor(() => expect(history("Checkout copy")).toHaveLength(0));
});

test("searches inside a chat and steps between matches", async () => {
  const { user } = await openApp("#/topic/t4");
  await user.click(within(screen.getByRole("main")).getByRole("button", { name: "Search in chat" }));
  await user.type(screen.getByRole("textbox", { name: "Search in chat" }), "checkout");
  await waitFor(() => expect(document.querySelector(".find__count")).toHaveTextContent(/of \d+/));
  await waitFor(() => expect(all(".bubble.is-found")).toHaveLength(1));
  await user.click(screen.getByRole("button", { name: "Older match" }));
  await waitFor(() => expect(all(".bubble.is-found")).toHaveLength(1));
});

test("lists history and resumes an exited conversation", async () => {
  const { user } = await openApp();
  await showHistory(user);
  await waitFor(() => expect(all(".list__label").some((el) => el.textContent?.includes("Live"))).toBe(true));
  // An agent still starting shows no time rather than one from 1970.
  const starting = () => all(".row--history").find((el) => el.querySelector(".row__title")?.textContent === "Claude");
  await waitFor(() => expect(starting()).toBeDefined());
  expect(starting()!.querySelector(".row__time")).toBeNull();
  const coach = all(".row--history").find((el) => el.textContent?.includes("Personal coach"))!;
  await user.click(coach.querySelector<HTMLElement>(".row__link")!);
  await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Resume" }));
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent("Resuming Personal coach"));
  await user.click(screen.getByRole("button", { name: "Back to chats" }));
  await openRow(user, "Personal coach");
  // Its transcript arrives as one batch, in order.
  await waitFor(() => expect(all(".message")).toHaveLength(2));
  expect(all(".message")[0]).toHaveTextContent("Plan my week");
  expect(all(".message")[1]).toHaveTextContent("three training sessions");
});

test("History lists muted agents below the rest, and search ranks them after the unmuted", async () => {
  const { user } = await openApp();
  await showHistory(user);
  const list = () => document.querySelector<HTMLElement>(".sidebar__list .list")!;
  // Each row after the Muted label is muted, every one before it not: the labels and rows in order.
  const sections = () =>
    [...list().children]
      .filter((el) => el.classList.contains("list__label") || el.classList.contains("row--history"))
      .map((el) => (el.classList.contains("list__label") ? `# ${el.firstChild?.textContent}` : (el.querySelector(".row__title")?.textContent ?? "")));
  await waitFor(() => expect(sections()).toContain("# Muted"));
  await waitFor(() => expect(sections()).toContain("Endpoint examples"));
  const shown = sections();
  const at = shown.indexOf("# Muted");
  expect(shown.slice(at + 1)).toEqual(expect.arrayContaining(["Resumed audit", "Changelog sweep", "API reference lead", "Endpoint examples", "Invoice API", "Ledger tests"]));
  expect(shown.slice(0, at)).toEqual(expect.arrayContaining(["Web client parity", "Docs lead", "Personal coach"]));
  expect(shown.slice(0, at)).not.toContain("Changelog sweep");
  // The Live and Ended labels stay above it, in today's order.
  expect(shown.indexOf("# Live")).toBeLessThan(shown.indexOf("# Ended"));
  expect(shown.indexOf("# Ended")).toBeLessThan(at);
  // A filter keeps the split.
  await user.type(screen.getByRole("searchbox", { name: "Search history" }), "lead");
  await waitFor(() => expect(sections().filter((t) => !t.startsWith("# ")).every((t) => / lead$/i.test(t))).toBe(true));
  const filtered = sections();
  expect(filtered.indexOf("API reference lead")).toBeGreaterThan(filtered.indexOf("# Muted"));
  expect(filtered.indexOf("Docs lead")).toBeLessThan(filtered.indexOf("# Muted"));
  // The search popup: a muted name after the unmuted ones holding the same text.
  await user.click(screen.getByRole("button", { name: "Back to chats" }));
  await user.keyboard("{Control>}k{/Control}");
  await user.keyboard("lead");
  const titles = () => all(".switcher__title", screen.getByRole("dialog", { name: "Search" })).filter((el) => el.closest('[role="option"]'));
  await waitFor(() => expect(titles().length).toBeGreaterThan(0));
  const leads = titles()
    .map((el) => el.textContent ?? "")
    .filter((t) => / lead$/i.test(t));
  expect(leads.at(-1)).toBe("API reference lead");
  expect(leads).toEqual(expect.arrayContaining(["Docs lead", "Billing lead"]));
});

/** A right click on a row, as opens its menu. */
const rightClick = (user: Opened["user"], target: Element) => user.pointer({ keys: "[MouseRight]", target });

test("starts a new agent in a project without agents, its chat open and its row there at once", async () => {
  const { user } = await openApp();
  // Its start holds until the row was seen, however slow the machine.
  await mock("/start?step=200&hold=launching");
  await newAgent(user);
  await startNewChat(user, { provider: "Codex", project: "dot" });
  await screen.findByRole("main", { name: "New codex" });
  expect(location.hash).toMatch(/^#\/topic\/t\d+$/);
  // Its row, with a spinner while it starts, and no placeholder before it.
  const rows = () => all(".row", screen.getByRole("region", { name: "dot" }));
  await waitFor(() => expect(rows()).toHaveLength(1));
  const starting = () => rows()[0].querySelector(".start-icon");
  expect(starting()).not.toBeNull();
  await mock("/start?step=200&go=1");
  await waitFor(() => expect(starting()).toBeNull(), { timeout: 10_000 });
  expect(rows()).toHaveLength(1);
});

test("opens a new manager's chat at once", async () => {
  const { user } = await openApp();
  await startSelecting(user);
  await user.click(await screen.findByRole("checkbox", { name: "Select Checkout copy" }));
  await user.click(within(screen.getByRole("toolbar", { name: "Selected agents" })).getByRole("button", { name: "New manager" }));
  const dialog = within(await screen.findByRole("dialog", { name: "New manager" }));
  // It starts once it has read where the team runs.
  await waitFor(() => expect(dialog.getByRole("button", { name: /^Start the manager in / })).toBeEnabled());
  await user.click(dialog.getByRole("button", { name: /^Start the manager in / }));
  await screen.findByRole("main", { name: "New manager" });
});

test("pins projects and chats for every device, and lists the pins", async () => {
  const { user } = await openApp();
  const project = all(".project").find((el) => el.textContent?.includes("acme-art.shop"))!;
  await user.click(within(project).getByRole("button", { name: "Actions for acme-art.shop" }));
  await user.click(await screen.findByRole("menuitem", { name: "Pin project" }));
  // Chats stays right below the Master, above the pinned project.
  const names = () => all(".project__name").map((el) => el.textContent);
  await waitFor(() => expect(names().slice(0, 2)).toEqual(["Chats", "acme-art.shop"]));
  const master = row("Master");
  expect(master.compareDocumentPosition(all(".project__name")[0]) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  // A pinned chat leads its project's rows after those that need you, an exited one too.
  const tops = () => all(".row:not([data-depth]) .row__title", screen.getByRole("region", { name: "vendetta" })).map((el) => el.textContent);
  const asking = () => tops().filter((t) => ["Fix the HUD resize", "Release notes"].includes(t ?? "")).length;
  await waitFor(() => expect(tops().at(-1)).toBe("Health check"));
  await rightClick(user, row("Health check"));
  await user.click(await screen.findByRole("menuitem", { name: "Pin" }));
  await waitFor(() => expect(tops().indexOf("Health check")).toBe(asking()));
  const pins = () => all(".row .pinned-mark").map((el) => [el.closest(".row")!.querySelector(".row__title")!.textContent, el.getAttribute("aria-label")]);
  expect(pins()).toEqual([["Health check", "Pinned"]]);
  // The worker keeps them: another load shows them as they were.
  const again = await reloadApp();
  await waitFor(() => expect(names().slice(0, 2)).toEqual(["Chats", "acme-art.shop"]));
  await waitFor(() => expect(tops().indexOf("Health check")).toBe(asking()));
  await rightClick(again.user, row("Health check"));
  expect(await screen.findByRole("menuitem", { name: "Unpin" })).toBeInTheDocument();
  await again.user.keyboard("{Escape}");
  await doAction(again.user, "Edit pins");
  const dialog = screen.getByRole("dialog");
  await waitFor(() => expect(all(".pins__item", dialog)).toHaveLength(2));
  await again.user.click(within(dialog).getByRole("button", { name: "Unpin Health check" }));
  await waitFor(() => expect(tops().at(-1)).toBe("Health check"));
  expect(pins()).toEqual([]);
});

test("collapses a project and remembers it", async () => {
  const { user } = await openApp();
  await user.click(screen.getAllByRole("button", { name: /acme-art\.shop/ })[0]);
  await waitFor(() => expect(() => row("Checkout copy")).toThrow());
  await reloadApp();
  expect(() => row("Checkout copy")).toThrow();
});

test("renames an agent from its menus, and an empty name restores its title", async () => {
  const { user } = await openApp();
  await rightClick(user, row("Checkout copy"));
  await user.click(await screen.findByRole("menuitem", { name: "Rename…" }));
  const field = () => screen.getByRole("textbox", { name: "Name" });
  await waitFor(() => expect(field()).toHaveValue("Checkout copy"));
  await user.clear(field());
  await user.type(field(), "Shop checkout");
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => row("Shop checkout"));
  await openRow(user, "Shop checkout");
  await user.click(await waitFor(() => chatTitle("Shop checkout")));
  await user.click(await screen.findByRole("menuitem", { name: "Rename…" }));
  await waitFor(() => expect(field()).toHaveValue("Shop checkout"));
  await user.clear(field());
  await user.type(field(), "{Enter}");
  await waitFor(() => row("Checkout copy"));
  // Master keeps its name.
  await rightClick(user, row("Master"));
  await screen.findByRole("menu");
  expect(screen.queryByRole("menuitem", { name: "Rename…" })).toBeNull();
});

test("reads a Claude agent's model, context, session, and limits from its chat menu", async () => {
  const { user } = await openApp("#/topic/t1", { delays: { "agents.info": 600 } });
  await user.click(chatTitle("Web client parity"));
  await user.click(await screen.findByRole("menuitem", { name: "Usage & context" }));
  const dialog = () => within(screen.getByRole("dialog", { name: "Web client parity" }));
  expect(await dialog().findByText("Reading the agent's records")).toBeInTheDocument();
  const model = () => dialog().getByRole("region", { name: "Model" });
  await waitFor(() => expect(model().querySelector(".model-picks__name")).toHaveTextContent("Opus 5.5"));
  // The pointer on the title had the choices fetched: the effort is a picker already.
  await waitFor(() => expect(within(model()).getByRole("combobox", { name: "Switch effort" })).toHaveDisplayValue("xhigh"));
  expect(within(model()).getByText("Claude", { exact: true })).toBeInTheDocument();
  expect(within(model()).getByText("thinking summarized")).toBeInTheDocument();
  const context = dialog().getByRole("meter", { name: "Context used" });
  expect(context).toHaveAttribute("aria-valuenow", "71");
  // Work goes on well past half a context: amber starts at 80%.
  expect(context).toHaveAttribute("data-fill", "low");
  expect(dialog().getByRole("region", { name: "Context" })).toHaveTextContent("713k of 1M tokens · 71%");
  const session = dialog().getByRole("region", { name: "This session" });
  expect(session).toHaveTextContent("Input12k");
  expect(session).toHaveTextContent("Output340k120k reasoning");
  expect(session).toHaveTextContent("Cache read51M");
  expect(session).toHaveTextContent("Responses3,848");
  expect(session).not.toHaveTextContent("Cost");
  const limits = within(dialog().getByRole("list", { name: "Max 20x plan" })).getAllByRole("listitem");
  expect(limits).toHaveLength(2);
  expect(limits[0]).toHaveTextContent("5-hour");
  expect(within(limits[0]).getByRole("meter")).toHaveAttribute("aria-valuetext", "5% used");
  expect(limits[0].title).toContain("resets in 2h 14m");
  expect(limits[0].querySelector(".limits__reset")).toHaveTextContent(/^in 2h 14m$/);
  // One age for both limits, said once beside the plan's name.
  expect(limits[0]).not.toHaveTextContent("as of");
  expect(dialog().getByRole("region", { name: "Limits" }).querySelector(".limits__age")).toHaveTextContent("as of 5 min ago");
  expect(limits[1]).toHaveTextContent("Weekly · Opus");
  expect(limits[1].querySelector(".limits__used")).toHaveTextContent(/^61%$/);
  expect(limits[1].querySelector(".limits__reset")).toHaveTextContent(/^in 3d 4h$/);
  expect(dialog().getByRole("meter", { name: "Weekly · Opus" })).toHaveAttribute("data-fill", "low");
  expect(dialog().getByRole("region", { name: "Limits" })).toHaveTextContent("Max 20x plan");
  expect(screen.getByRole("dialog", { name: "Web client parity" })).toHaveTextContent("From the agent's own records · as of 2 min ago");
  // Refresh asks again, keeping what it shows until the answer comes.
  await user.click(dialog().getByRole("button", { name: "Refresh" }));
  await waitFor(() => expect(dialog().getByRole("button", { name: "Refresh" })).toBeDisabled());
  expect(model().querySelector(".model-picks__name")).toHaveTextContent("Opus 5.5");
  await waitFor(() => expect(dialog().getByRole("button", { name: "Refresh" })).toBeEnabled());
  await user.click(dialog().getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Web client parity" })).toBeNull());
  // Master has it too; Notices has no agent or message box.
  await rightClick(user, row("Master"));
  expect(await screen.findByRole("menuitem", { name: "Usage & context" })).toBeInTheDocument();
  await user.keyboard("{Escape}");
  go("#/root");
  expect(await screen.findByRole("main", { name: "Notices" })).toBeInTheDocument();
  expect(screen.queryByRole("textbox")).toBeNull();
});

test("reads a Codex agent's limits from the chat list, and says when a provider keeps no records", async () => {
  const { user } = await openApp();
  await rightClick(user, row("Fix the HUD resize"));
  await user.click(await screen.findByRole("menuitem", { name: "Usage & context" }));
  const dialog = () => within(screen.getByRole("dialog", { name: "Fix the HUD resize" }));
  expect(await dialog().findByText("GPT-5.5 Codex")).toBeInTheDocument();
  expect(screen.getByRole("dialog", { name: "Fix the HUD resize" }).querySelector(".model-picks__effort")).toHaveTextContent(/^high$/);
  expect(dialog().getByRole("region", { name: "Context" })).toHaveTextContent("182k of 272k tokens · 67%");
  const limits = dialog().getByRole("region", { name: "Limits" });
  const lines = within(within(limits).getByRole("list", { name: "Pro plan" })).getAllByRole("listitem");
  expect(lines).toHaveLength(2);
  expect(lines[0].querySelector(".limits__reset")).toHaveTextContent(/^in 1h 5m$/);
  expect(lines[1].querySelector(".limits__used")).toHaveTextContent(/^88%$/);
  expect(dialog().getByRole("meter", { name: "Weekly" })).toHaveAttribute("data-fill", "mid");
  expect(limits).toHaveTextContent("Pro plan");
  expect(limits).toHaveTextContent("Credits12.40");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Fix the HUD resize" })).toBeNull());
  // OMP: its cost, and a context with no known window.
  await rightClick(user, row("Release notes"));
  await user.click(await screen.findByRole("menuitem", { name: "Usage & context" }));
  const omp = () => within(screen.getByRole("dialog", { name: "Release notes" }));
  expect(await omp().findByText("Sonnet 5")).toBeInTheDocument();
  // Named by the harness whose usage it is, not the model's vendor.
  expect(omp().getByRole("region", { name: "Model" })).toHaveTextContent("OMP");
  expect(omp().getByRole("region", { name: "Context" })).toHaveTextContent("48.2k tokens in context");
  expect(omp().queryByRole("meter")).toBeNull();
  expect(omp().getByRole("region", { name: "This session" })).toHaveTextContent("Cost$1.23");
  expect(omp().queryByRole("region", { name: "Limits" })).toBeNull();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Release notes" })).toBeNull());
  // OpenCode keeps nothing Vendetta reads.
  await rightClick(user, row("Product photos"));
  await user.click(await screen.findByRole("menuitem", { name: "Usage & context" }));
  const unsupported = () => within(screen.getByRole("dialog", { name: "Product photos" }));
  expect(await unsupported().findByText("Vendetta can't read usage for OpenCode agents yet.")).toBeInTheDocument();
  expect(unsupported().queryByRole("region")).toBeNull();
});

test("shows why usage could not be read, and reads it again", async () => {
  const { user } = await openApp("#/topic/t4");
  await mock(`/fail?request=agents.info&message=${encodeURIComponent("The agent's records are unreadable")}`);
  await user.click(chatTitle("Checkout copy"));
  await user.click(await screen.findByRole("menuitem", { name: "Usage & context" }));
  const dialog = () => within(screen.getByRole("dialog", { name: "Checkout copy" }));
  await waitFor(() => expect(dialog().getByRole("alert")).toHaveTextContent("The agent's records are unreadable"));
  // Said once, in the sheet: no toast repeats it over it.
  expect(document.querySelector(".toast")).toBeNull();
  await mock("/fail?request=agents.info&clear=1");
  await user.click(dialog().getByRole("button", { name: "Try again" }));
  // A Claude agent with nothing recorded yet: its plan says why it has no limits.
  await waitFor(() => expect(dialog().getByRole("region", { name: "Model" })).toHaveTextContent("Not recorded"));
  expect(dialog().getByRole("region", { name: "Context" })).toHaveTextContent("Not recorded");
  expect(dialog().getByRole("region", { name: "This session" })).toHaveTextContent("Not recorded");
  expect(dialog().getByRole("region", { name: "Limits" })).toHaveTextContent("Max 20x planNo limits yet: they come with the next answer");
  expect(dialog().queryByRole("alert")).toBeNull();
});

test("an ended chat with something unread says its last words and where it ran; once read, its name is enough", async () => {
  const { store } = await openApp("#/");
  const health = () => row("Health check");
  await waitFor(() => expect(health()).toHaveClass("is-over"));
  expect(health().querySelector(".row__says, .row__place")).toBeNull();
  await mock("/say?topic=t8&text=All%20probes%20pass");
  await waitFor(() => expect(health().querySelector(".row__says")).toHaveTextContent(/^All probes pass$/));
  expect(health()).not.toHaveClass("is-over");
  expect(health().querySelector(".row__place")).not.toBeNull();
  store.markRead("t8");
  await waitFor(() => expect(health()).toHaveClass("is-over"));
});
