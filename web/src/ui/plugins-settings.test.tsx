// Settings → Plugins on a joined worker (docs/dev/plugin-ui-settings.md), the page
// the worker builds (src/plugins/install/page.rs) as the mock serves it from its
// fixture (mock/plugins.ts): "For all your workers" with each worker's state and the
// fleet's Install ask, this worker's Waiting for you and Failed with Retry rows, and
// installed plugins' switches saying where their value comes from.
import { afterEach, expect, test } from "vitest";
import { mock, openApp, poll, screen, waitFor, within } from "../test/app";

const plugins = () => within(screen.getByRole("main", { name: "Plugins" }));
const ask = () => within(document.querySelector<HTMLElement>(".dialog--confirm")!);
const taken = async () => JSON.parse(await mock("/plugins-actions")) as { action: string; args: Record<string, unknown> }[];
const on = () => mock("/plugins/on");
const row = (section: HTMLElement, name: string) => within(section).getByRole("listitem", { name });

afterEach(() => mock("/plugins/reset"));

test("the fleet's installs show each worker's state, and Install asks for every worker", async () => {
  const { user } = await openApp("#/p/vendetta/plugins", { before: on });
  const fleet = await plugins().findByRole("region", { name: "For all your workers" });
  const waiting = row(fleet, "alert-log");
  expect(waiting).toHaveTextContent("Confirm it in the app paired with your coordinator.");
  expect(waiting).toHaveTextContent("a: installs it · b: installs it · mac: can't: no macOS build");
  const going = row(fleet, "radio");
  expect(going).toHaveTextContent("Installing");
  expect(going).toHaveTextContent("a: installed · b: installing");
  expect(within(going).queryByRole("button")).toBeNull();
  await user.click(within(waiting).getByRole("button", { name: "Install" }));
  await waitFor(() => expect(document.querySelector(".dialog--confirm")).not.toBeNull());
  const dialog = document.querySelector<HTMLElement>(".dialog--confirm")!;
  expect(dialog).toHaveTextContent("Install alert-log on a and b?");
  expect(dialog).toHaveTextContent("It asks for: Runs `./alert-log` as you; Serves: alerts");
  expect(dialog).toHaveTextContent("Workers that turn it on later install it too.");
  await user.click(ask().getByRole("button", { name: "Install" }));
  await poll(taken, (t) => expect(t).toEqual([{ action: "fleet_install", args: { id: 4, plugin: "alert-log", source: "me/alert-log", commit: "c".repeat(40) }, fields: {} }]));
  // A worker's own page refuses it, as the worker does.
  await waitFor(() => expect(document.querySelector(".toast--error")).toHaveTextContent(/^Confirm it in the app paired with your coordinator\.$/));
});

test("this worker's wanted plugins wait for the owner or fail with Retry; switches say where they come from", async () => {
  const { user } = await openApp("#/p/vendetta/plugins", { before: on });
  const confirm = await plugins().findByRole("region", { name: "To confirm" });
  const wanted = row(confirm, "alert-log");
  expect(wanted).toHaveTextContent("Waiting for you");
  const failed = row(confirm, "radio");
  expect(failed).toHaveTextContent("Failed");
  expect(failed).toHaveTextContent("mac: no macOS build");
  await user.click(within(failed).getByRole("button", { name: "Retry" }));
  await poll(taken, (t) => expect(t).toEqual([{ action: "retry", args: { name: "radio" }, fields: {} }]));
  const installed = plugins().getByRole("region", { name: "Installed" });
  expect(row(installed, "notes").querySelector(".entry__source")).toHaveTextContent(/^From coordinator$/);
  expect(within(row(installed, "notes")).getByRole("button", { name: "Override here" })).toBeInTheDocument();
  expect(row(installed, "pager").querySelector(".entry__source")).toHaveTextContent(/^Set here$/);
  expect(within(row(installed, "pager")).getByRole("button", { name: "Reset to shared" })).toBeInTheDocument();
});
