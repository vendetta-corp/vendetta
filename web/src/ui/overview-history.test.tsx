// The web client against the mock endpoint: the overview, starting and resuming, history, renames,
// and pictures. An uploaded picture's crop and encoding need a browser's canvas; the schedule
// dialog's checks, deleting from History, and the Master and root chats' pictures stay there too
// for now:
// e2e/overview-history.spec.ts.
import { act } from "@testing-library/react";
import { expect, test } from "vitest";
import { agentsSent, all, mock, openApp, row, screen, strip, waitFor, within, doAction } from "../test/app";

const overviewEl = () => screen.getByRole("main", { name: "Overview" });
const overview = () => within(overviewEl());
const verdict = () => overviewEl().querySelector(".screen__sub");
const history = (text: string) => all(".row--history").find((el) => el.textContent?.includes(text));
/** The History row with `text`, which must be there. */
const historyRow = (text: string) => {
  const found = history(text);
  if (!found) throw new Error(`no history row ${text}`);
  return found;
};
const toast = () => document.querySelector(".toast");
type User = Awaited<ReturnType<typeof openApp>>["user"];
const showHistory = (user: User) => doAction(user, "History");
const showChats = (user: User) => user.click(screen.getByRole("button", { name: "Back to chats" }));

test("shows the overview at home and opens what it lists", async () => {
  const { user } = await openApp("#/p/dashboard/overview");
  await waitFor(() => expect(verdict()?.textContent).toMatch(/^3 need you/));
  const needs = () => within(overview().getByRole("region", { name: "Needs you" }));
  await waitFor(() => expect(needs().getByRole("group", { name: "Release notes" })).toBeInTheDocument());
  expect(needs().getByText("Where should the HUD anchor?")).toBeInTheDocument();
  expect(within(overview().getByRole("region", { name: "Working" })).getByRole("group", { name: "Web client parity" })).toBeInTheDocument();
  // A ready agent shows its last reply.
  await waitFor(() => expect(within(overview().getByRole("region", { name: "Ready" })).getByRole("group", { name: "Checkout copy" }).querySelector(".dash-card__line")?.textContent).toMatch(/^Copy audit/));
  await waitFor(() => expect(within(overview().getByRole("list", { name: "Notices" })).getByText(/check the last run/)).toBeInTheDocument());
  const today = () => within(overview().getByRole("region", { name: "Coming up" })).getByRole("button", { name: "Today's tasks" });
  await waitFor(() => expect(today()).toHaveTextContent("Renew the domain"));
  expect(today()).toHaveTextContent("overdue");
  expect(today()).not.toHaveTextContent("Call the accountant");
  expect(within(overview().getByRole("region", { name: "Ended today" })).getByRole("group", { name: "Personal coach" })).toBeInTheDocument();
  await user.click(needs().getByRole("group", { name: "Fix the HUD resize" }).querySelector<HTMLElement>(".dash-card__title")!);
  await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t2$/));
  await doAction(user, "Overview");
  await waitFor(() => expect(verdict()?.textContent).toMatch(/^3 need you/));
  await user.click(await waitFor(() => within(overview().getByRole("list", { name: "Notices" })).getByText(/tesla-news: check the last run/)));
  await waitFor(() => expect(location.hash).toMatch(/#\/schedule\/tesla-news$/));
});

test("acts on an agent from its card's menu as from its chat row", async () => {
  const { user } = await openApp("#/p/dashboard/overview");
  // A right click offers the card's items, its chat row's menu, then its project's.
  await user.pointer({ keys: "[MouseRight]", target: await waitFor(() => overview().getByRole("group", { name: "Web client parity" })) });
  await waitFor(() => {
    const names = screen.getAllByRole("menuitem").map((el) => el.textContent?.trim());
    for (const label of ["Open chat", "Interrupt", "Pin", "Mute", "Rename…", "View terminal", "Restart", "Stop agent", "Open project"]) {
      expect(names).toContain(label);
    }
    expect(names.indexOf("Open chat")).toBeLessThan(names.indexOf("Interrupt"));
    expect(names.indexOf("Interrupt")).toBeLessThan(names.indexOf("Pin"));
    expect(names.indexOf("Stop agent")).toBeLessThan(names.indexOf("Open project"));
  });
  await user.click(screen.getByRole("menuitem", { name: "Stop agent" }));
  await user.click(await waitFor(() => within(screen.getByRole("dialog")).getByRole("button", { name: "Stop agent" })));
  // It ended today.
  await waitFor(() => expect(within(overview().getByRole("region", { name: "Ended today" })).getByRole("group", { name: "Web client parity" })).toBeInTheDocument());
});

test("opens the overview on a phone, where home is the chat list", async () => {
  const { user } = await openApp("#/p/dashboard/overview", { width: 390, height: 844 });
  await doAction(user, "Overview");
  await waitFor(() => expect(location.hash).toMatch(/#\/p\/dashboard\/overview$/));
  await waitFor(() => expect(overview().getByRole("tablist", { name: "Lanes" })).toBeInTheDocument());
  await waitFor(() => expect(within(overview().getByRole("tabpanel", { name: "Needs you" })).getByRole("group", { name: "Release notes" })).toBeInTheDocument());
  await user.click(screen.getAllByRole("link", { name: "Chats" })[0]);
  await waitFor(() => expect(location.hash).not.toMatch(/overview/));
});

test("shows an agent still starting with a loader in its row, chat, history, and its overview card", async () => {
  const { user } = await openApp("#/p/dashboard/overview");
  const starting = await waitFor(() => row("Resumed audit"));
  await waitFor(() => expect(starting.querySelector(".row__glyph .state-dot.is-starting")).not.toBeNull());
  // Resumed audit is muted: reveal muted cards on the Overview first.
  await user.click(await waitFor(() => within(overview().getByRole("radiogroup", { name: "Hide muted or Show muted" })).getByRole("radio", { name: "Show muted" })));
  await waitFor(() => expect(overview().getByRole("group", { name: "Resumed audit" }).querySelector(".state-dot.is-starting")).not.toBeNull());
  await user.click(starting.querySelector<HTMLElement>(".row__link") ?? starting);
  const chatEl = await screen.findByRole("main", { name: "Resumed audit" });
  await waitFor(() => expect(strip()).toHaveTextContent(/^Starting/));
  expect(chatEl.querySelector(".chat__head .state-dot.is-starting")).not.toBeNull();
  // Its transcript is still on its way, so the chat does not read as empty.
  expect(within(chatEl).getByRole("heading", { name: "Starting…" })).toBeInTheDocument();
  expect(within(chatEl).queryByText("No messages yet")).toBeNull();
  await showHistory(user);
  const entry = () => all(".row--history").find((el) => el.querySelector(".row__title")?.textContent === "Claude");
  await waitFor(() => expect(entry()?.querySelector(".row__state")).toHaveTextContent(/^Starting…$/));
  expect(entry()?.querySelector(".row__glyph .state-dot.is-starting")).not.toBeNull();
});

test("shows loaders, never empty states, until history, the overview, schedules, and tasks arrive", async () => {
  // The chat list reads history at once for its exited counts: it is still loading when the tab opens.
  let { user } = await openApp("#/p/dashboard/overview", { delays: { ui_open: 1500, "agents.history": 4000 } });
  await waitFor(() => expect(overview().getByRole("status", { name: "Reading the overview" })).toBeInTheDocument());
  await waitFor(() => expect(verdict()?.textContent).toMatch(/^3 need you/));
  expect(overview().queryByRole("status", { name: "Reading the overview" })).toBeNull();
  await showHistory(user);
  await waitFor(() => expect(screen.getByRole("status", { name: "Loading history" })).toBeInTheDocument());
  expect(screen.queryByText("No history yet")).toBeNull();
  await waitFor(() => expect(history("Personal coach")).toBeDefined());
  expect(screen.queryByRole("status", { name: "Loading history" })).toBeNull();

  ({ user } = await openApp("#/project/acme-art.shop", { delays: { "agents.history": 1500 } }));
  const project = () => within(screen.getByRole("main", { name: "acme-art.shop" }));
  await waitFor(() => expect(project().getByRole("status", { name: "Loading earlier conversations" })).toBeInTheDocument());
  await waitFor(() => expect(project().getByRole("region", { name: "Ended" })).toHaveTextContent("Old pricing experiment"));
  // The page is the project's: its rows, ended ones too, don't name it again.
  expect(project().getByRole("region", { name: "Ended" })).not.toHaveTextContent("acme-art.shop");

  await openApp("#/schedules", { delays: { "schedule.list": 1500 } });
  await waitFor(() => expect(screen.getByRole("status", { name: "Loading schedules" })).toBeInTheDocument());
  await screen.findByRole("link", { name: /tesla-news/ });
  expect(screen.queryByRole("status", { name: "Loading schedules" })).toBeNull();

  await openApp("#/tasks", { delays: { tasks: 1500 } });
  await waitFor(() => expect(screen.getByRole("status", { name: "Loading tasks" })).toBeInTheDocument());
  await waitFor(() => expect(all(".task").some((el) => el.textContent?.includes("Renew the domain"))).toBe(true));
});

test("shows a resumed conversation starting in history and its chat before Vendetta answers", async () => {
  const { user } = await openApp("#/p/dashboard/overview", { delays: { "agents.resume": 1500 } });
  await mock("/exit?topic=t5");
  // Exited and read, it stays in the one list with the live agents.
  await user.pointer({ keys: "[MouseRight]", target: await waitFor(() => row("Product photos")) });
  await user.click(await screen.findByRole("menuitem", { name: "Mark as read" }));
  await waitFor(() => expect(row("Product photos").querySelector(".badge")).toBeNull());
  await showHistory(user);
  await waitFor(() => expect(historyRow("Product photos").querySelector(".row__resume")).not.toBeNull());
  await user.click(history("Product photos")!.querySelector<HTMLElement>(".row__link")!);
  await user.click(await waitFor(() => within(screen.getByRole("dialog")).getByRole("button", { name: "Resume" })));
  await waitFor(() => expect(history("Product photos")?.querySelector(".row__resume")).toBeNull());
  expect(history("Product photos")?.querySelector(".row__state")).toHaveTextContent(/^Starting…$/);
  expect(history("Product photos")?.querySelector(".row__glyph .state-dot.is-starting")).not.toBeNull();
  await showChats(user);
  // Its dot says it is starting.
  await waitFor(() => expect(row("Product photos").querySelector(".row__glyph .state-dot.is-starting")).not.toBeNull());
  await waitFor(() => expect(toast()).toHaveTextContent("Resuming Product photos"));
  // The agent comes up in the same chat.
  await waitFor(() => expect(row("Product photos").querySelector(".row__glyph .state-dot.is-starting")).toBeNull(), { timeout: 10_000 });
});

test("shows a conversation resumed from the overview as starting until it runs", async () => {
  const { user } = await openApp("#/p/dashboard/overview", { delays: { "agents.resume": 1500 } });
  const ended = () => within(overview().getByRole("region", { name: "Ended today" }));
  const coach = () => ended().getByRole("group", { name: "Personal coach" });
  await user.click(await waitFor(() => within(coach()).getByRole("button", { name: "Actions for Personal coach" })));
  await user.click(await screen.findByRole("menuitem", { name: "Resume" }));
  await user.click(await waitFor(() => within(screen.getByRole("dialog")).getByRole("button", { name: "Resume" })));
  await waitFor(() => expect(coach().querySelector(".state-dot.is-starting")).not.toBeNull());
  // Starting, it offers no Resume again.
  await user.click(within(coach()).getByRole("button", { name: "Actions for Personal coach" }));
  await screen.findByRole("menu");
  expect(screen.queryByRole("menuitem", { name: "Resume" })).toBeNull();
  await user.keyboard("{Escape}");
  await showHistory(user);
  await waitFor(() => expect(history("Personal coach")?.querySelector(".row__state")).toHaveTextContent(/^Starting…$/));
  // Once it runs, it is no longer an ended conversation, and it has its chat.
  await waitFor(() => expect(ended().queryAllByText("Personal coach")).toHaveLength(0), { timeout: 10_000 });
  await showChats(user);
  await waitFor(() => expect(row("Personal coach")).toBeInTheDocument());
});

test("moves a conversation to the top of History with a fresh age when its turn ends", async () => {
  const { user } = await openApp("#/p/dashboard/overview");
  await showHistory(user);
  const live = () => all(".row--history:not(.is-exited)");
  const pantry = () => live().find((el) => el.querySelector(".row__title")?.textContent === "Pantry sync");
  await waitFor(() => expect(pantry()).toBeDefined());
  expect(pantry()!.querySelector(".row__time")).not.toHaveTextContent(/^now$/);
  expect(live()[1].querySelector(".row__title")).not.toHaveTextContent(/^Pantry sync$/);
  // A turn starts and ends with History open: only its chat's own events reach the app.
  await mock("/state?topic=t9&state=running");
  await mock("/say?topic=t9&text=Synced.");
  await mock("/state?topic=t9&state=idle");
  // Right after the running agent (the muted one starting sits below), with the age its chat now has.
  await waitFor(() => expect(live()[1].querySelector(".row__title")).toHaveTextContent(/^Pantry sync$/));
  await waitFor(() => expect(pantry()!.querySelector(".row__time")).toHaveTextContent(/^now$/));
});

test("reads a conversation as exited again when resuming it fails", async () => {
  const { user } = await openApp("#/p/dashboard/overview", { delays: { "agents.resume": 1500 } });
  await mock(`/fail?request=agents.resume&message=${encodeURIComponent("The project session is gone")}`);
  await showHistory(user);
  const coach = () => historyRow("Personal coach");
  await user.click(await waitFor(() => coach().querySelector<HTMLElement>(".row__link")!));
  await user.click(await waitFor(() => within(screen.getByRole("dialog")).getByRole("button", { name: "Resume" })));
  await waitFor(() => expect(coach().querySelector(".row__state")).toHaveTextContent(/^Starting…$/));
  await waitFor(() => expect(toast()).toHaveTextContent(/^The project session is gone$/));
  await waitFor(() => expect(coach().querySelector(".row__resume")).not.toBeNull());
  expect(coach().querySelector(".row__state")).toBeNull();
});

test("keeps an exited conversation when its deletion is cancelled or refused", async () => {
  const deletes = agentsSent("delete");
  const { user } = await openApp("#/p/dashboard/overview");
  await showHistory(user);
  const entry = () => historyRow("Old pricing experiment");
  await waitFor(() => expect(entry()).toBeTruthy());
  await user.hover(entry()!);
  await user.click(within(entry()!).getByRole("button", { name: "Delete Old pricing experiment" }));
  const dialog = () => screen.getByRole("dialog");
  await waitFor(() => expect(within(dialog()).getByRole("heading")).toHaveTextContent(/^Delete Old pricing experiment\?$/));
  await user.click(within(dialog()).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(entry()).toBeDefined();
  expect([...deletes]).toEqual([]);
  // A refusal is shown as is, and the conversation stays.
  await mock(`/fail?request=agents.delete&message=${encodeURIComponent("This conversation or its chats changed; review the deletion again")}`);
  await user.hover(entry()!);
  await user.click(within(entry()!).getByRole("button", { name: "Delete Old pricing experiment" }));
  await user.click(await waitFor(() => within(dialog()).getByRole("button", { name: "Delete" })));
  await waitFor(() => expect(document.querySelector(".toast--error")).toHaveTextContent(/^This conversation or its chats changed; review the deletion again$/));
  await waitFor(() => expect(within(entry()!).getAllByRole("button", { name: "Delete Old pricing experiment" })).toHaveLength(1));
  // Without a chat, by its conversation key.
  expect([...deletes]).toEqual([{ conversation_key: "k-old", waits: true }]);
});

test("shows a rename as pending until Vendetta answers", async () => {
  const { user } = await openApp("#/topic/t4", { delays: { "agents.rename": 1500 } });
  await user.pointer({ keys: "[MouseRight]", target: await waitFor(() => row("Checkout copy")) });
  await user.click(await screen.findByRole("menuitem", { name: "Rename…" }));
  const name = await screen.findByRole("textbox", { name: "Name" });
  await user.clear(name);
  await user.type(name, "Shop checkout");
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(within(row("Checkout copy")).getByRole("status", { name: "Renaming" })).toBeInTheDocument());
  expect(within(document.querySelector<HTMLElement>(".chat__head")!).getByRole("status", { name: "Renaming" })).toBeInTheDocument();
  await waitFor(() => row("Shop checkout"));
  await waitFor(() => expect(screen.queryAllByRole("status", { name: "Renaming" })).toHaveLength(0));
});

test("History lists each section by the ages its rows say, newest first", async () => {
  const { user, store } = await openApp("#/");
  await showHistory(user);
  await waitFor(() => historyRow("Flaky test triage"));
  const lines = () => all(".sidebar .row--history").map((el) => `${el.querySelector(".row__title")?.textContent} ${el.querySelector(".row__time")?.textContent ?? ""}`);
  const ended = () => lines().filter((line) => /^(Personal coach|Flaky test triage) /.test(line));
  expect(ended()).toEqual(["Personal coach 1d", "Flaky test triage 2d"]);
  // The two swap their times, in the order the server gave them.
  const [coach, triage] = ["Personal coach", "Flaky test triage"].map((title) => store.history!.find((e) => e.title === title)!.updatedMs);
  act(() => {
    store.history = store.history!.map((e) => (e.title === "Personal coach" ? { ...e, updatedMs: triage } : e.title === "Flaky test triage" ? { ...e, updatedMs: coach } : e));
    store.changed();
  });
  expect(ended()).toEqual(["Flaky test triage 1d", "Personal coach 2d"]);
  // A chat's own last message counts, whatever its entry says.
  expect(lines()[0]).not.toMatch(/^Checkout copy /);
  await mock(`/say?topic=t4&text=${encodeURIComponent("Done with the copy.")}`);
  await waitFor(() => expect(lines().filter((line) => !line.endsWith(" ") && !line.startsWith("Master"))[0]).toBe("Checkout copy now"));
});
