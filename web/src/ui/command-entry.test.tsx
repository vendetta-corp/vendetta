// Command mode's entry takes nothing away: the sidebar's nav and a phone's dock
// are as they were before command mode, Overview first, and Command is a headset
// in the chat list's corner, with its own key.
// That the phone's corner fits on screen is layout: e2e/command-entry.spec.ts.
import { expect, test } from "vitest";
import { all, openApp, waitFor, within } from "../test/app";

const labels = (selector: string) => all(selector).map((el) => el.getAttribute("aria-label") || el.textContent!.trim());

test("the sidebar's nav is as before command mode, and Command is in its top row", async () => {
  await openApp("#/", { width: 1440, height: 900 });
  // Apps, the apps plugin's screen, sits after Overview by its order.
  await waitFor(() => expect(labels(".sidebar__nav .nav-item")).toEqual(["Overview", "Apps", "Changes", "Issues", "Tasks", "Calendar", "Schedules"]));
  expect(within(document.querySelector<HTMLElement>(".sidebar__nav")!).queryByRole("button", { name: "Command" })).toBeNull();
  const actions = within(document.querySelector<HTMLElement>(".sidebar__actions")!);
  expect(actions.getByRole("button", { name: "Command" })).toBeInTheDocument();
  for (const name of ["Talk to Master", "New agent", "Select agents", "More"]) expect(actions.getByRole("button", { name })).toBeInTheDocument();
  // K, as before.
  expect(document.querySelector('.sidebar__actions [data-action="command"] .key-hint')).toHaveTextContent(/^K$/);
});

test("a phone's dock is as before command mode, and Command is in the chat list's corner", async () => {
  await openApp("#/", { width: 390, height: 844 });
  // At 390 px six fit beside New agent: Changes and Issues, the plugins' screens past them, are in the ⋯ menu.
  await waitFor(() => expect(labels(".dock__item")).toEqual(["Chats", "Overview", "Apps", "Tasks", "Schedules", "Settings"]));
  expect(document.querySelector(".dock__action")).toHaveAccessibleName("New agent");
  const head = within(document.querySelector<HTMLElement>(".sidebar__head")!);
  for (const name of ["Command", "Talk to Master", "More"]) expect(head.getByRole("button", { name })).toBeInTheDocument();
});
