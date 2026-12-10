// Voice mode with Master, opened from anywhere. Listening to replies plays real audio: e2e/narration.spec.ts.
import { expect, test } from "vitest";
import { openApp, screen, waitFor } from "../test/app";

test("talks to Master in voice mode from anywhere, and closes it", async () => {
  const { user } = await openApp("#/tasks");
  await user.click(screen.getAllByRole("button", { name: "Talk to Master" })[0]);
  const panel = () => document.querySelector<HTMLElement>(".voice-panel");
  await waitFor(() => expect(panel()).toHaveTextContent("Master"));
  expect(panel()!.querySelector(".orb")).not.toBeNull();
  await user.click(screen.getByRole("button", { name: "End voice mode" }));
  await waitFor(() => expect(panel()).toBeNull());
  // V, its key, reaches it too.
  expect(document.querySelector('.sidebar__head [data-action="talkToMaster"] .key-hint')).toHaveTextContent(/^V$/);
  await user.keyboard("v");
  await waitFor(() => expect(panel()).not.toBeNull());
  await user.keyboard("{Escape}");
  await waitFor(() => expect(panel()).toBeNull());
});
