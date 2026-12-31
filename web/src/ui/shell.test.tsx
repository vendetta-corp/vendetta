// The shell: the list's By state bands and its menu, a project's glance, the rail, the palette's empty
// sections and its numbered chats, and Home. Their layout: e2e/narrow-rows.spec.ts, e2e/phone.spec.ts.
import { expect, test, vi } from "vitest";
import { all, mock, openApp, row, screen, sentFrames, waitFor, within } from "../test/app";
import { act } from "@testing-library/react";

const STATE = { prefs: { listBy: '"state"' } };
const home = () => within(screen.getByRole("main", { name: "Home" }));

test("By state lists Needs you, Review and Working, each row saying what it waits for and where it runs", async () => {
  await openApp("#/", STATE);
  const groups = await waitFor(() => {
    const found = all(".sidebar .band");
    if (!found.length) throw new Error("no bands");
    return found;
  });
  const titles = groups.map((g) => g.querySelector(".band__head, h3, h2")?.textContent ?? "");
  expect(titles[0]).toMatch(/^Needs you/);
  expect(titles.some((t) => /^Review/.test(t))).toBe(true);
  expect(titles.some((t) => /^Working/.test(t))).toBe(true);
  // What waits on the owner leads: its question, then its project on the last line; no answer buttons on the row.
  const needing = row("Fix the HUD resize");
  expect(needing.closest(".band")).toBe(groups[0]);
  expect(needing.querySelector(".row__says")).toHaveTextContent("Where should the HUD anchor?");
  expect(needing.querySelector(".row__bottom .place__part.is-project")).toHaveTextContent(/^vendetta$/);
  expect(needing.querySelector(".row__glyph .state-dot")).not.toBeNull();
  expect(within(needing).queryByRole("button", { name: "Top right" })).toBeNull();
});

test("a row's unread count and then its age end its first line", async () => {
  await openApp("#/", STATE);
  const unread = await waitFor(() => row("Checkout copy"));
  const top = unread.querySelector<HTMLElement>(".row__top")!;
  expect(top.lastElementChild).toHaveClass("row__end");
  expect([...top.lastElementChild!.children].map((el) => el.className.split(" ")[0])).toEqual(["badge", "row__time"]);
  expect(unread.querySelector(".row__time")).not.toHaveTextContent(/^\d+$/);
});

/** The list's name, which opens its menu: "Inbox" by state, "Projects" by project. */
const listName = () => document.querySelector<HTMLElement>(".list-head__menu")!;
/** Picks from the list's menu. */
async function pick(user: Awaited<ReturnType<typeof openApp>>["user"], name: string | RegExp) {
  await user.click(listName());
  await user.click(await screen.findByRole(/By /.test(String(name)) ? "menuitemradio" : "menuitem", { name }));
}

test("the list's menu groups it by state or by project, and remembers it", async () => {
  const { user } = await openApp("#/", STATE);
  await waitFor(() => expect(all(".sidebar .band").length).toBeGreaterThan(0));
  expect(listName()).toHaveTextContent(/^Inbox/);
  await user.click(listName());
  expect(await screen.findByRole("menuitemradio", { name: /^By state/ })).toHaveAttribute("aria-checked", "true");
  await user.click(screen.getByRole("menuitemradio", { name: /^By project/ }));
  await waitFor(() => expect(all(".sidebar .project").length).toBeGreaterThan(3));
  // Only the trailing Snoozed and Settled sections show By project.
  expect(all(".sidebar .band:not([data-band=snoozed]):not([data-band=settled])")).toHaveLength(0);
  expect(localStorage.getItem("vendetta.listBy")).toBe('"project"');
  expect(listName()).toHaveTextContent(/^Projects/);
  await pick(user, /^By state/);
  await waitFor(() => expect(all(".sidebar .band").length).toBeGreaterThan(0));
});

test("the list's header has a Mark all as read button that confirms first and goes when nothing is unread", async () => {
  const { user } = await openApp("#/", STATE);
  const button = () => screen.queryByRole("button", { name: "Mark all as read" });
  await waitFor(() => expect(button()).not.toBeNull());
  expect(button()).toHaveAttribute("title", "Mark all as read (Shift+R)");
  await user.click(button()!);
  const dialog = await screen.findByRole("dialog");
  expect(dialog).toHaveTextContent(/Mark \d+ chats? as read/);
  await user.click(within(dialog).getByRole("button", { name: "Mark as read" }));
  await waitFor(() => expect(button()).toBeNull());
  // Its menu keeps it, with nothing to mark.
  await user.click(listName());
  expect(await screen.findByRole("menuitem", { name: /^Mark all as read/ })).toBeDisabled();
});

test("Shift+U flips the list between by state and by project, and remembers it", async () => {
  const { user } = await openApp("#/", STATE);
  await waitFor(() => expect(all(".sidebar .band").length).toBeGreaterThan(0));
  await user.keyboard("{Shift>}U{/Shift}");
  await waitFor(() => expect(listName()).toHaveTextContent(/^Projects/));
  expect(localStorage.getItem("vendetta.listBy")).toBe('"project"');
  await user.keyboard("{Shift>}U{/Shift}");
  await waitFor(() => expect(listName()).toHaveTextContent(/^Inbox/));
  expect(localStorage.getItem("vendetta.listBy")).toBe('"state"');
});

test("a capital U typed in the palette's field or the message box types the letter and leaves the list alone", async () => {
  const { user } = await openApp("#/topic/t1", STATE);
  await waitFor(() => expect(listName()).toHaveTextContent(/^Inbox/));
  // The search field opens the palette, whose own field takes the typing.
  await user.keyboard("{Control>}k{/Control}");
  const field = within(await screen.findByRole("dialog", { name: "Search" })).getByRole("combobox");
  expect(field).toHaveFocus();
  await user.keyboard("{Shift>}U{/Shift}");
  expect(field).toHaveValue("U");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Search" })).toBeNull());
  const box = document.querySelector<HTMLElement>(".composer [contenteditable], .composer textarea")!;
  await user.click(box);
  await user.keyboard("{Shift>}U{/Shift}");
  expect(box.textContent || (box as HTMLTextAreaElement).value).toBe("U");
  expect(listName()).toHaveTextContent(/^Inbox/);
});

test("the palette's Group by action shows the toggle's key, not Chats'", async () => {
  const { user } = await openApp("#/", STATE);
  await user.keyboard("{Control>}k{/Control}");
  await user.keyboard(">group by");
  const option = await screen.findByRole("option", { name: /Group by project/ });
  expect(option).toHaveTextContent(/Shift U$/);
  expect(option).not.toHaveTextContent(/\bL\b/);
});

test("a project header shows its live agents and who needs the owner, and folded how many work", async () => {
  const { user } = await openApp("#/");
  const header = () => all<HTMLElement>(".sidebar .project").find((p) => p.dataset.project === "vendetta")!;
  const glance = () => header().querySelector<HTMLElement>(".state-counts")!;
  await waitFor(() => expect(glance()).not.toBeNull());
  expect(glance().querySelector(".project__total")).toHaveTextContent(/^\d+$/);
  const marks = () => [...glance().querySelectorAll<HTMLElement>(".project__mark")].map((mark) => [mark.dataset.state, mark.textContent]);
  // One out of usage waits for the owner too.
  await mock("/state?topic=t6&state=limited");
  await waitFor(() => expect(marks().map(([state]) => state)).toEqual(["approval", "question", "limited"]));
  const waiting = marks();
  for (const [, count] of waiting) expect(count).toMatch(/^([2-9]|\d\d)?$/);
  await user.click(within(header()).getByRole("button", { name: /^Hide vendetta/ }));
  await waitFor(() => expect(header().querySelector(".project__fold")).toHaveAttribute("aria-expanded", "false"));
  // With its rows hidden, those at work too.
  expect(marks().slice(0, -1)).toEqual(waiting);
  expect(marks().at(-1)![0]).toBe("running");
  expect(glance().querySelector(".project__total")).not.toBeNull();
});

test("the rail holds every screen with its figure, the plan's usage and Settings; Tasks and Calendar switch each other", async () => {
  const { user } = await openApp("#/tasks", { prefs: { tasksCalendar: "false" } });
  const nav = () => within(screen.getByRole("navigation", { name: "Screens" }));
  for (const name of [/^Tasks/, /^Calendar/, /^Schedules/, /^Apps/, /^Changes/, /^Issues/]) expect(nav().getByRole("button", { name })).toBeInTheDocument();
  // A plugin screen carries its badge.
  expect(nav().getByRole("button", { name: /^Apps, \d/ })).toBeInTheDocument();
  expect(nav().getByRole("button", { name: "Settings" })).toBeInTheDocument();
  const usage = await waitFor(() => nav().getByRole("button", { name: /^Usage/ }));
  // No bare figure: the tooltip names every limit.
  expect(usage).toHaveTextContent(/^Usage$/);
  expect(usage.title).toMatch(/usage: .+% used, .+% used/);
  await waitFor(() => expect(nav().getByRole("button", { name: /^Tasks/ })).toHaveAttribute("aria-current", "page"));
  // Calendar while on Tasks shows the calendar, and Tasks brings the list back.
  await user.click(nav().getByRole("button", { name: /^Calendar/ }));
  await waitFor(() => expect(nav().getByRole("button", { name: /^Calendar/ })).toHaveAttribute("aria-current", "page"));
  expect(nav().getByRole("button", { name: /^Tasks/ })).not.toHaveAttribute("aria-current");
  expect(screen.getByRole("radio", { name: "Calendar" })).toHaveAttribute("aria-checked", "true");
  await user.click(nav().getByRole("button", { name: /^Tasks/ }));
  await waitFor(() => expect(nav().getByRole("button", { name: /^Tasks/ })).toHaveAttribute("aria-current", "page"));
  expect(screen.getByRole("radio", { name: "List" })).toHaveAttribute("aria-checked", "true");
});

test("the rail marks a plugin's status that asks, says it in its name, marks the current plugin screen and Settings, and names each key in the tooltip", async () => {
  const { user } = await openApp("#/", { before: () => mock("/resources?on=1&variant=full&move=0") });
  const nav = () => within(screen.getByRole("navigation", { name: "Screens" }));
  const resources = await waitFor(() => nav().getByRole("button", { name: /^Resources, \S/ }));
  expect(resources.querySelector(".rail__dot")).toHaveClass("tone-ask");
  expect(resources).not.toHaveAttribute("aria-current");
  // Every screen's tooltip carries its key, Settings' too.
  expect(resources.title).toMatch(/^Resources: .+ \(.+\)$/);
  expect(nav().getByRole("button", { name: "Settings" }).title).toMatch(/^Settings \(.+\)$/);
  await user.click(resources);
  await waitFor(() => expect(nav().getByRole("button", { name: /^Resources/ })).toHaveAttribute("aria-current", "page"));
  expect(nav().getByRole("button", { name: "Settings" })).not.toHaveAttribute("aria-current");
  await user.click(nav().getByRole("button", { name: "Settings" }));
  await waitFor(() => expect(nav().getByRole("button", { name: "Settings" })).toHaveAttribute("aria-current", "page"));
  expect(nav().getByRole("button", { name: /^Resources/ })).not.toHaveAttribute("aria-current");
});

test("the empty palette lists Needs you oldest first, Recent and Actions, and Ctrl+1 opens the first chat", async () => {
  const { user } = await openApp("#/", STATE);
  await waitFor(() => row("Fix the HUD resize"));
  await user.keyboard("{Control>}k{/Control}");
  const palette = within(await screen.findByRole("dialog", { name: "Search" }));
  expect(palette.getByRole("combobox")).toHaveAttribute("placeholder", "Jump to a chat, or > for actions");
  const text = document.querySelector(".switcher")!.textContent ?? "";
  expect(text.indexOf("Needs you")).toBeGreaterThanOrEqual(0);
  expect(text.indexOf("Recent")).toBeGreaterThan(text.indexOf("Needs you"));
  expect(text.indexOf("Actions")).toBeGreaterThan(text.indexOf("Recent"));
  const options = palette.getAllByRole("option");
  // What has waited longest first, one out of usage too, numbered for Ctrl+1…9.
  for (const [at, title] of ["Invoice export", "Fix the HUD resize", "Release notes"].entries()) {
    expect(options[at]).toHaveTextContent(title);
    expect(options[at]).toHaveTextContent(new RegExp(`Ctrl\\s?${at + 1}`));
  }
  await user.keyboard("{Control>}3{/Control}");
  expect(await screen.findByRole("main", { name: "Release notes" })).toBeInTheDocument();
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Search" })).toBeNull());
});

test("Ctrl+2 opens the list's second numbered row, without the palette", async () => {
  const { user } = await openApp("#/", STATE);
  await waitFor(() => expect(document.querySelector('.sidebar__list [data-key-badge="2"]')).not.toBeNull());
  const title = document.querySelector<HTMLElement>('.sidebar__list [data-key-badge="2"]')!.querySelector(".row__title")?.textContent ?? "";
  await user.keyboard("{Control>}2{/Control}");
  expect(await screen.findByRole("main", { name: title })).toBeInTheDocument();
});

test("the palette's > lists the actions the old strip and nav reached", async () => {
  const { user } = await openApp("#/", STATE);
  await user.keyboard("{Control>}k{/Control}");
  await user.type(await screen.findByRole("combobox"), ">");
  const names = within(screen.getByRole("listbox")).getAllByRole("option").map((o) => o.querySelector(".switcher__title")?.textContent ?? "");
  for (const name of ["New agent", "Select agents", "History", "Settings"]) expect(names.some((n) => n.startsWith(name)), name).toBe(true);
});

test("Home shows what needs you as cards that answer in place, Unread rows, and Next, Today and Usage", async () => {
  const { user } = await openApp("#/");
  const main = await waitFor(() => home());
  await waitFor(() => expect(main.getByRole("heading", { name: /^Needs you/ })).toBeInTheDocument());
  for (const name of ["Unread", "Next", "Today"]) expect(await main.findByRole("heading", { name: new RegExp(`^${name}`) })).toBeInTheDocument();
  expect(await main.findByRole("region", { name: "Usage" })).toBeInTheDocument();
  // The question's options and the approval's buttons are on the card.
  expect(main.getByText("Where should the HUD anchor?")).toBeInTheDocument();
  expect(main.getByRole("button", { name: "Top right" })).toBeInTheDocument();
  expect(main.getByText(/git push origin main/)).toBeInTheDocument();
  expect(main.getByRole("button", { name: "Allow once" })).toBeInTheDocument();
  // An unread chat is the list's own row, to open.
  expect(within(main.getByRole("region", { name: "Unread" })).getByRole("link", { name: /Training coach/ })).toHaveAttribute("href", expect.stringMatching(/#\/topic\//));
  const presses = sentFrames(["press"]);
  await user.click(main.getByRole("button", { name: "Top right" }));
  await waitFor(() => expect(presses.length).toBe(1));
});

test("what waits in the computers' own settings tops Needs you, is counted with it, and goes once answered", async () => {
  const { user } = await openApp("#/");
  const main = await waitFor(() => home());
  const count = () => Number(main.getByRole("heading", { name: /^Needs you/ }).textContent?.match(/\d+/)?.[0]);
  await waitFor(() => expect(count()).toBeGreaterThan(0));
  const before = count();
  await mock("/secret?kind=computers");
  const card = await main.findByTestId("secret-card");
  expect(card.getAttribute("aria-label")?.replace(/[\u2068\u2069]/g, "")).toBe("mac and box ask you to confirm settings from the coordinator");
  expect(within(card).getByText(/harnesses\.claude\.args \(new\)/)).toBeInTheDocument();
  // It waits until it is decided: no time is left on it.
  expect(within(card).queryByTestId("secret-left")).toBeNull();
  expect(count()).toBe(before + 1);
  const presses = sentFrames(["press"]);
  await user.click(within(card).getByRole("button", { name: "Confirm" }));
  await waitFor(() => expect(presses.length).toBe(1));
  await waitFor(() => expect(main.queryByTestId("secret-card")).toBeNull());
  expect(count()).toBe(before);
});

test("on a phone the computers' own card tops the list, and the Inbox tab counts it", async () => {
  await openApp("#/", { width: 390, height: 844 });
  const inbox = () => Number(within(screen.getByRole("navigation", { name: "Screens" })).getByRole("button", { name: /^Inbox/ }).querySelector(".tabbar__badge")?.textContent);
  await waitFor(() => expect(inbox()).toBeGreaterThan(0));
  const before = inbox();
  await mock("/secret?kind=computers");
  const list = await screen.findByRole("region", { name: "Your computers" });
  expect(within(list).getByTestId("secret-card")).toBeInTheDocument();
  await waitFor(() => expect(inbox()).toBe(before + 1));
});

test("Home says All caught up when nothing waits and nothing is unread", async () => {
  const { user } = await openApp("#/");
  const main = await waitFor(() => home());
  await user.click(await main.findByRole("button", { name: "Top right" }));
  await user.click(await main.findByRole("button", { name: "Allow once" }));
  for (let i = 1; i <= 30; i++) await mock(`/state?topic=t${i}&state=idle`).catch(() => undefined);
  await user.keyboard("{Control>}k{/Control}");
  await user.type(await screen.findByRole("combobox"), ">mark all");
  const option = () => within(screen.getByRole("listbox")).getByRole("option");
  await user.click(option());
  await user.click(option());
  await waitFor(() => expect(main.getByRole("heading", { name: "All caught up" })).toBeInTheDocument(), { timeout: 8000 });
  expect(main.queryByRole("heading", { name: /^Needs you/ })).toBeNull();
});

test("on a phone the Inbox tab leaves History, and the list's menu holds Mark all as read behind a confirmation", async () => {
  const { user } = await openApp("#/", { width: 390, height: 844 });
  const bar = () => within(screen.getByRole("navigation", { name: "Screens" }));
  await waitFor(() => expect(bar().getByRole("button", { name: /^Inbox/ })).toBeInTheDocument());
  // No count on Tasks: only Inbox carries the needs-you badge.
  expect(bar().getByRole("button", { name: /^Tasks/ }).querySelector(".tabbar__badge")).toBeNull();
  await user.click(bar().getByRole("button", { name: /^More/ }));
  await user.click(await screen.findByRole("menuitem", { name: "History" }));
  await waitFor(() => expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("History"));
  await user.click(bar().getByRole("button", { name: /^Inbox/ }));
  await waitFor(() => expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(/^(Inbox|Projects)$/));
  await pick(user, /^Mark all as read/);
  const dialog = within(await screen.findByRole("dialog"));
  const reads = sentFrames(["read"]);
  expect(reads).toHaveLength(0);
  await user.click(dialog.getByRole("button", { name: "Mark as read" }));
  await waitFor(() => expect(reads.length).toBe(1));
});

const menu = async (user: Awaited<ReturnType<typeof openApp>>["user"], name: string) => {
  await user.pointer({ keys: "[MouseRight]", target: row(name) });
  return screen.findByRole("menu");
};

test("a row's right column holds its age on line 1 and its changes or pull request on its last line", async () => {
  await openApp("#/", STATE);
  await waitFor(() => row("Checkout copy"));
  expect(row("Checkout copy").querySelector(".row__bottom .row__git")).toHaveTextContent("+14 −2");
  expect(row("Product photos").querySelector(".row__bottom .row__git")).toHaveTextContent("#412");
  expect(row("Fix the HUD resize").querySelector(".row__git")).toBeNull();
  expect(row("Checkout copy").querySelector(".row__top .row__time")).not.toBeNull();
});

test("Snooze folds a chat into Snoozed, and Unsnooze brings it back, each with a toast", async () => {
  const sent = sentFrames(["agents"]);
  const { user } = await openApp("#/", STATE);
  await waitFor(() => row("Product photos"));
  await menu(user, "Product photos");
  await user.click(await screen.findByRole("menuitem", { name: /^Snooze/ }));
  await user.click(await screen.findByRole("menuitem", { name: "In 1 hour" }));
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^Snoozed Product photos until /));
  const sentSnooze = sent.filter((f) => f.action === "snooze");
  expect(sentSnooze).toHaveLength(1);
  expect(sentSnooze[0].args?.topic).toBe("t5");
  expect(sentSnooze[0].args?.until_ms).toBeGreaterThan(Date.now());
  // Snoozed is a folded band with its count; its rows show once it is opened.
  const band = await waitFor(() => {
    const found = document.querySelector<HTMLElement>('.sidebar .band[data-band="snoozed"]');
    if (!found) throw new Error("no Snoozed band");
    return found;
  });
  expect(band.querySelector(".band__head")).toHaveTextContent(/^Snoozed\s*1$/);
  expect(band.querySelectorAll(".row--chat")).toHaveLength(0);
  await user.click(band.querySelector(".band__head")!);
  await user.pointer({ keys: "[MouseRight]", target: row("Product photos") });
  expect(screen.queryByRole("menuitem", { name: /^Snooze/ })).toBeNull();
  await user.click(await screen.findByRole("menuitem", { name: "Unsnooze" }));
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent("Product photos is back"));
  expect(sent.filter((f) => f.action === "unsnooze").map((f) => f.args)).toEqual([{ topic: "t5" }]);
  await waitFor(() => expect(document.querySelector('.sidebar .band[data-band="snoozed"]')).toBeNull());
});

test("Settle moves a chat to Settled, and Unsettle returns it", async () => {
  const sent = sentFrames(["agents"]);
  const { user } = await openApp("#/", STATE);
  await waitFor(() => row("Checkout copy"));
  await menu(user, "Checkout copy");
  await user.click(await screen.findByRole("menuitem", { name: "Settle" }));
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent("Settled Checkout copy"));
  expect(sent.filter((f) => f.action === "settle").map((f) => f.args)).toEqual([{ topic: "t4" }]);
  const band = await waitFor(() => {
    const found = document.querySelector<HTMLElement>('.sidebar .band[data-band="settled"]');
    if (!found) throw new Error("no Settled band");
    return found;
  });
  await user.click(band.querySelector(".band__head")!);
  await menu(user, "Checkout copy");
  await user.click(await screen.findByRole("menuitem", { name: "Unsettle" }));
  expect(sent.filter((f) => f.action === "unsettle").map((f) => f.args)).toEqual([{ topic: "t4" }]);
  await waitFor(() => expect(row("Checkout copy").closest(".band")).not.toHaveAttribute("data-band", "settled"));
});

test("the palette snoozes and settles the chat in view", async () => {
  const sent = sentFrames(["agents"]);
  const { user } = await openApp("#/topic/t4", STATE);
  await screen.findByRole("main", { name: "Checkout copy" });
  await user.keyboard("{Control>}k{/Control}");
  const palette = within(await screen.findByRole("dialog", { name: "Search" }));
  await user.type(palette.getByRole("combobox"), ">snooze");
  expect(palette.getAllByRole("option").map((o) => o.textContent)).toEqual(expect.arrayContaining([expect.stringMatching(/Snooze in 1 hour/i), expect.stringMatching(/Snooze tomorrow morning/i)]));
  await user.click(palette.getByRole("option", { name: /Snooze in 1 hour/i }));
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^Snoozed Checkout copy until /));
  expect(sent.filter((f) => f.action === "snooze").map((f) => f.args?.topic)).toEqual(["t4"]);
  await user.keyboard("{Control>}k{/Control}");
  const again = within(await screen.findByRole("dialog", { name: "Search" }));
  await user.type(again.getByRole("combobox"), ">settle");
  await user.click(again.getByRole("option", { name: /^Settle/ }));
  await waitFor(() => expect(sent.filter((f) => f.action === "settle").map((f) => f.args?.topic)).toEqual(["t4"]));
});

test("By project folds a snoozed or settled chat out of its project into the trailing sections", async () => {
  const { user } = await openApp("#/");
  const group = () => within(document.querySelector<HTMLElement>(".sidebar")!).getByRole("region", { name: "acme-art.shop" });
  await waitFor(() => expect(within(group()).getByText("Product photos")).toBeInTheDocument());
  await menu(user, "Product photos");
  await user.click(await screen.findByRole("menuitem", { name: "Settle" }));
  await waitFor(() => expect(within(group()).queryByText("Product photos")).toBeNull());
  const band = await waitFor(() => {
    const found = document.querySelector<HTMLElement>('.sidebar .band[data-band="settled"]');
    if (!found) throw new Error("no Settled band");
    return found;
  });
  expect(band.querySelector(".band__head")).toHaveAttribute("aria-expanded", "false");
  // The trailing sections come after every project.
  const last = [...document.querySelectorAll(".sidebar .group")].at(-1)!;
  expect(last.compareDocumentPosition(band) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  await user.click(band.querySelector(".band__head")!);
  expect(row("Product photos").closest(".band")).toBe(band);
  // The project keeps its header and start button.
  expect(within(group()).getByRole("button", { name: "Start an agent in acme-art.shop" })).toBeInTheDocument();
});

test("Home leaves a snoozed chat's ask out of Needs you, and Unread rows carry their changes", async () => {
  const { user } = await openApp("#/", STATE);
  await waitFor(() => expect(home().getByText("Release notes")).toBeInTheDocument());
  expect(home().getByText("Release notes").closest(".ask-card")).toHaveTextContent("git push origin main");
  await menu(user, "Release notes");
  await user.click(await screen.findByRole("menuitem", { name: /^Snooze/ }));
  await user.click(await screen.findByRole("menuitem", { name: "In 1 hour" }));
  await waitFor(() => expect(within(screen.getByRole("main", { name: "Home" })).queryByText("git push origin main")).toBeNull());
  // A row shows its changes or pull request.
  expect(home().getByText("Checkout copy").closest(".row")!.querySelector(".row__git")).toHaveTextContent("+14 −2");
  expect(home().getByText("Product photos").closest(".row")!.querySelector(".row__git")).toHaveTextContent("#412");
});

test("By state lists each chat once in its own section: a manager's teammates are not under Needs you", async () => {
  await openApp("#/", STATE);
  await waitFor(() => row("Fix the HUD resize"));
  const needs = document.querySelector<HTMLElement>('.sidebar .band[data-band="needs_you"]')!;
  expect(within(needs).getByText("Fix the HUD resize")).toBeInTheDocument();
  expect(within(needs).queryByText("Web client parity")).toBeNull();
  expect(within(needs).queryByText("Resumed audit")).toBeNull();
  expect(row("Web client parity").closest(".band")).toHaveAttribute("data-band", "working");
  expect(all(".sidebar .row--chat").filter((r) => r.textContent?.includes("Web client parity"))).toHaveLength(1);
});

test("a project's header counts only the chats it lists: settled and snoozed ones leave its count and its urgent mark", async () => {
  const { user } = await openApp("#/");
  const header = (name: string) => within(document.querySelector<HTMLElement>(".sidebar")!).getByRole("region", { name }).querySelector<HTMLElement>(".project")!;
  await waitFor(() => expect(header("acme-art.shop").querySelector(".project__total")).toHaveTextContent("2"));
  await menu(user, "Product photos");
  await user.click(await screen.findByRole("menuitem", { name: "Settle" }));
  await waitFor(() => expect(header("acme-art.shop").querySelector(".project__total")).toHaveTextContent(/^1$/));
  // The approval in vendetta is the urgent mark until its chat is snoozed.
  expect(header("vendetta").querySelector(".state-counts .state-dot")?.className).toMatch(/tone-alarm/);
  await menu(user, "Release notes");
  await user.click(await screen.findByRole("menuitem", { name: /^Snooze/ }));
  await user.click(await screen.findByRole("menuitem", { name: "In 1 hour" }));
  await waitFor(() => expect(header("vendetta").querySelector(".state-counts .state-dot")?.className ?? "").not.toMatch(/tone-alarm/));
});

test("a row's last line says where it runs and, at its end, whom it works under or how its team does", async () => {
  await openApp("#/", STATE);
  await waitFor(() => row("Web client parity"));
  const facts = (title: string) => [...row(title).querySelector(".row__bottom")!.children].map((el) => el.textContent);
  expect(facts("Web client parity")).toEqual(["vendetta", "under Fix the HUD resize"]);
  expect(facts("Fix the HUD resize")).toEqual(["vendetta", "2 of 2 working"]);
});

test("row ages move on the minute, in the sidebar and on Home", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ["setTimeout", "clearTimeout", "Date"] });
  try {
    await openApp("#/", STATE);
    await waitFor(() => row("Web client parity"));
    const age = () => row("Web client parity").querySelector(".row__time")?.textContent;
    const homeAge = () => home().getByText("Checkout copy").closest(".row")!.querySelector(".row__time")?.textContent;
    const was = [age(), homeAge()];
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3 * 3_600_000 + 60_000);
    });
    await waitFor(() => expect([age(), homeAge()]).not.toEqual(was));
    expect(age()).not.toBe(was[0]);
    expect(homeAge()).not.toBe(was[1]);
  } finally {
    vi.useRealTimers();
  }
});
