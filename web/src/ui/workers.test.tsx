// Workers (docs/app-protocol.md, "Workers"): every chat shows its worker's icon on its row and
// header, named on hover; on a worker's own pairing other workers' chats stay listed and readable
// but read-only; Settings → Workers lists each worker and lets the admin pick its icon.
import { expect, test } from "vitest";
import { all, mock, openApp, row, screen, sentFrames, waitFor, within } from "../test/app";

const DESK = "00112233aabbccdd";
const VM = "8899aabbccddeeff";

const iconOf = (el: ParentNode) => el.querySelector<HTMLElement>(".worker-icon");

test("on a fleet each chat's row and header show its worker's icon, its name on hover", async () => {
  const { user } = await openApp("#/", {
    before: async () => {
      await mock("/fleet?on");
      await mock("/on-workers");
    },
  });
  // vm is a Mac: apple; desk runs Linux.
  await waitFor(() => expect(iconOf(row("Checkout copy"))?.dataset.icon).toBe("apple"));
  expect(iconOf(row("Checkout copy"))).toHaveAttribute("title", "vm");
  expect(iconOf(row("Product photos"))?.dataset.icon).toBe("linux");
  expect(iconOf(row("Product photos"))).toHaveAttribute("title", "desk");
  // Beside its icon a host's place has no rack of its own; a sandbox's keeps its box.
  expect(row("Product photos").querySelector(".place-mark svg")).toBeNull();
  await user.click(row("Checkout copy").querySelector<HTMLElement>(".row__link")!);
  await waitFor(() => expect(document.querySelector(".chat__head .worker-icon")).toHaveAttribute("title", "vm"));
  expect(document.querySelector<HTMLElement>(".chat__head .worker-icon")?.dataset.icon).toBe("apple");
});

test("off a fleet no chat shows a worker icon, and Settings lists no workers", async () => {
  await openApp("#/");
  await waitFor(() => row("Checkout copy"));
  expect(all(".sidebar .worker-icon")).toHaveLength(0);
  location.hash = "#/settings";
  await screen.findByRole("main", { name: "Settings" });
  expect(screen.queryByRole("region", { name: "Workers" })).toBeNull();
});

test("on a worker's pairing another worker's chat is listed and reads, but takes no input: no composer, no answers, a read-only menu", async () => {
  const { user } = await openApp("#/", {
    width: 1280,
    height: 900,
    before: async () => {
      await mock("/fleet?paired");
      await mock("/on-workers?vm=t2,t3");
    },
  });
  // Listed, its icon and an unreachable mark; desk's own chats take input.
  await waitFor(() => expect(within(row("Checkout copy")).getByRole("img", { name: "On vm, unreachable" })).toBeInTheDocument());
  expect(within(row("Product photos")).queryByRole("img", { name: /unreachable/ })).toBeNull();
  // Its menu keeps opening, pinning, muting, marking read, and usage; nothing that changes it.
  await user.pointer({ keys: "[MouseRight]", target: row("Checkout copy") });
  const items = (await screen.findAllByRole("menuitem")).map((item) => item.textContent?.trim());
  expect(items.filter((label) => !["Open chat", "Open in new window", "Pin", "Unpin", "Mute", "Unmute", "Mark as read", "Usage & Context"].includes(label ?? ""))).toEqual([]);
  expect(items).toContain("Mute");
  await user.keyboard("{Escape}");
  // Opened, it reads: its messages show, with the kit's note in the composer's place.
  await user.click(row("Checkout copy").querySelector<HTMLElement>(".row__link")!);
  const column = () => within(document.querySelector<HTMLElement>(".chat__column")!);
  await waitFor(() => expect(column().getByText(/Almost yours/)).toBeInTheDocument());
  expect(screen.getByText("vm can't be reached from here, so this chat is read-only.")).toBeInTheDocument();
  expect(document.querySelector(".chat__column .composer")).toBeNull();
  expect(screen.queryByRole("button", { name: "View terminal" })).toBeNull();
  expect(column().queryAllByRole("button", { name: "Reply" })).toHaveLength(0);
  // A question on vm shows its options, which take no answer here.
  await user.click(row("Fix the HUD resize").querySelector<HTMLElement>(".row__link")!);
  const question = await waitFor(() => document.querySelector<HTMLElement>(".question")!);
  for (const option of within(question).getAllByRole("radio")) expect(option).toBeDisabled();
  // An approval on vm shows no buttons.
  await user.click(row("Release notes").querySelector<HTMLElement>(".row__link")!);
  await waitFor(() => expect(column().getByTestId("approval-card")).toBeInTheDocument());
  expect(within(column().getByTestId("approval-card")).queryByRole("button", { name: "Allow once" })).toBeNull();
  expect(sentFrames(["send", "press"])).toHaveLength(0);
});

test("a worker's pairing never falls back to the coordinator and stays on its own endpoint", async () => {
  await openApp("#/", { before: () => mock("/fleet?paired") });
  const { store } = await import("../model/store");
  await waitFor(() => expect(store.pairedWorker).toBe(DESK));
  expect(store.coordinator).toBe(false);
  expect(store.direct).toBeNull();
});

test("Settings → Workers lists each worker with its OS and icon, and the admin picks one", async () => {
  const { user } = await openApp("#/settings", {
    before: async () => {
      await mock("/features?admin=true");
      await mock("/fleet?on");
      await mock("/on-workers");
    },
  });
  const panel = within(await screen.findByRole("region", { name: "Workers" }));
  const workerRow = (name: string) => document.querySelector<HTMLElement>(`.worker-row[data-worker="${name}"]`)!;
  await waitFor(() => expect(workerRow("vm")).toBeTruthy());
  expect(workerRow("desk")).toHaveTextContent("Linux");
  expect(workerRow("vm")).toHaveTextContent("macOS");
  expect(workerRow("vm").querySelector(".worker-row__icon")).toHaveAttribute("aria-label", "Icon Apple");
  expect(panel.getAllByText("Linked")).toHaveLength(2);
  // A built-in icon.
  await user.click(within(workerRow("desk")).getByRole("button", { name: "Icon…" }));
  let dialog = within(await screen.findByRole("dialog", { name: "desk's icon" }));
  expect(dialog.getAllByRole("radio").map((r) => r.textContent)).toEqual(["Linux", "Apple", "Desktop", "Laptop", "Server", "Raspberry Pi", "Cloud"]);
  await user.click(dialog.getByRole("radio", { name: "Server" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "desk's icon" })).toBeNull());
  expect(sentFrames(["workers"]).map((f) => [f.action, f.args])).toEqual([["set_icon", { id: DESK, icon: "server" }]]);
  await waitFor(() => expect(workerRow("desk").querySelector(".worker-row__icon")).toHaveAttribute("aria-label", "Icon Server"));
  // Any one emoji; a word is not one.
  await user.click(within(workerRow("vm")).getByRole("button", { name: "Icon…" }));
  dialog = within(await screen.findByRole("dialog", { name: "vm's icon" }));
  await user.type(dialog.getByRole("textbox", { name: "Emoji" }), "rocket");
  expect(dialog.getByText("Type a single emoji.")).toBeInTheDocument();
  expect(dialog.getByRole("button", { name: "Use" })).toBeDisabled();
  await user.clear(dialog.getByRole("textbox", { name: "Emoji" }));
  await user.type(dialog.getByRole("textbox", { name: "Emoji" }), "🦀");
  await user.click(dialog.getByRole("button", { name: "Use" }));
  await waitFor(() => expect(workerRow("vm").querySelector(".worker-row__icon")).toHaveAttribute("aria-label", "Icon 🦀"));
  expect(sentFrames(["workers"]).at(-1)?.args).toEqual({ id: VM, icon: "🦀" });
  // Its chats show it at once.
  location.hash = "#/";
  await waitFor(() => expect(iconOf(row("Checkout copy"))?.dataset.icon).toBe("🦀"));
  // Back to its OS's default.
  location.hash = "#/settings";
  await waitFor(() => expect(workerRow("vm")).toBeTruthy());
  await user.click(within(workerRow("vm")).getByRole("button", { name: "Icon…" }));
  dialog = within(await screen.findByRole("dialog", { name: "vm's icon" }));
  await user.click(dialog.getByRole("button", { name: /Default for macOS/ }));
  await waitFor(() => expect(workerRow("vm").querySelector(".worker-row__icon")).toHaveAttribute("aria-label", "Icon Apple"));
  expect(sentFrames(["workers"]).at(-1)?.args).toEqual({ id: VM, icon: null });
});

test("an icon the coordinator can't take says why, plainly, and nothing changes", async () => {
  const { user } = await openApp("#/settings", {
    before: async () => {
      await mock("/features?admin=true");
      await mock("/fleet?paired&icon-refuse=coordinator_unreachable");
    },
  });
  await screen.findByRole("region", { name: "Workers" });
  const vm = await waitFor(() => document.querySelector<HTMLElement>('.worker-row[data-worker="vm"]')!);
  // desk is this app's own worker.
  expect(document.querySelector('.worker-row[data-worker="desk"]')).toHaveTextContent("This app's worker");
  await user.click(within(vm).getByRole("button", { name: "Icon…" }));
  const dialog = within(await screen.findByRole("dialog", { name: "vm's icon" }));
  await user.click(dialog.getByRole("radio", { name: "Cloud" }));
  expect(await dialog.findByRole("alert")).toHaveTextContent("The coordinator can't be reached, so icons can't change until it's back.");
  expect(vm.querySelector(".worker-row__icon")).toHaveAttribute("aria-label", "Icon Apple");
});

test("a device that isn't the admin's sees the workers but picks no icon", async () => {
  await openApp("#/settings", { before: () => mock("/fleet?on") });
  const panel = within(await screen.findByRole("region", { name: "Workers" }));
  await waitFor(() => expect(panel.getByText("vm")).toBeInTheDocument());
  expect(panel.queryByRole("button", { name: "Icon…" })).toBeNull();
});

test("an empty list, a worker leaving its coordinator, and unpairing each forget the workers", async () => {
  await openApp("#/settings", { before: () => mock("/fleet?paired") });
  const { store } = await import("../model/store");
  const kept = () => localStorage.getItem("vendetta.workerList");
  await screen.findByRole("region", { name: "Workers" });
  await waitFor(() => expect(store.workerList).toHaveLength(2));
  expect(kept()).not.toBeNull();
  // An empty list is no fleet.
  await mock("/fleet?empty");
  await waitFor(() => expect(screen.queryByRole("region", { name: "Workers" })).toBeNull());
  expect(kept()).toBeNull();
  await mock("/fleet?vm=unreachable");
  await waitFor(() => expect(store.workerList).toHaveLength(2));
  // desk leaves its coordinator: back, it names no `self_worker` and no workers.
  await mock("/fleet?left");
  await waitFor(() => expect(store.pairedWorker).toBeUndefined());
  expect(store.workerList).toHaveLength(0);
  expect(kept()).toBeNull();
  await mock("/fleet?on");
  await mock("/fleet?vm=linked");
  await waitFor(() => expect(store.workerList).toHaveLength(2));
  await store.unpair();
  expect(store.workerList).toHaveLength(0);
  expect(kept()).toBeNull();
});
