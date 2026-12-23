// The web client against the mock endpoint: personal tasks, the calendar, and schedules. Making and
// running schedules through their dialogs stays in e2e/tasks-schedules.spec.ts for now: no dialog
// opened for them here.
import { expect, test } from "vitest";
import { all, openApp, screen, waitFor, within } from "../test/app";

const $ = (selector: string, root: ParentNode = document) => root.querySelector<HTMLElement>(selector);
const find = (selector: string, text: string, root: ParentNode = document) => {
  const found = all(selector, root).find((el) => el.textContent?.toLowerCase().includes(text.toLowerCase()));
  if (!found) throw new Error(`no ${selector} with ${text}`);
  return found;
};
const dialogEl = () => {
  const open = all("dialog[open]").at(-1);
  if (!open) throw new Error("no open dialog");
  return open;
};
const dialog = () => within(dialogEl());
const toast = () => $(".toast");

test("completes, edits, snoozes, and creates personal tasks", async () => {
  const { user } = await openApp("#/tasks");
  await user.click(await screen.findByRole("button", { name: "Mark Read the Bun 2 changelog done" }));
  await waitFor(() => expect(find(".task-section", "done")).toHaveTextContent("Read the Bun 2 changelog"));
  await user.click(screen.getByRole("button", { name: "Reopen" }));
  await waitFor(() => expect(find(".task-section", "Personal")).toHaveTextContent("Read the Bun 2 changelog"));
  await user.click(screen.getByRole("button", { name: "Actions for Coach check-in" }));
  await user.click(await screen.findByRole("menuitem", { name: "Snooze" }));
  await user.click(await screen.findByRole("menuitem", { name: "Tomorrow morning" }));
  await waitFor(() => expect(find(".task-section", "snoozed")).toHaveTextContent("Coach check-in"));
  await user.click(screen.getByRole("button", { name: "New task" }));
  await user.type(await waitFor(() => dialog().getByLabelText("Title")), "Buy coffee");
  await user.click(dialog().getByRole("switch", { name: "Deadline" }));
  await user.click(dialog().getByRole("button", { name: "Add" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Task added$/));
  await waitFor(() => expect(find(".task", "Buy coffee")).toHaveTextContent("Due"));
});

test("shows tasks on a week calendar and opens them", async () => {
  const { user } = await openApp("#/tasks", { prefs: { tasksCalendar: "true" } });
  await waitFor(() => expect(all(".calendar__head")).toHaveLength(7));
  await waitFor(() => expect($(".late-label")).toHaveTextContent(/^1 overdue$/));
  await user.click(await waitFor(() => find(".calendar__entry", "Coach check-in")));
  await waitFor(() => expect(all("dialog[open]").some((el) => /edit task/i.test(el.textContent ?? ""))).toBe(true));
});

test("a phone's switch between the list and the calendar is icons with their names, beside the whole title", async () => {
  const { user } = await openApp("#/tasks", { prefs: { tasksCalendar: "false" }, width: 390, height: 844 });
  const view = (name: string) => screen.getByRole("radio", { name });
  const title = () => within(screen.getByRole("main", { name: "Tasks" })).getByRole("heading", { level: 1 });
  await user.click(await screen.findByRole("radio", { name: "Calendar" }));
  await waitFor(() => expect(title()).toHaveTextContent(/^Calendar$/));
  expect(view("Calendar")).toHaveAttribute("aria-checked", "true");
  expect(view("Calendar").querySelector("svg")).not.toBeNull();
  await user.click(view("List"));
  await waitFor(() => expect(title()).toHaveTextContent(/^Tasks$/));
});

test("opens the calendar from the home list", async () => {
  const { user } = await openApp();
  await user.click(await screen.findByRole("button", { name: "Calendar" }));
  await waitFor(() => expect($(".calendar")).not.toBeNull());
});

test("opens a project's schedules from its header", async () => {
  const { user } = await openApp();
  const button = await screen.findByRole("link", { name: "vendetta schedules, 2" });
  // vendetta's, and billing's file schedule.
  expect(all('.project__link[href^="#/schedules"]')).toHaveLength(2);
  await user.click(button);
  await waitFor(() => expect(location.hash).toMatch(/#\/schedules\/vendetta$/));
  await waitFor(() => expect($(".screen__head h1")).toHaveTextContent(/^vendetta$/));
  await waitFor(() => expect(all(".schedule-row")).toHaveLength(2));
  expect(all(".schedule-row").filter((el) => el.textContent?.includes("tesla-news"))).toHaveLength(0);
  await user.click(find(".schedule-row", "daily-health-check"));
  await waitFor(() => expect(location.hash).toMatch(/#\/schedules\/vendetta\/daily-health-check$/));
  expect(all(".schedule-row")).toHaveLength(2);
  await user.click(screen.getByRole("button", { name: "All schedules" }));
  // billing's file schedule among them.
  await waitFor(() => expect(all(".schedule-row")).toHaveLength(4));
});

test("files tasks under projects and opens a project's tasks", async () => {
  const { user } = await openApp();
  await user.click(await screen.findByRole("link", { name: "vendetta tasks, 1" }));
  await waitFor(() => expect(location.hash).toMatch(/#\/tasks\/vendetta$/));
  await waitFor(() => expect($(".screen__head h1")).toHaveTextContent(/^vendetta$/));
  await waitFor(() => expect(all(".task")).toHaveLength(1));
  expect($(".task")).toHaveTextContent("Review the iOS build");
  await user.click(screen.getByRole("button", { name: "New task" }));
  await waitFor(() => expect(dialog().getByLabelText("Project")).toHaveValue("vendetta"));
  await user.type(dialog().getByLabelText("Title"), "Ship the web client");
  await user.click(dialog().getByRole("button", { name: "Add" }));
  await waitFor(() => find(".task", "Ship the web client"));
  await user.click(screen.getByRole("button", { name: "All tasks" }));
  // Late and today's first, saying their project; then personal ones, and each project.
  await waitFor(() => expect(all(".task-section .q-section__title").map((el) => el.textContent?.trim())).toEqual(["Overdue 1", "Today 2", "Personal 2", "vendetta 1", "Snoozed 1"]));
  expect(find(".task-section", "Overdue")).toHaveTextContent("Renew the domain");
  expect(find(".task", "Renew the domain")).toHaveTextContent("acme-art.shop");
  await user.click($(".task__body", find(".task", "Read the Bun 2 changelog"))!);
  await user.selectOptions(await waitFor(() => dialog().getByLabelText("Project")), "vendetta");
  await user.click(dialog().getByRole("button", { name: "Save" }));
  await waitFor(() => expect(find(".task-section__project", "vendetta").closest(".task-section")).toHaveTextContent("Read the Bun 2 changelog"));
  await user.click($("a", find(".task-section__project", "vendetta"))!);
  await waitFor(() => expect(location.hash).toMatch(/#\/tasks\/vendetta$/));
  await user.click(screen.getByRole("button", { name: "All tasks" }));
  await user.click(await screen.findByRole("button", { name: "Actions for Renew the domain" }));
  await user.click(await screen.findByRole("menuitem", { name: "All tasks in acme-art.shop" }));
  await waitFor(() => expect(location.hash).toMatch(/#\/tasks\/acme-art\.shop$/));
  await user.pointer({ keys: "[MouseRight]", target: find(".project", "acme-art.shop") });
  await screen.findByRole("menuitem", { name: "Project tasks" });
  await user.click(screen.getByRole("menuitem", { name: "Project schedules" }));
  await waitFor(() => expect(location.hash).toMatch(/#\/schedules\/acme-art\.shop$/));
});

test("opens tasks from the toolbar", async () => {
  const { user } = await openApp("#/", { prefs: { tasksCalendar: "true" } });
  await user.click(within(screen.getByRole("navigation", { name: "Screens" })).getByRole("button", { name: /^Tasks/ }));
  await waitFor(() => expect(location.hash).toMatch(/#\/tasks$/));
  await waitFor(() => expect($(".tasks")).not.toBeNull());
});
