// A part of the page that fails to draw shows a note in its place, the rest of the page
// stays, and it draws again on Try again or once new chat state arrives.
import { expect, test, vi } from "vitest";
import { openApp, openRow, row, screen, waitFor, within } from "../test/app";

const fail = (part: string | null) => ((globalThis as unknown as { VENDETTA_TEST: Record<string, unknown> }).VENDETTA_TEST = { RENDER_ERROR: part });

test("an open chat that fails to draw leaves the chat list, and draws again on Try again", async () => {
  const { user } = await openApp();
  // React reports the failure it recovers from.
  const quiet = vi.spyOn(console, "error").mockImplementation(() => {});
  fail("screen");
  await openRow(user, "Release notes");
  const note = () => screen.getAllByRole("alert").find((el) => el.textContent?.includes("This part didn't load"))!;
  await waitFor(() => expect(note()).toBeTruthy());
  expect(row("Release notes")).toBeInTheDocument();
  fail(null);
  await user.click(within(note()).getByRole("button", { name: "Try again" }));
  await waitFor(() => expect(document.querySelector(".chat__head")).toHaveTextContent("Release notes"));
  expect(screen.queryAllByRole("alert").filter((el) => el.textContent?.includes("This part didn't load"))).toHaveLength(0);
  quiet.mockRestore();
});
