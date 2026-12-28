// Workers (docs/app-protocol.md, "Workers"): every chat names its worker on its row and header, and its
// info window lists what else runs there; on a worker's own pairing other workers' chats stay listed and readable
// but read-only.
import { expect, test } from "vitest";
import { all, mock, openAbout, openApp, row, screen, sentFrames, strip, waitFor, within } from "../test/app";

const DESK = "00112233aabbccdd";

const host = (el: ParentNode) => el.querySelector<HTMLElement>(".place__part.is-host");

test("on a fleet each chat's row and header name its worker, and its info window opens what runs there", async () => {
  const { user } = await openApp("#/", {
    before: async () => {
      await mock("/fleet?on");
      await mock("/on-workers");
    },
  });
  await waitFor(() => expect(host(row("Checkout copy"))).toHaveTextContent(/^vm$/));
  expect(host(row("Product photos"))).toHaveTextContent(/^desk$/);
  // A sandbox's place: its worker first, then the sandbox.
  expect(row("Pantry sync").querySelector(".row__place")).toHaveTextContent(/^desk · groceries$/);
  await user.click(row("Checkout copy").querySelector<HTMLElement>(".row__link")!);
  await waitFor(() => expect(host(document.querySelector(".chat__head")!)).toHaveTextContent(/^vm$/));
  // The host's menu: another agent of the project there, then the agents already on it, none of another host.
  const about = within(await openAbout(user, "Checkout copy"));
  const button = about.getByRole("button", { name: "vm" });
  // vm is a Mac.
  expect(button.closest("dd")).toHaveTextContent("macOS");
  await user.click(button);
  const items = () => screen.getAllByRole("menuitem").map((el) => el.textContent ?? "");
  await waitFor(() => expect(items().length).toBeGreaterThan(0));
  expect(items().some((t) => t.includes("Product photos"))).toBe(false);
  await user.keyboard("{Escape}");
  // Escape closes the menu alone, then the window, and the title has the focus again.
  await waitFor(() => expect(screen.queryByRole("menuitem")).toBeNull());
  expect(screen.getByRole("dialog", { name: "About Checkout copy" })).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "About Checkout copy" })).toBeNull());
  expect(document.querySelector(".chat__about")).toHaveFocus();
});

test("off a fleet no chat names a worker", async () => {
  await openApp("#/");
  await waitFor(() => row("Checkout copy"));
  expect(all(".sidebar .place__part.is-host")).toHaveLength(0);
});

test("on a worker's pairing another worker's chat takes input as its own do", async () => {
  const { user } = await openApp("#/", {
    before: async () => {
      await mock("/fleet?paired");
      await mock("/on-workers?vm=t2,t3");
    },
  });
  await waitFor(() => expect(host(row("Checkout copy"))).toHaveTextContent(/^vm$/));
  expect(host(row("Checkout copy"))).not.toHaveClass("is-down");
  await user.click(row("Checkout copy").querySelector<HTMLElement>(".row__link")!);
  await user.type(await screen.findByRole("textbox", { name: "Message" }), "Through desk{Enter}");
  await waitFor(() => expect(sentFrames(["send"])).toHaveLength(1));
  // A question on vm takes its answer here too.
  await user.click(row("Fix the HUD resize").querySelector<HTMLElement>(".row__link")!);
  const question = await waitFor(() => document.querySelector<HTMLElement>(".question")!);
  for (const option of within(question).getAllByRole("radio")) expect(option).toBeEnabled();
});

test("a chat of a worker that is out of reach is listed and reads, but takes no input: no composer, no answers, and its menu offers little but Delete", async () => {
  const { user } = await openApp("#/", {
    width: 1280,
    height: 900,
    before: async () => {
      await mock("/fleet?paired");
      await mock("/fleet?vm=unreachable");
      await mock("/on-workers?vm=t2,t3");
    },
  });
  // Listed, its host offline; desk's own chats take input.
  await waitFor(() => expect(host(row("Checkout copy"))).toHaveTextContent(/^vm offline$/));
  expect(host(row("Checkout copy"))).toHaveClass("is-down");
  expect(host(row("Product photos"))).not.toHaveClass("is-down");
  // Its menu keeps opening, muting, marking read, the owner's own Snooze and Settle, and Delete, which waits for its computer.
  await user.pointer({ keys: "[MouseRight]", target: row("Checkout copy") });
  const items = (await screen.findAllByRole("menuitem")).map((item) => item.textContent?.trim().replace(/\+$/, ""));
  expect(items.filter((label) => !["Open chat", "Open in new window", "Mute", "Unmute", "Mark as read", "Snooze…", "Settle"].includes(label ?? ""))).toEqual(["Delete agent…"]);
  expect(items).toContain("Mute");
  await user.keyboard("{Escape}");
  // Opened, it reads: its messages show, with the kit's note in the composer's place.
  await user.click(row("Checkout copy").querySelector<HTMLElement>(".row__link")!);
  const column = () => within(document.querySelector<HTMLElement>(".chat__column")!);
  await waitFor(() => expect(column().getByText(/Almost yours/)).toBeInTheDocument());
  expect(screen.getByText(/^vm isn't linked to the coordinator\./)).toBeInTheDocument();
  expect(screen.queryByRole("textbox", { name: "Message" })).toBeNull();
  expect(strip()).toHaveTextContent("vm is unreachable");
  expect(screen.queryByRole("tab", { name: "Terminal" })).toBeNull();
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

test("a chat of a worker older than the coordinator's says its worker needs the update", async () => {
  await openApp("#/topic/t2", {
    width: 1280,
    height: 900,
    before: async () => {
      await mock("/fleet?on");
      await mock("/fleet?vm=old");
      await mock("/on-workers?vm=t2,t3");
    },
  });
  expect(await screen.findByText(/^vm needs the update: /)).toBeInTheDocument();
  expect(screen.queryByRole("textbox", { name: "Message" })).toBeNull();
});

test("a worker's pairing names its own worker and is no coordinator's", async () => {
  await openApp("#/", { before: () => mock("/fleet?paired") });
  const { store } = await import("../model/store");
  await waitFor(() => expect(store.pairedWorker).toBe(DESK));
  expect(store.coordinator).toBe(false);
});

test("an empty list, a worker leaving its coordinator, and unpairing each forget the workers", async () => {
  await openApp("#/", { before: () => mock("/fleet?paired") });
  const { store } = await import("../model/store");
  const kept = () => localStorage.getItem("vendetta.mock.workerList");
  await waitFor(() => expect(store.workerList).toHaveLength(2));
  expect(kept()).not.toBeNull();
  // An empty list is no fleet.
  await mock("/fleet?empty");
  await waitFor(() => expect(store.workerList).toHaveLength(0));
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

test("one computer's own app says where another computer's chat is, not that it is gone", async () => {
  (globalThis as { VENDETTA_TEST?: object }).VENDETTA_TEST = { PUSH_WAIT_MS: 50 };
  const { store } = await openApp("#/topic/of-another", { before: () => mock("/fleet?paired") });
  const says = "This app is connected to desk alone. Chats with agents on other computers are on the coordinator: https://web.example";
  const chat = within(await screen.findByRole("main"));
  expect(await chat.findByRole("heading", { name: "This chat isn't here" })).toBeInTheDocument();
  expect(chat.getByRole("link", { name: "https://web.example" }).closest("p")).toHaveTextContent(says);
  expect(chat.queryByText("This chat is gone")).toBeNull();
  // A push of the coordinator's, about a chat desk's app does not list.
  store.openPush({ topic: "of-another", fleetKey: "fleet-of-another" });
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(says));
});
