// A project's Color from the chat list's project menu and the project page, at phone width:
// any project, one with no live agent too, and everything in its colour follows at once.
import { describe, expect, test } from "vitest";
import { agentsSent, all, go, mock, openApp, poll, reloadApp, screen, waitFor } from "../test/app";

const PHONE = { width: 390, height: 844 };
type User = Awaited<ReturnType<typeof openApp>>["user"];

const context = () => document.documentElement.dataset.context ?? null;
/** The project bar's colour, as its classes and style give it. */
const bar = (project: string) => {
  const el = all(".project").find((p) => p.querySelector(".project__name")?.textContent === project)?.querySelector(".q-pbar");
  if (!el) throw new Error(`no bar for ${project}`);
  return `${el.className}|${el.getAttribute("style") ?? ""}`;
};
const swatch = (name: string) => screen.getByRole("menuitemradio", { name });

/** A project page's Color: on a phone, in its Project actions menu. */
async function pageColor(user: User) {
  await user.click(await screen.findByRole("button", { name: "Project actions" }));
  await user.click(await screen.findByRole("menuitem", { name: "Color" }));
}
async function listColor(user: User, project: string) {
  await user.click(await screen.findByRole("button", { name: `Actions for ${project}` }));
  await user.click(await screen.findByRole("menuitem", { name: "Color" }));
}

test("a project takes another colour from its menu, and its page's accent follows", async () => {
  const picks = agentsSent("canvas_color");
  const { user } = await openApp("#/", PHONE);
  const before = await waitFor(() => bar("billing"));
  await listColor(user, "billing");
  await waitFor(() => expect(screen.getAllByRole("menuitemradio")).toHaveLength(12));
  // Its colour is ticked once the project's colours have arrived, which may be after the swatches.
  await waitFor(() => expect(all('[role="menuitemradio"][aria-checked="true"]')).toHaveLength(1));
  expect(swatch("Teal")).toHaveAttribute("aria-checked", "false");
  await user.click(swatch("Teal"));
  await poll(() => picks.length, (n) => expect(n).toBe(1));
  expect(picks[0]).toEqual({ project: "billing", color: 4 });
  await waitFor(() => expect(bar("billing")).not.toBe(before));

  // Its page wears it, and its Color (in Project actions on a phone) shows it checked; picking another changes the accent at once.
  go("#/project/billing");
  await waitFor(() => expect(context()).not.toBeNull());
  const teal = context();
  await pageColor(user);
  await waitFor(() => expect(swatch("Teal")).toHaveAttribute("aria-checked", "true"));
  await user.click(swatch("Rose"));
  await poll(() => picks.length, (n) => expect(n).toBe(2));
  expect(picks[1]).toEqual({ project: "billing", color: 10 });
  await waitFor(() => expect(context()).not.toBe(teal));

  // Kept by the server: after a reload it is still Rose.
  await reloadApp();
  await waitFor(() => expect(context()).not.toBeNull());
  await pageColor(user);
  await waitFor(() => expect(swatch("Rose")).toHaveAttribute("aria-checked", "true"));
});

test("a team's manager colour moves off its project's new colour", async () => {
  const { user } = await openApp("#/", PHONE);
  // t2 manages Fix the HUD resize in vendetta: its rail and tag colour differs from vendetta's whichever it takes.
  for (const name of ["Teal", "Sky", "Blue", "Indigo", "Violet", "Magenta"]) {
    await listColor(user, "vendetta");
    await user.click(await waitFor(() => swatch(name)));
    go("#/project/vendetta");
    await waitFor(() => expect(context()).not.toBeNull());
    const project = context();
    // The chat takes its team's colour once it shows, never its project's.
    go("#/topic/t1");
    await screen.findByRole("textbox", { name: "Message" });
    await waitFor(() => expect(context()).not.toBe(project));
    expect(context()).not.toBeNull();
    go("#/");
    await waitFor(() => expect(context()).toBeNull());
  }
});

describe("shared", () => {
  test("a project another person shares takes a colour named with their person, its own same-named one untouched", async () => {
    const picks = agentsSent("canvas_color");
    const { user } = await openApp("#/", { ...PHONE, before: () => mock("/sharing?on") });
    const title = "recipes · Ana";
    const before = await waitFor(() => bar(title));
    await listColor(user, title);
    await user.click(await waitFor(() => swatch("Violet")));
    await poll(() => picks.length, (n) => expect(n).toBe(1));
    expect(picks[0]).toEqual({ project: "recipes", color: 8, person: "ana" });
    await waitFor(() => expect(bar(title)).not.toBe(before));

    // Its page offers it too, the new one checked.
    go(`#/project/${encodeURIComponent(title)}`);
    await waitFor(() => expect(context()).not.toBeNull());
    await user.click(await screen.findByRole("button", { name: "Color" }));
    await waitFor(() => expect(swatch("Violet")).toHaveAttribute("aria-checked", "true"));
  });
});
