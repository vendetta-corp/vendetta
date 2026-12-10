// Settings → Workflows (docs/dev/plugin-ui-settings.md), the page the worker
// builds (src/workflows/page.rs) as the mock serves it from its fixture
// (mock/workflows.ts): a review's whole text, its Install asking where, an
// installed workflow's text by role, and the owner's own text edited in a
// multi-line field, sent with its lines.
import { afterEach, expect, test } from "vitest";
import { mock, openApp, poll, screen, waitFor, within } from "../test/app";

const workflows = () => within(screen.getByRole("main", { name: "Workflows" }));
const ask = () => within(document.querySelector<HTMLElement>(".dialog--confirm")!);
const taken = async () => JSON.parse(await mock("/workflows-actions")) as { action: string; args: Record<string, unknown>; fields: Record<string, string> }[];
const on = () => mock("/workflows/on");

afterEach(() => mock("/workflows/reset"));

test("Settings opens Workflows: a review shows its whole text, and Install asks where, pinned to its commit", async () => {
  const { user } = await openApp("#/settings", { before: on });
  await user.click(within(await screen.findByTestId("settings-ui-vendetta-workflows")).getByRole("button", { name: "Open Workflows" }));
  await waitFor(() => expect(location.hash).toBe("#/p/vendetta/workflows"));
  await waitFor(() => expect(workflows().getByRole("heading", { name: "Workflows", level: 1 })).toBeInTheDocument());
  const review = await workflows().findByRole("region", { name: "To install: new" });
  expect(review).toHaveTextContent("Waiting for you");
  expect(review).toHaveTextContent("manager.md");
  expect(review.querySelector(".ui-text.is-mono")).toHaveTextContent('name = "new"');
  await user.click(within(review).getByRole("button", { name: "Install" }));
  await waitFor(() => expect(document.querySelector(".dialog--confirm")).not.toBeNull());
  await user.type(ask().getByRole("textbox", { name: "Projects" }), "shop, web");
  await user.click(ask().getByRole("button", { name: "Install" }));
  await poll(taken, (t) => expect(t).toEqual([{ action: "install", args: { job: 2, commit: "b".repeat(40) }, fields: { projects: "shop, web" } }]));
  // An update shows what changed.
  expect(workflows().getByRole("region", { name: "To update: careful" })).toHaveTextContent("+Review twice.");
});

test("an installed workflow opens to its text by role; the owner's text is edited with its lines", async () => {
  const { user } = await openApp("#/p/vendetta/workflows", { before: on });
  const careful = await workflows().findByRole("region", { name: "careful" });
  await user.click(within(careful).getByRole("button", { name: "careful" }));
  await waitFor(() => expect(workflows().getByRole("region", { name: "careful" })).toHaveTextContent("Review first."));
  const members = within(workflows().getByRole("region", { name: "careful" })).getByRole("listitem", { name: "Members" });
  expect(members).toHaveTextContent("Your text");
  await user.click(within(members).getByRole("button", { name: "Edit" }));
  const text = await waitFor(() => ask().getByRole("textbox", { name: "Your text" }));
  expect(text).toHaveValue("Ask me first.");
  await user.click(text);
  await user.keyboard("{Control>}{End}{/Control}{Enter}Then merge.");
  await user.click(ask().getByRole("button", { name: "Save" }));
  await poll(taken, (t) => expect(t).toEqual([{ action: "add", args: { name: "careful", part: "member" }, fields: { text: "Ask me first.\nThen merge." } }]));
});
