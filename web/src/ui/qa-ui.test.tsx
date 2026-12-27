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

test("#14 #15 a running chat: Send sends, Queue keeps one message for after the turn, Stop ends it and the chat says so", async () => {
  const { user } = await open("#/topic/t1");
  const row = () => within(document.querySelector<HTMLElement>(".composer__row")!);
  await waitFor(() => expect(document.querySelector(".composer__row")).not.toBeNull());
  // With nothing typed there is no Queue.
  expect(screen.queryByRole("button", { name: /^Queue/ })).toBeNull();
  const field = () => document.querySelector<HTMLElement>(".composer .composer__field")!;
  await user.type(field(), "later, please");
  // Queue beside Send; Stop comes back once the box is empty.
  await waitFor(() => expect(row().queryByRole("button", { name: "Stop" })).toBeNull());
  await user.click(row().getByRole("button", { name: "Queue for after this turn" }));
  await waitFor(() => expect(field()).toHaveTextContent(/^$/));
  await waitFor(() => expect(all(".queued__card")).toHaveLength(1));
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
  const chat = within(await screen.findByRole("dialog", { name: "New agent" }));
  expect(await chat.findByLabelText("Host: This computer")).toBeInTheDocument();
  expect(chat.queryAllByText(/Agents window|at the terminal/)).toHaveLength(0);
});

test("the pairing page asks a person for a link or code, the command only behind Set it up yourself", async () => {
  // An unpaired page: no credentials, so no link to wait for.
  const { store } = await openApp("#/", PHONE);
  cleanup();
  (store as unknown as { session?: { stop(): void } }).session?.stop();
  localStorage.removeItem("vendetta.servers");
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
