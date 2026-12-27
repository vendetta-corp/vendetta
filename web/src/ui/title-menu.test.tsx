// A chat's title opens its menu, which begins with the whole title; Details in it shows what there is to know of the agent.
import { expect, test } from "vitest";
import { all, chatTitle, mock, openApp, row, screen, waitFor } from "../test/app";

const LONG = "Find out why the night build of the iPhone app fails on the Mac mini, and mend it without touching the release";
const menu = () => screen.queryByRole("menu");
const items = () => screen.getAllByRole("menuitem").map((el) => el.textContent);

test("the title opens the chat's menu: its whole name, its project and manager, then Details", async () => {
  const { user } = await openApp("#/topic/t1");
  await mock(`/retitle?topic=t1&title=${encodeURIComponent(LONG)}`);
  await waitFor(() => expect(chatTitle()).toHaveTextContent(LONG));
  expect(chatTitle().title.split("\n")[0]).toBe(LONG);
  expect(document.querySelector(".chat__head button[aria-label^='More']")).toBeNull();
  await user.click(chatTitle());
  expect(await screen.findByRole("menu", { name: LONG })).toBeInTheDocument();
  expect(chatTitle()).toHaveAttribute("aria-expanded", "true");
  expect(menu()!.querySelector(".menu__name")).toHaveTextContent(LONG);
  expect(menu()!.querySelector(".menu__line")).toHaveTextContent(/^vendetta · under Fix the HUD resize$/);
  expect(items()[0]).toBe("Details");
  // A press on the title again closes it.
  await user.click(chatTitle());
  await waitFor(() => expect(menu()).toBeNull());
});

test("the keyboard opens the menu, reaches Details, and comes back to the title", async () => {
  const { user } = await openApp("#/topic/t1");
  chatTitle().focus();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(screen.getByRole("menuitem", { name: "Details" })).toHaveFocus());
  await user.keyboard("{Escape}");
  await waitFor(() => expect(menu()).toBeNull());
  expect(chatTitle()).toHaveFocus();
  // Its shortcut opens the same menu.
  await user.keyboard("{Alt>}.{/Alt}");
  await waitFor(() => expect(screen.getByRole("menuitem", { name: "Details" })).toHaveFocus());
  await user.keyboard("{Enter}");
  expect(await screen.findByRole("dialog", { name: /^About / })).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /^About / })).toBeNull());
  expect(chatTitle()).toHaveFocus();
  // A press on the title while Details is open puts the menu in its place.
  await user.keyboard("{Enter}");
  await user.click(await screen.findByRole("menuitem", { name: "Details" }));
  await screen.findByRole("dialog", { name: /^About / });
  await user.click(chatTitle());
  await waitFor(() => expect(menu()).not.toBeNull());
  expect(screen.queryByRole("dialog", { name: /^About / })).toBeNull();
});

test("the root chat's title opens its menu too, with no agent to show details of", async () => {
  const { user } = await openApp("#/root");
  await user.click(await waitFor(() => chatTitle()));
  await screen.findByRole("menu");
  expect(items()).toContain("Refresh");
  expect(items()).not.toContain("Details");
});

test("a row's tooltip and its menu say its whole title", async () => {
  const { user } = await openApp("#/");
  await mock(`/retitle?topic=t4&title=${encodeURIComponent(LONG)}`);
  await waitFor(() => expect(all(".sidebar .row__title").some((el) => el.title === LONG)).toBe(true));
  await user.pointer({ keys: "[MouseRight]", target: row(LONG) });
  const opened = await screen.findByRole("menu", { name: LONG });
  expect(opened.querySelector(".menu__name")).toHaveTextContent(LONG);
});
