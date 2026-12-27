// What tests/person_sidebar.py does in the real client with a real person, against the mock, so the
// gate says when the page no longer has what that nightly test looks for (test/personSidebar.ts).
import userEvent from "@testing-library/user-event";
import { expect, test } from "vitest";
import { launched, mock, openApp, poll, recordId, screen, waitFor, within } from "../test/app";
import { ADD, MESSAGE, ONLINE, PREFS, SCREEN, SECTION, SIDEBAR, START, drawn } from "../test/personSidebar";

const sidebar = () => document.querySelector<HTMLElement>(SIDEBAR)!;
const section = (label: string) => sidebar().querySelector<HTMLElement>(`${SECTION}[aria-label="${label}"]`)!;

test("a person's + starts an agent in a shared project at once and in their own through New agent, and the list reads by project", async () => {
  // As a browser that never chose starts, but for what the script sets.
  const unchosen: Record<string, string> = { listBy: '"state"', followProjects: "true" };
  await openApp("#/", { prefs: { ...unchosen, ...PREFS }, before: () => mock("/sharing?on") });
  const user = userEvent.setup({ delay: null });
  expect(document.querySelector(ONLINE)).toBeInTheDocument();
  await waitFor(() => expect(section("recipes · Ana")).toBeInTheDocument());

  await user.click(within(section("recipes · Ana")).getByRole("button", { name: ADD }));
  await poll(launched, (l) => expect(l.map((x) => x.group)).toEqual(["g-peer-ana-recipes"]));
  expect(screen.queryByRole("dialog", { name: SCREEN })).toBeNull();

  await user.click(within(section("vendetta")).getByRole("button", { name: ADD }));
  const dialog = within(await screen.findByRole("dialog", { name: SCREEN }));
  await user.type(dialog.getByRole("textbox", { name: MESSAGE }), "hello");
  await waitFor(() => expect(dialog.getByRole("button", { name: START })).toBeEnabled());
  await user.click(dialog.getByRole("button", { name: START }));
  await poll(launched, (l) => expect(l[1]?.project_id).toEqual(recordId("vendetta")));

  const view = drawn(sidebar());
  expect(view.master.map((row) => row.text)).toEqual([expect.stringMatching(/^Master/)]);
  const shared = view.sections.find((s) => s.label === "recipes · Ana")!;
  expect(shared.rows.map((row) => row.topic)).toEqual(expect.arrayContaining(["ts1", "ts2"]));
});
