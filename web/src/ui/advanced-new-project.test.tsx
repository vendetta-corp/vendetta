// A person who is not the admin, in Advanced, makes a project as easily as in Simple:
// the home's ⋯ menu, the end of the home's list, and the end of New agent's projects.
// At iPhone size and on a desktop.
import { expect, test } from "vitest";
import { mock, openApp, screen, waitFor, within } from "../test/app";

const made = () => screen.queryByRole("dialog", { name: "New project" });

for (const size of [
  { name: "phone", width: 390, height: 844 },
  { name: "desktop", width: 1280, height: 800 },
]) {
  test(`a person's Advanced home offers New project in its menu and at the end of its list (${size.name})`, async () => {
    const { user } = await openApp("#/", { width: size.width, height: size.height, before: () => mock("/empty") });
    const home = within(document.querySelector<HTMLElement>(".sidebar")!);
    expect(home.getByRole("radio", { name: "History" })).toBeInTheDocument();
    // Its ⋯ menu.
    await user.click(home.getAllByRole("button", { name: "More" })[0]);
    await user.click(await screen.findByRole("menuitem", { name: "New project" }));
    await waitFor(() => expect(within(made()!).getByRole("textbox", { name: "Project name" })).toBeInTheDocument());
    // No "for whom": a person makes their own.
    expect(within(made()!).queryByText("Whose", { exact: true })).toBeNull();
    await user.click(within(made()!).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(made()).toBeNull());
    // The end of its list, in either layout.
    for (const layout of ["Tree", "Projects"]) {
      const toggle = home.queryByRole("radio", { name: layout });
      if (toggle) await user.click(toggle);
      const end = await waitFor(() => [...document.querySelectorAll<HTMLElement>(".sidebar .list-end")].find((el) => el.textContent?.includes("New project"))!);
      await user.click(end);
      await waitFor(() => expect(made()).not.toBeNull());
      await user.click(within(made()!).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(made()).toBeNull());
    }
  });

  test(`the new chat screen's projects end with New project in Advanced too (${size.name})`, async () => {
    const { user } = await openApp("#/", { width: size.width, height: size.height, before: () => mock("/sharing?on") });
    await user.click(screen.getAllByRole("button", { name: "New agent" })[0]);
    const chat = within(await screen.findByRole("dialog", { name: "New chat" }));
    await user.click(chat.getByRole("button", { name: /^Project: / }));
    await user.click(await chat.findByRole("button", { name: "New project…" }));
    await waitFor(() => expect(within(made()!).getByRole("textbox", { name: "Project name" })).toBeInTheDocument());
  });
}
