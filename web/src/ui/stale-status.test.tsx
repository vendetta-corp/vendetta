// An agent whose status went unreported (its native bridge stopped) says for how
// long, quietly, on its row and in its chat's header.
import { expect, test } from "vitest";
import { openApp, row, screen, waitFor } from "../test/app";

test("a stale status says for how long on the row and in the header", async () => {
  await openApp("#/topic/t15");
  await waitFor(() => expect(row("Error codes table").querySelector(".stale-for")).toHaveTextContent(/^Status stale for 3h$/));
  expect(screen.getByRole("main", { name: "Error codes table" }).querySelector(".chat__stale")).toHaveTextContent(/^Status stale for 3h$/);
  // Only the stale one says so.
  expect(row("Endpoint examples").querySelector(".stale-for")).toBeNull();
});
