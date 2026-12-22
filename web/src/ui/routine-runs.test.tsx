// The web client against the mock endpoint: a manager's routine team updates as one run row, and the
// unread rule (a quiet message never counts) in rows and the tab's count.
import { expect, test } from "vitest";
import { act } from "@testing-library/react";
import { doAction, fireAlert, go, mock, openAbout, openApp, openRow, poll, row, screen, showHistory, strip, waitFor, within } from "../test/app";

const titleCount = () => Number(/^\((\d+)\)/.exec(document.title)?.[1] ?? 0);
const NOTE = "Noted the changelog draft; nothing to relay.";

test("a manager's routine team updates fold into one run row that opens and closes", async () => {
  const { user } = await openApp("#/");
  await openRow(user, "Docs lead");
  const main = screen.getByRole("main", { name: "Docs lead" });
  const line = await within(main).findByRole("button", { name: /2 routine team updates/ });
  expect(line).toHaveAttribute("aria-expanded", "false");
  expect(within(main).queryByText(NOTE)).toBeNull();
  await user.click(line);
  expect(line).toHaveAttribute("aria-expanded", "true");
  expect(await within(main).findByText(NOTE)).toBeInTheDocument();
  await user.click(line);
  await waitFor(() => expect(within(main).queryByText(NOTE)).toBeNull());
});

test("an owner message after the run stays its own row and the run stays folded", async () => {
  const { user } = await openApp("#/");
  await openRow(user, "Docs lead");
  const main = screen.getByRole("main", { name: "Docs lead" });
  await within(main).findByRole("button", { name: /2 routine team updates/ });
  await user.click(within(main).getByRole("textbox", { name: "Message" }));
  await user.paste("Thanks, carry on");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(within(main).getByText("Thanks, carry on")).toBeInTheDocument());
  expect(within(main).getByRole("button", { name: /2 routine team updates/ })).toHaveAttribute("aria-expanded", "false");
  expect(within(main).queryByText(NOTE)).toBeNull();
});

test("a muted chat's quiet message counts no unread, in its row or the tab", async () => {
  await openApp("#/");
  expect(row("Resumed audit").querySelector(".badge")).toBeNull();
  const before = titleCount();
  await mock(`/say?topic=t6&text=${encodeURIComponent("Quiet progress note")}`);
  await poll(() => 0, () => expect(row("Resumed audit")).toHaveClass("is-muted"));
  expect(row("Resumed audit").querySelector(".badge")).toBeNull();
  expect(titleCount()).toBe(before);
  // An unmuted manager's one reply counts, none of its quiet team-update replies.
  expect(row("Docs lead").querySelector(".badge")).toHaveTextContent(/^1$/);
});

test("an alert in a muted chat counts on its row, not in the tab", async () => {
  await openApp("#/");
  const before = titleCount();
  await fireAlert("t6", "Disk almost full", { sound: "alarm" });
  await waitFor(() => expect(row("Resumed audit")).toHaveClass("is-unread"));
  expect(row("Resumed audit").querySelector("a")).toHaveAttribute("aria-description", expect.stringContaining("1 unread"));
  expect(titleCount()).toBe(before);
});

test("every screen says a manager was last active before its routine updates", async () => {
  // Docs lead spoke 15 hours ago; its team's routine updates came 14 and 13 hours ago. A question waits, which its strip and info window say with the time.
  const { user } = await openApp("#/topic/t11", { before: () => mock("/state?topic=t11&state=question") });
  const time = (el: Element | null | undefined) => el?.querySelector(".row__time")?.textContent;
  await waitFor(() => expect(time(row("Docs lead"))).toBe("15h"));
  const about = await openAbout(user, "Docs lead");
  expect(about.querySelector(".about__state")).toHaveTextContent(/15h/);
  expect(strip()).toHaveTextContent(/15h/);
  await user.keyboard("{Escape}");
  // A member's info window names it too, and the team view.
  go("#/topic/t13");
  await screen.findByRole("main", { name: "API reference lead" });
  expect(within(await openAbout(user, "API reference lead")).getByRole("button", { name: /Docs lead/ })).toHaveTextContent("15h");
  await user.keyboard("{Escape}");
  const inspector = within(screen.getByRole("complementary", { name: /^Details of / }));
  await user.click(inspector.getByRole("tab", { name: "Team" }));
  const managers = await inspector.findByRole("region", { name: "Managers" });
  await waitFor(() => expect(time(managers)).toBe("15h"));
  await doAction(user, "Overview");
  await waitFor(() => expect(within(screen.getByRole("main", { name: "Overview" })).getByRole("group", { name: "Docs lead" })).toHaveTextContent("15h"));
  await showHistory(user);
  await waitFor(() => expect(time([...document.querySelectorAll(".row--history")].find((el) => el.textContent?.includes("Docs lead")))).toBe("15h"));
  // The search.
  await user.keyboard("{Control>}k{/Control}");
  const hit = [...(await screen.findByRole("dialog", { name: "Search" })).querySelectorAll('[role="option"]')].find((el) => el.querySelector(".switcher__title")?.textContent === "Docs lead");
  expect(hit).toHaveTextContent(/15h/);
});

test("a search hit inside a folded run opens the run and shows the hit", async () => {
  const { user } = await openApp("#/");
  await openRow(user, "Docs lead");
  const main = screen.getByRole("main", { name: "Docs lead" });
  const line = await within(main).findByRole("button", { name: /2 routine team updates/ });
  expect(within(main).queryByText(NOTE)).toBeNull();
  await user.click(within(main).getByRole("button", { name: "Search in chat" }));
  await user.type(await within(main).findByRole("textbox", { name: "Search in chat" }), "changelog draft; nothing");
  await waitFor(() => expect(line).toHaveAttribute("aria-expanded", "true"));
  expect(await within(main).findByText(NOTE)).toBeInTheDocument();
});

test("a search for text in a run's first card finds it once, highlighted, with the run open", async () => {
  const { user } = await openApp("#/");
  await openRow(user, "Docs lead");
  const main = screen.getByRole("main", { name: "Docs lead" });
  await user.click(within(main).getByRole("button", { name: "Search in chat" }));
  await user.type(await within(main).findByRole("textbox", { name: "Search in chat" }), "Changelog sweep finished");
  await waitFor(() => expect(within(main).getByRole("button", { name: /2 routine team updates/ })).toHaveAttribute("aria-expanded", "true"));
  // One hit: one message element carries the highlight.
  await waitFor(() => expect(new Set([...main.querySelectorAll(".is-found")].map((el) => el.closest("[data-message]")?.getAttribute("data-message"))).size).toBe(1));
});

test("a reference to a reply inside a folded run opens the run", async () => {
  const { user } = await openApp("#/");
  await openRow(user, "Docs lead");
  const main = screen.getByRole("main", { name: "Docs lead" });
  const line = await within(main).findByRole("button", { name: /2 routine team updates/ });
  const { store } = await import("../model/store");
  const reply = Object.values(store.state.messages).flat().find((m) => m.text.includes("changelog draft; nothing"))!;
  expect(reply.anchor).toBeTruthy();
  store.focusChat("t11", reply.anchor);
  await waitFor(() => expect(line).toHaveAttribute("aria-expanded", "true"));
  await waitFor(() => expect(main.querySelector(".is-referenced")).not.toBeNull());
});

test("Manager updates loads once the link is online and a failed write puts the old value back", async () => {
  const { user } = await openApp("#/", { before: () => mock("/fail?request=agents.team_updates&message=Down") });
  go("#/settings");
  const toggle = await screen.findByRole("switch", { name: "Manager updates" });
  expect(toggle).toBeDisabled();
  await mock("/fail?request=agents.team_updates&clear=1");
  // The link drops and comes back: the setting is read again.
  const { store } = await import("../model/store");
  const online = store.link;
  await act(async () => {
    store.link = { kind: "waiting", seconds: 1 };
    store.changed();
  });
  await act(async () => {
    store.link = online;
    store.changed();
  });
  await waitFor(() => expect(toggle).toBeEnabled());
  await mock("/fail?request=agents.set_team_updates&message=Refused");
  await user.click(toggle);
  await waitFor(() => expect(document.querySelector(".toast")?.textContent).toContain("Refused"));
  await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "false"));
});
