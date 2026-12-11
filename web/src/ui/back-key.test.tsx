// A key pressed just after the address changed acts on the screen the address names, though its
// `hashchange` has not come yet: Chrome runs input before it, as e2e/keyboard.spec.ts saw under load.
import { expect, test } from "vitest";
import { openApp, screen, waitFor } from "../test/app";

const key = (init: KeyboardEventInit) => window.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));

test("Alt+← right after a screen opened goes back from it", async () => {
  await openApp("#/");
  location.hash = "#/tasks";
  key({ key: "ArrowLeft", code: "ArrowLeft", altKey: true });
  await waitFor(() => expect(location.hash).toBe("#/"));
  expect(screen.queryByRole("main", { name: "Tasks" })).toBeNull();
});
