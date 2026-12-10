// A sandbox project with no agents is on home the moment it is ready, on a phone and a desktop.
import { expect, test } from "vitest";
import { mock, openApp, screen, waitFor, within } from "../test/app";

for (const size of [
  { name: "phone", width: 390, height: 844 },
  { name: "desktop", width: 1280, height: 800 },
]) {
  test(`a new sandbox project shows on home with no agents, building then running, and opens to New agent (${size.name})`, async () => {
    const { user } = await openApp("#/", { width: size.width, height: size.height, before: () => mock("/empty") });
    await user.click(screen.getAllByRole("button", { name: "More" })[0]);
    await user.click(await screen.findByRole("menuitem", { name: "New project" }));
    const sheet = () => within(document.querySelector<HTMLElement>("dialog[open]")!);
    await user.type(await waitFor(() => sheet().getByRole("textbox", { name: "Project name" })), "groceries");
    await user.click(sheet().getByRole("button", { name: "Create" }));
    const project = () => within(within(document.querySelector<HTMLElement>(".sidebar")!).getByRole("region", { name: "groceries" }));
    // While its sandbox is made it is listed already, as building.
    await waitFor(() => expect(project().getByLabelText("Sandbox building")).toBeInTheDocument());
    await waitFor(() => expect(sheet().getByRole("button", { name: "Done" })).toBeInTheDocument(), { timeout: 10_000 });
    // The job's end rereads the projects: running, no agents, without a reload.
    await waitFor(() => expect(project().getByLabelText("Sandbox running")).toBeInTheDocument());
    expect(within(document.querySelector<HTMLElement>(".sidebar")!).getByRole("region", { name: "groceries" }).querySelectorAll(".row")).toHaveLength(0);
    await user.click(sheet().getByRole("button", { name: "Done" }));
    // Its header opens the project, which offers New agent.
    await user.click(within(document.querySelector<HTMLElement>(".sidebar")!).getByRole("region", { name: "groceries" }).querySelector(".project__toggle")!);
    const main = within(await screen.findByRole("main", { name: "groceries" }));
    expect(main.getByText("No agents")).toBeInTheDocument();
    await user.click(main.getAllByRole("button", { name: "New agent" })[0]);
    const chat = within(await screen.findByRole("dialog", { name: "New chat" }));
    expect(chat.getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: groceries");
  });
}
