// The Notices screen: bell in sidebar header with unread/waiting mark, waiting decisions on top
// with their buttons, alerts newest first with computer/program source and tap targets, and no
// message box.
import { screen, waitFor, within } from "@testing-library/react";
import { expect, test } from "vitest";
import { fireAlert, go, mock, openApp } from "../test/app";

const bell = () => within(document.querySelector<HTMLElement>(".list-head")!).getByRole("button", { name: /^Notices/ });
const notices = () => screen.getByRole("main", { name: "Notices" });

test("bell opens Notices with no message box, shows waiting decisions on top and alerts newest first", async () => {
  const { user } = await openApp("#/", {
    before: async () => {
      await mock("/resources?on=1&variant=full&move=0");
      await mock("/secret?kind=computers&quiet");
    },
  });

  // Bell shows its unread/waiting mark before opening.
  await waitFor(() => expect(bell().querySelector(".list-head__dot")).not.toBeNull());

  // Click the bell to open Notices.
  await user.click(bell());
  expect(await screen.findByRole("main", { name: "Notices" })).toBeInTheDocument();
  expect(location.hash).toBe("#/notices");

  // No message box on Notices.
  expect(within(notices()).queryByRole("textbox")).toBeNull();

  // Waiting decision card stands on top in "Waiting on you".
  const waiting = within(notices()).getByRole("region", { name: "Waiting on you" });
  expect(within(waiting).getByTestId("secret-card")).toBeInTheDocument();

  // Alerts stand below, newest first: low-disk alert (12m ago) before older alerts and timers.
  const alerts = within(notices()).getByRole("region", { name: "Alerts" });
  expect(alerts.querySelectorAll("[data-notice]").length).toBeGreaterThanOrEqual(4);
  const rows = alerts.querySelectorAll(".notice-row");
  expect(rows.length).toBeGreaterThanOrEqual(3);
  expect(rows[0]).toHaveTextContent("mac has 4.2 GB of disk left.");
  expect(rows[0].querySelector(".notice-row__meta")).toHaveTextContent(/^mac/);
  // Root-chat timers keep their timer card inside Notices.
  expect(within(alerts).getByText("Filament dryer").closest(".timer-line, .timer-card")).not.toBeNull();

  // Tapping the low-disk alert opens Resources at that computer.
  await user.click(rows[0] as HTMLElement);
  expect(await screen.findByRole("main", { name: "Resources" })).toBeInTheDocument();
  expect(location.hash).toBe("#/p/resources/resources/host%3Amac");
});

test("confirming a waiting decision settles it and clears the bell mark once alerts are read", async () => {
  const { user } = await openApp("#/notices", {
    before: () => mock("/secret?kind=computers&quiet"),
  });

  const waiting = await within(notices()).findByRole("region", { name: "Waiting on you" });
  // Wait for the answer guard (0.6s) to clear, then press Confirm.
  const confirm = within(waiting).getByRole("button", { name: "Confirm" });
  await waitFor(() => expect(confirm).toBeEnabled(), { timeout: 2000 });
  await user.click(confirm);

  await waitFor(() => expect(within(notices()).queryByRole("region", { name: "Waiting on you" })).toBeNull());
  await waitFor(() => expect(bell().querySelector(".list-head__dot")).toBeNull());
});

test("a push for a root-chat notice opens Notices at that notice, and a program alert expands its time", async () => {
  const { user } = await openApp("#/topic/t4");
  await screen.findByRole("main", { name: "Checkout copy" });
  const id = (await fireAlert("", "Backup complete", { sound: "chime", origin: { kind: "process", name: "restic-backup" } })).trim();
  expect(id).not.toBe("");

  // Push link for a root-chat notice opens Notices focused at that notice.
  go(`#/push/root?m=${encodeURIComponent(id)}`);
  expect(await screen.findByRole("main", { name: "Notices" })).toBeInTheDocument();
  await waitFor(() => expect(location.hash).toBe(`#/notices/${id}`));

  const focused = await waitFor(() => {
    const el = notices().querySelector(`[data-notice="${id}"]`);
    expect(el).not.toBeNull();
    return el!;
  });
  expect(focused).toHaveClass("is-focused");
  // Expanded by focus, showing exact timestamp.
  expect(focused.querySelector(".notice-row__detail")).not.toBeNull();

  // Tapping again collapses detail.
  await user.click(focused.querySelector("button.notice-row")!);
  expect(focused.querySelector(".notice-row__detail")).toBeNull();
});
