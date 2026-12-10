// Settings > Match project colors: the accent follows the chat's team or project, at phone width.
// That Send's glyph reads on the accent is CSS: e2e/context-accent.spec.ts.
import { expect, test } from "vitest";
import { go, openApp, reloadApp, screen, waitFor } from "../test/app";

const PHONE = { width: 390, height: 844 };
const context = () => document.documentElement.dataset.context ?? null;
const accent = () => document.documentElement.style.getPropertyValue("--color-accent").trim();

for (const mode of ["light", "dark"] as const) {
  test(`a chat takes its team's colour, else its project's, in ${mode} mode`, async () => {
    await openApp("#/", { ...PHONE, prefs: { appearance: JSON.stringify(mode) } });
    const normal = accent();
    expect(context()).toBeNull();
    // In Fix the HUD resize's team: the manager's colour, the same for every member.
    go("#/topic/t1");
    await waitFor(() => expect(context()).not.toBeNull());
    const team = context();
    go("#/topic/t6");
    await waitFor(() => expect(context()).toBe(team));
    go("#/topic/t2");
    await waitFor(() => expect(context()).toBe(team));
    // In no team: its project's, the project page's own.
    go("#/project/vendetta");
    await waitFor(() => expect(context()).not.toBeNull());
    const project = context();
    expect(project).not.toBe(team);
    go("#/topic/t3");
    await waitFor(() => expect(context()).toBe(project));
    // Back home: the normal accent.
    go("#/");
    await waitFor(() => expect(context()).toBeNull());
    await waitFor(() => expect(accent()).toBe(normal));
  });
}

test("with Match project colors off, chats keep the app's accent", async () => {
  const { user } = await openApp("#/", PHONE);
  go("#/settings");
  const toggle = await screen.findByRole("switch", { name: "Match project colors" });
  expect(toggle).toHaveAttribute("aria-checked", "true");
  await user.click(toggle);
  await waitFor(() => expect(screen.getByRole("switch", { name: "Match project colors" })).toHaveAttribute("aria-checked", "false"));
  go("#/");
  await waitFor(() => expect(screen.queryByRole("switch", { name: "Match project colors" })).toBeNull());
  const normal = accent();
  go("#/topic/t1");
  await screen.findByRole("textbox", { name: "Message" });
  expect(context()).toBeNull();
  expect(accent()).toBe(normal);
  // Kept for this browser.
  await reloadApp();
  await screen.findByRole("textbox", { name: "Message" });
  expect(context()).toBeNull();
  go("#/settings");
  await waitFor(() => expect(screen.getByRole("switch", { name: "Match project colors" })).toHaveAttribute("aria-checked", "false"));
});
