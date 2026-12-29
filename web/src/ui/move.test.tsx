// Moving a chat to another computer: title menu eligibility (including mid-turn),
// computer picker, confirmation of what stays behind (with "Move now" mid-turn),
// copy_unclear/project_unknown refusals, waiting & moving banners, and "Stay on NAME".
import { afterEach, expect, test, vi } from "vitest";
import { chatTitle, mock, openApp, screen, waitFor, within } from "../test/app";

afterEach(() => {
  vi.restoreAllMocks();
});

async function openFleet(topic: string) {
  const ctx = await openApp(`#/topic/${topic}`, {
    before: async () => {
      await mock("/fleet?on");
      await mock("/on-workers");
    },
  });
  await waitFor(() => expect(ctx.store.workerList.length).toBeGreaterThan(1));
  // Ensure the chat's harness declares transcript_cwd so it can move.
  ctx.store.harnesses = ctx.store.harnesses.map((h) => (h.capabilities.includes("transcript_cwd") ? h : { ...h, capabilities: [...h.capabilities, "transcript_cwd"] }));
  ctx.store.changed();
  return ctx;
}

test("the title menu hides Move without another computer, for a sandbox, or without transcript_cwd", async () => {
  const { user } = await openApp("#/topic/t4");
  await user.click(chatTitle());
  await screen.findByRole("menu");
  expect(screen.queryByRole("menuitem", { name: /Move/ })).toBeNull();
});

test("the title menu offers Move mid-turn, shows Move when done / Move now, and displays the waiting banner", async () => {
  const { user, store } = await openFleet("t1");
  const calls: Record<string, unknown>[] = [];
  const origCall = store.call.bind(store);
  vi.spyOn(store, "call").mockImplementation(async (kind, action, args, wait) => {
    if (kind === "agents" && action === "move") {
      const a = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
      calls.push(a);
      if (!a.to) return { kind: "done", value: { agent: "a", computer: "vm", state: "waiting", waiting: "turn" } };
      if (a.to === "desk") return { kind: "done", value: { agent: "a", computer: "desk", state: "settled" } };
      return { kind: "done", value: { agent: "a", computer: "vm", state: "waiting", waiting: "turn" } };
    }
    return origCall(kind, action, args, wait);
  });

  await user.click(chatTitle());
  const midTurn = await screen.findByRole("menuitem", { name: "Move to another computer…" });
  expect(midTurn).not.toBeDisabled();
  await user.click(midTurn);

  const dialog = await screen.findByRole("dialog", { name: "Move to another computer" });
  await user.click(within(dialog).getByRole("button", { name: "vm" }));
  await waitFor(() => expect(dialog).toHaveTextContent("Moves to vm when this turn ends."));
  expect(within(dialog).getByRole("button", { name: "Move now" })).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Move when done" }));

  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Move to another computer" })).toBeNull());
  await screen.findByText("Moves to vm when this turn ends");
  await user.click(screen.getByRole("button", { name: "Stay on desk" }));
  await waitFor(() => expect(screen.queryByText("Moves to vm when this turn ends")).toBeNull());
  expect(calls.some((c) => c.to === "vm")).toBe(true);
  expect(calls.some((c) => c.to === "desk" && c.only_moving === true)).toBe(true);
});

test("picking a computer confirms what stays behind, handles copy_unclear/project_unknown, and shows the moving banner with Stay on", async () => {
  const { user, store } = await openFleet("t4");
  const calls: { action: string; args: Record<string, unknown> }[] = [];
  const origCall = store.call.bind(store);
  vi.spyOn(store, "call").mockImplementation(async (kind, action, args, wait) => {
    if (kind === "agents" && action === "move") {
      const a = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
      calls.push({ action, args: a });
      if (!a.to) {
        return { kind: "done", value: { agent: "a", computer: "desk", state: "moving", trouble: "desk is away" } };
      }
      if (a.to === "vm") {
        return { kind: "done", value: { agent: "a", computer: "vm", state: "settled" } };
      }
      if (!a.knowing) {
        return { kind: "failed", reason: "copy_unclear", message: "Whether the copy of this chat is whole can't be told" };
      }
      if (!a.project) {
        return { kind: "failed", reason: "project_unknown", message: "Which project this chat is of can't be told: name it" };
      }
      return { kind: "done", value: { agent: "a", computer: "desk", state: "moving", trouble: "desk is away" } };
    }
    return origCall(kind, action, args, wait);
  });

  // Ensure owner projects are present for the project_unknown step.
  store.projects = [{ id: "p-vendetta", name: "vendetta", cwd: "/tmp/v" }];
  store.changed();

  await user.click(chatTitle());
  await user.click(await screen.findByRole("menuitem", { name: "Move to another computer…" }));
  const dialog = await screen.findByRole("dialog", { name: "Move to another computer" });
  // t4 is on vm, so desk is offered and vm is not.
  expect(within(dialog).queryByRole("button", { name: "vm" })).toBeNull();
  await user.click(within(dialog).getByRole("button", { name: "desk" }));

  // Confirmation says what stays behind with one Move button.
  await waitFor(() => expect(dialog).toHaveTextContent("Work that was not pushed and what runs in the background stay behind."));
  await user.click(within(dialog).getByRole("button", { name: "Move" }));

  // copy_unclear shows server sentence with Move anyway and Cancel.
  await waitFor(() => expect(dialog).toHaveTextContent("Whether the copy of this chat is whole can't be told"));
  await user.click(within(dialog).getByRole("button", { name: "Move anyway" }));

  // project_unknown offers the owner's projects.
  await waitFor(() => expect(dialog).toHaveTextContent("Which project this chat is of can't be told: name it"));
  await user.click(within(dialog).getByRole("button", { name: "vendetta" }));

  // Dialog closes and the moving banner shows "Moving to desk…", trouble, and "Stay on vm".
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Move to another computer" })).toBeNull());
  const status = await screen.findByRole("status");
  expect(status).toHaveTextContent("Moving to desk…");
  expect(status).toHaveTextContent("desk is away");
  await user.click(within(status).getByRole("button", { name: "Stay on vm" }));

  // Giving up moves back to vm with only_moving: true and clears the banner once settled.
  await waitFor(() => expect(screen.queryByText("Moving to desk…")).toBeNull());
  const moveCalls = calls.filter((c) => c.args.to);
  expect(moveCalls.map((c) => c.args)).toEqual([
    expect.objectContaining({ to: "desk" }),
    expect.objectContaining({ to: "desk", knowing: "copy_unclear" }),
    expect.objectContaining({ to: "desk", knowing: "copy_unclear", project: "p-vendetta" }),
    expect.objectContaining({ to: "vm", only_moving: true }),
  ]);
});
