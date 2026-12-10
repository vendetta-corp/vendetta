// QA 2026-11-10's interface findings, at iPhone size, as QA ran them. What fits a short screen
// and what sits clear of a row's words are layout, and a sandbox project's provider menu
// lists more than Claude here: e2e/qa-ui.spec.ts.
import { cleanup, render } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { all, mock, openApp, screen, waitFor, within } from "../test/app";

const PHONE = { width: 390, height: 844 };

/** Opens the app paired at phone size, after the mock paths in `setup`. */
const open = (route = "#/", setup: string[] = []) =>
  openApp(route, { ...PHONE, before: async () => { for (const path of setup) await mock(path); } });

type User = Awaited<ReturnType<typeof openApp>>["user"];

const sheetEl = () => all("dialog[open]").at(-1)!;
const sheet = () => within(sheetEl());

/** A project's Sandbox sheet on a phone: in its Project actions menu. */
async function sandboxSheet(user: User) {
  await user.click(await screen.findByRole("button", { name: "Project actions" }));
  await user.click(await screen.findByRole("menuitem", { name: "Sandbox…" }));
  await waitFor(() => expect(sheetEl()).toBeDefined());
}
async function newProject(user: User) {
  await user.click(screen.getAllByRole("button", { name: "More" })[0]);
  await user.click(await screen.findByRole("menuitem", { name: "New project" }));
  await waitFor(() => expect(sheet().getByRole("textbox", { name: "Project name" })).toBeInTheDocument());
}

test("#4 an existing folder the worker refuses says why in the dialog", async () => {
  const { user } = await open("#/", ["/sharing?on"]);
  await newProject(user);
  await user.click(sheet().getByRole("radio", { name: "Existing folder" }));
  const folder = () => sheet().getByRole("textbox", { name: "Folder" });
  await user.type(await waitFor(folder), "~/projects/missing-notes");
  await user.click(sheet().getByRole("button", { name: "Create" }));
  await waitFor(() => expect(sheet().getByRole("alert")).toHaveTextContent(/^~\/projects\/missing-notes does not exist: No such file or directory$/));
  // Still the form, to put it right: a changed folder clears it.
  await user.clear(folder());
  await user.type(folder(), "~/projects/notes");
  await waitFor(() => expect(sheet().queryByRole("alert")).toBeNull());
});

test("after removing a project, its Sandbox sheet closes and its page goes home", async () => {
  const { user } = await open("#/project/groceries", ["/sharing?on"]);
  await sandboxSheet(user);
  await user.click(await waitFor(() => sheet().getByRole("button", { name: "Remove" })));
  const plan = () => screen.getByRole("dialog", { name: /Remove groceries/ });
  await waitFor(() => expect(plan().querySelector(".confirm__items li")).not.toBeNull());
  await user.click(within(plan()).getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(screen.getByText(/Removed groceries/)).toBeInTheDocument(), { timeout: 15_000 });
  await waitFor(() => expect(all("dialog[open]")).toHaveLength(0));
  await waitFor(() => expect(location.hash).toMatch(/^(#\/)?$/));
  expect(screen.queryAllByText(/isn’t a sandbox project/)).toHaveLength(0);
});

test("#7 the Sandbox sheet says Stopping… and Starting… plainly until the sandbox is so, never the link's error", async () => {
  const { user } = await open("#/project/groceries", ["/sharing?on"]);
  await sandboxSheet(user);
  const state = () => sheetEl().querySelector(".facts dd");
  await waitFor(() => expect(state()).toHaveTextContent(/^Running$/));
  await user.click(await waitFor(() => sheet().getByRole("button", { name: "Stop" })));
  await waitFor(() => expect(state()).toHaveTextContent(/^Stopping…$/));
  expect(sheet().queryByText(/event channel closed/)).toBeNull();
  await waitFor(() => expect(state()).toHaveTextContent(/^Stopped$/), { timeout: 10_000 });
  await user.click(await waitFor(() => sheet().getByRole("button", { name: "Start" })));
  await waitFor(() => expect(state()).toHaveTextContent(/^Starting…$/));
  // Its next action is already the started sandbox's.
  await waitFor(() => expect(sheet().getByRole("button", { name: "Stop" })).toBeInTheDocument());
  await waitFor(() => expect(state()).toHaveTextContent(/^Running$/), { timeout: 10_000 });
});

test("#13 a new project reads ready on home once its job is done, not building", async () => {
  const { user } = await open("#/", ["/sharing?on"]);
  await newProject(user);
  await user.type(sheet().getByRole("textbox", { name: "Project name" }), "soup");
  await user.click(sheet().getByRole("button", { name: "Create" }));
  await user.click(await waitFor(() => sheet().getByRole("button", { name: "Done" }), { timeout: 15_000 }));
  const project = () => within(within(document.querySelector<HTMLElement>(".sidebar")!).getByRole("region", { name: "soup" }));
  // At once, though the list says absent for a few seconds more.
  await waitFor(() => expect(project().getByLabelText("Sandbox running")).toBeInTheDocument(), { timeout: 1500 });
  expect(project().queryByLabelText("Sandbox building")).toBeNull();
});

test("#14 #15 a running chat: Send sends, Queue keeps one message for after the turn, Stop ends it and the chat says so", async () => {
  const { user } = await open("#/topic/t1");
  const row = () => within(document.querySelector<HTMLElement>(".composer__row")!);
  await waitFor(() => expect(document.querySelector(".composer__row")).not.toBeNull());
  // No mode to turn on: idle chats have no Queue at all.
  expect(screen.queryByRole("button", { name: /Queue on/ })).toBeNull();
  const field = () => document.querySelector<HTMLElement>(".composer__row .composer__field")!;
  await user.type(field(), "later, please");
  // Queue beside Send; Stop comes back once the box is empty.
  await waitFor(() => expect(row().queryByRole("button", { name: "Stop" })).toBeNull());
  await user.click(row().getByRole("button", { name: "Queue for after this turn" }));
  await waitFor(() => expect(field()).toHaveTextContent(/^$/));
  await waitFor(() => expect(document.querySelector(".working__queue")).toHaveTextContent("1 queued"));
  // Send while it runs sends at once, as before.
  await user.type(field(), "now, please");
  await user.click(row().getByRole("button", { name: "Send" }));
  await waitFor(() => expect(all(".message--owner").at(-1)).toHaveTextContent("now, please"));
  await user.click(await waitFor(() => row().getByRole("button", { name: "Stop" })));
  await waitFor(() => expect(screen.getAllByRole("status").some((el) => el.textContent?.includes("Interrupted"))).toBe(true));
  await waitFor(() => expect(row().queryByRole("button", { name: "Stop" })).toBeNull());
});

test("#16 for a person who uses only the apps, New agent says nothing of terminals", async () => {
  const { user } = await openApp("#/", { ...PHONE, before: () => mock("/empty") });
  await user.click(screen.getAllByRole("button", { name: "New agent" })[0]);
  const chat = within(await screen.findByRole("dialog", { name: "New chat" }));
  await waitFor(() => expect(chat.getByText(/It starts in the project\./)).toBeInTheDocument());
  expect(chat.queryAllByText(/Agents window|at the terminal/)).toHaveLength(0);
});

test("#17 Fetch branches says what it did inside the open Sandbox sheet, as on iOS", async () => {
  const { user } = await open("#/project/garden", ["/sharing?on"]);
  await sandboxSheet(user);
  await user.click(await waitFor(() => sheet().getByRole("button", { name: "Fetch branches" })));
  // In the sheet, where it can be read: a toast would be behind it.
  await waitFor(() => expect(sheet().getByRole("status")).toHaveTextContent(/^Fetched 1 branches into refs\/remotes\/sandbox\/$/));
  expect(document.querySelector(".toast")).toBeNull();
});

test("the pairing page asks a person for a link or code, the command only behind Set it up yourself", async () => {
  // An unpaired page: no credentials, so no link to wait for.
  const { store } = await openApp("#/", PHONE);
  cleanup();
  (store as unknown as { session?: { stop(): void } }).session?.stop();
  localStorage.removeItem("vendetta.credentials");
  vi.resetModules();
  const { App } = await import("../App");
  const userEvent = (await import("@testing-library/user-event")).default;
  const user = userEvent.setup({ delay: null });
  render(<App />);
  await screen.findByText("Ask whoever set up Vendetta for you for a pairing link or code.");
  const command = () => screen.getByText(/vendetta app pair/);
  expect(command()).not.toBeVisible();
  await user.click(screen.getByText("Set it up yourself"));
  await waitFor(() => expect(command()).toBeVisible());
});

test("home's project headers keep their sandbox's mark when they have agents", async () => {
  await open("#/", ["/sharing?on"]);
  const groceries = await waitFor(() => within(document.querySelector<HTMLElement>(".sidebar")!).getByRole("region", { name: "groceries" }));
  await waitFor(() => expect(groceries.querySelector(".row")).not.toBeNull());
  expect(within(groceries.querySelector<HTMLElement>(".project")!).getByRole("img", { name: /Sandbox groceries/ })).toBeInTheDocument();
});
