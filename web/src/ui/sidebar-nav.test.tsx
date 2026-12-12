// The sidebar's navigation list collapses to a compact icon strip, remembers the
// choice per device, and keeps every screen's click target and shortcut working.
import { expect, test } from "vitest";
import { openApp, reloadApp, waitFor, within } from "../test/app";
import { readLocal, writeLocal } from "../model/storage";
import { NAV_COLLAPSED_KEY } from "./SidebarNav";

test("collapsing the sidebar nav persists per device and keeps tooltips, clicks, and shortcuts working", async () => {
  const { user } = await openApp("#/", { width: 1440, height: 900 });
  const nav = () => document.querySelector<HTMLElement>(".sidebar__nav")!;
  await waitFor(() => expect(within(nav()).getByRole("button", { name: "Overview" })).toBeInTheDocument());
  expect(nav()).not.toHaveClass("is-collapsed");

  const collapse = within(nav()).getByRole("button", { name: "Collapse navigation" });
  expect(collapse).toHaveAttribute("aria-expanded", "true");
  await user.click(collapse);

  expect(nav()).toHaveClass("is-collapsed");
  expect(readLocal(NAV_COLLAPSED_KEY, false)).toBe(true);
  const expand = within(nav()).getByRole("button", { name: "Expand navigation" });
  expect(expand).toHaveAttribute("aria-expanded", "false");

  // Collapsed icons carry their name, count, and shortcut key in their tooltip.
  expect(within(nav()).getByRole("button", { name: "Overview" })).toHaveAttribute("title", expect.stringMatching(/^Overview .* \(O\)$/));
  expect(within(nav()).getByRole("button", { name: "Calendar" })).toHaveAttribute("title", "Calendar (C)");

  // Clicking a collapsed icon still opens its screen.
  await user.click(within(nav()).getByRole("button", { name: "Schedules" }));
  await waitFor(() => expect(location.hash).toBe("#/schedules"));

  // Single-letter shortcuts still work while collapsed.
  await user.keyboard("t");
  await waitFor(() => expect(location.hash).toBe("#/tasks"));

  // Reloading restores the saved collapsed state on this device.
  const second = await reloadApp();
  await waitFor(() => expect(nav()).toHaveClass("is-collapsed"));
  expect(within(nav()).getByRole("button", { name: "Expand navigation" })).toHaveAttribute("aria-expanded", "false");

  // Expanding restores the full list and clears the saved flag.
  await second.user.click(within(nav()).getByRole("button", { name: "Expand navigation" }));
  expect(nav()).not.toHaveClass("is-collapsed");
  expect(readLocal(NAV_COLLAPSED_KEY, true)).toBe(false);
  expect(within(nav()).getByRole("button", { name: "Calendar" })).not.toHaveAttribute("title");
  writeLocal(NAV_COLLAPSED_KEY, null);
});
