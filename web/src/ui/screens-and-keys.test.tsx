// Where the rail, the keys and the list's folds lead, and what stays put beside a list: against the mock endpoint.
import { act } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { type Opened, agentsSent, all, go, mock, openApp, row, screen, sentFrames, showHistory, waitFor, within } from "../test/app";

const STATE = { prefs: { listBy: '"state"' } };
const nav = () => within(screen.getByRole("navigation", { name: "Screens" }));
const band = (kind: string) => {
  const found = document.querySelector<HTMLElement>(`.sidebar .band[data-band="${kind}"]`);
  if (!found) throw new Error(`no ${kind} section`);
  return found;
};
const head = (kind: string) => band(kind).querySelector<HTMLElement>(".band__head")!;
const listed = () => all(".sidebar .row--chat .row__title").map((el) => el.textContent);

test("a section folded by hand stays folded, and opens for a chat opened inside it", async () => {
  const { user, store } = await openApp("#/", STATE);
  await waitFor(() => row("Web client parity"));
  await user.click(head("working"));
  expect(head("working")).toHaveAttribute("aria-expanded", "false");
  expect(band("working").querySelectorAll(".row--chat")).toHaveLength(0);
  // A chat of another section leaves it folded.
  act(() => store.openFromSwitcher("t4"));
  await screen.findByRole("main", { name: "Checkout copy" });
  expect(head("working")).toHaveAttribute("aria-expanded", "false");
  // One of its own, by a link, opens it with the chat selected.
  go("#/topic/t1");
  await waitFor(() => expect(row("Web client parity")).toHaveClass("is-selected"));
  expect(head("working")).toHaveAttribute("aria-expanded", "true");
  // Folded again while it is open, the switcher opens it again.
  await user.click(head("working"));
  expect(head("working")).toHaveAttribute("aria-expanded", "false");
  act(() => store.openFromSwitcher("t1"));
  await waitFor(() => expect(row("Web client parity")).toHaveClass("is-selected"));
});

test("the next and previous chat keys follow the list as it is shown", async () => {
  const { user } = await openApp("#/", STATE);
  await waitFor(() => row("Web client parity"));
  const main = () => screen.getByRole("main").getAttribute("aria-label");
  const down = () => user.keyboard("{Alt>}{ArrowDown}{/Alt}");
  // With nothing open, the first row; then every row in turn, though a chat moves down as it is read.
  const titles = listed();
  expect(titles.length).toBeGreaterThan(8);
  for (const title of titles) {
    await down();
    await waitFor(() => expect(main()).toBe(title));
    await waitFor(() => expect(row(title!).querySelector(".badge")).toBeNull());
  }
  expect(listed()).not.toEqual(titles);
  await user.keyboard("{Alt>}{ArrowUp}{/Alt}");
  await waitFor(() => expect(main()).toBe(titles.at(-2)));
  // A section folded away is stepped over.
  go("#/");
  await screen.findByRole("main", { name: "Home" });
  const needs = band("needs_you").querySelectorAll(".row--chat").length;
  await user.click(head("needs_you"));
  const after = listed();
  expect(after).toHaveLength(titles.length - needs);
  for (const title of after.slice(0, 2)) {
    await down();
    await waitFor(() => expect(main()).toBe(title));
  }
});

test("Inbox's key returns to the last chat from another screen, as its click does", async () => {
  const { user } = await openApp("#/topic/t4", STATE);
  await screen.findByRole("main", { name: "Checkout copy" });
  for (const leave of [() => user.keyboard("l"), () => user.click(nav().getByRole("button", { name: /^Inbox/ }))]) {
    go("#/tasks");
    await screen.findByRole("main", { name: "Tasks" });
    await leave();
    await screen.findByRole("main", { name: "Checkout copy" });
  }
});

test("between a phone and a wide window, without a plugin's home page, Overview is Home beside the rail", async () => {
  const { user } = await openApp("#/", { width: 800, height: 900, before: () => mock("/ui?dashboard=off") });
  const overview = () => nav().getByRole("button", { name: "Overview" });
  const inbox = () => nav().getByRole("button", { name: /^Inbox/ });
  await waitFor(() => overview());
  expect(screen.queryByRole("main", { name: "Home" })).toBeNull();
  expect(inbox()).toHaveAttribute("aria-current", "page");
  for (const open of [() => user.click(overview()), () => user.keyboard("o")]) {
    await open();
    await screen.findByRole("main", { name: "Home" });
    expect(overview()).toHaveAttribute("aria-current", "page");
    expect(inbox()).not.toHaveAttribute("aria-current");
    // Inbox is the list alone again.
    await user.click(inbox());
    await waitFor(() => expect(screen.queryByRole("main", { name: "Home" })).toBeNull());
    expect(inbox()).toHaveAttribute("aria-current", "page");
  }
});

const shownSchedule = () => document.querySelector<HTMLElement>(".schedules__detail")!;
const onRow = () => document.querySelector(".schedule-row.is-on .item__title")?.textContent;

test("the schedule open beside the list stays when it is switched off or another needs a check", async () => {
  const { user } = await openApp("#/schedules/vendetta");
  await waitFor(() => expect(onRow()).toBeTruthy());
  const first = onRow();
  const toggle = () => within(shownSchedule()).getByRole("switch");
  expect(toggle()).toHaveAttribute("aria-checked", "true");
  await user.click(toggle());
  await waitFor(() => expect(document.querySelector(".schedule-row.is-on")).toHaveClass("is-off"));
  expect(onRow()).toBe(first);
  expect(toggle()).toHaveAttribute("aria-checked", "false");
  // The owner's own pick is what stays after that.
  const other = all(".schedule-row").find((el) => !el.classList.contains("is-on"))!;
  const picked = other.querySelector(".item__title")!.textContent;
  await user.click(other);
  await waitFor(() => expect(onRow()).toBe(picked));
  go("#/schedules/vendetta");
  await waitFor(() => expect(location.hash).toBe("#/schedules/vendetta"));
  expect(onRow()).toBe(picked);
});

test("a phone's More says which screens need attention, and its menu their figures", async () => {
  const { user } = await openApp("#/", { width: 390, height: 844, before: () => mock("/resources?on=1&variant=full&move=0") });
  const more = await waitFor(() => nav().getByRole("button", { name: /^More, .*Resources.* needs? attention$/ }));
  await user.click(more);
  expect(await screen.findByRole("menuitem", { name: /^Resources ?, \S/ })).toBeInTheDocument();
});

test("Home's Today keeps a snoozed task that is overdue, as the Tasks screen does", async () => {
  const snoozed = async ({ store }: Opened, title: string) => {
    const task = store.tasks!.tasks.find((t) => t.title === title)!;
    const { changeSnooze } = await import("../kit/tasks");
    await act(async () => void (await store.changeTask(changeSnooze(task, new Date(Date.now() + 3 * 3_600_000)))));
    await waitFor(() => expect(store.tasks!.tasks.find((t) => t.title === title)?.snoozedUntil).toBeDefined());
  };
  const app = await openApp("#/");
  const today = () => within(screen.getByRole("region", { name: "Today" }));
  await waitFor(() => expect(today().getByText("Renew the domain")).toBeInTheDocument());
  expect(today().getByText("Review the iOS build")).toBeInTheDocument();
  await snoozed(app, "Review the iOS build");
  await waitFor(() => expect(today().queryByText("Review the iOS build")).toBeNull());
  await snoozed(app, "Renew the domain");
  expect(today().getByText("Renew the domain").closest("a")).toHaveTextContent(/^overdue/);
});

test("the Master's plan is read once for the rail and Home together", async () => {
  const sent = sentFrames(["agents"]);
  await openApp("#/", STATE);
  await screen.findByRole("region", { name: "Usage" });
  await waitFor(() => nav().getByRole("button", { name: /^Usage/ }));
  expect(agentsSent("info")).toHaveLength(1);
  // Home left and opened again shows what the rail already has.
  go("#/tasks");
  await screen.findByRole("main", { name: "Tasks" });
  go("#/");
  await screen.findByRole("region", { name: "Usage" });
  expect(sent.filter((f) => f.action === "info")).toHaveLength(1);
});

test("a plugin's line without a time ends with its project, after its own parts", async () => {
  const { store } = await openApp("#/p/dashboard/overview", { width: 1280 });
  await waitFor(() => expect(document.querySelector(".dash-lane")).not.toBeNull());
  const nodes = {
    top: { kind: "lanes", children: ["lane"] },
    lane: { kind: "lane", title: "Soon", children: ["list"] },
    list: { kind: "list", title: "Coming up", children: ["plain", "timed"] },
    plain: { kind: "row", title: "Nightly review", spans: [{ text: "paused" }], project: { name: "billing" } },
    timed: { kind: "row", title: "Health check", spans: [{ time: Date.now() + 3_600_000, style: "run" }], project: { name: "vendetta" } },
  };
  act(() => {
    store.takeUi({ type: "ui_page", plugin: "dashboard", page: "overview", rev: 9999, title: "Overview", root: "top", nodes });
    store.changed();
  });
  const line = (title: string) => within(screen.getByRole("main", { name: "Overview" })).getByText(title).closest(".when-line")!;
  await waitFor(() => expect(line("Nightly review").querySelector(".item__end")).toHaveTextContent(/^paused\s*billing$/));
  expect(line("Health check").querySelector(".item__end")).toHaveTextContent(/^vendetta$/);
});

test("Home's Today says a task that starts and is due today once, and moves with the clock", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ["setTimeout", "clearTimeout", "Date"] });
  // Noon, where the tasks are kept.
  vi.setSystemTime(new Date("2026-06-10T09:00:00Z"));
  try {
    const { store } = await openApp("#/");
    await waitFor(() => expect(store.tasks?.available).toBe(true));
    const zone = store.tasks!.timezone;
    const at = (minutes: number) => ({ kind: "moment" as const, at: new Date(Date.now() + minutes * 60_000), zone });
    const [task] = store.tasks!.tasks;
    const plain = { ...task, projectIds: [], status: "open" as const, scheduled: undefined, deadline: undefined, snoozedUntil: undefined };
    act(() => {
      store.tasks = {
        ...store.tasks!,
        tasks: [
          { ...plain, id: "both", title: "Send the offer", scheduled: at(30), deadline: at(120) },
          { ...plain, id: "later", title: "Call the printer", scheduled: at(-60), snoozedUntil: new Date(Date.now() + 10 * 60_000) },
        ],
      };
      store.changed();
    });
    const today = () => all(".when-lines a", screen.getByRole("region", { name: "Today" })).map((el) => el.textContent);
    await waitFor(() => expect(today()).toHaveLength(1));
    expect(today()[0]).toContain("Send the offer");
    await act(async () => void (await vi.advanceTimersByTimeAsync(11 * 60_000)));
    await waitFor(() => expect(today().join()).toContain("Call the printer"));
    // Past its deadline it is late, with no new list.
    await act(async () => void (await vi.advanceTimersByTimeAsync(130 * 60_000)));
    await waitFor(() => expect(today().find((line) => line?.includes("Send the offer"))).toMatch(/^overdue/));
  } finally {
    vi.useRealTimers();
  }
});

test("with History in the sidebar the next and previous keys walk its open chats", async () => {
  const { user } = await openApp("#/", STATE);
  await waitFor(() => row("Web client parity"));
  await showHistory(user);
  await waitFor(() => expect(all(".sidebar .row--history").length).toBeGreaterThan(3));
  const shown = all('.sidebar .row--history:not(.is-exited) .row__link[title="Open its chat"] .row__title').map((el) => el.textContent);
  for (const title of shown.slice(0, 3)) {
    await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
    await waitFor(() => expect(screen.getByRole("main")).toHaveAccessibleName(title!));
  }
  await user.keyboard("{Alt>}{ArrowUp}{/Alt}");
  await waitFor(() => expect(screen.getByRole("main")).toHaveAccessibleName(shown[1]!));
});

test("a message found in the palette says its chat's manager", async () => {
  const { user } = await openApp("#/");
  await user.keyboard("{Control>}k{/Control}");
  const palette = within(await screen.findByRole("dialog", { name: "Search" }));
  await user.type(palette.getByRole("combobox"), "the");
  await user.click(palette.getByRole("radio", { name: "Messages" }));
  await waitFor(() => expect(all(".is-hit").find((el) => el.querySelector(".item__title")?.textContent === "Web client parity")).toHaveTextContent(/under Fix the HUD resize · /));
});
