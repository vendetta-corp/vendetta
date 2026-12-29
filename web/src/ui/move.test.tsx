// Moving a chat to another computer from Details → Host: dropdown eligibility,
// checked current host, greyed unavailable hosts with reasons, confirmation dialog
// ("Move to NAME?", "Move" / "Move when this turn ends" + "Move now"), copy_unclear/
// project_unknown refusals, waiting & moving states, and "Stay on NAME".
import { afterEach, expect, test, vi } from "vitest";
import { chatTitle, mock, openAbout, openApp, screen, waitFor, within } from "../test/app";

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
  ctx.store.harnesses = ctx.store.harnesses.map((h) => (h.capabilities.includes("transcript_cwd") ? h : { ...h, capabilities: [...h.capabilities, "transcript_cwd"] }));
  ctx.store.changed();
  return ctx;
}

test("Move is absent from the chat menu, and Details → Host is plain text where a chat cannot move", async () => {
  const { user, store } = await openFleet("t9");
  // Chat menu no longer offers "Move to another computer…".
  await user.click(chatTitle());
  await screen.findByRole("menu");
  expect(screen.queryByRole("menuitem", { name: /Move/ })).toBeNull();
  await user.keyboard("{Escape}");

  // t9 runs in a sandbox: Details → Host is plain text with no dropdown button.
  const dialog = within(await openAbout(user, "Pantry sync"));
  expect(dialog.queryByRole("button", { name: "desk" })).toBeNull();
  expect(dialog.getByText("desk")).toBeInTheDocument();

  // Without another computer, even a normal chat shows plain text.
  store.workerList = store.workerList.slice(0, 1);
  store.changed();
});

test("Details → Host lists computers with current checked and unavailable ones grey with their reason", async () => {
  const { user, store } = await openFleet("t4");
  store.workerList = [
    { id: "w-desk", name: "desk", os: "linux", state: "linked" },
    { id: "w-vm", name: "vm", os: "linux", state: "linked" },
    { id: "w-away", name: "away", os: "macos", state: "unreachable" },
    { id: "w-old", name: "old", os: "linux", state: "unreachable", needs_update: true },
    { id: "w-none", name: "other", os: "linux", state: "linked" },
  ];
  // t4's topic worker id is w-vm in the mock; align with workerList.
  const vmId = store.state.topics.t4.worker!.id;
  store.workerList[1].id = vmId;
  // A local (non-git) project requires an existing checkout on the target computer.
  store.projects = [
    {
      id: "local:acme",
      name: store.state.groups[store.state.topics.t4.group!]!.name,
      cwd: "/tmp/acme",
      places: [
        { place: "desk", os: "linux", tags: [], checkout: "/tmp/acme", clonable: false },
        { place: "vm", os: "linux", tags: [], checkout: "/tmp/acme", clonable: false },
      ],
    },
  ];
  store.changed();

  const about = within(await openAbout(user, "Checkout copy"));
  const hostBtn = about.getByRole("button", { name: "vm" });
  await user.click(hostBtn);
  const menu = within(await screen.findByRole("menu", { name: "Host" }));

  const current = menu.getByRole("menuitemradio", { name: "vm" });
  expect(current).toHaveAttribute("aria-checked", "true");
  expect(menu.getByRole("menuitemradio", { name: "desk" })).toBeEnabled();

  const offline = menu.getByRole("menuitemradio", { name: /^away/ });
  expect(offline).toBeDisabled();
  expect(offline).toHaveTextContent("Offline");

  const needsUpdate = menu.getByRole("menuitemradio", { name: /^old/ });
  expect(needsUpdate).toBeDisabled();
  expect(needsUpdate).toHaveTextContent("Needs an update");

  const unknownProj = menu.getByRole("menuitemradio", { name: /^other/ });
  expect(unknownProj).toBeDisabled();
  expect(unknownProj).toHaveTextContent("Project unknown there");

  // Second press on Host button closes the menu rather than reopening it.
  await user.click(hostBtn);
  await waitFor(() => expect(screen.queryByRole("menu", { name: "Host" })).toBeNull());
});

test("mid-turn Details → Host asks Move to NAME? with Move when this turn ends / Move now, and shows waiting state with Stay on", async () => {
  const { user, store } = await openFleet("t1");
  const calls: Record<string, unknown>[] = [];
  let started = false;
  const origCall = store.call.bind(store);
  vi.spyOn(store, "call").mockImplementation(async (kind, action, args, wait) => {
    if (kind === "agents" && action === "move") {
      const a = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
      calls.push(a);
      if (!a.to) {
        return started
          ? { kind: "done", value: { agent: "a", computer: "vm", state: "waiting", waiting: "turn" } }
          : { kind: "done", value: { agent: "a", computer: "desk" } };
      }
      if (a.to === "desk") {
        started = false;
        return { kind: "done", value: { agent: "a", computer: "desk", state: "settled" } };
      }
      started = true;
      return { kind: "done", value: { agent: "a", computer: "vm", state: "waiting", waiting: "turn" } };
    }
    return origCall(kind, action, args, wait);
  });

  const about = within(await openAbout(user, store.state.topics.t1.title));
  await user.click(about.getByRole("button", { name: "desk" }));
  const menu = within(await screen.findByRole("menu", { name: "Host" }));
  await user.click(menu.getByRole("menuitemradio", { name: "vm" }));

  const dialog = await screen.findByRole("dialog", { name: "Move to vm?" });
  expect(dialog).toHaveTextContent("Moves to vm when this turn ends. Move now stops this turn first.");
  expect(within(dialog).getByRole("button", { name: "Move now" })).toBeInTheDocument();
  // Cancel leaves the dropdown as it was.
  await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Move to vm?" })).toBeNull());
  expect(about.getByRole("button", { name: "desk" })).toBeInTheDocument();

  // Pick vm again and confirm "Move when this turn ends".
  await user.click(about.getByRole("button", { name: "desk" }));
  await user.click(within(await screen.findByRole("menu", { name: "Host" })).getByRole("menuitemradio", { name: "vm" }));
  const confirm = await screen.findByRole("dialog", { name: "Move to vm?" });
  await user.click(within(confirm).getByRole("button", { name: "Move when this turn ends" }));

  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Move to vm?" })).toBeNull());
  // Details → Host row shows vm with "when this turn ends", message box stays open while waiting, and dropdown offers "Stay on desk".
  expect(about.getByRole("button", { name: "vm" })).toBeInTheDocument();
  expect(about.getByText("when this turn ends")).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "Message" })).toBeInTheDocument();
  await user.click(about.getByRole("button", { name: "vm" }));
  const waitingMenu = within(await screen.findByRole("menu", { name: "Host" }));
  await user.click(waitingMenu.getByRole("menuitem", { name: "Stay on desk" }));

  await waitFor(() => expect(about.queryByText("when this turn ends")).toBeNull());
  expect(calls.some((c) => c.to === "vm")).toBe(true);
  expect(calls.some((c) => c.to === "desk" && c.only_moving === true)).toBe(true);
});

test("idle Details → Host confirms Move to desk?, handles copy_unclear/project_unknown, and shows Moving… with Stay on", async () => {
  const { user, store } = await openFleet("t4");
  const calls: { action: string; args: Record<string, unknown> }[] = [];
  let started = false;
  const origCall = store.call.bind(store);
  vi.spyOn(store, "call").mockImplementation(async (kind, action, args, wait) => {
    if (kind === "agents" && action === "move") {
      const a = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
      calls.push({ action, args: a });
      if (!a.to) {
        return started
          ? { kind: "done", value: { agent: "a", computer: "desk", state: "moving", trouble: "desk is away" } }
          : { kind: "done", value: { agent: "a", computer: "vm" } };
      }
      if (a.to === "vm") {
        started = false;
        return { kind: "done", value: { agent: "a", computer: "vm", state: "settled" } };
      }
      if (!a.knowing) {
        return { kind: "failed", reason: "copy_unclear", message: "Whether the copy of this chat is whole can't be told" };
      }
      if (!a.project) {
        return { kind: "failed", reason: "project_unknown", message: "Which project this chat is of can't be told: name it" };
      }
      started = true;
      return { kind: "done", value: { agent: "a", computer: "desk", state: "moving", trouble: "desk is away" } };
    }
    return origCall(kind, action, args, wait);
  });

  store.projects = [{ id: "p-vendetta", name: "vendetta", cwd: "/tmp/v" }];
  store.changed();

  const about = within(await openAbout(user, "Checkout copy"));
  await user.click(about.getByRole("button", { name: "vm" }));
  await user.click(within(await screen.findByRole("menu", { name: "Host" })).getByRole("menuitemradio", { name: "desk" }));

  const dialog = await screen.findByRole("dialog", { name: "Move to desk?" });
  await waitFor(() => expect(dialog).toHaveTextContent("Work that was not pushed and what runs in the background stay behind."));
  await user.click(within(dialog).getByRole("button", { name: "Move" }));

  await waitFor(() => expect(dialog).toHaveTextContent("Whether the copy of this chat is whole can't be told"));
  await user.click(within(dialog).getByRole("button", { name: "Move anyway" }));

  await waitFor(() => expect(dialog).toHaveTextContent("Which project this chat is of can't be told: name it"));
  await user.click(within(dialog).getByRole("button", { name: "vendetta" }));

  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Move to desk?" })).toBeNull());
  expect(about.getByRole("button", { name: "desk" })).toBeInTheDocument();
  expect(about.getByText("Moving…")).toBeInTheDocument();
  const status = await screen.findByRole("status");
  expect(status).toHaveTextContent("Moving to desk…");
  expect(status).toHaveTextContent("desk is away");
  await user.click(within(status).getByRole("button", { name: "Stay on vm" }));

  await waitFor(() => expect(screen.queryByText("Moving to desk…")).toBeNull());
  const moveCalls = calls.filter((c) => c.args.to);
  expect(moveCalls.map((c) => c.args)).toEqual([
    expect.objectContaining({ to: "desk" }),
    expect.objectContaining({ to: "desk", knowing: "copy_unclear" }),
    expect.objectContaining({ to: "desk", knowing: "copy_unclear", project: "p-vendetta" }),
    expect.objectContaining({ to: "vm", only_moving: true }),
  ]);
});
