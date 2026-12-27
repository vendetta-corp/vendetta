// A page of a worker that can't be reached opens from a copy, which says that it is one.
import { act } from "@testing-library/react";
import { expect, test } from "vitest";
import { openApp, screen, waitFor, within } from "../test/app";

const NOTE = /^A copy from earlier/;

test("a copy says so wherever the page opens, and the page itself does not", async () => {
  await openApp("#/view/away~2026-10-31-training-log");
  const page = within(await screen.findByRole("main", { name: "Training log" }));
  await page.findByText(NOTE);

  // The one this app runs on.
  const { store } = await import("../model/store");
  await act(() => store.openPageLink("away~2026-10-31-training-log"));
  const viewer = () => within(screen.getByRole("dialog", { name: "Training log" }));
  await waitFor(() => expect(viewer().getByText(NOTE)).toBeInTheDocument());
  await act(() => store.openPageLink("2026-10-31-training-log"));
  await waitFor(() => expect(viewer().queryByText(NOTE)).toBeNull());
});
