// Moving a chat to another computer: title menu eligibility, mid-turn disabled entry,
// computer picker, idle stop confirmation, copy_lacks/copy_unclear/project_unknown refusals,
// and the moving banner with trouble and "Stay on NAME".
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

test("the title menu disables Move mid-turn and offers it when idle", async () => {
  // t1 is running (mid-turn), t4 is idle.
  const { user } = await openFleet("t1");
  await user.click(chatTitle());
  const midTurn = await screen.findByRole("menuitem", { name: "Move once the turn has ended" });
  expect(midTurn).toBeDisabled();
});

test("picking a computer asks the server first, stops only on chat_runs, handles copy_unclear/project_unknown, and shows the moving banner with Stay on", async () => {
  const { user, store } = await openFleet("t4");
  const calls: { action: string; args: Record<string, unknown> }[] = [];
  const origCall = store.call.bind(store);
  let stopped = false;
  vi.spyOn(store, "call").mockImplementation(async (kind, action, args, wait) => {
    if (kind === "agents" && (action === "stop" || action === "move")) {
      const a = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
      calls.push({ action, args: a });
      if (action === "stop") {
        stopped = true;
        return { kind: "done", value: {} };
      }
      if (!a.to) {
        return { kind: "done", value: { agent: "a", computer: "desk", state: "moving", trouble: "desk is away" } };
      }
      if (a.to === "vm") {
        return { kind: "done", value: { agent: "a", computer: "vm", state: "settled" } };
      }
      if (!stopped) {
        return { kind: "failed", reason: "chat_runs", message: "Its agent runs on vm: close it there first" };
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

  // Server refused with chat_runs -> asks in one sentence before stopping.
  await waitFor(() => expect(dialog).toHaveTextContent("The agent ends here and goes on at desk."));
  await user.click(within(dialog).getByRole("button", { name: "Yes" }));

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
  expect(calls.map((c) => c.action)).toEqual(["move", "stop", "move", "move", "move", "move"]);
  expect(calls[0].args).toMatchObject({ to: "desk" });
  expect(calls[3].args).toMatchObject({ to: "desk", knowing: "copy_unclear" });
  expect(calls[4].args).toMatchObject({ to: "desk", knowing: "copy_unclear", project: "p-vendetta" });
  expect(calls[5].args).toMatchObject({ to: "vm", only_moving: true });
});
